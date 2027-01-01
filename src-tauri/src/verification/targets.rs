//! Background inspection and explicit decisions. Capture metadata under the Db
//! lock, inspect the registered checkouts and tools without locks, then validate
//! the same source, policy and evidence in the transaction consuming consent.
mod followup;
mod settings;
use super::{
    audit, discovery,
    queue::{self, Permissions, Source},
    run,
    state::{Decision, Issue, Protection, Reason, Record, Revision, Selected, Target},
    Inventory, Kind, Preparation, Stage,
};
use crate::{
    completion::Evidence,
    core::{Core, Host},
    err,
    integration::{findings, Candidate},
    state::{now, Db},
    Result,
};
pub(crate) use followup::Followup;
pub use settings::Settings;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicBool, Ordering},
};

const CHANGED: &str = "Verification changed. Inspect the current revision and results again.";
const PENDING: &str = "Finish or cancel pending checks for this revision first.";

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Binding {
    request: queue::Request,
    serial: u64,
    pending: Vec<String>,
    runtimes: BTreeMap<String, String>,
    readers: Vec<(String, u64)>,
}

fn pending(db: &Db, r: &Revision) -> Vec<String> {
    db.batches
        .iter()
        .filter(|b| b.request.revision == *r && b.state != queue::State::Stale)
        .map(|b| b.id.clone())
        .collect()
}
fn readers(db: &Db, r: &Revision) -> Vec<(String, u64)> {
    db.jobs
        .iter()
        .filter(|j| {
            j.review.is_some()
                && (j.parent == r.target || j.candidate.as_ref().is_some_and(|c| c.id == r.target))
        })
        .map(|j| (j.id.clone(), j.event))
        .collect()
}
impl Binding {
    /// Use the exact checks admitted by the publication gate. Optional
    /// checks outside this change never have a runtime in this binding.
    pub(crate) fn publication_results<'a>(
        &self,
        db: &'a Db,
    ) -> Result<Vec<(&'a Selected, &'a super::state::Outcome)>> {
        self.validate(db)?;
        self.request.validate_publication(db, None)?;
        let r = &self.request.revision;
        let p = &db.verification[&r.project];
        let rec = p.records.get(&r.target).ok_or(CHANGED)?;
        self.runtimes
            .iter()
            .map(|(key, runtime)| {
                let selected = p.checks.get(key).ok_or(CHANGED)?;
                let (revision, row) = rec.current.get(key).ok_or(CHANGED)?;
                if revision != r
                    || row.proof != selected.proof(runtime)
                    || row.outcome.status != super::state::Status::Passed
                {
                    return Err(CHANGED.into());
                }
                Ok((selected, &row.outcome))
            })
            .collect()
    }

    fn validate(&self, db: &Db) -> Result<()> {
        let r = &self.request.revision;
        let profile = db.verification.get(&r.project).ok_or(CHANGED)?;
        if self.serial != profile.records.get(&r.target).map_or(0, |rec| rec.serial)
            || self.pending != pending(db, r)
            || self.readers != readers(db, r)
        {
            return Err(CHANGED.into());
        }
        Ok(())
    }
}

