//! A proposal binds the inventory and the affected open targets. Saving never
//! schedules work or rewrites accepted jobs, legacy suite choices or receipts.
use super::*;
use crate::{completion::Suite, git, integration::Phase, verification::state::Profile};
use std::path::PathBuf;

#[derive(PartialEq, Eq)]
struct Authority {
    project: String,
    root: PathBuf,
    common: PathBuf,
    completion: u64,
    policy: Option<u64>,
    suite: Suite,
    affected: BTreeMap<String, u64>,
}
impl Authority {
    fn read(db: &Db, id: &str) -> Result<Self> {
        let p = db.project(id)?;
        if db.closing || p.direct {
            return Err("Choose a Git project.".into());
        }
        let mut affected = BTreeMap::new();
        for j in db.jobs.iter().filter(|j| {
            j.project == id
                && !j.removed
                && !j.planner
                && j.review.is_none()
                && j.accepted_revision.is_none()
                && j.state != "Accepted"
        }) {
            affected.insert(j.id.clone(), j.event);
        }
        for c in db
            .candidates
            .values()
            .filter(|c| c.project == id && c.phase != Phase::Removed)
        {
            affected.insert(c.id.clone(), c.revision);
        }
        Ok(Self {
            project: id.into(),
            root: p.root.clone(),
            common: p.common.clone(),
            completion: p.completion_policy_revision,
            policy: db.verification.get(id).map(|p| p.policy),
            suite: p.suite,
            affected,
        })
    }
    fn available(&self, db: &Db) -> Result<()> {
        let id = &self.project;
        if db.verifying.contains_key(id)
            || db.batches.iter().any(|b| b.request.revision.project == *id)
            || db
                .integrating
                .keys()
                .any(|k| db.candidates.get(k).is_some_and(|c| c.project == *id))
            || db
                .jobs
                .iter()
                .any(|j| j.project == *id && j.state == "Testing")
        {
            return Err(
                "Finish or cancel pending checks and integration work for this project first."
                    .into(),
            );
        }
        if self.policy.is_none() {
            for key in self.affected.keys() {
                if let Some(c) = db.candidates.get(key) {
                    if c.check
                        .as_ref()
                        .is_some_and(|r| !r.complete || r.exit != Some(0) || r.count == 0)
                    {
                        return Err(format!("Resolve the previous combined test result for {key} before replacing the suite."));
                    }
                } else if db
                    .job(key)?
                    .evidence
                    .as_ref()
                    .is_some_and(|e| e.suite != Suite::Off && e.exit != Some(0))
                {
                    return Err(format!(
                        "Resolve the previous test result for {key} before replacing the suite."
                    ));
                }
            }
        }
        Ok(())
    }
}
pub struct Settings {
    pub inventory: Inventory,
    pub profile: Option<Profile>,
    authority: Authority,
    source: Option<queue::Request>,
}
impl Settings {
    pub fn suite(&self) -> Suite {
        self.authority.suite
    }
    pub fn affected(&self) -> impl Iterator<Item = &str> {
        self.authority.affected.keys().map(String::as_str)
    }
    pub fn scan(
        core: &Core,
        project: &str,
        target: Option<(Target, &str)>,
        stop: &AtomicBool,
    ) -> Result<Self> {
        let (authority, profile) = {
            let db = core.db.lock().map_err(err)?;
            (
                Authority::read(&db, project)?,
                db.verification.get(project).map(Profile::settings),
            )
        };
        let (inventory, source) = if let Some((kind, id)) = target {
            let s = Source::inspect(core, kind, id, stop)?;
            if s.revision.project != project {
                return Err(CHANGED.into());
            }
            (
                discovery::scan(&s.repo, &s.revision.head, stop)?,
                Some(s.request(vec![], false, false)),
            )
        } else {
            if git::identity(&authority.root)? != (authority.root.clone(), authority.common.clone())
            {
                return Err(CHANGED.into());
            }
            (discovery::scan(&authority.root, "HEAD", stop)?, None)
        };
        Ok(Self {
            authority,
            profile,
            inventory,
            source,
        })
    }
    pub fn save(
        &self,
        core: &Core,
        keys: &[&str],
        protections: BTreeMap<String, Protection>,
        confirmed_groups: &BTreeSet<String>,
        stop: &AtomicBool,
    ) -> Result<()> {
        let id = &self.authority.project;
        let target = self
            .source
            .as_ref()
            .map(|r| (r.revision.kind, r.revision.target.as_str()));
        let now = Self::scan(core, id, target, stop)?;
        if self.authority != now.authority
            || self.source != now.source
            || self.inventory.head != now.inventory.head
            || self.inventory.checks != now.inventory.checks
        {
            return Err(CHANGED.into());
        }
        let replaced: BTreeSet<_> = now
            .profile
            .iter()
            .flat_map(|p| &p.protections)
            .filter(|(k, v)| protections.get(*k) != Some(*v))
            .map(|(k, _)| k.clone())
            .collect();
        if replaced != *confirmed_groups {
            return Err("Confirm each changed or retired protection separately.".into());
        }
        core.change(|db| {
            if stop.load(Ordering::Acquire) || self.authority != Authority::read(db, id)? {
                return Err(CHANGED.into());
            }
            self.authority.available(db)?;
            let p = db.verification.entry(id.clone()).or_default();
            p.apply(&now.inventory, keys, protections)?;
            if self.authority.policy == Some(p.policy) {
                return Err("No changes to save.".into());
            }
            Ok(())
        })
    }
}
