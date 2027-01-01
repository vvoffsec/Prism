use crate::AppHandle;
use crate::{
    chat::{self, Control},
    checks, err, git,
    state::*,
    Result,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{atomic::Ordering, Arc, Mutex},
    thread,
};
#[cfg(feature = "webview")]
use tauri::Emitter;

pub struct Core {
    pub db: Mutex<Db>,
    pub dir: PathBuf,
    pub app: AppHandle,
    pub active: Mutex<HashMap<String, Control>>,

    pub git: Mutex<()>,
    pub queue: Mutex<()>,
    pub checking: Mutex<()>,
}
pub type Host = Arc<Core>;
impl Core {
    pub fn change<T>(&self, f: impl FnOnce(&mut Db) -> Result<T>) -> Result<T> {
        self.change_retaining_failure(false, f)
    }
    // A failed check is an observation, unlike an action requiring a durable
    // commit. Keep the block visible even if storage fails. The caller must
    // still handle the error and retry saving before doing more work.
    pub(crate) fn change_retaining_failure<T>(
        &self,
        observed_failure: bool,
        f: impl FnOnce(&mut Db) -> Result<T>,
    ) -> Result<T> {
        let mut db = self.db.lock().map_err(err)?;
        let mut staged = db.clone();
        staged.revision += 1;
        let value = f(&mut staged)?;
        staged.version = staged.storage_version();
        let saved = staged.save(&self.dir);
        if saved.is_ok() || observed_failure {
            *db = staged;
            drop(db);
            let _ = self.app.emit("changed", ());
        }
        saved.map(|_| value)
    }
    pub fn wt(&self, id: &str) -> Result<PathBuf> {
        validate_task_id(id)?;
        Ok(self.dir.join("wt").join(id))
    }
    pub fn chat_path(&self, id: &str) -> Result<PathBuf> {
        transcript_path(&self.dir, id)
    }
    pub fn stop(&self, id: &str) -> Result<()> {
        let active = self.active.lock().map_err(err)?;
        let c = active.get(id).ok_or("Task is no longer active.")?;
        c.user_stopped.store(true, Ordering::Relaxed);
        c.stop.store(true, Ordering::Release);
        Ok(())
    }
    pub(crate) fn record_failure(&self, id: &str, c: &Control, reason: &str) -> Result<()> {
        self.change(|db| {
            let j = db.job(id)?;
            let stopped = c.stop.load(Ordering::Acquire);
            let state =
                if db.closing && j.attempt.is_some() && !c.user_stopped.load(Ordering::Relaxed) {
                    "Recovering"
                } else if stopped {
                    "Stopped"
                } else if j.state == "Checking" {
                    "Held"
                } else {
                    "Failed"
                };
            db.update(id, state, reason)?;
            Ok(())
        })
    }
    pub fn capacity(&self, cli: &str, fresh: bool) -> Result<Capacity> {
        let _guard = self.checking.lock().map_err(err)?;
        if self.db.lock().map_err(err)?.installing.as_deref() == Some(cli) {
            return Err(format!(
                "{cli} is updating. Check usage after installation."
            ));
        }
        if !fresh {
            if let Some(c) = self.db.lock().map_err(err)?.allowance(cli).filter(|c| {
                (c.checked..=c.checked + 5).contains(&now())
                    && c.windows.iter().all(|w| w.2.is_none_or(|r| r > now()))
            }) {
                return Ok(c.clone());
            }
        }
        let info = crate::quota::usage(cli);
        self.change(|d| {
            let cap = info.as_ref().ok().cloned();
            if cli == "codex" {
                d.capacity = cap
            } else if let Some(c) = cap {
                d.allowances.insert(cli.into(), c);
            } else {
                d.allowances.remove(cli);
            }
            Ok(())
        })?;
        info
    }
    // A scheduling fault belongs to the queue, not the result just saved.
    pub(crate) fn resume_queue(self: &Arc<Self>) {
        if let Err(e) = self.pump() {
            let _ = self.app.emit("fault", e);
        }
    }
    pub fn pump(self: &Arc<Self>) -> Result<()> {
        let _guard = self.queue.lock().map_err(err)?;
        loop {
            let db = self.db.lock().map_err(err)?;
            let agent = db.next();
            #[cfg(not(feature = "webview"))]
            if let Some(id) = crate::verification::queue::choose(&db, agent.is_some()) {
                drop(db);
                crate::verification::queue::launch(self, &id)?;
                continue;
            }
            drop(db);
            let Some(id) = agent else {
                return Ok(());
            };
            let (c, pipes) = chat::controls();
            self.active
                .lock()
                .map_err(err)?
                .insert(id.clone(), c.clone());
            let start = self.change(|d| {
                if d.job(&id)?.state != "Queued" {
                    return Err("Task changed.".into());
                }
                d.agent_turn = false;
                Ok(d.update(&id, "Checking", "Checking route and capacity")?
                    .clone())
            });
            let job = match start {
                Ok(j) => j,
                Err(e) => {
                    self.active.lock().unwrap().remove(&id);
                    return Err(e);
                }
            };
            let core = self.clone();
            thread::spawn(move || {
                let result = core.run(job, pipes);
                if let Err(e) = result {
                    let _ = core.record_failure(&id, &c, &e);
                }
                core.active.lock().unwrap().remove(&id);
                core.resume_queue();
            });
        }
    }
    pub fn before_send(&self, job: &Job, stop: &std::sync::atomic::AtomicBool) -> Result<()> {
        crate::review::panel::verify_fix(self, job)?;
        if stop.load(Ordering::Relaxed) {
            return Err("Stopped before sending.".into());
        }
        if job.candidate.is_some()
            || job.round.is_some()
            || job.review.as_ref().is_some_and(|r| !r.round.is_empty())
        {
            crate::review::panel::recovery::before_send(self, job, stop)?;
            if stop.load(Ordering::Relaxed) {
                return Err("Stopped before sending.".into());
            }
        }
        Ok(())
    }
    fn run(self: &Arc<Self>, mut job: Job, pipes: chat::Pipes) -> Result<()> {
        let id = &job.id;
        let mut wt = self.wt(id)?;
        let (p, context) = {
            let db = self.db.lock().map_err(err)?;
            let p = db.project(&job.project)?.clone();
            crate::review::validate_job(&db, &job)?;
            crate::review::panel::validate_reader(&db, &job)?;
            let mut prior = db
                .jobs
                .iter()
                .filter(|j| {
                    j.project == p.id
                        && j.planner
                        && j.round.is_none()
                        && j.plan.is_some()
                        && j.route == job.route
                        && !j.archived
                })
                .rev()
                .take(4)
                .map(|j| {
                    format!(
                        "Earlier user: {}\nEarlier reply: {}",
                        j.prompt,
                        j.plan.as_ref().unwrap().reply
                    )
                })
                .collect::<Vec<_>>();
            prior.reverse();
            (p, prior.join("\n"))
        };
        if job.route.local && p.routing.current.local_workers == crate::routing::LocalWorkers::Off {
            return Err("Local models are off for this project.".into());
        }
        if job.round.is_some() {
            job.prompt = crate::review::panel::synthesis(self, &job)?;
        }
        #[cfg(not(feature = "webview"))]
        if job.candidate.is_some() {
            job.prompt = crate::review::integration::checked_packet(self, &job, &pipes.stop)?;
        }
        if job.route.local {
            let actual = crate::profiles::inspect(&job.route)?;
            if job.route.fingerprint.as_deref() != Some(&actual) {
                return Err("Save a verified profile. Engine or model identity changed.".into());
            }
            if job.review.is_none()
                && job.decision.as_ref().is_none_or(|d| d.source != "manual")
                && (p.routing.current.local_workers != crate::routing::LocalWorkers::Rules
                    || !self.db.lock().map_err(err)?.qualified(&job.route))
            {
                return Err("Automatic local work requires rule-based assignments and a passing capability test.".into());
            }
        }
        job.route.validate(
            p.routing.current.ai_project
                || p.name.eq_ignore_ascii_case("Prism")
                || is_ai(&job.prompt)
                || is_ai(&job.title)
                || job.followup.as_ref().is_some_and(|t| is_ai(t)),
            job.planner,
        )?;
        if !job.route.local && cfg!(feature = "live-fixtures") && job.route.model != "gpt-6-luna" {
            return Err("Only GPT-6 Luna is enabled for live tests.".into());
        }
        if let Some(d) = &job.decision {
            if d.target_cli != job.route.cli() || d.blocked.is_some() || d.route != job.route {
                return Err("The approved destination does not match this task.".into());
            }
        }
        let cli = job.route.cli();
        if cli == "claude" && !self.db.lock().map_err(err)?.claude_enabled {
            return Err("Enable Claude Code in Usage first.".into());
        }
        let codex = git::binary(cli)?;
        if codex.starts_with(&p.root) {
            return Err("Install the CLI outside the project.".into());
        }
        if !job.route.local {
            let cap = self.capacity(cli, false)?;
            if let Err(e) = cap.check(Some(&job.route.model)) {
                if !pipes.stop.load(Ordering::Relaxed)
                    && self.change(|db| db.schedule(id, &cap, false, now()))?
                {
                    return Ok(());
                }
                return Err(e);
            }
        }
        if pipes.stop.load(Ordering::Relaxed) {
            return Err("Stopped before launch.".into());
        }
        crate::review::panel::verify_fix(self, &job)?;
        if p.direct {
            p.verify_folder()?;
            if !job.base.is_empty() || job.review.is_some() {
                return Err("Git review jobs cannot run directly in a folder.".into());
            }
            wt = p.root.clone();
        } else {
            let _git = self.git.lock().map_err(err)?;
            if git::identity(&p.root)?.1 != p.common {
                return Err("Project identity changed. Verify the checkout.".into());
            }
            if job.attempt.is_some() && wt.try_exists().map_err(err)? {
                crate::review::panel::recovery::clean_checkout(&p, &job, &wt)?;
            } else if job.session.is_some() && !job.planner {
                git::verify(&p.root, &wt, &job.branch())?;
            } else {
                if !job.after.is_empty() {
                    let db = self.db.lock().map_err(err)?;
                    let mut bases = Vec::new();
                    for dep in &job.after {
                        let prev = db.job(dep)?;
                        if prev.state != "Accepted" || prev.project != p.id {
                            return Err("Review the prerequisite first.".into());
                        }
                        let base = prev
                            .accepted_revision
                            .as_deref()
                            .ok_or("Missing approved revision.")?;
                        if !bases.contains(&base) {
                            bases.push(base)
                        }
                    }
                    if bases.len() != 1 {
                        return Err("Dependencies need an integrated revision. Prepare one before replanning.".into());
                    }
                    job.base = bases[0].to_string();
                }
                self.change(|db| {
                    db.update(id, "Starting", "Creating isolated checkout")?
                        .base = job.base.clone();
                    Ok(())
                })?;
                git::add(&p.root, &wt, &job.branch(), &job.base)?;
            }
        }
        if pipes.stop.load(Ordering::Relaxed) {
            return Err("Stopped before launch.".into());
        }
        self.change(|db| {
            db.update(
                id,
                "Running",
                if job.planner {
                    "Reading the project"
                } else {
                    "Working"
                },
            )?;
            Ok(())
        })?;
        if job.review.is_some() {
            chat::worker(self, &job, &wt, pipes, None)?;
            let log = chat::Chat::load(&self.chat_path(id)?)?;
            if log.cut
                || log
                    .entries
                    .iter()
                    .any(|e| matches!(e.kind.as_str(), "tool" | "command" | "edit"))
                || !log.entries.iter().any(|e| {
                    e.kind == "assistant" && e.status == "completed" && !e.text.trim().is_empty()
                })
            {
                return Err("Expected a complete, text-only review without tool activity.".into());
            }
            git::verify(&p.root, &wt, &job.branch())?;
            if git::head(&wt)? != job.base || !git::status(&wt, &job.base)?.is_empty() {
                return Err(
                    "Reviewer checkout changed. Discard the review and inspect the checkout."
                        .into(),
                );
            }
            return self.change(|db| {
                db.update(
                    id,
                    "Answered",
                    "Review complete. Record findings before sharing.",
                )?;
                if job.attempt.is_some() {
                    let reply = log.verified_review(db.job(id)?)?;
                    if job.candidate.is_some() {
                        #[cfg(not(feature = "webview"))]
                        crate::review::integration::validate(db, db.job(id)?)?;
                        #[cfg(feature = "webview")]
                        return Err("Use the native app to complete combined reviews.".into());
                    } else {
                        crate::review::panel::answered(db, &job, &reply)?;
                    }
                }
                Ok(())
            });
        }
        if job.planner {
            let (plan, session) = chat::plan(self, &job, &wt, &pipes, &context)?;
            if job.round.is_some() {
                crate::review::panel::recovery::save_plan(self, &job, &plan)?;
                if pipes.stop.load(Ordering::Relaxed) {
                    return Err("Stopped.".into());
                }
                return crate::review::panel::finish(self, id, plan);
            }
            let mut detail = "Plan ready".to_string();
            if !plan.tasks.is_empty() && self.db.lock().map_err(err)?.auto_kev {
                self.change(|db| {
                    db.update(id, "Running", "Classifying tasks with Kev")?;
                    Ok(())
                })?;
                if let Err(e) = crate::kev::ask(
                    self,
                    job.project.clone(),
                    Some(id.clone()),
                    plan.tasks.clone(),
                    None,
                ) {
                    detail = format!("Kev unavailable. {e} Using local rules.")
                }
            }
            if pipes.stop.load(Ordering::Relaxed) {
                return Err("Stopped.".into());
            }
            self.change(|d| {
                let j = d.update(
                    id,
                    if plan.tasks.is_empty() {
                        "Answered"
                    } else {
                        "Proposed"
                    },
                    &detail,
                )?;
                j.plan = Some(plan);
                j.session = session;
                Ok(())
            })
        } else {
            let stop = pipes.stop.clone();
            // Only approved task instructions can declare files. Reference notes,
            // tool output and the previous turn are never parsed for declarations.
            let mut observation = crate::artifacts::Observation::start(&self.dir, &wt);
            observation.declare(&job, p.direct)?;
            job.include_memory();
            observation.report.record(&mut job);
            let id = &job.id;
            self.change(|db| {
                crate::artifacts::ownership::reserve(db, &observation.report)?;
                if !observation.report.declarations.is_empty() {
                    observation.report.auto_files = db.project(&job.project)?.auto_files.clone();
                }
                let j = db
                    .jobs
                    .iter_mut()
                    .find(|j| j.id == *id)
                    .ok_or("Missing task.")?;
                observation.report.record(j);
                Ok(())
            })?;
            let outcome = chat::worker(self, &job, &wt, pipes, Some(&mut observation));
            let report = observation.finish(outcome.is_ok());
            let changes = if p.direct {
                p.verify_folder()?;
                String::new()
            } else {
                git::verify(&p.root, &wt, &job.branch())?;
                git::status(&wt, &job.base)?
            };
            let evidence = (outcome.is_ok() && !p.direct && !changes.is_empty())
                .then(|| crate::completion::automatic(&p, &job, &wt));
            let _dispatch = self.change(|db| {
                let j = if outcome.is_err() {
                    db.jobs
                        .iter_mut()
                        .find(|j| j.id == *id)
                        .ok_or("Missing task.")?
                } else if p.direct {
                    db.update(
                        id,
                        "Review",
                        "Turn complete. Check the files in your folder.",
                    )?
                } else if changes.is_empty() {
                    db.update(id, "No changes", "Turn complete. No file changes.")?
                } else {
                    db.update(id, "Review", "Review changes before accepting this work.")?
                };
                j.changes = changes;
                j.evidence = evidence;
                let pending = j
                    .observations
                    .last_mut()
                    .filter(|r| r.attempt == report.attempt)
                    .ok_or("Observation changed during this task.")?;
                *pending = report;
                #[cfg(not(feature = "webview"))]
                return Ok(crate::verification::targets::Trigger::worker(db, id));
                #[cfg(feature = "webview")]
                Ok(())
            })?;
            #[cfg(not(feature = "webview"))]
            if let Some(trigger) = _dispatch {
                trigger.dispatch(self, &stop);
            }
            if outcome.as_ref().err().map(String::as_str) == Some(crate::quota::CAPPED)
                && !job.route.local
            {
                let cap = self.capacity(cli, true)?;
                if !stop.load(Ordering::Relaxed)
                    && self.change(|db| db.schedule(id, &cap, true, now()))?
                {
                    return Ok(());
                }
            }
            outcome
        }
    }
    pub fn releases(self: &Arc<Self>) {
        for name in ["Prism", "codex", "claude", "agy"] {
            let core = self.clone();
            thread::spawn(move || {
                if core
                    .db
                    .lock()
                    .is_ok_and(|db| db.installing.as_deref() == Some(name))
                {
                    return;
                }
                let info = checks::check(name);
                let _ = core.change(|db| {
                    if db.installing.as_deref() == Some(name) {
                        return Ok(());
                    }
                    db.record_release(info);
                    Ok(())
                });
            });
        }
    }
}