pub struct View {
    pub source: Source,
    pub inventory: Inventory,
    pub original: Inventory,
    pub checks: BTreeMap<String, Selected>,
    pub protections: BTreeMap<String, Protection>,
    pub record: Record,
    pub inspection: audit::Inspection,
    pub findings: BTreeMap<usize, (String, BTreeSet<(String, String)>)>,
    pub reasons: Vec<Reason>,
    pub publication: Vec<Reason>,
    pub requirements: Result<()>,
    pub unavailable: BTreeMap<String, String>,
    pub conditional: BTreeSet<String>,
    binding: Binding,
}
fn evidence(s: &Source) -> Evidence {
    Evidence {
        at: now(),
        snapshot: s.revision.patch.clone(),
        head: s.revision.head.clone(),
        committed: true,
        files: s.snapshot.files.iter().map(|f| f.path.clone()).collect(),
        ..Default::default()
    }
}
fn worker_requirements(db: &Db, s: &Source) -> Result<Vec<String>> {
    let j = db.job(&s.revision.target)?;
    db.ensure_source_free(&j.id)?;
    evidence(s).requirements(db, db.project(&j.project)?, j, false)
}
pub fn inspect(core: &Core, kind: Target, id: &str, stop: &AtomicBool) -> Result<View> {
    inspect_owned(core, kind, id, stop, None)
}
fn inspect_owned(
    core: &Core,
    kind: Target,
    id: &str,
    stop: &AtomicBool,
    owner: Option<&str>,
) -> Result<View> {
    let source = Source::inspect_owned(core, kind, id, stop, owner)?;
    let r = &source.revision;
    let (mut profile, record, requirements, findings, mut binding) = {
        let db = core.db.lock().map_err(err)?;
        source.validate_owned(&db, owner)?;
        let p = &db.verification[&r.project];
        let record = p.records.get(id).cloned().unwrap_or_default();
        let requirements = match kind {
            Target::Worker => worker_requirements(&db, &source).map(drop),
            Target::Candidate => findings::requirements(&db, &db.candidates[id]),
        };
        let binding = Binding {
            request: source.request(vec![], false, false),
            serial: record.serial,
            pending: pending(&db, r),
            runtimes: Default::default(),
            readers: readers(&db, r),
        };
        let mut findings = BTreeMap::new();
        if kind == Target::Candidate {
            let c = &db.candidates[id];
            for row in findings::list(&db, c)? {
                let mut remedies = BTreeSet::new();
                for scope in &c.scopes {
                    for (path, key) in scope.paths.iter().zip(&scope.remedies) {
                        if path == row.path {
                            remedies.insert((scope.worker.clone(), key.clone()));
                        }
                    }
                }
                findings.insert(row.position, (row.path.to_string(), remedies));
            }
        }
        (p.settings(), record, requirements, findings, binding)
    };
    let inventory = discovery::scan(&source.repo, &r.head, stop)?;
    let original = discovery::scan(&source.repo, &r.base, stop)?;
    let paths: Vec<_> = source
        .snapshot
        .files
        .iter()
        .flat_map(|f| std::iter::once(&f.path).chain(&f.renamed_from))
        .map(String::as_str)
        .collect();
    let mut inspection =
        audit::inspect_with_original(&profile, r, &record, &source.snapshot, Some(&original));
    // A missing member requires an explicit policy edit. A revision-level
    // approval cannot restore the path or protect its replacement.
    inspection.required.retain(|d| match &d.issue {
        Issue::Protection(name) => profile.protections[name]
            .paths
            .iter()
            .all(|p| inventory.has_file(p)),
        _ => true,
    });
    let checks = profile.checks.clone();
    let mut unavailable = BTreeMap::new();
    let mut conditional = BTreeSet::new();
    let safe = audit::guard(&source.snapshot);
    for (key, s) in &checks {
        let check = &s.check;
        if matches!(check.kind, Kind::Blood | Kind::NativeBuild)
            && !paths.iter().any(|p| check.applies(p))
        {
            conditional.insert(key.clone());
            profile.checks.remove(key);
            continue;
        }
        if kind == Target::Worker && check.stage == Stage::Publication {
            continue;
        }
        let runtime = if inventory.runnable(key) != Some(check) {
            Err("Review changed setup or command before running.".into())
        } else {
            safe.clone()
                .and_then(|_| run::runtime(check, &source.repo, &r.head, stop))
        };
        match runtime {
            Ok(value) => {
                binding.runtimes.insert(key.clone(), value);
            }
            Err(reason) => {
                unavailable.insert(key.clone(), reason);
            }
        }
    }
    let chosen = profile
        .checks
        .values()
        .filter(|s| kind == Target::Candidate || s.check.stage == Stage::Baseline)
        .map(|s| s.check.clone())
        .collect::<Vec<_>>();
    for gap in original.gaps(&inventory, &paths, &chosen) {
        inspection
            .required
            .push(profile.decision(r, Issue::Gap(gap), &r.patch));
    }
    let gate = |stage| {
        record.gate(
            &profile,
            r,
            stage,
            &inventory,
            &binding.runtimes,
            &inspection.required,
        )
    };
    let reasons = gate(Stage::Baseline);
    let publication = gate(Stage::Publication);
    #[cfg(test)]
    super::verification_targets::AFTER_PROBES.with(|slot| {
        if let Some(f) = slot.take() {
            f()
        }
    });
    if stop.load(Ordering::Acquire) {
        return Err("Inspection stopped.".into());
    }
    {
        let db = core.db.lock().map_err(err)?;
        source.validate_owned(&db, owner)?;
        binding.validate(&db)?;
    }
    Ok(View {
        source,
        inventory,
        original,
        checks,
        protections: profile.protections,
        record,
        inspection,
        findings,
        reasons,
        publication,
        requirements,
        unavailable,
        conditional,
        binding,
    })
}

