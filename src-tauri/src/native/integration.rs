//! One short-lived view over a saved combination. No patch or send permission
//! survives navigation. Only the operation worker touches Git or launches tests.
use super::*;
use crate::{
    completion::Suite,
    integration::{
        self as local, capture, checks,
        findings::{self, Status},
        github::{self, Draft, Publication, Target},
        merge,
        operations::{self, Operation},
        publish::{self, Outcome, Receipt, Step},
        Candidate, Phase,
    },
    review::{diff, integration as reader, panel},
};
use std::{collections::BTreeSet, path::Path};
use view::clip;

const CHANGED: &str = "The combination changed. Inspect it again.";
const LINES: usize = 60;
type Transport = Arc<dyn github::Transport + Send + Sync>;

#[derive(Default)]
pub(super) struct View {
    workers: Vec<String>,
    id: String,
    preview: Option<capture::Preview>,
    destination: std::path::PathBuf,
    included: HashSet<String>,
    report: Option<Report>,
    open: String,
    page: usize,
    staged_page: usize,
    details: bool,
    reviewing: bool,
    selected: BTreeSet<usize>,
    consent: Option<Consent>,
    #[cfg(test)]
    pub(super) transport: Option<Transport>,
}
struct Report {
    snapshot: diff::Snapshot,
    revision: u64,
    problem: Option<String>,
}
struct Consent {
    revision: u64,
    until: Instant,
    action: Approval,
}
enum Approval {
    Publish(Publication),
    Combine,
    Test(checks::TestCommand),
    Remove,
    Decision(findings::Decision),
    Send(Box<Job>),
    Retry(String),
}
pub(super) struct Pending {
    label: &'static str,
    publication: bool,
    // Navigation stops transient reads and publication. Local operations
    // use their own durable reservation and explicit stop control.
    left: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<Update>>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.left.store(true, Ordering::Release);
    }
}
enum Update {
    Preview(capture::Preview),
    Inspected(Report, BTreeSet<usize>),
    Ask(u64, Approval),
    Decided(u64),
    Verdict,
    Done,
}

fn workers<'a>(db: &'a Db, lead: &'a Job) -> impl Iterator<Item = &'a Job> {
    db.jobs
        .iter()
        .filter(move |j| j.parent == lead.id && j.review.is_none() && !j.planner)
}

fn attempts<'a>(db: &'a Db, lead: &Job) -> Vec<&'a Candidate> {
    let mut saved: Vec<_> = db
        .candidates
        .values()
        .filter(|c| c.lead == lead.id && c.project == lead.project && c.phase != Phase::Selected)
        .collect();
    saved.sort_by_key(|c| std::cmp::Reverse(c.revision));
    saved
}

impl Frame {
    pub(super) fn integration_entry(&mut self, db: &Db, lead: &Job) {
        let saved = attempts(db, lead);
        if !saved.is_empty() {
            self.button("combine-open", "Combined changes");
        } else if local::source(db, lead).is_ok()
            && workers(db, lead)
                .filter(|j| j.repair.is_some())
                .take(2)
                .count()
                == 2
        {
            self.button("combine-open", "Choose fixes");
        }
    }
}

impl View {
    pub(super) fn target(&self) -> &str {
        &self.id
    }
    pub(super) fn verified_decision(&mut self, snapshot: &str, revision: u64) {
        if let Some(report) = &mut self.report {
            if report.snapshot.id == snapshot {
                report.revision = revision;
                self.open.clear();
            }
        }
    }
    fn transport(&self) -> Transport {
        #[cfg(test)]
        if let Some(transport) = &self.transport {
            return transport.clone();
        }
        Arc::new(github::Installed)
    }

    pub(super) fn title(&self) -> &'static str {
        if self.id.is_empty() || self.preview.is_some() {
            "Choose fixes"
        } else {
            "Combined changes"
        }
    }

    pub(super) fn key(&self, confirm: &str) -> String {
        let phase = if matches!(confirm, "combine-push" | "combine-draft") {
            confirm
        } else if confirm == "combine-yes" {
            "confirm"
        } else if self.reviewing {
            "review"
        } else if self.preview.is_some() {
            "preview"
        } else {
            "local"
        };
        format!("combine-{}-{phase}", self.id)
    }

    fn select(db: &Db, lead: &Job) -> Self {
        let ids: Vec<_> = workers(db, lead)
            .filter(|j| {
                j.repair.is_some()
                    && matches!(j.state.as_str(), "Review" | "Accepted")
                    && !j.archived
                    && !j.removed
            })
            .map(|j| j.id.clone())
            .collect();
        let workers = if local::eligible(db, &lead.id, &ids).is_ok() {
            ids
        } else {
            vec![]
        };
        Self {
            workers,
            ..Self::default()
        }
    }

    fn loaded(c: &Candidate) -> Self {
        Self {
            id: c.id.clone(),
            workers: c.scopes.iter().map(|s| s.worker.clone()).collect(),
            ..Self::default()
        }
    }

    fn current<'a>(&self, db: &'a Db) -> Result<&'a Candidate> {
        let c = db.candidates.get(&self.id).ok_or(CHANGED)?;
        c.validate_sources(db)?;
        if c.id != self.id
            || c.intent.is_some()
            || self
                .preview
                .as_ref()
                .is_some_and(|p| p.revision != c.revision || p.id != c.id)
            || self.report.as_ref().is_some_and(|r| {
                r.revision != c.revision
                    || c.checkout
                        .as_ref()
                        .is_none_or(|o| o.snapshot != r.snapshot.id)
            })
        {
            return Err(CHANGED.into());
        }
        Ok(c)
    }
}

fn saved(core: &Host, id: &str) -> Result<Candidate> {
    core.db
        .lock()
        .map_err(err)?
        .candidates
        .get(id)
        .cloned()
        .ok_or_else(|| CHANGED.into())
}

fn operate(
    core: &Host,
    c: &Candidate,
    op: Operation,
    run: impl FnOnce(&Candidate, &AtomicBool) -> Result<()>,
) -> Result<Candidate> {
    operations::start(core, &c.id, c.revision, op)?;
    let admitted = saved(core, &c.id)?;
    let intent = admitted.intent.as_ref().ok_or(CHANGED)?;
    let result = (|| {
        let stop = core
            .active
            .lock()
            .map_err(err)?
            .get(&c.id)
            .ok_or(CHANGED)?
            .stop
            .clone();
        run(&admitted, &stop)
    })();
    operations::finish(core, &c.id, intent, result)?;
    saved(core, &c.id)
}

fn inspect(core: &Host, c: &Candidate, stop: &AtomicBool) -> Result<Update> {
    if stop.load(Ordering::Acquire) {
        return Ok(Update::Done);
    }
    let (snapshot, problem) = match checks::inspect(core, c, stop) {
        Ok(snap) => (snap, None),
        Err(reason) => (merge::inspect_with(core, c, stop)?, Some(reason)),
    };
    if stop.load(Ordering::Acquire) {
        return Ok(Update::Done);
    }
    let db = core.db.lock().map_err(err)?.clone();
    let suggested = reader::suggest(&db, c, &snapshot, &BTreeSet::new());
    Ok(Update::Inspected(
        Report {
            snapshot,
            revision: c.revision,
            problem,
        },
        suggested,
    ))
}

