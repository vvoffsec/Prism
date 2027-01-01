//! One immutable inspection per desk. The pipe only conveys visible operations.
//! Changing persisted evidence expires a decision instead of replacing it.
mod decisions;
mod evidence;
mod followup;
mod settings;
use super::*;
use crate::{
    integration::findings,
    verification::{
        audit::Comparison,
        queue::{self, Permissions},
        state::{Issue, Outcome, Protection, Reason, Revision, Status, Target},
        targets::{self, Change, Presentation, Settings, View},
        Check, Kind, Preparation, Stage,
    },
};
use std::collections::{BTreeMap, BTreeSet};
use view::{clip, stamp};

const EXPIRED: &str = "Verification changed. Inspect the revision again.";
const PERMISSIONS: &str = "Project code runs with your Windows permissions outside the agent sandbox and can access the network. A private checkout only isolates files.";
const PREPARE: &str = "npm ci --offline --ignore-scripts --no-audit --no-fund";

pub(super) struct Returns {
    notify: mpsc::SyncSender<()>,
    stop: Arc<AtomicBool>,
}
impl Returns {
    pub(super) fn new(probe: impl Fn(&AtomicBool) + Send + 'static) -> Self {
        // Keep one wakeup if the user returns during a slow inspection.
        let (notify, events) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let worker = stop.clone();
        thread::spawn(move || {
            while events.recv().is_ok() && !worker.load(Ordering::Acquire) {
                probe(&worker)
            }
        });
        Self { notify, stop }
    }
    pub(super) fn dispatch(&self) {
        let _ = self.notify.try_send(());
    }
}
impl Drop for Returns {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release)
    }
}

#[derive(Default)]
pub(super) struct Review {
    pub(super) shown: Option<Arc<View>>,
    dialog: Dialog,
    drafts: BTreeMap<usize, followup::Draft>,
}
#[derive(Default)]
enum Dialog {
    #[default]
    None,
    Settings(Box<settings::Editor>),
    Run(Batch),
    Decision(decisions::Reader),
    History(Vec<crate::verification::state::Run>, Option<usize>),
    Followup(usize),
}
enum Update {
    Settings(Box<settings::Editor>),
    Inspected(Arc<View>, Option<u64>),
    Done,
}
pub(super) struct Pending {
    label: &'static str,
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<Result<Update>>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release)
    }
}