impl View {
    pub(crate) fn original_check(&self, key: &str) -> Result<(super::Check, Vec<String>)> {
        let selected = self.checks.get(key).ok_or(CHANGED)?;
        if self.inventory.runnable(key) != Some(&selected.check) {
            return Err("Review setup on this revision before comparing.".into());
        }
        selected.comparison(&self.original).ok_or_else(||"The original runner, dependencies or configuration differ, or the check is blocked. Review the original manually.".into())
    }

    pub fn pending(&self) -> &[String] {
        &self.binding.pending
    }
    pub fn current(&self, key: &str) -> bool {
        self.record.current.get(key).is_some_and(|(rev, row)| {
            rev == &self.source.revision
                && self.binding.runtimes.get(key).is_some_and(|rt| {
                    self.checks
                        .get(key)
                        .is_some_and(|s| s.proof(rt) == row.proof)
                })
        })
    }
    /// A manual desktop result can be read without requiring a native tool
    /// probe on a host-only patch. It never supplies current runtime proof.
    pub(crate) fn manual_result(&self, key: &str) -> bool {
        self.conditional.contains(key)
            && self.record.current.get(key).is_some_and(|(rev, row)| {
                rev == &self.source.revision
                    && self.checks.get(key).is_some_and(|selected| {
                        self.inventory.runnable(key) == Some(&selected.check)
                            && row.proof == selected.proof(&row.proof.runtime)
                    })
            })
    }
    pub(crate) fn validate(&self, db: &Db, stop: &AtomicBool) -> Result<()> {
        if stop.load(Ordering::Acquire) {
            return Err("Stopped.".into());
        }
        self.source.validate(db)?;
        self.binding.validate(db)
    }
    fn refresh(&self, core: &Core, stop: &AtomicBool) -> Result<Self> {
        let r = &self.binding.request.revision;
        let fresh = inspect(core, r.kind, &r.target, stop)?;
        if fresh.binding != self.binding {
            return Err(CHANGED.into());
        }
        fresh.recheck_source(core, stop, None)?;
        Ok(fresh)
    }
    // Inventory and executable inspection can be slow. Compare the full live
    // checkout again before consuming a decision, outside the checkout lock.
    fn recheck_source(&self, core: &Core, stop: &AtomicBool, owner: Option<&str>) -> Result<()> {
        let r = &self.source.revision;
        let latest = Source::inspect_owned(core, r.kind, &r.target, stop, owner)?;
        if latest.request(Vec::new(), false, false) != self.binding.request {
            return Err(CHANGED.into());
        }
        Ok(())
    }
    fn ready(&self) -> Result<()> {
        if !self.pending().is_empty() {
            return Err(PENDING.into());
        }
        self.requirements.clone()?;
        let reasons = if self.source.revision.kind == Target::Worker {
            &self.reasons
        } else {
            &self.publication
        };
        if !reasons.is_empty() {
            return Err("Complete the required checks and decisions first.".into());
        }
        Ok(())
    }
    fn automatic_keys(&self) -> Vec<String> {
        let r = &self.source.revision;
        self.checks
            .iter()
            .filter(|(key, s)| {
                s.check.stage == Stage::Baseline
                    && s.check.preparation == Preparation::None
                    && !self.conditional.contains(*key)
                    && !self.unavailable.contains_key(*key)
                    && !self
                        .record
                        .current
                        .get(*key)
                        .is_some_and(|(rev, row)| rev == r && row.proof.generation == s.generation)
                    && self.record.corrections.get(*key) != Some(r)
                    && !self.record.failures.iter().any(|f| {
                        f.revision == *r && f.retry.is_none() && f.first.proof.key == **key
                    })
            })
            .map(|(key, _)| key.clone())
            .collect()
    }
    fn enqueue(
        &self,
        core: &Host,
        keys: Vec<String>,
        manual: bool,
        original: bool,
        permissions: Permissions,
        stop: &AtomicBool,
    ) -> Result<String> {
        let mut req = self.source.request(keys, manual, original);
        if original {
            for key in &req.keys {
                let (check, paths) = self.original_check(key)?;
                if !paths.is_empty() {
                    req.comparisons.insert(key.clone(), (check.setup, paths));
                }
            }
        }
        let id = core.change(|db| {
            self.validate(db, stop)?;
            let r = &self.source.revision;
            let record = db
                .verification
                .get_mut(&r.project)
                .ok_or(CHANGED)?
                .records
                .entry(r.target.clone())
                .or_default();
            if r.kind == Target::Worker {
                record.observed_head.clone_from(&r.head);
            }
            // A cancelled pending request must not restore an old confirmation.
            if manual {
                record.serial = record.serial.checked_add(1).ok_or(CHANGED)?;
            }
            queue::insert(db, req, permissions)
        })?;
        core.pump()?;
        Ok(id)
    }
}
pub fn request(
    core: &Host,
    shown: &View,
    keys: Vec<String>,
    original: bool,
    permissions: Permissions,
    stop: &AtomicBool,
) -> Result<String> {
    let view = shown.refresh(core, stop)?;
    for key in &keys {
        let check = &view.checks.get(key).ok_or(CHANGED)?.check;
        if original && shown.original_check(key)? != view.original_check(key)? {
            return Err(CHANGED.into());
        }
        if view.inventory.runnable(key) != Some(check) {
            return Err("Review setup on the selected revision first.".into());
        }
    }
    audit::guard(&view.source.snapshot)?;
    view.enqueue(core, keys, true, original, permissions, stop)
}
pub fn check_again(
    core: &Host,
    kind: Target,
    id: &str,
    stop: &AtomicBool,
) -> Result<Option<String>> {
    let view = inspect(core, kind, id, stop)?;
    dispatch_view(core, &view, stop)
}
fn dispatch_view(core: &Host, view: &View, stop: &AtomicBool) -> Result<Option<String>> {
    let keys = view.automatic_keys();
    if keys.is_empty() {
        return Ok(None);
    }
    view.enqueue(core, keys, false, false, Permissions::default(), stop)
        .map(Some)
}

