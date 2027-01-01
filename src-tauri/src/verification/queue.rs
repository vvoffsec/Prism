//! One durable intent per batch. Only live reservations consume capacity.
//! Permissions and diagnostics never survive a process restart.
mod source;
use super::{
    run,
    state::{Outcome, Proof, ResultRow, Revision, Run, Status, Target},
    storage::{self, Receipt},
    Preparation, Stage,
};
use crate::{
    chat,
    core::Host,
    err,
    state::{self, Db},
    Result,
};
use serde::{Deserialize, Serialize};
pub use source::Source;
pub(super) use source::Stamp;
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

#[derive(Clone, Debug, Default)]
pub struct Permissions {
    pub prepare: bool,
    pub publication: bool,
    pub low_space: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub revision: Revision,
    stamp: Stamp,
    pub keys: Vec<String>,
    pub manual: bool,
    pub original: bool,
    // Only setup deltas for an explicitly reviewed original. Never applied
    // to the standing profile, automatic checks or current results.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) comparisons: std::collections::BTreeMap<String, (String, Vec<String>)>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Queued,
    Running,
    Paused,
    LowSpace,
    Stale,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Batch {
    pub id: String,
    pub request: Request,
    pub state: State,
    pub next: usize,
    pub attempt: Option<(Receipt, Proof)>,
    #[serde(skip)]
    permissions: Permissions,
    started: u64,
    grouped: bool,
}

impl Request {
    pub(crate) fn selected(&self, db: &Db, key: &str) -> Result<super::state::Selected> {
        let mut selected = db
            .verification
            .get(&self.revision.project)
            .and_then(|profile| profile.checks.get(key))
            .ok_or("Check removed.")?
            .clone();
        if let Some((setup, _)) = self.comparisons.get(key) {
            if !self.original || !self.manual {
                return Err("Confirm the original comparison first.".into());
            }
            selected.check.setup.clone_from(setup);
        }
        Ok(selected)
    }