impl Desk {
    fn target(&self) -> (Target, &str) {
        self.integration
            .as_ref()
            .map_or((Target::Worker, self.thread.as_str()), |v| {
                (Target::Candidate, v.target())
            })
    }
    fn shown(&self, db: &Db) -> Result<Arc<View>> {
        let v = self
            .verification
            .shown
            .as_ref()
            .ok_or("Inspect checks first.")?;
        let r = &v.source.revision;
        if (r.kind, r.target.as_str()) != self.target() {
            return Err(EXPIRED.into());
        }
        v.validate(db, &AtomicBool::new(false))?;
        Ok(v.clone())
    }
    pub(super) fn leave_verification(&mut self) {
        self.close_verification_panel();
        self.verification = Default::default();
    }
    pub(super) fn close_verification_panel(&mut self) {
        if let Some(p) = &self.verifying {
            p.stop.store(true, Ordering::Release)
        }
        if let Dialog::Followup(i) = self.verification.dialog {
            if let Some(draft) = self.verification.drafts.get_mut(&i) {
                draft.keep(self.fields.remove("verify-message"));
            }
        }
        self.verification.dialog = Dialog::None;
        self.fields.retain(|k, _| !k.starts_with("verify-"));
    }
    fn dialog(&mut self, dialog: Dialog) {
        self.panel = "verification".into();
        self.verification.dialog = dialog;
    }
    // The feed keeps its own key. Only navigation inside the drawer resets
    // its scroll position. Background evidence never changes these keys.
    pub(super) fn verification_drawer(&self) -> String {
        if self.panel != "verification" {
            return String::new();
        }
        match &self.verification.dialog {
            Dialog::Decision(reader) => reader.page(),
            Dialog::Settings(editor) => editor.page().into(),
            Dialog::Run(_) => "verify-run".into(),
            Dialog::History(..) => "verify-history".into(),
            Dialog::Followup(i) => self.verification.drafts[&i].page().into(),
            Dialog::None => "verify-scan".into(),
        }
    }
    fn verify_work(
        &mut self,
        core: &Host,
        label: &'static str,
        work: impl FnOnce(&Host, &AtomicBool) -> Result<Update> + Send + 'static,
    ) -> Result<()> {
        if self.verifying.is_some() {
            return Err("Wait for the current inspection to finish.".into());
        }
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        self.verifying = Some(Pending {
            label,
            stop: stop.clone(),
            rx,
        });
        let core = core.clone();
        thread::spawn(move || {
            let _ = tx.send(work(&core, &stop));
            core.app.dirty.store(true, Ordering::Release);
        });
        Ok(())
    }
    pub(super) fn receive_verification(&mut self) {
        let Some(p) = &self.verifying else { return };
        let result = match p.rx.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("Verification stopped.".into()),
        };
        let cancelled = p.stop.load(Ordering::Acquire);
        self.verifying = None;
        if cancelled {
            return;
        }
        match result {
            Err(e) => self.message = e,
            Ok(Update::Settings(editor)) => self.dialog(Dialog::Settings(editor)),
            Ok(update) => {
                if self.panel == "verification" {
                    self.panel.clear();
                    self.close_verification_panel();
                }
                if let Update::Inspected(view, revision) = update {
                    if let (Some(c), Some(rev)) = (&mut self.integration, revision) {
                        c.verified_decision(&view.source.snapshot.id, rev)
                    }
                    self.verification
                        .drafts
                        .retain(|i, draft| draft.matches(&view, *i));
                    self.verification.shown = Some(view);
                } else {
                    self.verification.shown = None;
                }
            }
        }
    }
    pub(super) fn verification_action(
        &mut self,
        core: &Host,
        db: &Db,
        f: &Frame,
        op: &str,
        arg: &str,
    ) -> Result<()> {
        if self.verifying.is_some() {
            return Err("Wait for the current inspection to finish.".into());
        }
        let (kind, id) = self.target();
        let id = id.to_owned();
        let project = self.project.clone();
        let index = || arg.parse::<usize>().map_err(err);
        match op {
            "verify-inspect" | "verify-again" => {
                let dispatch = op == "verify-again";
                self.verification.shown = None;
                self.verify_work(
                    core,
                    "Inspecting the revision and tools…",
                    move |core, stop| {
                        if dispatch && targets::check_again(core, kind, &id, stop)?.is_some() {
                            return Ok(Update::Done);
                        }
                        Ok(Update::Inspected(
                            Arc::new(targets::inspect(core, kind, &id, stop)?),
                            None,
                        ))
                    },
                )
            }
            "verify-scan" | "verify-setup" => {
                let target = op == "verify-setup";
                self.dialog(Dialog::None);
                self.verify_work(
                    core,
                    "Reading tracked project files…",
                    move |core, stop| {
                        let scan = Settings::scan(
                            core,
                            &project,
                            target.then_some((kind, id.as_str())),
                            stop,
                        )?;
                        Ok(Update::Settings(Box::new(settings::Editor::new(scan))))
                    },
                )
            }
            "verify-recent" => {
                let rec = db.verification[&project].records.get(&id).ok_or(EXPIRED)?;
                self.dialog(Dialog::History(rec.history.iter().cloned().collect(), None));
                Ok(())
            }
            "verify-history" => {
                if let Dialog::History(_, selected) = &mut self.verification.dialog {
                    let i = index()?;
                    *selected = (*selected != Some(i)).then_some(i);
                }
                Ok(())
            }
            "verify-stop" => {
                let batch = arg.to_owned();
                self.verify_work(core, "Stopping checks…", move |core, _| {
                    queue::cancel(core, &batch)?;
                    Ok(Update::Done)
                })
            }
            "verify-resume" => {
                let b = db
                    .batches
                    .iter()
                    .find(|b| b.id == arg && b.request.revision.project == project)
                    .ok_or(EXPIRED)?;
                self.dialog(Dialog::Run(Batch::resume(db, b)?));
                Ok(())
            }
            "verify-run-now" => {
                let Dialog::Run(batch) = &self.verification.dialog else {
                    return Err(EXPIRED.into());
                };
                batch.validate(self, db)?;
                let batch = batch.clone();
                let shown = self.verification.shown.clone();
                self.verify_work(
                    core,
                    "Checking permissions and source…",
                    move |core, stop| {
                        batch.submit(core, shown, stop)?;
                        Ok(Update::Done)
                    },
                )
            }
            "verify-low-space" | "verify-prepare" => {
                let Dialog::Run(b) = &mut self.verification.dialog else {
                    return Err(EXPIRED.into());
                };
                if op == "verify-prepare" {
                    b.permissions.prepare = !b.permissions.prepare
                } else {
                    b.permissions.low_space = !b.permissions.low_space
                }
                Ok(())
            }
            "verify-run" | "verify-original" | "verify-publication" | "verify-baseline" => {
                let v = self.shown(db)?;
                let mut changes = BTreeMap::new();
                let checks = match op {
                    "verify-original" => {
                        let key = v.checks.keys().nth(index()?).ok_or(EXPIRED)?;
                        let (check, paths) = v.original_check(key)?;
                        changes.insert(key.clone(), paths);
                        vec![check]
                    }
                    "verify-publication" | "verify-baseline" => remaining(
                        &v,
                        if op == "verify-publication" {
                            Stage::Publication
                        } else {
                            Stage::Baseline
                        },
                    ),
                    _ => vec![v
                        .checks
                        .values()
                        .nth(index()?)
                        .ok_or(EXPIRED)?
                        .check
                        .clone()],
                };
                let mut batch =
                    Batch::new(v.source.revision.clone(), checks, op == "verify-original");
                batch.changes = changes;
                self.dialog(Dialog::Run(batch));
                Ok(())
            }
            "verify-accept" => {
                let v = self.shown(db)?;
                self.verify_work(core, "Rechecking the revision…", move |core, stop| {
                    targets::accept(core, &v, stop)?;
                    crate::artifacts::cleanup::after_accept(core, &v.source.revision.target)?;
                    Ok(Update::Done)
                })
            }
            "verify-follow" => self.open_followup(db, index()?),
            _ if matches!(self.verification.dialog, Dialog::Followup(_)) => {
                self.followup_action(core, db, op, arg)
            }
            _ if matches!(self.verification.dialog, Dialog::Settings(_)) => {
                self.settings_action(core, op, arg)
            }
            _ => self.decision_action(core, db, f, op, arg),
        }
    }
    pub(super) fn verification_panel(&self, f: &mut Frame, db: &Db) {
        f.text(
            "title",
            match self.verification.dialog {
                Dialog::Settings(_) => "Completion requirements",
                Dialog::Run(_) => "Review commands",
                Dialog::Decision(_) => "Review changes",
                Dialog::History(..) => "Recent runs",
                Dialog::Followup(_) => "Follow-up",
                _ => "Project checks",
            },
        );
        if let Some(p) = &self.verifying {
            f.text("note", p.label);
            return;
        }
        match &self.verification.dialog {
            Dialog::Settings(s) => s.render(self, db, f),
            Dialog::Run(b) => b.render(self, db, f),
            Dialog::Decision(r) => match self.shown(db) {
                Ok(v) => r.render(&v, db, f),
                Err(e) => f.text("warn", e),
            },
            Dialog::History(runs, selected) => evidence::history(f, runs, *selected),
            Dialog::Followup(i) => self.verification.drafts[i].render(self, db, f),
            Dialog::None => f.button("verify-scan", "Rescan project checks"),
        }
    }
}