/// Capture completion authority inside the same transaction. Saving new
/// settings after a worker or combination finishes cannot trigger work.
pub(crate) struct Trigger {
    kind: Target,
    id: String,
    stamp: queue::Stamp,
    evidence: Option<Evidence>,
}
impl Trigger {
    pub(crate) fn worker(db: &Db, id: &str) -> Option<Self> {
        let evidence = db.job(id).ok()?.evidence.as_ref()?.clone();
        if !evidence.problem.is_empty() || evidence.snapshot.is_empty() {
            return None;
        }
        Some(Self {
            kind: Target::Worker,
            id: id.into(),
            stamp: queue::Stamp::read(db, Target::Worker, id).ok()?,
            evidence: Some(evidence),
        })
    }
    pub(crate) fn candidate(db: &Db, id: &str) -> Option<Self> {
        Some(Self {
            kind: Target::Candidate,
            id: id.into(),
            stamp: queue::Stamp::read(db, Target::Candidate, id).ok()?,
            evidence: None,
        })
    }
    pub(crate) fn dispatch(&self, core: &Host, stop: &AtomicBool) {
        if self.evidence.as_ref().is_none_or(|e| e.committed) {
            let _ = self.run(core, stop);
        }
    }
    fn run(&self, core: &Host, stop: &AtomicBool) -> Result<()> {
        let view = inspect(core, self.kind, &self.id, stop)?;
        let r = &view.source.revision;
        self.stamp.validate(&*core.db.lock().map_err(err)?, r)?;
        if let Some(e) = &self.evidence {
            if e.committed && e.head != r.head {
                return Err(CHANGED.into());
            }
            if !e.committed {
                core.change(|db| {
                    view.validate(db, stop)?;
                    db.verification
                        .get_mut(&r.project)
                        .ok_or(CHANGED)?
                        .records
                        .entry(self.id.clone())
                        .or_default()
                        .observed_head
                        .clone_from(&r.head);
                    Ok(())
                })?;
            }
            if e.snapshot != r.patch
                && (e.pending_digest.is_empty() || e.pending_digest != view.source.snapshot.content)
            {
                return Err(CHANGED.into());
            }
        }
        dispatch_view(core, &view, stop).map(drop)
    }
}
pub fn on_return(core: &Host, stop: &AtomicBool) -> Result<()> {
    let pending = {
        let db = core.db.lock().map_err(err)?;
        db.jobs
            .iter()
            .filter_map(|j| {
                let e = j.evidence.as_ref()?;
                if e.committed || e.head.is_empty() {
                    return None;
                }
                let profile = db.verification.get(&j.project)?;
                let seen = profile
                    .records
                    .get(&j.id)
                    .map(|rec| rec.observed_head.clone())
                    .unwrap_or_default();
                Some((Trigger::worker(&db, &j.id)?, e.head.clone(), seen))
            })
            .collect::<Vec<_>>()
    };
    for (trigger, head, seen) in pending {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let Ok(wt) = core.wt(&trigger.id) else {
            continue;
        };
        if crate::git::Git::new(&wt, stop)
            .text(&["rev-parse", "--verify", "HEAD^{commit}"])
            .is_ok_and(|h| h != head && h != seen)
        {
            let _ = trigger.run(core, stop);
        }
    }
    Ok(())
}
pub fn accept(core: &Host, shown: &View, stop: &AtomicBool) -> Result<()> {
    if shown.binding.request.revision.kind != Target::Worker {
        return Err(CHANGED.into());
    }
    let fresh = shown.refresh(core, stop)?;
    fresh.ready()?;
    {
        // A blocking wait would let the just-observed worktree go stale.
        let _guard = core
            .git
            .try_lock()
            .map_err(|_| "Checkout busy. Inspect and accept again.")?;
        core.change(|db| {
            fresh.validate(db, stop)?;
            let mut next = evidence(&fresh.source);
            next.reviewed_by = worker_requirements(db, &fresh.source)?;
            let label = if next.reviewed_by.is_empty() {
                "Accepted · Project checks passed"
            } else {
                "Verified · Project checks and independent review passed"
            };
            let j = db.update(&fresh.source.revision.target, "Accepted", label)?;
            j.accepted_revision = Some(next.head.clone());
            j.evidence = Some(next);
            Ok(())
        })?;
    }
    core.pump()
}

