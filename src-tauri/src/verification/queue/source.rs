//! Shared launch and decision inspection. Clone metadata under the Db lock,
//! do Git and content checks outside it, then compare again at the caller's save.
use super::{Request, Revision, Target};
use crate::{
    completion,
    core::Core,
    err,
    git::Git,
    integration::{capture, checks, Phase},
    review::diff::{self, Snapshot},
    state::Db,
    Result,
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::atomic::AtomicBool};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Stamp {
    pub(super) project: String,
    root: PathBuf,
    common: PathBuf,
    event: u64,
    policy: u64,
    completion: u64,
}
impl Stamp {
    pub(super) fn read(db: &Db, kind: Target, id: &str) -> Result<Self> {
        let (project, event) = match kind {
            Target::Worker => {
                let j = db.job(id)?;
                if j.state != "Review" || j.archived || j.removed || j.planner || j.review.is_some()
                {
                    return Err("Finish the worker before verifying its patch.".into());
                }
                (&j.project, j.event)
            }
            Target::Candidate => {
                let c = db.candidates.get(id).ok_or("Missing integration.")?;
                if c.id != id
                    || c.phase != Phase::Inspectable
                    || c.intent.is_some()
                    || c.checkout.is_none()
                    || db.integrating.contains_key(id)
                {
                    return Err("Inspect the combined checkout before verification.".into());
                }
                c.validate_sources(db)?;
                (&c.project, c.revision)
            }
        };
        let p = db.project(project)?;
        if p.direct || db.closing {
            return Err("Verification is unavailable.".into());
        }
        Ok(Self {
            project: p.id.clone(),
            root: p.root.clone(),
            common: p.common.clone(),
            event,
            policy: db
                .verification
                .get(project)
                .ok_or("Review suggested checks first.")?
                .policy,
            completion: p.completion_policy_revision,
        })
    }
    pub(super) fn validate(&self, db: &Db, rev: &Revision) -> Result<()> {
        if self.project != rev.project || *self != Self::read(db, rev.kind, &rev.target)? {
            return Err("Verification settings or source changed. Inspect again.".into());
        }
        Ok(())
    }
}

pub struct Source {
    pub revision: Revision,
    pub snapshot: Snapshot,
    pub repo: PathBuf,
    pub(super) stamp: Stamp,
}
impl Source {
    pub fn inspect(core: &Core, kind: Target, id: &str, stop: &AtomicBool) -> Result<Self> {
        let db = core.db.lock().map_err(err)?;
        let stamp = Stamp::read(&db, kind, id)?;
        let (repo, base, head, tree, contributors, snapshot) = match kind {
            Target::Worker => {
                let j = db.job(id)?.clone();
                drop(db);
                let repo = core.wt(id)?;
                let g = Git::new(&repo, stop);
                let head = g.text(&["rev-parse", "--verify", "HEAD^{commit}"])?;
                capture::clean_checkout(g, &stamp.root, &stamp.common, &j.base, id, &head)?;
                let tree = g.text(&["rev-parse", "--verify", "HEAD^{tree}"])?;
                let snapshot = diff::checked_git(g, &j.base)?;
                completion::check_patch(g, &j.base, &snapshot)?;
                if !j.fix_paths.is_empty()
                    && snapshot.files.iter().any(|f| {
                        !j.fix_paths.contains(&f.path)
                            || f.renamed_from
                                .as_ref()
                                .is_some_and(|old| !j.fix_paths.contains(old))
                    })
                {
                    return Err("Repair changed outside its approved paths.".into());
                }
                if g.text(&["rev-parse", "--verify", "HEAD"])? != head {
                    return Err("Worker commit changed.".into());
                }
                (repo, j.base, head, tree, [j.id].into(), snapshot)
            }
            Target::Candidate => {
                let c = db.candidates[id].clone();
                drop(db);
                let snapshot = checks::inspect(core, &c, stop)?;
                let checkout = c.checkout.ok_or("Missing checkout.")?;
                (
                    checkout.path,
                    c.base,
                    checkout.commit,
                    checkout.tree,
                    c.frozen.into_iter().map(|f| f.worker).collect(),
                    snapshot,
                )
            }
        };
        let revision = Revision {
            project: stamp.project.clone(),
            target: id.into(),
            kind,
            base,
            head,
            tree,
            patch: snapshot.id.clone(),
            contributors,
        };
        let source = Self {
            revision,
            snapshot,
            repo,
            stamp,
        };
        source.validate(&*core.db.lock().map_err(err)?)?;
        Ok(source)
    }
    pub fn validate(&self, db: &Db) -> Result<()> {
        self.stamp.validate(db, &self.revision)
    }
    pub fn request(&self, keys: Vec<String>, manual: bool, original: bool) -> Request {
        Request {
            revision: self.revision.clone(),
            stamp: self.stamp.clone(),
            keys,
            manual,
            original,
        }
    }
}
