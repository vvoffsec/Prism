//! Expiry applies only to recorded quarantine entries. Never discover candidates
//! by walking a folder or interpreting an output file name.
use super::*;

#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Policy {
    pub days: u16,
    // A fresh enrollment for each opt-in. Older moves cannot inherit it.
    pub automatic: Option<String>,
}
impl Policy {
    pub fn label(&self) -> String {
        match self.days {
            7 | 30 | 90 => format!("{} days", self.days),
            _ => "Forever".into(),
        }
    }
    pub(super) fn due(&self, moved: u64, at: u64) -> Option<u64> {
        if moved == 0 || moved < at || !matches!(self.days, 7 | 30 | 90) {
            return None;
        }
        moved.checked_add(u64::from(self.days) * 86400)
    }
    pub fn deadline(&self, r: &Report) -> Option<u64> {
        if r.cleanup.location != Location::Quarantined || r.cleanup.restored.is_some() {
            return None;
        }
        self.due(r.cleanup.moved?, r.at)
    }
    fn enrolled(&self, r: &Report) -> bool {
        self.automatic
            .as_ref()
            .is_some_and(|token| !token.is_empty() && r.cleanup.automatic.as_ref() == Some(token))
    }
}

#[derive(Default)]
pub(crate) struct Handles {
    pub files: Vec<File>,
    pub dirs: Vec<File>,
}
pub(crate) fn pin_directory(dir: &Path) -> Result<File> {
    if !ordinary(dir) {
        return Err("Quarantine folder changed.".into());
    }
    // GENERIC_READ | DELETE, no sharing of delete access, backup semantics,
    // open reparse point. Keep each directory pinned until its children close.
    let h = File::options()
        .read(true)
        .access_mode(0x80000000 | 0x10000)
        .share_mode(3)
        .custom_flags(0x02000000 | 0x00200000)
        .open(dir)
        .map_err(err)?;
    let m = h.metadata().map_err(err)?;
    if !m.is_dir() || m.file_attributes() & REPARSE_POINT != 0 || m.permissions().readonly() {
        return Err("Protected folder. Quarantine retained.".into());
    }
    if !prism_disposition::single_stream(&h).map_err(err)? {
        return Err("Folder has additional data streams. Quarantine retained.".into());
    }
    Ok(h)
}
impl Handles {
    pub(crate) fn remove(self) -> Result<()> {
        // No path-based delete, wildcard, recursive fallback or forced unlock.
        // Mark the entire batch before closing files. Cancel earlier marks on
        // failure. Any interrupted/partial operation needs human inspection.
        for (i, f) in self.files.iter().enumerate() {
            if let Err(e) = prism_disposition::mark(f, true) {
                for prev in &self.files[..i] {
                    let _ = prism_disposition::mark(prev, false);
                }
                return Err(err(e));
            }
        }
        drop(self.files);
        for dir in self.dirs {
            prism_disposition::mark(&dir, true).map_err(err)?;
        }
        Ok(())
    }
}

fn check(db: &Db, j: &Job, r: &Report, at: u64, automatic: bool) -> Result<()> {
    let policy = &db.project(&j.project)?.retention;
    if !unique(db, &r.attempt) || policy.deadline(r).is_none_or(|t| t > at) {
        return Err("The retention period has not elapsed or ownership changed.".into());
    }
    if automatic
        && (!policy.enrolled(r) || !r.cleanup.problem.is_empty() || db.jobs.iter().any(Job::live))
    {
        return Err("Automatic reclamation is on hold.".into());
    }
    eligible(db, j, r)
}

