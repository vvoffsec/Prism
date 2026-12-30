use crate::{
    chat::{self, Control},
    checks, err, git, runner,
    state::*,
    Result,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{atomic::Ordering, Arc, Mutex},
    thread,
};
use tauri::{AppHandle, Emitter};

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
        let mut db = self.db.lock().map_err(err)?;
        let mut staged = db.clone();
        staged.revision += 1;
        let value = f(&mut staged)?;
        staged.save(&self.dir)?;
        *db = staged;
        drop(db);
        let _ = self.app.emit("changed", ());
        Ok(value)
    }
    pub fn wt(&self, id: &str) -> Result<PathBuf> {
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Bad thread ID.".into());
        }
        Ok(self.dir.join("wt").join(id))
    }
    pub fn chat_path(&self, id: &str) -> Result<PathBuf> {
        self.wt(id)?;
        Ok(self.dir.join("chats").join(format!("{id}.json")))
    }
    pub fn stop(&self, id: &str) -> Result<()> {
        self.active
            .lock()
            .map_err(err)?
            .get(id)
            .ok_or("Thread is no longer active.")?
            .stop
            .store(true, Ordering::Relaxed);
        Ok(())
    }
    pub fn capacity(&self, model: Option<&str>) -> Result<()> {
        let _guard = self.checking.lock().map_err(err)?;
        if model.is_some() {
            let db = self.db.lock().map_err(err)?;
            if let Some(c) = db
                .capacity
                .as_ref()
                .filter(|c| (c.checked..=c.checked + 5).contains(&now()) && !c.models.is_empty())
            {
                return c.check(model);
            }
        }
        let info = checks::usage().map_err(|e| format!("Usage unknown. {e}"))?;
        let ready = info.check(model);
        self.change(|d| {
            d.capacity = Some(info);
            Ok(())
        })?;
        ready
    }
    pub fn pump(self: &Arc<Self>) -> Result<()> {
        let _guard = self.queue.lock().map_err(err)?;
        loop {
            let Some(id) = self.db.lock().map_err(err)?.next() else {
                return Ok(());
            };
            let (c, pipes) = chat::controls();
            self.active
                .lock()
                .map_err(err)?
                .insert(id.clone(), c.clone());
            let start = self.change(|d| {
                if d.job(&id)?.state != "Queued" {
                    return Err("Thread changed.".into());
                }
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
                    let stopped = c.stop.load(Ordering::Relaxed);
                    let _ = core.change(|d| {
                        let phase = if stopped {
                            "Stopped"
                        } else if d.job(&id)?.state == "Checking" {
                            "Held"
                        } else {
                            "Failed"
                        };
                        d.update(&id, phase, &e)?;
                        Ok(())
                    });
                }
                core.active.lock().unwrap().remove(&id);
                if let Err(e) = core.pump() {
                    let _ = core.app.emit("fault", e);
                }
            });
        }
    }
    fn run(&self, mut job: Job, pipes: chat::Pipes) -> Result<()> {
        let id = &job.id;
        let wt = self.wt(id)?;
        let (p, context) = {
            let db = self.db.lock().map_err(err)?;
            let p = db.project(&job.project)?.clone();
            let mut prior = db
                .jobs
                .iter()
                .filter(|j| {
                    j.project == p.id
                        && j.planner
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
            return Err("Local workers are off for this project.".into());
        }
        job.route.validate(
            p.routing.current.ai_project || is_ai(job.followup.as_ref().unwrap_or(&job.prompt)),
            job.planner,
        )?;
        if !job.route.local && cfg!(feature = "live-fixtures") && job.route.model != "gpt-6-luna" {
            return Err("Only GPT-6 Luna is enabled for live tests.".into());
        }
        if let Some(d) = &job.decision {
            if d.target_cli != "codex" || d.blocked.is_some() || d.route != job.route {
                return Err("The approved destination does not match this worker.".into());
            }
        }
        let codex = git::binary("codex")?;
        if codex.starts_with(&p.root) {
            return Err("Install Codex outside the project.".into());
        }
        if !job.route.local {
            self.capacity(Some(&job.route.model))?;
        }
        if pipes.stop.load(Ordering::Relaxed) {
            return Err("Stopped before launch.".into());
        }
        {
            let _git = self.git.lock().map_err(err)?;
            if git::identity(&p.root)?.1 != p.common {
                return Err("Project identity changed. Verify the checkout.".into());
            }
            if job.session.is_some() && !job.planner {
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
        if job.planner {
            let (plan, session) = runner::plan(&job, &wt, &pipes.stop, &context)?;
            self.change(|d| {
                let j = d.update(
                    id,
                    if plan.tasks.is_empty() {
                        "Answered"
                    } else {
                        "Proposed"
                    },
                    "Coordinator finished",
                )?;
                j.plan = Some(plan);
                j.session = session;
                Ok(())
            })
        } else {
            let outcome = chat::worker(self, &job, &wt, pipes);
            git::verify(&p.root, &wt, &job.branch())?;
            let changes = git::status(&wt, &job.base)?;
            self.change(|db| {
                let j = if outcome.is_err() {
                    db.jobs
                        .iter_mut()
                        .find(|j| j.id == *id)
                        .ok_or("Missing worker.")?
                } else if changes.is_empty() {
                    db.update(id, "No changes", "Turn complete. No file changes.")?
                } else {
                    db.update(id, "Review", "Review changes before accepting this work.")?
                };
                j.changes = changes;
                Ok(())
            })?;
            outcome
        }
    }
    pub fn releases(self: &Arc<Self>) {
        for name in ["Prism", "codex", "claude", "agy"] {
            let core = self.clone();
            thread::spawn(move || {
                let info = checks::check(name);
                let _ = core.change(|db| {
                    db.record_release(info);
                    Ok(())
                });
            });
        }
    }
}