impl Desk {
    pub(super) fn close_integration(&mut self) {
        self.leave_verification();
        self.integration = None;
        // Keep the slot until the worker exits, including when Escape races
        // delivery. Reopening must not spawn a second set of Git processes.
        if let Some(work) = &self.combining {
            work.left.store(true, Ordering::Release);
        }
        self.fields.retain(|k, _| !k.starts_with("combine-"));
        self.confirm.clear();
    }

    fn background(
        &mut self,
        core: &Host,
        label: &'static str,
        work: impl FnOnce(&Host, &AtomicBool) -> Result<Update> + Send + 'static,
    ) -> Result<()> {
        if self.combining.is_some() {
            return Err("Please wait for this operation.".into());
        }
        let core = core.clone();
        let (tx, rx) = mpsc::channel();
        let left = Arc::new(AtomicBool::new(false));
        let read_stop = left.clone();
        thread::Builder::new()
            .name("combined-changes".into())
            .spawn(move || {
                let result = work(&core, &read_stop);
                if tx
                    .send(if read_stop.load(Ordering::Acquire) {
                        Ok(Update::Done)
                    } else {
                        result
                    })
                    .is_ok()
                {
                    core.app.dirty.store(true, Ordering::Release);
                }
            })
            .map_err(err)?;
        self.combining = Some(Pending {
            label,
            rx,
            left,
            publication: false,
        });
        Ok(())
    }

    fn publication_work(
        &mut self,
        core: &Host,
        label: &'static str,
        work: impl FnOnce(&Host, &AtomicBool, &dyn github::Transport) -> Result<Update> + Send + 'static,
    ) -> Result<()> {
        let transport = self.integration.as_ref().ok_or(CHANGED)?.transport();
        self.background(core, label, move |core, stop| {
            work(core, stop, transport.as_ref())
        })?;
        self.combining.as_mut().unwrap().publication = true;
        Ok(())
    }

    fn publication_form(&self, db: &Db, c: &Candidate) -> Result<(Target, Draft)> {
        let target = match c.publication.as_deref() {
            Some(r) => r.target.clone(),
            None => Target {
                remote: self.value("combine-remote", "origin"),
                branch: c.original_branch(db)?,
            },
        };
        let draft = Draft::default();
        Ok((
            target,
            Draft {
                title: self.value("combine-title", &draft.title),
                body: self.value("combine-body", &draft.body),
            },
        ))
    }