fn remaining(v: &View, stage: Stage) -> Vec<Check> {
    v.checks
        .iter()
        .filter(|(k, s)| {
            s.check.stage == stage
                && !v.conditional.contains(*k)
                && !v.unavailable.contains_key(*k)
                && (!v.current(k) || v.record.current[*k].1.outcome.status != Status::Passed)
        })
        .map(|(_, s)| s.check.clone())
        .collect()
}

#[derive(Clone)]
struct Batch {
    revision: Revision,
    checks: Vec<Check>,
    original: bool,
    changes: BTreeMap<String, Vec<String>>,
    resume: Option<(String, usize, queue::State)>,
    permissions: Permissions,
}
impl Batch {
    fn new(revision: Revision, checks: Vec<Check>, original: bool) -> Self {
        let publication = checks.iter().any(|c| c.stage == Stage::Publication);
        Self {
            revision,
            checks,
            original,
            changes: Default::default(),
            resume: None,
            permissions: Permissions {
                publication,
                ..Default::default()
            },
        }
    }
    fn resume(db: &Db, b: &queue::Batch) -> Result<Self> {
        let rev = &b.request.revision;
        let checks = b
            .request
            .keys
            .get(b.next..)
            .ok_or(EXPIRED)?
            .iter()
            .map(|k| b.request.selected(db, k).map(|s| s.check))
            .collect::<Result<_>>()?;
        let mut batch = Self::new(rev.clone(), checks, b.request.original);
        for (key, (_, paths)) in &b.request.comparisons {
            batch.changes.insert(key.clone(), paths.clone());
        }
        batch.resume = Some((b.id.clone(), b.next, b.state));
        Ok(batch)
    }
    fn validate(&self, d: &Desk, db: &Db) -> Result<()> {
        if let Some((id, next, state)) = &self.resume {
            let b = db
                .batches
                .iter()
                .find(|b| b.id == *id && b.next == *next && b.state == *state)
                .ok_or(EXPIRED)?;
            let fresh = Self::resume(db, b)?;
            if fresh.revision != self.revision
                || fresh.checks != self.checks
                || fresh.changes != self.changes
                || fresh.original != self.original
            {
                return Err(EXPIRED.into());
            }
        } else {
            d.shown(db)?;
        }
        Ok(())
    }
    fn submit(self, core: &Host, view: Option<Arc<View>>, stop: &AtomicBool) -> Result<()> {
        if let Some((id, _, _)) = self.resume {
            if stop.load(Ordering::Acquire) {
                return Err(EXPIRED.into());
            }
            queue::resume(core, &id, self.permissions)
        } else {
            targets::request(
                core,
                view.as_deref().ok_or(EXPIRED)?,
                self.checks.into_iter().map(|c| c.key).collect(),
                self.original,
                self.permissions,
                stop,
            )
            .map(drop)
        }
    }
    fn render(&self, d: &Desk, db: &Db, f: &mut Frame) {
        if self.validate(d, db).is_err() {
            f.text("warn", EXPIRED);
            return;
        }
        let rev = &self.revision;
        let head = if self.original { &rev.base } else { &rev.head };
        f.text("mono", head);
        if self.original {
            f.text("note","Original commit · Comparison only. This cannot satisfy the revision or authorize publication.")
        }
        if self.permissions.publication {
            f.text(
                "note",
                "Publication checks only. No app launch, push or pull request.",
            )
        }
        f.text("warn", PERMISSIONS);
        for check in &self.checks {
            f.line();
            command(f, check);
            if self.original {
                f.text("mono", format!("Original setup · {}", check.setup));
                if let Some(paths) = self.changes.get(&check.key).filter(|p| !p.is_empty()) {
                    f.text(
                        "mono",
                        format!(
                            "Current setup · {}",
                            db.verification[&rev.project].checks[&check.key].check.setup
                        ),
                    );
                    f.text("warn","Approve the original test inputs once. Your saved requirements stay unchanged.");
                    for path in paths {
                        f.text("mono", format!("Changed test input · {path}"));
                    }
                }
            }
        }
        let prepare = self
            .checks
            .iter()
            .any(|c| c.preparation == Preparation::NpmOffline);
        if prepare {
            f.text("mono", PREPARE);
            f.button(
                "verify-prepare",
                if self.permissions.prepare {
                    "Cancel offline preparation"
                } else {
                    "Allow offline preparation once"
                },
            );
        }
        if matches!(self.resume, Some((_, _, queue::State::LowSpace))) {
            f.text("warn","Less than 2 GiB available or free space unknown. An override applies only to known low space.");
            f.button(
                "verify-low-space",
                if self.permissions.low_space {
                    "Remove low-space override"
                } else {
                    "Allow low space once"
                },
            );
        }
        if !prepare || self.permissions.prepare {
            f.button(
                "*verify-run-now",
                if self.resume.is_some() {
                    "Resume checks"
                } else if self.original {
                    "Run original"
                } else {
                    "Run listed checks"
                },
            );
        }
    }
}
pub(super) fn publication_results(
    f: &mut Frame,
    db: &Db,
    binding: &targets::Binding,
) -> Result<()> {
    for (selected, result) in binding.publication_results(db)? {
        command(f, &selected.check);
        evidence::outcome(f, result);
    }
    Ok(())
}

