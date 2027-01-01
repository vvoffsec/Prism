//! A draft belongs to the inspected View. Only Send can queue work.
use super::*;
use crate::{
    integration::Sharing,
    review::panel,
    routing::{self, LocalWorkers},
    state::Route,
    verification::state::Outcome,
};

#[derive(Clone, PartialEq)]
pub(crate) struct Contributor {
    pub id: String,
    pub route: Route,
    session: Option<String>,
    pub files: BTreeSet<usize>,
}

#[derive(Clone, PartialEq)]
pub(crate) struct Followup {
    pub key: String,
    pub workers: Vec<Contributor>,
    revision: Revision,
    result: super::super::state::ResultRow,
    excerpt: Option<String>,
    serial: u64,
    policy: u64,
    sharing: Sharing,
}

impl View {
    pub(crate) fn failure(&self, key: &str) -> Option<&Outcome> {
        let (_, row) = self.record.current.get(key)?;
        (row.failed() && (self.current(key) || self.manual_result(key))).then_some(&row.outcome)
    }
}

impl Followup {
    pub(crate) fn matches(&self, view: &View, index: usize) -> bool {
        self.revision == view.source.revision
            && view.checks.keys().nth(index) == Some(&self.key)
            && view.failure(&self.key).is_some()
            && view.record.current[&self.key].1 == self.result
            && view.record.diagnostics.get(&self.key) == self.excerpt.as_ref()
    }

    // Only an unsent draft can follow an unrelated history update. Its
    // preview is discarded and must be confirmed against the new binding.
    pub(crate) fn refresh_draft(&mut self, fresh: &Self) -> bool {
        self.serial = fresh.serial;
        self == fresh
    }

    pub(crate) fn bind(view: &View, db: &Db, key: &str) -> Result<Self> {
        let r = &view.source.revision;
        let record = db
            .verification
            .get(&r.project)
            .and_then(|p| p.records.get(&r.target))
            .ok_or(CHANGED)?;
        if view.failure(key).is_none()
            || record.current.get(key) != view.record.current.get(key)
            || record.diagnostics.get(key) != view.record.diagnostics.get(key)
        {
            return Err(CHANGED.into());
        }
        let mut workers = Vec::new();
        let mut add = |id: &str, files| -> Result<()> {
            let j = db.job(id)?;
            if j.project != r.project || !r.contributors.contains(id) {
                return Err(CHANGED.into());
            }
            workers.push(Contributor {
                id: id.into(),
                route: j.route.clone(),
                session: j.session.clone(),
                files,
            });
            Ok(())
        };
        let files = &view.source.snapshot.files;
        let sharing = match r.kind {
            Target::Worker => {
                add(&r.target, (0..files.len()).collect())?;
                db.job(&r.target)?.sharing
            }
            Target::Candidate => {
                let c = db.candidates.get(&r.target).ok_or(CHANGED)?;
                let checkout = c.checkout.as_ref().ok_or(CHANGED)?;
                if checkout.snapshot != r.patch || c.frozen.len() != r.contributors.len() {
                    return Err(CHANGED.into());
                }
                // Match actual changes, never approved scope or the failing test name.
                for input in &c.frozen {
                    let mut own = BTreeSet::new();
                    for (i, file) in files.iter().enumerate() {
                        let contribution = checkout.files.get(&file.path).ok_or(CHANGED)?;
                        if contribution.workers.contains(&input.worker) {
                            own.insert(i);
                        }
                    }
                    add(&input.worker, own)?;
                }
                c.sharing
            }
        };
        Ok(Self {
            key: key.into(),
            workers,
            revision: r.clone(),
            result: view.record.current[key].1.clone(),
            excerpt: view.record.diagnostics.get(key).cloned(),
            serial: record.serial,
            policy: db.project(&r.project)?.routing.revision,
            sharing,
        })
    }

    pub(crate) fn allowed(&self, db: &Db, index: usize, text: &str) -> Result<()> {
        let worker = self.workers.get(index).ok_or(CHANGED)?;
        let j = db.job(&worker.id)?;
        let p = db.project(&j.project)?;
        if j.session.as_deref().is_none_or(str::is_empty)
            || j.followup.is_some()
            || j.state != "Review"
        {
            return Err("This worker cannot receive a reply.".into());
        }
        let route = &j.route;
        if j.decision.as_ref().is_some_and(|d| {
            d.route != *route || d.target_cli != route.cli() || d.blocked.is_some()
        }) {
            return Err("The original model no longer matches the approved route.".into());
        }
        if routing::rule_request(text) {
            return Err("Use Model rules to change routing.".into());
        }
        let mut local =
            self.sharing.restrict(text) != Sharing::NeedsApproval || routing::local_only(text);
        let mut restricted = panel::restricted(db, p, j, text);
        if self.revision.kind == Target::Candidate {
            let c = db.candidates.get(&self.revision.target).ok_or(CHANGED)?;
            for id in [&c.original, &c.lead]
                .into_iter()
                .chain(&self.revision.contributors)
            {
                let source = db.job(id)?;
                local |= panel::local_only(db, source);
                restricted |= panel::restricted(db, p, source, "");
            }
        } else {
            local |= panel::local_only(db, j);
        }
        if route.local {
            if p.routing.current.local_workers == LocalWorkers::Off
                || !db.profiles.iter().any(|profile| profile.route == *route)
                || (restricted && !route.approved_non_claude)
                || (j.decision.as_ref().is_none_or(|d| d.source != "manual")
                    && (p.routing.current.local_workers != LocalWorkers::Rules
                        || !db.qualified(route)))
            {
                return Err("Check the original local model and its permissions.".into());
            }
        } else if local {
            return Err("Sharing rules prevent sending this follow-up to a hosted model.".into());
        }
        if route.cli() == "claude" && (!db.claude_enabled || restricted) {
            return Err("Claude Code is unavailable for this reply.".into());
        }
        crate::artifacts::ownership::paths(text)?;
        Ok(())
    }

    pub(crate) fn send(
        &self,
        core: &Host,
        shown: &View,
        index: usize,
        text: String,
        stop: &AtomicBool,
    ) -> Result<()> {
        let fresh = shown.refresh(core, stop)?;
        let id = &self.workers.get(index).ok_or(CHANGED)?.id;
        {
            let _guard = core
                .git
                .try_lock()
                .map_err(|_| "Checkout busy. Preview again.")?;
            if core.active.lock().map_err(err)?.contains_key(id) {
                return Err("Still finishing the previous turn. Try again.".into());
            }
            core.change(|db| {
                fresh.validate(db, stop)?;
                if self != &Self::bind(shown, db, &self.key)? {
                    return Err(CHANGED.into());
                }
                self.allowed(db, index, &text)?;
                db.reply(id, text)
            })?;
        }
        core.pump()
    }
}