pub fn reclaim(core: &Host, id: &str, attempt: &str, automatic: bool) -> Result<()> {
    let _queue = core.queue.lock().map_err(err)?;
    let _git = core.git.lock().map_err(err)?;
    {
        let active = core.active.lock().map_err(err)?;
        if active.contains_key(id) || (automatic && !active.is_empty()) {
            return Err("Work is still active.".into());
        }
    }
    let (j, p, r) = {
        let d = core.db.lock().map_err(err)?;
        let j = d.job(id)?;
        let r = j
            .observations
            .iter()
            .find(|r| r.attempt == attempt)
            .ok_or("Unknown quarantine entry.")?;
        check(&d, j, r, now(), automatic)?;
        (j.clone(), d.project(&j.project)?.clone(), r.clone())
    };
    if p.direct {
        if Some(digest(&p.root, None)?) != j.folder_check {
            return Err("Folder changed since approval. Quarantine retained.".into());
        }
    } else {
        let e = crate::completion::inspect(&p, &j, &core.wt(id)?)?;
        if !j.evidence.as_ref().is_some_and(|old| old.same(&e)) {
            return Err("The approved worktree changed.".into());
        }
    }
    let (src, bin) = paths(&core.dir, &r)?;
    let _home = pin(&core.dir)?;
    let _scratch = pin(&core.dir.join("scratch"))?;
    let _quarantine = pin(&core.dir.join("quarantine"))?;
    if !absent(&src) {
        return Err("The original scratch path is occupied.".into());
    }
    let (stamp, handles, _) = scan(&bin, Some(r.scratch_files), true, None)?;
    if stamp != r.cleanup.seal {
        return Err("Quarantine contents changed. Nothing deleted.".into());
    }
    let held = handles.ok_or("Could not lock quarantine contents.")?;
    let size = held
        .files
        .iter()
        .try_fold(0u64, |n, f| f.metadata().map(|m| n + m.len()))
        .map_err(err)?;
    if size != r.scratch_bytes {
        return Err("Quarantine size changed.".into());
    }
    core.change(|d| {
        let job = d.job(id)?;
        let current = job
            .observations
            .iter()
            .find(|r| r.attempt == attempt)
            .ok_or("Unknown entry.")?;
        if job.event != j.event
            || current.cleanup.seal != stamp
            || current.cleanup.moved != r.cleanup.moved
            || d.project(&job.project)?.retention != p.retention
            || !absent(&src)
        {
            return Err("Task or policy changed. Review it again.".into());
        }
        check(d, job, current, now(), automatic)?;
        report_mut(d, id, attempt)?.cleanup.location = Location::Reclaiming;
        Ok(())
    })?;
    let result = held.remove().and_then(|()| {
        if absent(&bin) {
            Ok(())
        } else {
            Err("Quarantine directory still exists.".into())
        }
    });
    core.change(|d| {
        let record = &mut report_mut(d, id, attempt)?.cleanup;
        record.automatic = None;
        if let Err(e) = &result {
            record.location = Location::Conflict;
            record.problem = format!("Reclamation incomplete. Inspect quarantine manually. {e}");
        } else {
            record.location = Location::Reclaimed;
            record.reclaimed = Some(now());
            record.problem.clear();
        }
        Ok(())
    })?;
    result
}

// At most one item per maintenance interval. Never sweep unregistered paths.
// A failed automatic attempt is held for inspection, never retried silently.
pub fn maintain(core: &Host) -> Result<()> {
    let next = {
        let d = core.db.lock().map_err(err)?;
        if d.jobs.iter().any(Job::live) || d.testing.is_some() || d.installing.is_some() {
            return Ok(());
        }
        let at = now();
        d.jobs.iter().find_map(|j| {
            let policy = &d.project(&j.project).ok()?.retention;
            if policy.automatic.is_none() {
                return None;
            }
            j.observations
                .iter()
                .find(|r| {
                    policy.enrolled(r)
                        && policy.deadline(r).is_some_and(|t| t <= at)
                        && check(&d, j, r, at, true).is_ok()
                })
                .map(|r| (j.id.clone(), r.attempt.clone()))
        })
    };
    if let Some((id, attempt)) = next {
        if let Err(e) = reclaim(core, &id, &attempt, true) {
            core.change(|d| {
                let record = &mut report_mut(d, &id, &attempt)?.cleanup;
                if record.location == Location::Quarantined {
                    record.automatic = None;
                    record.problem = format!("Automatic deletion skipped. {e}");
                }
                Ok(())
            })?;
        }
    } else {
        project::expiry::maintain(core)?;
    }
    Ok(())
}