    pub(super) fn receive_integration(&mut self, core: &Host) {
        let Some(work) = &self.combining else { return };
        let result = match work.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("Operation interrupted. Inspect the checkout.".into()),
        };
        let stale = work.left.load(Ordering::Acquire);
        self.combining = None;
        if stale {
            return;
        }
        if let Err(reason) = self.apply_integration(core, result) {
            self.message = reason;
        }
    }

    fn apply_integration(&mut self, core: &Host, result: Result<Update>) -> Result<()> {
        let update = result?;
        if matches!(update, Update::Verdict) {
            self.fields.remove(&format!("findings-{}", self.thread));
            return Ok(());
        }
        let v = self.integration.as_mut().ok_or(CHANGED)?;
        let db = core.db.lock().map_err(err)?;
        match update {
            Update::Preview(p) => {
                let c = db.candidates.get(&p.id).ok_or(CHANGED)?;
                c.validate_sources(&db)?;
                if c.revision != p.revision || c.lead != self.thread {
                    return Err(CHANGED.into());
                }
                *v = View::loaded(c);
                v.destination = core.wt(&p.id)?;
                v.preview = Some(p);
            }
            Update::Inspected(report, selected) => {
                let c = v.current(&db)?;
                if c.revision != report.revision {
                    return Err(CHANGED.into());
                }
                v.report = Some(report);
                v.selected = selected;
            }
            Update::Ask(rev, action) => {
                if v.current(&db)?.revision != rev {
                    return Err(CHANGED.into());
                }
                self.ask(&db, action)?;
            }
            Update::Decided(revision) => {
                v.report.as_mut().ok_or(CHANGED)?.revision = revision;
                v.open.clear();
                v.current(&db)?;
            }
            Update::Done | Update::Verdict => {}
        }
        Ok(())
    }

    pub(super) fn integration_verdict(
        &mut self,
        core: &Host,
        db: &Db,
        j: &Job,
        text: String,
        disposition: &str,
    ) -> Result<()> {
        let c = db
            .candidates
            .get(&j.candidate.as_ref().ok_or(CHANGED)?.id)
            .ok_or(CHANGED)?
            .clone();
        let id = j.id.clone();
        let event = j.event;
        let disposition = disposition.to_owned();
        self.background(core, "Checking the combined checkout…", move |core, _| {
            capture::recheck(core, &c)?;
            let snapshot = merge::inspect(core, &c)?;
            core.change(|db| {
                let reader = db.job(&id)?;
                if reader.event != event
                    || db.candidates.get(&c.id) != Some(&c)
                    || c.intent.is_some()
                {
                    return Err(CHANGED.into());
                }
                reader::validate(db, reader)?;
                review_ui::record_verdict(db, &id, &snapshot.id, text, &disposition)
            })?;
            Ok(Update::Verdict)
        })
    }

    pub(super) fn integration_action(
        &mut self,
        core: &Host,
        db: &Db,
        op: &str,
        arg: &str,
        confirm: &str,
    ) -> Result<()> {
        if op == "combine-close" {
            self.close_integration();
            return Ok(());
        }
        let lead = db.job(&self.thread)?;
        if db.project(&self.project)?.direct || lead.project != self.project {
            return Err(CHANGED.into());
        }
        if op == "combine-stop-publication" {
            let work = self
                .combining
                .as_ref()
                .filter(|w| w.publication)
                .ok_or(CHANGED)?;
            work.left.store(true, Ordering::Release);
            return Ok(());
        }
        if op == "combine-stop" {
            let v = self.integration.as_ref().ok_or(CHANGED)?;
            return core.stop(&v.id);
        }
        if self.combining.is_some() && op != "combine-open" {
            return Err("Please wait for this operation.".into());
        }
        if matches!(op, "combine-open" | "combine-new" | "combine-attempt") {
            let saved = attempts(db, lead);
            let c = match op {
                "combine-open" => saved.first().copied(),
                "combine-attempt" => Some(*saved.iter().find(|c| c.id == arg).ok_or(CHANGED)?),
                _ => None,
            };
            if c.is_none() {
                local::source(db, lead)?;
            }
            self.close_integration();
            self.integration = Some(c.map_or_else(|| View::select(db, lead), View::loaded));
            if let Some(c) = c.filter(|c| {
                self.combining.is_none()
                    && c.phase == Phase::Inspectable
                    && c.intent.is_none()
                    && c.validate_sources(db).is_ok()
            }) {
                let c = c.clone();
                return self.background(
                    core,
                    "Checking the combined checkout…",
                    move |core, left| inspect(core, &c, left),
                );
            }
            return Ok(());
        }
        let v = self.integration.as_mut().ok_or(CHANGED)?;
        let index = || arg.parse::<usize>().map_err(err);
        let consent = v.consent.take();
        match op {
            "combine-cancel" => return Ok(()),
            "combine-check" => {
                if publish::review_pending(db, &v.id) {
                    return Err(CHANGED.into());
                }
                let id = v.id.clone();
                v.report = None;
                return self.publication_work(
                    core,
                    "Checking GitHub…",
                    move |core, stop, transport| {
                        let result = publish::reconcile_with(core, &id, transport, stop);
                        core.resume_queue();
                        result.map(|_| Update::Done)
                    },
                );
            }
            "combine-publication" => {
                let c = v.current(db)?.clone();
                let step = publish::next(&c)?;
                publication_requirements(db, &c)?;
                v.open.clear();
                v.page = 0;
                let (target, draft) = self.publication_form(db, &c)?;
                return self.publication_work(
                    core,
                    "Verifying the checkout and GitHub destination…",
                    move |core, stop, transport| {
                        let preview =
                            github::preview_with(core, &c, &target, &draft, step, transport, stop)?;
                        Ok(Update::Ask(c.revision, Approval::Publish(preview)))
                    },
                );
            }
            "combine-pick" => {
                if !workers(db, lead).any(|j| j.id == arg && j.repair.is_some()) {
                    return Err(CHANGED.into());
                }
                if v.workers.iter().any(|w| w == arg) {
                    v.workers.retain(|w| w != arg)
                } else if v.workers.len() < 4 {
                    v.workers.push(arg.into())
                } else {
                    return Err("Choose at most four repairs.".into());
                }
            }
            "combine-preview" => {
                let selected = local::eligible(db, &lead.id, &v.workers)?;
                let previous = db.candidates.values().find(|c| {
                    c.lead == lead.id
                        && c.phase == Phase::Selected
                        && c.scopes == selected
                        && c.validate_sources(db).is_ok()
                });
                let id = match previous {
                    Some(c) => c.id.clone(),
                    None => operations::select(core, &lead.id, &v.workers)?,
                };
                return self.background(
                    core,
                    "Reading final working files…",
                    move |core, left| capture::preview_with(core, &id, left).map(Update::Preview),
                );
            }
            "combine-file" => {
                v.page = 0;
                v.staged_page = 0;
                v.open = if v.open == arg {
                    String::new()
                } else {
                    arg.into()
                };
            }
            "combine-page" => v.page = index()?,
            "combine-staged" => v.staged_page = index()?,
            "combine-details" => v.details = !v.details,
            "combine-include" => {
                let (i, j) = arg.split_once(':').ok_or(CHANGED)?;
                let i = i.parse::<usize>().map_err(err)?;
                let j = j.parse::<usize>().map_err(err)?;
                let p = v.preview.as_mut().ok_or(CHANGED)?;
                let path = p
                    .inputs
                    .get(i)
                    .and_then(|x| x.files.get(j))
                    .ok_or(CHANGED)?
                    .path
                    .clone();
                let include = !v.included.remove(arg);
                p.include(i, &path, include)?;
                if include {
                    v.included.insert(arg.into());
                }
            }
            "combine-review" => v.reviewing = !v.reviewing,
            "combine-path" => {
                let i = index()?;
                if !v.selected.remove(&i) {
                    v.selected.insert(i);
                }
            }
            "combine-inspect" => {
                let c = db.candidates.get(&v.id).ok_or(CHANGED)?.clone();
                *v = View::loaded(&c);
                return self.background(
                    core,
                    "Checking the combined checkout…",
                    move |core, left| {
                        let c = if c.phase != Phase::Inspectable {
                            operate(core, &c, Operation::Inspect, |c, stop| {
                                merge::inspect_with(core, c, stop).map(drop)
                            })?
                        } else {
                            c
                        };
                        inspect(core, &c, left)
                    },
                );
            }
            "combine-tests" => {
                let c = v.current(db)?.clone();
                let manifest = self
                    .fields
                    .get("combine-manifest")
                    .filter(|s| !s.is_empty())
                    .cloned();
                return self.background(core, "Checking the test command…", move |_, _| {
                    let command = checks::preview(&c, manifest.as_deref().map(Path::new))?;
                    Ok(Update::Ask(c.revision, Approval::Test(command)))
                });
            }
            "combine-reader" => {
                let c = v.current(db)?;
                let (_, route) = panel::choices(db)
                    .into_iter()
                    .nth(index()?)
                    .ok_or(CHANGED)?;
                let names = c
                    .scopes
                    .iter()
                    .filter_map(|s| {
                        self.fields
                            .get(&format!("combine-author-{}", s.worker))
                            .map(|p| (s.worker.clone(), p.clone()))
                    })
                    .collect();
                let field =
                    |key: &str| self.fields.get(key).map(String::as_str).unwrap_or_default();
                let job = reader::preview_with_publishers(
                    db,
                    c,
                    &v.report.as_ref().ok_or(CHANGED)?.snapshot,
                    &v.selected,
                    field("combine-criteria"),
                    &route,
                    &names,
                    field("combine-publisher"),
                )?;
                self.ask(db, Approval::Send(Box::new(job)))?;
            }
            "combine-yes" | "combine-push" | "combine-draft" if op == confirm => {
                let consent = consent.ok_or(CHANGED)?;
                consent.validate(db, confirm)?;
                let c = v.current(db)?.clone();
                return self.perform(core, db, c, consent.action);
            }
            "combine-local" => self.ask(db, Approval::Combine)?,
            "combine-remove" => self.ask(db, Approval::Remove)?,
            "combine-retry" => self.ask(db, Approval::Retry(arg.into()))?,
            "combine-decide" => {
                let c = v.current(db)?;
                let position = index()?;
                let row = findings::list(db, c)?
                    .into_iter()
                    .find(|r| r.position == position)
                    .ok_or(CHANGED)?;
                let action = match row.status {
                    Status::Open => findings::Action::Exclude { independent: true },
                    Status::Changed => findings::Action::Confirm {
                        complementary: row.shared,
                        tests: row.tests,
                    },
                    _ => findings::Action::Reopen,
                };
                let decision = findings::Decision {
                    round: c.lead.clone(),
                    snapshot: c.checkout.as_ref().ok_or(CHANGED)?.snapshot.clone(),
                    position,
                    action,
                };
                if db.verification.contains_key(&c.project) {
                    return self.review_fix(db, decision);
                }
                self.ask(db, Approval::Decision(decision))?;
            }
            _ => return Err(CHANGED.into()),
        }
        // Browsing the exact diff does not extend the preview lifetime.
        if matches!(op, "combine-file" | "combine-page")
            && matches!(confirm, "combine-push" | "combine-draft")
        {
            let consent = consent.ok_or(CHANGED)?;
            consent.validate(db, confirm)?;
            self.confirm = confirm.into();
            self.integration.as_mut().ok_or(CHANGED)?.consent = Some(consent);
        }
        Ok(())
    }

    fn ask(&mut self, db: &Db, action: Approval) -> Result<()> {
        let v = self.integration.as_mut().ok_or(CHANGED)?;
        v.current(db)?;
        self.confirm = action.key().into();
        v.consent = Some(Consent {
            revision: db.revision,
            until: Instant::now() + Duration::from_secs(120),
            action,
        });
        Ok(())
    }

    fn perform(&mut self, core: &Host, db: &Db, c: Candidate, action: Approval) -> Result<()> {
        let v = self.integration.as_mut().ok_or(CHANGED)?;
        match action {
            Approval::Publish(p) => {
                v.report = None;
                let (target, draft) = self.publication_form(db, &c)?;
                if p.candidate != c || !p.matches(&target, &draft) {
                    return Err("Publication changed. Preview again.".into());
                }
                let label = match p.step {
                    Step::Push => "Checking and pushing the new branch…",
                    Step::OpenDraft => "Checking for an existing PR before opening a draft…",
                };
                self.publication_work(core, label, move |core, stop, transport| {
                    // Always release the queue, even if navigation drops the reply.
                    let result = publish::write_with(core, &p, p.step, transport, stop);
                    core.resume_queue();
                    result.map(|_| Update::Done)
                })
            }
            Approval::Combine => {
                let preview = v.preview.take().filter(|p| p.ready()).ok_or(CHANGED)?;
                *v = View::loaded(&c);
                self.background(core, "Combining fixes locally…", move |core, left| {
                    let c = operate(core, &c, Operation::Capture, |_, stop| {
                        capture::freeze(core, &preview, stop).map(drop)
                    })?;
                    let c = operate(core, &c, Operation::Build, |c, stop| {
                        merge::build(core, c, stop).map(drop)
                    })?;
                    if c.phase == Phase::Conflict {
                        return Ok(Update::Done);
                    }
                    inspect(core, &c, left)
                })
            }
            Approval::Test(command) => {
                *v = View::loaded(&c);
                self.background(core, "Running project tests…", move |core, left| {
                    let manifest = command.manifest.clone();
                    let c = operate(core, &c, Operation::Test(command), |c, stop| {
                        checks::run(core, c, manifest.as_deref().map(Path::new), stop).map(drop)
                    })?;
                    inspect(core, &c, left)
                })
            }
            Approval::Remove => {
                *v = View::loaded(&c);
                self.background(
                    core,
                    "Checking ownership and contents…",
                    move |core, _| {
                        operate(core, &c, Operation::Remove, |c, _| {
                            merge::remove_checkout(core, c)
                        })?;
                        Ok(Update::Done)
                    },
                )
            }
            Approval::Decision(decision) => {
                self.background(core, "Checking the combined diff…", move |core, _| {
                    capture::recheck(core, &c)?;
                    if merge::inspect(core, &c)?.id != decision.snapshot {
                        return Err(CHANGED.into());
                    }
                    let revision = core.change(|db| {
                        findings::decide(db, &c.id, c.revision, decision)?;
                        Ok(db.revision)
                    })?;
                    Ok(Update::Decided(revision))
                })
            }
            Approval::Send(job) => {
                v.reviewing = false;
                self.background(core, "Checking the approved request…", move |core, _| {
                    reader::enqueue(core, &job)?;
                    Ok(Update::Done)
                })
            }
            Approval::Retry(id) => {
                self.background(core, "Looking for a verified answer…", move |core, _| {
                    panel::recovery::retry(core, &c.id, &id)?;
                    Ok(Update::Done)
                })
            }
        }
    }
}