/// A single finding can be paired only with changes involving that file.
/// Selecting another remedy, group, gap or discrepancy is a separate action.
#[derive(Clone)]
pub enum Change {
    Review {
        fix: Option<findings::Decision>,
        issues: Vec<Decision>,
    },
    Undo(Decision),
    CorrectSetup(String),
}
#[derive(Default, Clone, PartialEq, Eq)]
pub struct Presentation {
    pub paths: BTreeSet<String>,
    pub remedies: BTreeSet<(String, String)>,
    pub checks: BTreeSet<String>,
}
impl View {
    pub fn presentation(&self, change: &Change) -> Result<Presentation> {
        let mut seen = Presentation::default();
        let Change::Review { fix, issues } = change else {
            return Ok(seen);
        };
        if fix.is_none() && issues.len() != 1 {
            return Err(CHANGED.into());
        }
        let mut joint = None;
        if let Some(d) = fix {
            let (path, remedies) = self.findings.get(&d.position).ok_or(CHANGED)?;
            seen.paths.insert(path.clone());
            seen.remedies = remedies.clone();
            if matches!(d.action, findings::Action::Confirm { .. }) {
                joint = Some(path)
            } else if !issues.is_empty() {
                return Err(CHANGED.into());
            }
        }
        let mut protection = false;
        let mut test = false;
        for decision in issues {
            if !self.inspection.required.contains(decision)
                || self.record.decisions.contains(decision)
            {
                return Err(CHANGED.into());
            }
            match &decision.issue {
                Issue::Gap(_) if fix.is_some() => return Err(CHANGED.into()),
                Issue::Gap(_) => {
                    seen.paths
                        .extend(self.source.snapshot.files.iter().map(|f| f.path.clone()));
                }
                Issue::Protection(name) => {
                    if protection {
                        return Err(CHANGED.into());
                    }
                    protection = true;
                    let group = self.protections.get(name).ok_or(CHANGED)?;
                    let affected = |f: &&crate::review::diff::File| {
                        group.paths.contains(&f.path)
                            || f.renamed_from
                                .as_ref()
                                .is_some_and(|p| group.paths.contains(p))
                    };
                    let members = self
                        .source
                        .snapshot
                        .files
                        .iter()
                        .filter(affected)
                        .map(|f| f.path.clone())
                        .collect::<BTreeSet<_>>();
                    if joint.is_some_and(|path| !members.contains(path)) {
                        return Err(CHANGED.into());
                    }
                    seen.paths.extend(members);
                }
                Issue::TestChange(key) => {
                    if test
                        || joint.is_some_and(|path| {
                            !self
                                .inspection
                                .changed_tests
                                .get(path)
                                .is_some_and(|changes| changes.contains(key))
                        })
                    {
                        return Err(CHANGED.into());
                    }
                    test = true;
                    seen.paths
                        .extend(self.source.snapshot.files.iter().map(|f| f.path.clone()));
                }
            }
        }
        seen.checks.extend(
            self.record
                .current
                .iter()
                .filter(|(_, (rev, _))| rev == &self.source.revision)
                .map(|(k, _)| k.clone()),
        );
        Ok(seen)
    }
}