fn check_name(key: &str) -> &str {
    match key {
        ".:Node" => "Node tests",
        ".:Jest" => "Jest tests",
        ".:Vitest" => "Vitest tests",
        ".:Playwright" => "Playwright tests",
        ".:CargoFmt" => "Cargo formatting",
        ".:CargoCheck" => "Cargo check",
        ".:CargoTest" => "Cargo tests",
        ".:Sampler" => "Sampler tests",
        ".:Blood" => "Blood check",
        ".:NativeBuild" => "Native build",
        _ => key,
    }
}

fn directory(path: &str) -> &str {
    if path == "." {
        "project root (./)"
    } else {
        path
    }
}

fn command(f: &mut Frame, c: &Check) {
    f.text(
        "byline",
        format!(
            "{} · {:?} · in {}",
            check_name(&c.key),
            c.stage,
            directory(&c.cwd)
        ),
    );
    f.text(
        "mono",
        c.argv
            .iter()
            .map(|s| {
                if s.contains(char::is_whitespace) {
                    format!("{s:?}")
                } else {
                    s.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    );
    let scope = c.scope.iter().map(|s| directory(s)).collect::<Vec<_>>();
    f.text("note", format!("Scope · {}", scope.join(", ")));
    match c.kind {
        Kind::CargoCheck => f.text("note", "Compiles test targets without running tests."),
        Kind::Blood | Kind::NativeBuild => f.text(
            "note",
            "Required on changes in scope. Available manually on other revisions.",
        ),
        _ => {}
    }
    if c.preparation == Preparation::Manual {
        f.text("warn", "Prepare missing tools or dependencies manually.")
    }
}