impl Desk {
    pub(super) fn render_integration(&self, f: &mut Frame, db: &Db) -> Result<()> {
        let v = self.integration.as_ref().ok_or(CHANGED)?;
        let lead = db.job(&self.thread)?;
        let saved = db
            .candidates
            .get(&v.id)
            .filter(|c| c.project == lead.project && c.lead == lead.id);
        if matches!(self.confirm.as_str(), "combine-push" | "combine-draft") {
            let consent = v.consent.as_ref().ok_or(CHANGED)?;
            let Approval::Publish(p) = &consent.action else {
                return Err(CHANGED.into());
            };
            if consent.validate(db, &self.confirm).is_err() || v.current(db) != Ok(&p.candidate) {
                // Blood retains unsent edits across refreshes by field key.
                f.text(
                    "warn",
                    "Preview expired. Return to changes and review publication again.",
                );
                f.draft_fields(self, &p.draft);
                f.button("combine-cancel", "Back to changes");
                return Ok(());
            }
            f.button("combine-cancel", "Cancel");
            return f.publication(self, db, v, p);
        }
        let (original, base) = if let Some(c) = saved {
            let branch = match c.publication.as_deref() {
                Some(r) => r.target.branch.clone(),
                None => db.job(&c.original)?.branch(),
            };
            (branch, &c.base)
        } else {
            (local::source(db, lead)?.0.branch(), &lead.base)
        };
        f.text(
            "label",
            format!("Target · {original}  ·  {}", clip(base, 10)),
        );
        if let Some(c) = saved {
            if let Some(o) = &c.checkout {
                f.text(
                    "mono",
                    format!("Local · {}  ·  {}", o.branch, clip(&o.commit, 10)),
                );
            }
            if !c.detail.is_empty() {
                f.text("warn", &c.detail);
            }
        }
        if let Some(work) = &self.combining {
            f.text(
                "note",
                if work.left.load(Ordering::Acquire) {
                    "Finishing the previous operation…"
                } else {
                    work.label
                },
            );
            if work.publication && !work.left.load(Ordering::Acquire) {
                f.button("combine-stop-publication", "Stop");
                f.text(
                    "note",
                    "Stopping cannot undo a push, a PR, notifications or CI.",
                );
            }
        }
        if let Some(intent) = saved.and_then(|c| c.intent.as_ref()) {
            if matches!(intent.op, Operation::Test(_)) {
                f.button("combine-stop", "Stop tests");
            } else if self.combining.is_none() {
                f.text("note", "Local operation in progress.");
            }
            return Ok(());
        }
        if self.combining.is_some() {
            return Ok(());
        }
        // Old rounds remain available for inspecting saved evidence. They
        // cannot authorize a new selection, a fresh test or a review.
        if let Some(c) = saved {
            if let Some(receipt) = c.publication.as_deref() {
                f.receipt(receipt);
                if publish::review_pending(db, &c.id) {
                    f.text("warn", "Finish the pending review before checking GitHub.");
                } else {
                    f.button(
                        "combine-check",
                        if receipt.step == Step::Push {
                            "Check remote branch"
                        } else {
                            "Check for existing PR"
                        },
                    );
                }
            }
            if let Err(reason) = c.validate_sources(db) {
                f.text("warn", reason);
                f.unverified(c);
                if local::source(db, lead).is_ok() {
                    f.button("combine-new", "Change selection");
                }
                f.history(db, lead, &c.id);
                return Ok(());
            }
        }
        if self.confirm == "combine-yes" {
            let consent = v.consent.as_ref().ok_or(CHANGED)?;
            f.button("combine-cancel", "Cancel");
            consent.validate(db, &self.confirm)?;
            if let Some(p) = &v.preview {
                f.text("byline", format!("{} <{}>", p.author.name, p.author.email));
                f.text("mono", &p.author.message);
                f.text("mono", v.destination.to_string_lossy());
                for input in &p.inputs {
                    f.text("byline", &db.job(&input.worker)?.title);
                    for file in &input.files {
                        f.text("mono", &file.path);
                    }
                }
            }
            return consent.render(f, db, v.current(db)?);
        }
        if v.id.is_empty() {
            return v.chooser(f, db, lead);
        }
        if !v.reviewing {
            f.button("combine-new", "Change selection");
        }
        if let (Some(c), Some(report)) = (saved, &v.report) {
            if c.revision != report.revision && c.checkout.is_some() && c.phase != Phase::Removed {
                f.text("warn", CHANGED);
                f.unverified(c);
                f.button("*combine-inspect", "Inspect checkout");
                return Ok(());
            }
        }
        let c = v.current(db)?;
        if let Some(p) = &v.preview {
            v.preview_files(f, db, p)?;
            return Ok(());
        }
        if c.phase == Phase::Conflict {
            f.text(
                "warn",
                "Conflict · No checkout created. Correct the repair and preview again.",
            );
        } else if c.phase == Phase::Removed {
            f.text("note", "Checkout removed. Local branch retained.");
        } else if let Some(report) = &v.report {
            if v.reviewing {
                return self.review_selection(f, db, c, v, report);
            }
            self.checked_files(f, db, c, v, report)?;
        } else if c.checkout.is_some() {
            if c.publication.is_some() {
                f.publication_entry(self, db, c);
                f.button("combine-inspect", "Inspect checkout");
            } else {
                f.unverified(c);
                f.button("*combine-inspect", "Inspect checkout");
            }
        } else {
            f.text(
                "note",
                "No combined checkout. Choose the repairs and preview again.",
            );
        }
        if v.report.is_none() || v.details {
            for scope in &c.scopes {
                f.link(
                    &format!("thread:{}", scope.worker),
                    &db.job(&scope.worker)?.title,
                    &scope.paths.join(", "),
                    false,
                );
            }
        }
        f.button(
            "combine-close",
            if c.publication.is_some() {
                "Return to review"
            } else {
                "Keep local and return"
            },
        );
        Ok(())
    }