pub fn decide(
    core: &Core,
    shown: &View,
    change: &Change,
    presented: &Presentation,
    stop: &AtomicBool,
) -> Result<u64> {
    if &shown.presentation(change)? != presented {
        return Err("Inspect every affected path, remedy and executed check.".into());
    }
    let view = shown.refresh(core, stop)?;
    if &view.presentation(change)? != presented {
        return Err(CHANGED.into());
    }
    if !view.pending().is_empty() {
        return Err(PENDING.into());
    }
    let r = &view.source.revision;
    core.change(|db| {
        view.validate(db, stop)?;
        let record = db
            .verification
            .get_mut(&r.project)
            .ok_or(CHANGED)?
            .records
            .entry(r.target.clone())
            .or_default();
        match change {
            Change::CorrectSetup(key) => {
                if !record.correct_setup(r, key) {
                    return Err(CHANGED.into());
                }
            }
            Change::Undo(d) => {
                if &d.revision != r || !record.undo(d) {
                    return Err(CHANGED.into());
                }
            }
            Change::Review { issues, fix } => {
                for issue in issues {
                    if !record.acknowledge(issue.clone()) {
                        return Err(CHANGED.into());
                    }
                }
                if let Some(fix) = fix {
                    let c = db.candidates.get(&r.target).ok_or(CHANGED)?;
                    if c.decisions.get(&fix.position) == Some(fix)
                        || (fix.action == findings::Action::Reopen
                            && !c.decisions.contains_key(&fix.position))
                    {
                        return Err(CHANGED.into());
                    }
                    findings::decide_inspected(db, &r.target, c.revision, fix.clone())?;
                }
            }
        }
        Ok(db.revision)
    })
}

pub(crate) fn publication(
    core: &Core,
    c: &Candidate,
    owner: Option<&str>,
    stop: &AtomicBool,
) -> Result<(crate::review::diff::Snapshot, Option<Binding>)> {
    let enabled = {
        let db = core.db.lock().map_err(err)?;
        findings::requirements(&db, c)?;
        db.verification.contains_key(&c.project)
    };
    if !enabled {
        return Ok((crate::integration::checks::inspect(core, c, stop)?, None));
    }
    let view = inspect_owned(core, Target::Candidate, &c.id, stop, owner)?;
    view.ready()?;
    view.recheck_source(core, stop, owner)?;
    Ok((view.source.snapshot, Some(view.binding)))
}
pub(crate) fn validate_publication(
    db: &Db,
    c: &Candidate,
    binding: Option<&Binding>,
    owner: Option<&str>,
) -> Result<()> {
    if db.integrating.get(&c.id).map(String::as_str) != owner {
        return Err(CHANGED.into());
    }
    if let Some(b) = binding {
        if b.request.revision.target != c.id {
            return Err(CHANGED.into());
        }
        b.request.validate_publication(db, owner)?;
        b.validate(db)?;
        findings::requirements(db, c)
    } else {
        findings::gate(db, c)
    }
}