    pub(super) fn validate_publication(&self, db: &Db, owner: Option<&str>) -> Result<()> {
        if self.stamp != Stamp::read_owned(db, Target::Candidate, &self.revision.target, owner)? {
            return Err("Publication source changed.".into());
        }
        Ok(())
    }
    fn validate(&self, db: &Db, next: usize, permissions: &Permissions) -> Result<()> {
        self.stamp.validate(db, &self.revision)?;
        if next >= self.keys.len()
            || self.keys.iter().collect::<BTreeSet<_>>().len() != self.keys.len()
            || (!self.manual
                && (self.original
                    || permissions.low_space
                    || permissions.prepare
                    || permissions.publication))
        {
            return Err("Choose distinct checks and confirm one-time permissions.".into());
        }
        let profile = &db.verification[&self.revision.project];
        // A recovered batch retains the completed prefix for history. The
        // resume preview grants permissions only for its unfinished steps.
        for key in &self.keys[next..] {
            let selected = profile.checks.get(key).ok_or("Check removed.")?;
            if selected.check.stage == Stage::Publication && !permissions.publication
                || selected.check.preparation == Preparation::NpmOffline && !permissions.prepare
            {
                return Err("Confirm these checks and offline preparation first.".into());
            }
        }
        Ok(())
    }
    fn inspect(&self, core: &Host, stop: &AtomicBool) -> Result<Source> {
        let s = Source::inspect(core, self.revision.kind, &self.revision.target, stop)?;
        if s.revision != self.revision || s.stamp != self.stamp {
            return Err("Verification source changed.".into());
        }
        Ok(s)
    }
}
impl Batch {
    fn space(&self, bytes: Option<u64>) -> bool {
        storage::allowed(bytes, self.permissions.low_space)
    }
    fn pause(&mut self, state: State) {
        self.state = state;
        self.permissions = Permissions::default();
        self.grouped = false;
    }
}

pub(super) fn insert(
    db: &mut Db,
    mut request: Request,
    permissions: Permissions,
) -> Result<String> {
    request.validate(db, 0, &permissions)?;
    // A click cannot convert an in-flight automatic run into a manual retry.
    // Submit only the additional commands, retaining the original consent.
    for b in &db.batches {
        if b.state != State::Stale
            && b.request.revision == request.revision
            && b.request.original == request.original
            && b.request.stamp == request.stamp
        {
            let pending = b
                .request
                .keys
                .get(b.next..)
                .ok_or("Invalid verification position.")?;
            request.keys.retain(|key| !pending.contains(key));
            if request.keys.is_empty() {
                return Ok(b.id.clone());
            }
        }
    }
    let id = state::id();
    db.batches.push(Batch {
        id: id.clone(),
        request,
        state: State::Queued,
        next: 0,
        attempt: None,
        permissions,
        started: 0,
        grouped: false,
    });
    Ok(id)
}
pub fn enqueue(core: &Host, request: Request, permissions: Permissions) -> Result<String> {
    let id = core.change(|db| insert(db, request, permissions))?;
    core.pump()?;
    Ok(id)
}
fn index(db: &Db, id: &str) -> Result<usize> {
    db.batches
        .iter()
        .position(|b| b.id == id)
        .ok_or_else(|| "Verification is no longer pending.".into())
}
fn requeue(db: &mut Db, id: &str, permissions: Permissions) -> Result<()> {
    let i = index(db, id)?;
    let b = &db.batches[i];
    if !matches!(b.state, State::Paused | State::LowSpace) {
        return Err("Inspect this request again.".into());
    }
    let mut request = b.request.clone();
    request.manual = true;
    request.validate(db, b.next, &permissions)?;
    let b = &mut db.batches[i];
    b.request = request;
    b.state = State::Queued;
    b.permissions = permissions;
    Ok(())
}
pub fn resume(core: &Host, id: &str, permissions: Permissions) -> Result<()> {
    core.change(|db| requeue(db, id, permissions))?;
    core.pump()
}
pub fn cancel(core: &Host, id: &str) -> Result<()> {
    let guard = core.queue.lock().map_err(err)?;
    let db = core.db.lock().map_err(err)?;
    let active = running(&db, id).is_ok();
    drop(db);
    if active {
        return core.stop(id);
    }
    core.change(|db| {
        let i = index(db, id)?;
        if db.batches[i].state == State::Running {
            return Err("Check is finishing.".into());
        }
        db.batches.remove(i);
        Ok(())
    })?;
    drop(guard);
    core.pump()
}
pub fn pause_queued(db: &mut Db) {
    for b in &mut db.batches {
        if b.state == State::Queued {
            b.pause(State::Paused)
        }
    }
}

pub(crate) fn choose(db: &Db, agent: bool) -> Option<String> {
    if db.closing {
        return None;
    }
    db.batches
        .iter()
        .filter(|b| {
            b.state == State::Queued
                && (b.request.manual || !agent || !db.agent_turn)
                && db
                    .project(&b.request.revision.project)
                    .is_ok_and(|p| db.check_verification_slot(p).is_ok())
        })
        .min_by_key(|b| !b.request.manual)
        .map(|b| b.id.clone())
}
fn claim(db: &mut Db, id: &str) -> Result<()> {
    let i = index(db, id)?;
    let b = &db.batches[i];
    if b.state != State::Queued {
        return Err("Already admitted.".into());
    }
    b.request.validate(db, b.next, &b.permissions)?;
    let project = &b.request.revision.project;
    db.check_verification_slot(db.project(project)?)?;
    db.verifying.insert(project.clone(), id.into());
    if !b.request.manual {
        db.agent_turn = true
    }
    db.batches[i].state = State::Running;
    db.batches[i].started = state::now();
    Ok(())
}
fn running(db: &Db, id: &str) -> Result<usize> {
    let i = index(db, id)?;
    let b = &db.batches[i];
    if b.state != State::Running
        || db
            .verifying
            .get(&b.request.revision.project)
            .is_none_or(|owner| owner != id)
    {
        return Err("Verification reservation changed.".into());
    }
    Ok(i)
}
fn begin(db: &mut Db, id: &str, receipt: Receipt, proof: Proof) -> Result<()> {
    let i = running(db, id)?;
    let b = &mut db.batches[i];
    if b.attempt.is_some() || b.request.keys.get(b.next) != Some(&proof.key) {
        return Err("Step already started or changed.".into());
    }
    let rev = &b.request.revision;
    db.verification
        .get_mut(&rev.project)
        .ok_or("Profile removed.")?
        .records
        .entry(rev.target.clone())
        .or_default()
        .receipts
        .insert(receipt.id());
    b.attempt = Some((receipt, proof));
    Ok(())
}

fn record(db: &mut Db, id: &str, row: ResultRow) -> Result<()> {
    let i = index(db, id)?;
    let b = &mut db.batches[i];
    let r = &b.request;
    let rec = db
        .verification
        .get_mut(&r.revision.project)
        .ok_or("Profile removed.")?
        .records
        .entry(r.revision.target.clone())
        .or_default();
    let previous = if b.grouped {
        rec.history.pop_front()
    } else {
        None
    };
    rec.record(Run {
        revision: r.revision.clone(),
        original: r.original,
        manual: r.manual,
        at: b.started,
        results: vec![row],
    });
    if let Some(mut prev) = previous {
        let current = rec.history.front_mut().unwrap();
        prev.results.append(&mut current.results);
        current.results = prev.results;
    }
    b.grouped = true;
    b.attempt = None;
    b.next += 1;
    Ok(())
}

// An interrupted attempt never reuses its receipt, even if the old process
// left an empty directory. Resume starts at that step with a new reservation.
fn interrupt(db: &mut Db, id: &str) {
    let Ok(i) = index(db, id) else { return };
    if let Some((_, proof)) = db.batches[i].attempt.take() {
        let row = ResultRow {
            proof,
            outcome: Outcome {
                status: Status::Interrupted,
                ..Default::default()
            },
        };
        if record(db, id, row).is_ok() {
            db.batches[i].next -= 1;
        }
    }
    db.batches[i].pause(State::Paused);
}
pub fn recover(db: &mut Db) {
    pause_queued(db);
    for i in 0..db.batches.len() {
        if db.batches[i].state == State::Running {
            let id = db.batches[i].id.clone();
            interrupt(db, &id);
        }
    }
}

fn execute(core: &Host, id: &str, stop: &AtomicBool) -> Result<()> {
    execute_with_space(core, id, stop, &|| storage::free_space(&core.dir))
}

fn pause_for_space(core: &Host, id: &str) -> Result<()> {
    core.change(|db| {
        let i = running(db, id)?;
        let b = &mut db.batches[i];
        b.attempt = None;
        b.pause(State::LowSpace);
        db.verifying.remove(&b.request.revision.project);
        Ok(())
    })
}
fn execute_with_space(
    core: &Host,
    id: &str,
    stop: &AtomicBool,
    free_space: &dyn Fn() -> Option<u64>,
) -> Result<()> {
    loop {
        let db = core.db.lock().map_err(err)?;
        let b = db.batches[running(&db, id)?].clone();
        let req = &b.request;
        req.validate(&db, b.next, &b.permissions)?;
        let rev = &req.revision;
        let key = req.keys.get(b.next).ok_or("Missing verification step.")?;
        let selected = req.selected(&db, key)?;
        drop(db);
        if stop.load(Ordering::Acquire) {
            return Err("Stopped.".into());
        }
        let source = req.inspect(core, stop)?;
        if req.original {
            let original = super::discovery::scan(&source.repo, &rev.base, stop)?;
            let db = core.db.lock().map_err(err)?;
            let (check, paths) = db
                .verification
                .get(&rev.project)
                .and_then(|p| p.checks.get(key))
                .and_then(|s| s.comparison(&original))
                .ok_or("Original setup changed.")?;
            if selected.check != check
                || req
                    .comparisons
                    .get(key)
                    .map_or(&[][..], |(_, paths)| paths.as_slice())
                    != paths
            {
                return Err("Inspect the original setup again.".into());
            }
        }
        if !b.space(free_space()) {
            return pause_for_space(core, id);
        }
        let proof = selected.proof("");
        let receipt = Receipt::reserve(&core.dir)?;
        core.change(|db| {
            req.validate(db, b.next, &b.permissions)?;
            if stop.load(Ordering::Acquire) {
                return Err("Stopped.".into());
            }
            begin(db, id, receipt.clone(), proof)
        })?;
        let report = run::execute_checked(
            run::Request {
                repo: &source.repo,
                home: &core.dir,
                receipt: &receipt,
                check: &selected.check,
                revision: rev,
                snapshot: &source.snapshot,
                stop,
                original: req.original,
                prepare: b.permissions.prepare,
                low_space: b.permissions.low_space,
            },
            free_space,
            &|| {
                req.inspect(core, stop).is_ok()
                    && core.db.lock().is_ok_and(|db| {
                        running(&db, id).is_ok()
                            && req.validate(&db, b.next, &b.permissions).is_ok()
                    })
            },
        );
        if report.paused_for_space && !stop.load(Ordering::Acquire) {
            return pause_for_space(core, id);
        }
        // Passes were revalidated immediately before cleanup. Keep failures
        // on their original revision, but stop the batch on changed sources.
        let fresh = match report.outcome.status {
            Status::Passed => true,
            Status::Interrupted => false,
            _ => req.inspect(core, stop).is_ok(),
        };
        let mut row = ResultRow {
            proof: selected.proof(&report.runtime),
            outcome: report.outcome,
        };
        let done = core.change_retaining_failure(row.failed(), |db| {
            let i = running(db, id)?;
            let stale = !fresh || req.validate(db, b.next, &b.permissions).is_err();
            let stopped = stop.load(Ordering::Acquire) || row.outcome.status == Status::Interrupted;
            if (stopped || stale) && row.outcome.status == Status::Passed {
                row.outcome.status = Status::Interrupted;
            }
            let rec = db
                .verification
                .get_mut(&rev.project)
                .ok_or("Profile removed.")?
                .records
                .get_mut(&rev.target)
                .ok_or("Target removed.")?;
            if !report.retained {
                rec.receipts.remove(&receipt.id());
            }
            if !req.original {
                rec.diagnostics.remove(key);
                if let Some(text) = report.diagnostic {
                    rec.diagnostics.insert(key.clone(), text);
                }
            }
            record(db, id, row)?;
            let done = stopped || stale || db.batches[i].next == req.keys.len();
            if done {
                db.batches.remove(i);
                db.verifying.remove(&rev.project);
            }
            Ok(done)
        })?;
        if done {
            return Ok(());
        }
    }
}

fn abandon(db: &mut Db, id: &str, stopped: bool) {
    let Ok(i) = index(db, id) else { return };
    let project = db.batches[i].request.revision.project.clone();
    interrupt(db, id);
    db.verifying.remove(&project);
    if stopped {
        db.batches.remove(i);
    } else {
        db.batches[i].pause(State::Stale);
    }
}

// Called by Core::pump under the queue lock. Never run Git or launch a
// command here. All paths after admission release controls and repump.
pub(crate) fn launch(core: &Host, id: &str) -> Result<()> {
    let mut active = core.active.lock().map_err(err)?;
    if active.contains_key(id) {
        return Err("Operation is already active.".into());
    }
    let admitted = core.change(|db| {
        let i = index(db, id)?;
        let b = &db.batches[i];
        if b.state != State::Queued {
            return Err("Request is no longer queued.".into());
        }
        if b.request.validate(db, b.next, &b.permissions).is_err() {
            db.batches[i].pause(State::Stale);
            return Ok(false);
        }
        claim(db, id)?;
        Ok(true)
    })?;
    if !admitted {
        return Ok(());
    }
    let control = chat::controls().0;
    active.insert(id.into(), control.clone());
    drop(active);
    let host = core.clone();
    let token = id.to_string();
    let start = thread::Builder::new().spawn(move || {
        if let Err(e) = execute(&host, &token, &control.stop) {
            let stopped = control.stop.load(Ordering::Acquire);
            if let Err(save) = host.change(|db| {
                abandon(db, &token, stopped);
                Ok(())
            }) {
                abandon(&mut host.db.lock().unwrap(), &token, stopped);
                let _ = host.app.emit("fault", save);
            } else if !stopped {
                let _ = host.app.emit("fault", e);
            }
        }
        host.active.lock().unwrap().remove(&token);
        host.resume_queue();
    });
    if let Err(e) = start {
        core.active.lock().map_err(err)?.remove(id);
        abandon(&mut *core.db.lock().map_err(err)?, id, false);
        return Err(err(e));
    }
    Ok(())
}

#[cfg(test)]
mod verification_queue;