    fn checked_files(
        &self,
        f: &mut Frame,
        db: &Db,
        c: &Candidate,
        v: &View,
        report: &Report,
    ) -> Result<()> {
        let checkout = c.checkout.as_ref().ok_or(CHANGED)?;
        let rows = findings::list(db, c)?;
        // Starting a suite or recording a finding advances the revision bound
        // to a reader. Keep an in-flight or uncertain request recoverable.
        let readers = || {
            db.jobs
                .iter()
                .filter(|j| j.candidate.as_ref().is_some_and(|r| r.id == c.id))
        };
        let pending = publish::review_pending(db, &c.id);
        if pending && c.publication.is_none() {
            f.text(
                "warn",
                "Finish the pending review before changing this combination.",
            );
        }
        if rows.iter().any(|r| r.status == Status::Excluded) {
            f.text("warn", "Partial result · Excluded findings remain on hold.");
        }
        if let Some(reason) = &report.problem {
            f.text("warn", reason);
            f.unverified(c);
            f.button("*combine-inspect", "Check again");
        } else if db.verification.contains_key(&c.project) {
            self.verification_summary(f, db, &c.id);
        } else {
            f.text("good", "Built-in checks passed");
            let passed = checks::passed(c, db.project(&c.project)?).is_ok();
            if let Some(check) = &c.check {
                f.text(
                    if passed { "good" } else { "warn" },
                    format!("{} · {}", check.command.suite.label(), check.summary),
                );
                if !passed {
                    f.text("warn", "No current passing result for this checkout.");
                }
            }
            match c.suite {
                _ if pending => {}
                Suite::Off => f.text(
                    "warn",
                    "No project suite configured. This result stays local.",
                ),
                suite => {
                    if suite == Suite::Cargo {
                        f.input(
                            self,
                            "combine-manifest",
                            "Tracked manifest · relative to checkout",
                            c.check
                                .as_ref()
                                .and_then(|r| r.command.manifest.as_deref())
                                .unwrap_or("Cargo.toml"),
                            false,
                        );
                    }
                    f.button(
                        if passed {
                            "combine-tests"
                        } else {
                            "*combine-tests"
                        },
                        if passed {
                            "Run tests again…"
                        } else {
                            "Run tests…"
                        },
                    );
                }
            }
        }
        let mut covered = BTreeSet::new();
        let required = match findings::required(db, c) {
            Ok(true) => "Independent approval required",
            Ok(false) => "Optional review",
            Err(reason) => {
                f.text("warn", reason);
                "Review pending"
            }
        };
        for j in readers() {
            let decision = j
                .review
                .as_ref()
                .filter(|r| r.decided.is_some())
                .map_or(&j.state, |r| &r.disposition);
            let mut label = decision.clone();
            if reader::unsent_terminal(j) {
                label = "Stopped before sending".into();
            } else if let Err(reason) = reader::validate(db, j) {
                f.text("warn", reason);
            } else if let Ok(paths) =
                findings::coverage(db, c, [(j, &j.candidate.as_ref().unwrap().authors)])
            {
                if decision == "Approved" {
                    if paths.is_empty() {
                        label = "Advisory · Approved".into()
                    } else {
                        label = format!("Approved · {} independently covered", paths.len())
                    }
                }
                covered.extend(paths);
            }
            f.link(
                &format!("thread:{}", j.id),
                &model_name(&j.route.model),
                &label,
                false,
            );
            if panel::recovery::uncertain(j) {
                f.button(&format!("combine-retry:{}", j.id), "Retry once…");
            }
        }
        f.text(
            "note",
            format!(
                "{required} · {} of {} files independently approved",
                covered.len(),
                checkout.files.len()
            ),
        );
        if report.problem.is_none() {
            if !pending && (c.suite != Suite::Off || db.verification.contains_key(&c.project)) {
                f.publication_entry(self, db, c);
            }
            f.button("combine-review", "Choose files for review…");
        }
        f.button(
            "combine-details",
            if v.details {
                "Hide evidence"
            } else {
                "Checkout and missing coverage"
            },
        );
        if v.details {
            if report.problem.is_none() {
                f.saved_evidence(c);
            }
            for path in checkout.files.keys().filter(|p| !covered.contains(*p)) {
                f.text("note", format!("Needs independent coverage · {path}"));
            }
            f.button("combine-inspect", "Inspect again");
            if !pending
                && report.problem.is_none()
                && c.publication
                    .as_ref()
                    .is_none_or(|r| !r.shared && r.outcome == Outcome::Absent)
            {
                f.button("combine-remove", "Remove checkout…");
            }
        }
        f.text(
            "label",
            format!("{} changed files", report.snapshot.files.len()),
        );
        for (i, file) in report.snapshot.files.iter().enumerate() {
            let row = rows.iter().find(|r| r.path == file.path);
            let key = i.to_string();
            let open = v.open == key;
            f.file(
                &key,
                &file.path,
                &row.map_or("No finding".into(), |r| format!("{:?}", r.status)),
                open,
            );
            if !open {
                continue;
            }
            let contribution = checkout.files.get(&file.path).ok_or(CHANGED)?;
            for id in &contribution.workers {
                let scope = c.scopes.iter().find(|s| s.worker == *id).ok_or(CHANGED)?;
                let remedy = scope
                    .paths
                    .iter()
                    .zip(&scope.remedies)
                    .find(|(p, _)| **p == file.path)
                    .map_or("Unknown remedy", |(_, r)| r.as_str());
                let method = if scope.manual { "Manual" } else { "Agreed" };
                let worker = db.job(id)?;
                f.link(
                    &format!("thread:{id}"),
                    &worker.title,
                    &format!("{method} · {remedy} · {}", model_name(&worker.route.model)),
                    false,
                );
            }
            if contribution.workers.len() > 1 {
                f.text(
                    "warn",
                    "Shared file · Check that the edits complement each other.",
                );
            }
            if contribution.tests {
                f.text("warn", "Test changes · Check the effect on coverage.");
            }
            if let Some(row) = row {
                f.votes(db, row)?;
            }
            let last = f.hunks(file, v.page, "combine-page");
            if let Some(row) = row.filter(|_| last && !pending && report.problem.is_none()) {
                f.decision(row);
            }
        }
        for row in rows.iter().filter(|r| !checkout.files.contains_key(r.path)) {
            let key = format!("held-{}", row.position);
            let open = v.open == key;
            f.file(&key, row.path, &format!("{:?}", row.status), open);
            if open {
                f.text(
                    "note",
                    "Omitted from this checkout. The original decision stays in place.",
                );
                f.votes(db, row)?;
                if !pending && report.problem.is_none() {
                    f.decision(row);
                }
            }
        }
        f.line();
        Ok(())
    }

    fn review_selection(
        &self,
        f: &mut Frame,
        db: &Db,
        c: &Candidate,
        v: &View,
        report: &Report,
    ) -> Result<()> {
        f.button("combine-review", "Back to changes");
        let mentioned = self.mentioned(db, &report.snapshot.id);
        f.text("note","Suggested files include overlaps and changes since the last combination. Select the current diff against the original. Only the chosen files and criteria will be sent.");
        for (i, file) in report.snapshot.files.iter().enumerate() {
            let selected = v.selected.contains(&i);
            let flagged = mentioned.contains(&file.path);
            if flagged {
                f.text("note", "Mentioned in failure");
            }
            f.link(
                &format!("combine-path:{i}"),
                &file.path,
                if selected {
                    "Selected"
                } else if flagged {
                    "Add to review"
                } else {
                    "Omitted"
                },
                selected,
            );
        }
        f.input(
            self,
            "combine-criteria",
            "Review criteria · up to 4,000 bytes",
            "",
            true,
        );
        for s in &c.scopes {
            let j = db.job(&s.worker)?;
            if j.route.local {
                f.input(
                    self,
                    &format!("combine-author-{}", s.worker),
                    &format!("Model publisher · {} · self-reported", j.title),
                    "",
                    false,
                );
            }
        }
        if !db.profiles.is_empty() {
            f.input(
                self,
                "combine-publisher",
                "Local reviewer’s model publisher · self-reported",
                "",
                false,
            );
        }
        f.text("label", "Preview a request");
        for (i, (_, route)) in panel::choices(db).iter().enumerate() {
            let label = db.profiles.iter().find(|p| p.route == *route).map_or_else(
                || model_name(&route.model),
                |p| format!("Local · {}", p.name),
            );
            f.button(&format!("combine-reader:{i}"), &label);
        }
        Ok(())
    }
}

impl View {
    fn chooser(&self, f: &mut Frame, db: &Db, lead: &Job) -> Result<()> {
        let round = lead.round.as_ref().ok_or(CHANGED)?;
        match local::eligible(db, &lead.id, &self.workers) {
            Ok(_) => f.button("*combine-preview", "Preview changes"),
            Err(reason) => f.text("warn", reason),
        }
        f.text(
            "note",
            format!(
                "{} selected · Choose two to four independent repairs in this round.",
                self.workers.len()
            ),
        );
        for j in workers(db, lead) {
            let selected = self.workers.contains(&j.id);
            f.line();
            f.text("byline", &j.title);
            let method = match j.repair.as_deref() {
                Some(s) if s.manual => "Manual approval",
                Some(_) => "Agreed repair",
                None => "Missing scope · Manual only",
            };
            f.text(
                "note",
                format!("{} · {} · {method}", j.state, model_name(&j.route.model)),
            );
            if let Some(s) = &j.repair {
                f.text("mono", s.paths.join("\n"));
                f.row(&[
                    (
                        &format!("combine-pick:{}", j.id),
                        if selected {
                            "Selected · Leave out"
                        } else {
                            "Select repair"
                        },
                    ),
                    (&format!("thread:{}", j.id), "Open task"),
                ]);
            }
        }
        if lead.state == "Proposed" {
            for t in lead.plan.iter().flat_map(|p| &p.tasks) {
                let detail = round
                    .proposal(&t.prompt)
                    .map(|paths| {
                        paths
                            .iter()
                            .map(|(p, k)| format!("{p} · {k}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_else(|| "Scope unknown".into());
                f.text("warn", format!("On hold · {} · {detail}", t.title));
            }
        }
        f.history(db, lead, "");
        Ok(())
    }

    fn preview_files(&self, f: &mut Frame, db: &Db, p: &capture::Preview) -> Result<()> {
        if p.ready() {
            f.button("*combine-local", "Combine locally…");
        } else {
            f.text(
                "warn",
                "Include each new file explicitly or change the selection.",
            );
        }
        f.text("note","The final working file wins over the staging area. Worker files and indexes stay in place.");
        for (i, input) in p.inputs.iter().enumerate() {
            let j = db.job(&input.worker)?;
            f.text(
                "byline",
                format!("{} · {} · {}", i + 1, j.title, clip(&input.head, 10)),
            );
            for (n, file) in input.files.iter().enumerate() {
                let key = format!("{i}:{n}");
                let open = self.open == key;
                let status = if file.needs_inclusion {
                    "New file"
                } else if file.staged.is_empty() {
                    "Modified"
                } else {
                    "Staged edits"
                };
                f.file(&key, &file.path, status, open);
                if file.needs_inclusion {
                    f.button(
                        &format!("combine-include:{key}"),
                        if self.included.contains(&key) {
                            "Included · Undo"
                        } else {
                            "Include new file"
                        },
                    );
                }
                if file.converted {
                    f.text("note", "Git will normalize the working file.");
                }
                if open {
                    if !file.staged.is_empty() {
                        f.text("label", "Staged against worker HEAD · for comparison");
                        f.hunks(
                            &diff::File {
                                patch: file.staged.clone(),
                                ..Default::default()
                            },
                            self.staged_page,
                            "combine-staged",
                        );
                    }
                    f.text("label", "Final working file against original");
                    f.hunks(
                        &diff::File {
                            patch: file.patch.clone(),
                            ..Default::default()
                        },
                        self.page,
                        "combine-page",
                    );
                }
            }
        }
        f.line();
        Ok(())
    }
}

impl Frame {
    fn history(&mut self, db: &Db, lead: &Job, except: &str) {
        let saved = attempts(db, lead);
        if saved.iter().any(|c| c.id != except) {
            self.text("label", "Saved combinations");
        }
        for c in saved.into_iter().filter(|c| c.id != except) {
            let commit = c
                .checkout
                .as_ref()
                .map_or_else(|| clip(&c.id, 10), |o| clip(&o.commit, 10));
            self.link(
                &format!("combine-attempt:{}", c.id),
                &commit,
                &format!("{:?} · {} repairs", c.phase, c.scopes.len()),
                false,
            );
        }
    }

    fn publication_entry(&mut self, desk: &Desk, db: &Db, c: &Candidate) {
        if publish::next(c).is_err() {
            return;
        }
        if db.verification.contains_key(&c.project) && !desk.publication_ready(db, &c.id) {
            return;
        }
        if let Err(reason) = publication_requirements(db, c) {
            self.text("note", reason);
            return;
        }
        if c.publication.is_none() {
            self.input(desk, "combine-remote", "GitHub remote", "origin", false);
            let Ok(branch) = db.job(&c.original).map(Job::branch) else {
                return;
            };
            self.text("mono", format!("Only eligible target · {branch}"));
        }
        if desk.fields.contains_key("combine-title") {
            self.draft_fields(desk, &Draft::default());
        }
        self.text("note","Review publication checks the repository and both branches on GitHub. Code and draft text stay local during this check.");
        self.button("*combine-publication", "Review publication");
    }

    fn draft_fields(&mut self, desk: &Desk, draft: &Draft) {
        self.input(desk, "combine-title", "Draft PR title", &draft.title, false);
        self.input(desk, "combine-body", "Draft PR body", &draft.body, true);
    }

    fn publication(&mut self, desk: &Desk, db: &Db, v: &View, p: &Publication) -> Result<()> {
        let c = &p.candidate;
        let author = c.author.as_ref().ok_or(CHANGED)?;
        self.text("head", "Review publication");
        self.text(
            "byline",
            format!(
                "{} · {} · {}",
                p.destination.account, p.destination.repository, p.target.remote
            ),
        );
        self.text("note", github::IDENTITY_NOTICE);
        self.text("mono", &p.destination.push);
        self.text(
            "mono",
            format!("Target · {}\n{}", p.target.branch, p.base_oid),
        );
        let head = if p.step == Step::Push {
            "New branch"
        } else {
            "Branch shared"
        };
        self.text("mono", format!("{head} · {}\n{}", p.head, p.head_oid));
        self.text("byline", format!("{} <{}>", author.name, author.email));
        self.text("mono", &author.message);
        if let Some(binding) = &p.verification {
            super::verification::publication_results(self, db, binding)?;
        } else {
            let check = c.check.as_ref().ok_or(CHANGED)?;
            self.text(
                "good",
                format!(
                    "{} · {} · {}",
                    check.command.suite.label(),
                    view::stamp(check.started),
                    check.summary
                ),
            );
            self.command_line(&check.command);
        }
        self.text(
            "note",
            if findings::required(db, c)? {
                "Independent approval covers every changed file."
            } else {
                "Independent review was optional. Tests cover only the cases they ran."
            },
        );
        for path in &p.omissions {
            self.text("warn", format!("Excluded · Still on hold · {path}"));
        }
        self.text("label", format!("{} changed files", p.patches.len()));
        for (i, (path, patch)) in p.patches.iter().enumerate() {
            let key = i.to_string();
            let open = v.open == key;
            let contribution = c
                .checkout
                .as_ref()
                .and_then(|o| o.files.get(path))
                .ok_or(CHANGED)?;
            let label = match (contribution.workers.len() > 1, contribution.tests) {
                (true, true) => "Shared test",
                (true, false) => "Shared file",
                (false, true) => "Test change",
                _ => "Confirmed",
            };
            self.file(&key, path, label, open);
            if open {
                self.hunks(
                    &diff::File {
                        patch: patch.clone(),
                        ..Default::default()
                    },
                    v.page,
                    "combine-page",
                );
            }
        }
        self.line();
        self.draft_fields(desk, &p.draft);
        self.button("combine-publication", "Refresh preview after edits");
        match p.step {
            Step::Push => {
                self.text("warn","Pushing shares this commit and can trigger CI. The draft stays local until you approve it separately.");
                self.button("*combine-push", "Push new branch");
            }
            Step::OpenDraft => {
                self.text("warn","Opening a draft shares the title and body and can notify others. Merge on GitHub.");
                self.button("*combine-draft", "Open draft PR");
            }
        }
        Ok(())
    }

    fn receipt(&mut self, r: &Receipt) {
        if r.shared {
            self.text("good", "Branch shared");
        }
        self.text(
            "byline",
            format!("{} · {}", r.destination.account, r.destination.repository),
        );
        self.text(
            "mono",
            format!("Approved target · {}\n{}", r.target.branch, r.base_oid),
        );
        self.text(
            "mono",
            format!("Approved branch · {}\n{}", r.head, r.head_oid),
        );
        if let Some(pr) = &r.pr {
            let kind = if pr.draft { "Draft PR" } else { "PR" };
            self.text("label", format!("{kind} #{} · {}", pr.number, pr.state));
            self.text("copy", &pr.url);
            if pr.base != r.target.branch
                || pr.base_oid != r.base_oid
                || pr.head != r.head
                || pr.head_oid != r.head_oid
            {
                self.text(
                    "warn",
                    format!(
                        "Last PR target · {}\n{}\nLast PR head · {}\n{}",
                        pr.base, pr.base_oid, pr.head, pr.head_oid
                    ),
                );
            }
        } else if r.created {
            self.text(
                "warn",
                "GitHub reported PR creation. Verify the result before continuing.",
            );
            if let Some(url) = &r.created_url {
                self.text("mono", url);
            }
        }
        match r.outcome {
            Outcome::Unknown => {
                self.text("warn", "GitHub status uncertain. Check before continuing.")
            }
            Outcome::Divergent => {
                self.text("warn", "GitHub differs from the approved details. Check the branches and PR on GitHub.");
                self.text(
                    "mono",
                    format!(
                        "Observed target · {}\nObserved head · {}",
                        r.observed_base_oid.as_deref().unwrap_or("Missing"),
                        r.observed_head_oid.as_deref().unwrap_or("Missing")
                    ),
                );
            }
            Outcome::Absent => self.text(
                "note",
                if r.step == Step::Push {
                    "No remote branch found."
                } else {
                    "No matching PR found."
                },
            ),
            Outcome::Confirmed if r.step == Step::Push => {
                self.text("note", "Opening a draft PR needs separate approval.")
            }
            Outcome::Confirmed => self.text("note", "Manage this PR on GitHub."),
        }
    }

    fn unverified(&mut self, c: &Candidate) {
        self.text(
            "warn",
            "Unverified · Saved evidence only. Check the local files before continuing.",
        );
        self.saved_evidence(c);
    }

    fn saved_evidence(&mut self, c: &Candidate) {
        if let Some(o) = &c.checkout {
            self.text("copy", o.path.to_string_lossy());
            self.text("mono", &o.commit);
        }
        if let Some(check) = &c.check {
            self.command(&check.command);
            self.text(
                "note",
                format!("{} · {}", view::stamp(check.started), check.summary),
            );
        }
    }

    fn file(&mut self, key: &str, path: &str, status: &str, open: bool) {
        self.line();
        let action = format!("combine-file:{key}");
        self.buttons.insert(action.clone());
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        self.emit(
            if open { "patch-picked" } else { "patch-file" },
            &action,
            &[
                clip(name, 29),
                clip(dir, 26),
                status.into(),
                "+0".into(),
                "−0".into(),
            ]
            .join("\x1f"),
        );
        if open {
            self.text("mono", path);
        }
    }

    pub(super) fn hunks(&mut self, file: &diff::File, page: usize, op: &str) -> bool {
        let lines = file.lines();
        let end = (page + 1) * LINES;
        for (old, new, s) in lines.iter().skip(page * LINES).take(LINES) {
            let (kind, text) = match (old, new) {
                (None, Some(_)) => ("plus", &s[1..]),
                (Some(_), None) => ("minus", &s[1..]),
                (Some(_), Some(_)) => ("same", &s[1..]),
                _ => ("same", *s),
            };
            self.emit(
                kind,
                &new.or(*old).map_or_else(String::new, |n| n.to_string()),
                text,
            );
        }
        if page > 0 {
            self.button(&format!("{op}:{}", page - 1), "Previous lines");
        }
        if end < lines.len() {
            self.button(&format!("{op}:{}", page + 1), "Next lines");
        }
        end >= lines.len()
    }

    fn command_line(&mut self, cmd: &checks::TestCommand) {
        self.text(
            "mono",
            cmd.argv
                .iter()
                .map(|s| {
                    if s.contains(' ') {
                        format!("\"{s}\"")
                    } else {
                        s.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(" "),
        );
    }

    fn command(&mut self, cmd: &checks::TestCommand) {
        self.command_line(cmd);
        self.text("mono", cmd.cwd.to_string_lossy());
        self.text("warn","Five-minute timeout. Tests run with your Windows permissions and can change files outside this checkout.");
    }

    fn votes(&mut self, db: &Db, row: &findings::Finding<'_>) -> Result<()> {
        for (id, vote) in &row.votes {
            self.link(
                &format!("thread:{id}"),
                &model_name(&db.job(id)?.route.model),
                vote.unwrap_or("No structured answer · Check reply"),
                false,
            );
        }
        Ok(())
    }

    fn decision(&mut self, row: &findings::Finding<'_>) {
        self.button(
            &format!("combine-decide:{}", row.position),
            match row.status {
                Status::Changed => "Confirm remedy…",
                Status::Open => "Exclude finding…",
                _ => "Reopen finding…",
            },
        );
    }
}

fn publication_requirements(db: &Db, c: &Candidate) -> Result<()> {
    if db.verification.contains_key(&c.project) {
        findings::requirements(db, c)
    } else {
        findings::gate(db, c)
    }
}

impl Approval {
    fn key(&self) -> &'static str {
        match self {
            Self::Publish(p) if p.step == Step::Push => "combine-push",
            Self::Publish(_) => "combine-draft",
            _ => "combine-yes",
        }
    }
}

impl Consent {
    fn validate(&self, db: &Db, key: &str) -> Result<()> {
        if self.until <= Instant::now() || self.revision != db.revision || self.action.key() != key
        {
            return Err("Confirmation expired. Check the details again.".into());
        }
        Ok(())
    }

    fn render(&self, f: &mut Frame, db: &Db, c: &Candidate) -> Result<()> {
        let label = match &self.action {
            Approval::Publish(_) => return Err(CHANGED.into()),
            Approval::Combine => {
                f.text("head", "Create one local commit");
                f.text("note","Freeze the selected repairs in order, merge against the original and check out one new branch. A conflict stops before checkout.");
                if db.verification.contains_key(&c.project) {
                    f.text("note", "Approved baseline checks can run automatically after checkout. Publication checks need separate confirmation. No model calls or uploads.");
                } else {
                    f.text("note", "No tests, model calls or uploads.");
                }
                f.text("mono", format!("prism/{}", c.id));
                "Combine locally"
            }
            Approval::Test(cmd) => {
                f.text("head", "Run the project suite");
                f.command(cmd);
                "Run tests"
            }
            Approval::Remove => {
                let o = c.checkout.as_ref().ok_or(CHANGED)?;
                f.text("head", "Remove this checkout?");
                f.text("mono", o.path.to_string_lossy());
                f.text("note",format!("Keep {} and the worker snapshots. Changed, locked and ignored files prevent removal.",o.branch));
                "Remove checkout"
            }
            Approval::Decision(d) => {
                let row = findings::list(db, c)?
                    .into_iter()
                    .find(|r| r.position == d.position)
                    .ok_or(CHANGED)?;
                f.text("mono", row.path);
                match d.action {
                    findings::Action::Confirm {
                        complementary,
                        tests,
                    } => {
                        f.text(
                            "body",
                            "I checked these combined hunks against the agreed remedy.",
                        );
                        if complementary {
                            f.text("body", "The shared edits are complementary.");
                        }
                        if tests {
                            f.text("body", "I checked how these test changes affect coverage.");
                        }
                        "Confirm remedy"
                    }
                    findings::Action::Exclude { .. } => {
                        f.text("body","This finding shares no scope, dependency or required behavior with the selected fixes. Leave it on hold and mark this result partial.");
                        "Exclude finding"
                    }
                    findings::Action::Reopen => "Reopen finding",
                }
            }
            Approval::Retry(id) => {
                let j = db.job(id)?;
                if !panel::recovery::uncertain(j) {
                    return Err(CHANGED.into());
                }
                f.text(
                    "head",
                    format!("Retry {} once?", model_name(&j.route.model)),
                );
                f.text("warn","The first request may have used your allowance. Prism will look for a verified answer before sending again.");
                "Retry once"
            }
            Approval::Send(j) => {
                let req = j.candidate.as_ref().ok_or(CHANGED)?;
                let review = j.review.as_ref().ok_or(CHANGED)?;
                let destination = if j.route.local { "Local" } else { "Hosted" };
                f.text(
                    "head",
                    format!("{destination} · {}", model_name(&j.route.model)),
                );
                f.text("mono", &j.route.model);
                if let Some(engine) = &j.route.engine {
                    f.text("mono", engine.to_string_lossy());
                }
                if let Some(weights) = &j.route.weights {
                    f.text("mono", weights.to_string_lossy());
                }
                let publisher = &review.reviewer_publisher;
                f.text(
                    "note",
                    format!(
                        "Reviewer publisher · {}",
                        if publisher.is_empty() {
                            "Unknown"
                        } else {
                            publisher
                        }
                    ),
                );
                for (id, name) in &req.authors {
                    f.text(
                        "note",
                        format!(
                            "{} · {}",
                            db.job(id)?.title,
                            if name.is_empty() { "Unknown" } else { name }
                        ),
                    );
                }
                let independent = |names: &BTreeSet<String>| {
                    !publisher.is_empty()
                        && !names.is_empty()
                        && !names.contains("")
                        && !names.contains(publisher)
                };
                let eligible = req
                    .publishers
                    .values()
                    .filter(|names| independent(names))
                    .count();
                f.text(
                    "label",
                    format!(
                        "{eligible} of {} files eligible for independent review",
                        review.files.len()
                    ),
                );
                for (path, names) in &req.publishers {
                    let status = if independent(names) {
                        "Independent"
                    } else {
                        "Advisory"
                    };
                    f.text(
                        "mono",
                        format!(
                            "{status} · {path} · {}",
                            names
                                .iter()
                                .map(|n| if n.is_empty() { "Unknown" } else { n.as_str() })
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    );
                }
                f.text(
                    "note",
                    format!(
                        "{} selected files · Exact request · May use model allowance",
                        review.files.len()
                    ),
                );
                f.text("mono", &j.prompt);
                f.text("mono", &req.digest);
                "Send for review"
            }
        };
        f.button("*combine-yes", label);
        Ok(())
    }
}
