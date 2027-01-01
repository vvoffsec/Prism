//! Quarantine is one same-volume rename of an entire Prism-owned turn directory.
//! Only separately authorized expiry can remove sealed files from quarantine.
pub mod project;
pub mod retention;
use super::{ordinary, Report, MAX_ENTRIES, REPARSE_POINT};
use crate::{
    core::Host,
    err,
    state::{now, Db, Job, Project},
    Result,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use winapi_util::file::information;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
pub enum Location {
    #[default]
    Original,
    Moving,
    Quarantined,
    Restoring,
    Restored,
    Reclaiming,
    Reclaimed,
    Conflict,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub seal: String,
    pub location: Location,
    pub moved: Option<u64>,
    pub restored: Option<u64>,
    pub problem: String,
    pub tests: bool,
    pub reclaimed: Option<u64>,
    pub automatic: Option<String>,
}

pub(crate) fn pin(dir: &Path) -> Result<File> {
    if !ordinary(dir) {
        return Err("Directory moved or redirected.".into());
    }
    // Backup semantics opens directories. Open the reparse point itself and
    // withhold FILE_SHARE_DELETE while checking that it really is a directory.
    let f = File::options()
        .read(true)
        .share_mode(3)
        .custom_flags(0x02000000 | 0x00200000)
        .open(dir)
        .map_err(err)?;
    let m = f.metadata().map_err(err)?;
    if !m.is_dir() || m.file_attributes() & REPARSE_POINT != 0 {
        return Err("Unsafe folder.".into());
    }
    Ok(f)
}

pub(crate) fn key(file: &File) -> Result<(u64, u64)> {
    let i = information(file).map_err(err)?;
    if i.file_index() == 0 {
        return Err("File identity unavailable.".into());
    }
    Ok((i.volume_serial_number(), i.file_index()))
}
pub(super) fn identity(dir: &Path) -> Result<(u64, u64)> {
    key(&pin(dir)?)
}

// Project the folder stamp after removing exactly one selected file. Both
// hashes see the very same bytes so unrelated edits cannot gain approval.
struct FolderHash {
    full: Sha256,
    without: Option<Sha256>,
    omit: bool,
}
impl FolderHash {
    fn update(&mut self, data: impl AsRef<[u8]>) {
        self.full.update(data.as_ref());
        if let Some(other) = &mut self.without {
            if !self.omit {
                other.update(data.as_ref());
            }
        }
    }
}
struct Scan {
    locked: Option<retention::Handles>,
    hash: FolderHash,
    selected: Option<PathBuf>,
    remaining: u64,
    entries: usize,
    files: usize,
    deadline: Instant,
    private: bool,
}
impl Scan {
    fn visit(&mut self, dir: &Path, depth: usize) -> Result<()> {
        if depth > 12 {
            return Err("Folder too deep to verify.".into());
        }
        let handle = if self.locked.is_some() {
            retention::pin_directory(dir)?
        } else {
            pin(dir)?
        };
        let (volume, index) = key(&handle)?;
        self.hash.update(volume.to_le_bytes());
        self.hash.update(index.to_le_bytes());
        let mut entries = Vec::new();
        for entry in fs::read_dir(dir).map_err(err)? {
            self.entries += 1;
            if self.entries > MAX_ENTRIES || Instant::now() > self.deadline {
                return Err("Folder verification limit reached.".into());
            }
            let entry = entry.map_err(err)?;
            entries.push(entry.path());
        }
        entries.sort();
        for path in entries {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or("Unsupported file name.")?;
            if name.eq_ignore_ascii_case(".git")
                || name.eq_ignore_ascii_case("node_modules")
                || name.ends_with([' ', '.'])
                || name.contains(':')
            {
                return Err("Protected or ambiguous folder entry.".into());
            }
            if self.selected.as_ref() == Some(&path) {
                self.hash.without = Some(self.hash.full.clone());
                self.hash.omit = true;
            }
            self.hash.update(name.as_bytes());
            self.hash.update([0]);
            let metadata = fs::symlink_metadata(&path).map_err(err)?;
            if metadata.file_attributes() & REPARSE_POINT != 0 {
                return Err("Links are excluded.".into());
            }
            if metadata.is_dir() {
                if self.hash.omit {
                    return Err("Expected a regular file.".into());
                }
                self.hash.update([1]);
                self.visit(&path, depth + 1)?;
                continue;
            }
            if !metadata.is_file() || Instant::now() > self.deadline {
                return Err("Folder cannot be fully verified.".into());
            }
            // Private files must be idle. User folder reads permit other readers.
            let mut options = File::options();
            options.read(true);
            if self.locked.is_some() {
                options.access_mode(0x80000000 | 0x10000);
            }
            let mut file = options
                .share_mode(if self.private { 0 } else { 1 })
                .custom_flags(0x00200000)
                .open(&path)
                .map_err(err)?;
            let m = file.metadata().map_err(err)?;
            if !m.is_file()
                || m.file_attributes() & REPARSE_POINT != 0
                || information(&file).map_err(err)?.number_of_links() != 1
            {
                return Err("Linked or special file. Keeping this folder.".into());
            }
            self.remaining = self
                .remaining
                .checked_sub(m.len())
                .ok_or("Folder exceeds the verification size limit.")?;
            self.files += 1;
            self.hash.update([2]);
            self.hash.update(key(&file)?.1.to_le_bytes());
            self.hash.update(m.last_write_time().to_le_bytes());
            self.hash.update(m.len().to_le_bytes());
            let mut bytes = [0; 16384];
            let mut read = 0;
            loop {
                let n = file.read(&mut bytes).map_err(err)?;
                if n == 0 {
                    break;
                }
                read += n as u64;
                if read > m.len() || Instant::now() > self.deadline {
                    return Err("File changed or verification timed out.".into());
                }
                self.hash.update(&bytes[..n]);
            }
            if read != m.len() {
                return Err("File changed during verification.".into());
            }
            self.hash.omit = false;
            if let Some(held) = &mut self.locked {
                if m.permissions().readonly()
                    || !prism_disposition::single_stream(&file).map_err(err)?
                {
                    return Err("Protected file or extra data stream. Kept in quarantine.".into());
                }
                held.files.push(file);
            }
        }
        if let Some(held) = &mut self.locked {
            held.dirs.push(handle);
        }
        self.hash.update([0]);
        Ok(())
    }
}

fn digest(root: &Path, expected: Option<usize>) -> Result<String> {
    scan(root, expected, false, None).map(|(stamp, _, _)| stamp)
}

// A verified move may have removed the only file. The projected stamp
// still binds the approved tree to the identities of its directories.
fn digest_after_move(root: &Path) -> Result<String> {
    let scan = scan_tree(root, None, false, None)?;
    Ok(format!("{:x}", scan.hash.full.finalize()))
}

fn scan(
    root: &Path,
    expected: Option<usize>,
    lock: bool,
    selected: Option<PathBuf>,
) -> Result<(String, Option<retention::Handles>, Option<String>)> {
    let scan = scan_tree(root, expected, lock, selected)?;
    if scan.files == 0 || expected.is_some_and(|n| n != scan.files) {
        return Err("File count changed or empty folder.".into());
    }
    Ok((
        format!("{:x}", scan.hash.full.finalize()),
        scan.locked,
        scan.hash.without.map(|h| format!("{:x}", h.finalize())),
    ))
}

fn scan_tree(
    root: &Path,
    expected: Option<usize>,
    lock: bool,
    selected: Option<PathBuf>,
) -> Result<Scan> {
    let mut scan = Scan {
        locked: lock.then(retention::Handles::default),
        hash: FolderHash {
            full: Sha256::new(),
            without: None,
            omit: false,
        },
        selected,
        remaining: 64 * 1024 * 1024,
        entries: 0,
        files: 0,
        deadline: Instant::now() + Duration::from_secs(3),
        private: expected.is_some(),
    };
    scan.visit(root, 0)?;
    Ok(scan)
}

pub(super) fn seal(root: &Path, expected: (u64, u64), count: usize) -> Result<String> {
    let pin = pin(root)?;
    if key(&pin)? != expected {
        return Err("Scratch was replaced.".into());
    }
    digest(root, Some(count))
}

fn paths(home: &Path, r: &Report) -> Result<(PathBuf, PathBuf)> {
    if r.attempt.len() != 32
        || !r
            .attempt
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err("Invalid turn identifier.".into());
    }
    let src = home.join("scratch").join(&r.attempt);
    if r.scratch.as_ref() != Some(&src) {
        return Err("Unrecognized scratch owner.".into());
    }
    Ok((src, home.join("quarantine").join(&r.attempt)))
}

fn absent(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

fn transfer(home: &Path, r: &Report, restore: bool) -> Result<()> {
    let (mut src, mut dest) = paths(home, r)?;
    let _home = pin(home)?;
    let _scratch = pin(&home.join("scratch"))?;
    let bin = home.join("quarantine");
    if !restore && absent(&bin) {
        fs::create_dir(&bin).map_err(err)?
    }
    let _bin = pin(&bin)?;
    if restore {
        std::mem::swap(&mut src, &mut dest)
    }
    if !absent(&dest) {
        return Err("Destination occupied. Nothing was overwritten.".into());
    }
    if r.cleanup.seal.is_empty() || digest(&src, Some(r.scratch_files))? != r.cleanup.seal {
        return Err("Scratch changed. Keeping both locations intact.".into());
    }
    // On Windows renaming a directory never replaces an existing directory.
    // Do not fall back to copy/delete, merging or replacing files on failure.
    if !ordinary(&src) || !absent(&dest) {
        return Err("Location changed before move.".into());
    }
    fs::rename(&src, &dest).map_err(err)
}

pub fn recover(home: &Path, r: &mut Report) {
    use Location::*;
    for x in &mut r.outputs {
        if matches!(x.location, Moving | Restoring | Reclaiming) {
            x.location = Conflict;
        }
    }
    let intent = r.cleanup.location;
    if intent == Reclaiming {
        r.cleanup.location = Conflict;
        r.cleanup.problem =
            "Reclamation interrupted. Check the quarantine path. No deletion will be retried."
                .into();
        return;
    }
    if !matches!(intent, Moving | Restoring) {
        return;
    }
    // A crash between the intent and the final journal write never triggers a
    // second move. Reconcile only the two fixed names under this profile.
    r.cleanup.location = Conflict;
    let Ok((original, bin)) = paths(home, r) else {
        return;
    };
    if !ordinary(home)
        || !ordinary(&home.join("scratch"))
        || (!absent(&home.join("quarantine")) && !ordinary(&home.join("quarantine")))
    {
        return;
    }
    if absent(&original) && ordinary(&bin) {
        r.cleanup.location = Quarantined;
        r.cleanup.moved.get_or_insert_with(now);
    } else if absent(&bin) && ordinary(&original) {
        if intent == Restoring || r.cleanup.restored.is_some() {
            r.cleanup.location = Restored;
            r.cleanup.restored.get_or_insert_with(now);
        } else {
            r.cleanup.location = Original
        }
    }
}

fn folder_ready(db: &Db, j: &Job, p: &Project) -> Result<()> {
    p.verify_folder()?;
    if j.planner
        || j.review.is_some()
        || j.removed
        || j.reset.is_some()
        || j.followup.is_some()
        || p.require_review
        || p.suite != crate::completion::Suite::Off
        || j.decision
            .as_ref()
            .is_some_and(|d| d.risk_level == "high" || d.needs_security_audit)
        || !j
            .observations
            .last()
            .is_some_and(|r| r.complete && r.succeeded && r.skipped == 0 && r.added + r.changed > 0)
    {
        return Err("Folder verification requires a complete, successful ordinary task.".into());
    }
    for other in db.jobs.iter().filter(|other| {
        other.id != j.id
            && (other.live()
                || (j.state == "Accepted"
                    && matches!(other.state.as_str(), "Queued" | "Held" | "Waiting")))
    }) {
        let root = &db.project(&other.project)?.root;
        if root.starts_with(&p.root) || p.root.starts_with(root) {
            return Err("Another task needs this folder.".into());
        }
    }
    Ok(())
}

pub fn folder(core: &Host, id: &str, expected: Option<&str>) -> Result<String> {
    let _queue = core.queue.lock().map_err(err)?;
    let _git = core.git.lock().map_err(err)?;
    let (p, j) = {
        let d = core.db.lock().map_err(err)?;
        let j = d.job(id)?;
        let p = d.project(&j.project)?;
        folder_ready(&d, j, p)?;
        if j.archived || j.state != "Review" {
            return Err("Task is no longer awaiting review.".into());
        }
        (p.clone(), j.clone())
    };
    let current = digest(&p.root, None)?;
    if let Some(stamp) = expected {
        if stamp != current {
            return Err("Folder changed. Review the files again.".into());
        }
        core.change(|d| {
            let job = d.job(id)?;
            if job.archived || job.event != j.event || job.state != "Review" {
                return Err("Task changed.".into());
            }
            folder_ready(d, job, d.project(&job.project)?)?;
            d.update(
                id,
                "Accepted",
                "Folder checked and approved · No Git revision",
            )?
            .folder_check = Some(current.clone());
            Ok(())
        })?;
    }
    Ok(current)
}

pub fn eligible(db: &Db, j: &Job, r: &Report) -> Result<()> {
    if r.cleanup.seal.is_empty() || r.scratch_files == 0 {
        return Err("Keep · Verified completion and sealed scratch required.".into());
    }
    verified(db, j, r)
}
pub(crate) fn verified(db: &Db, j: &Job, r: &Report) -> Result<()> {
    db.ensure_source_free(&j.id)?;
    if j.state != "Accepted"
        || j.removed
        || j.planner
        || j.review.is_some()
        || j.followup.is_some()
        || j.reset.is_some()
        || !r.complete
        || !r.succeeded
        || r.skipped != 0
    {
        return Err("Keep · Verified completion required.".into());
    }
    if db
        .jobs
        .iter()
        .any(|c| c.after.contains(&j.id) && !matches!(c.state.as_str(), "Accepted" | "No changes"))
    {
        return Err("Keep · A dependent task still needs this output.".into());
    }
    if db.jobs.iter().any(|c| {
        c.parent == j.id
            && c.review.is_some()
            && (c.live()
                || matches!(c.state.as_str(), "Queued" | "Held" | "Waiting")
                || c.review.as_ref().is_some_and(|a| a.decided.is_none()))
    }) {
        return Err("Keep · Review pending.".into());
    }
    let p = db.project(&j.project)?;
    if p.direct {
        if j.folder_check.as_ref().is_none_or(|x| x.is_empty()) {
            return Err("Keep · Manual folder acceptance alone cannot authorize cleanup.".into());
        }
        folder_ready(db, j, p)?;
    } else {
        let e = j.evidence.as_ref().ok_or("Keep · Missing verification.")?;
        if e.reviewed_by.is_empty()
            || Some(&e.head) != j.accepted_revision.as_ref()
            || e.gate(db, p, j)? != e.reviewed_by
        {
            return Err("Keep · Independent approval of the accepted patch required.".into());
        }
    }
    Ok(())
}

fn unique(db: &Db, attempt: &str) -> bool {
    db.jobs
        .iter()
        .flat_map(|j| &j.observations)
        .filter(|r| r.attempt == attempt)
        .count()
        == 1
}

fn report_mut<'a>(db: &'a mut Db, id: &str, attempt: &str) -> Result<&'a mut Report> {
    db.ensure_source_free(id)?;
    db.jobs
        .iter_mut()
        .find(|j| j.id == id)
        .and_then(|j| j.observations.iter_mut().find(|r| r.attempt == attempt))
        .ok_or("Unknown cleanup turn.".into())
}

pub fn change(core: &Host, id: &str, attempt: &str, restore: bool) -> Result<()> {
    use Location::*;
    let _queue = core.queue.lock().map_err(err)?;
    let _git = core.git.lock().map_err(err)?;
    if core.active.lock().map_err(err)?.contains_key(id) {
        return Err("Wait for this task to finish.".into());
    }
    let (p, j, r) = {
        let db = core.db.lock().map_err(err)?;
        db.ensure_source_free(id)?;
        let j = db.job(id)?;
        let r = j
            .observations
            .iter()
            .find(|r| r.attempt == attempt)
            .ok_or("Turn not found.")?;
        if !unique(&db, attempt)
            || j.live()
            || if restore {
                r.cleanup.location != Quarantined
            } else {
                !matches!(r.cleanup.location, Original | Restored)
            }
        {
            return Err("Cleanup location or owner changed.".into());
        }
        if !restore {
            eligible(&db, j, r)?
        }
        (db.project(&j.project)?.clone(), j.clone(), r.clone())
    };
    if !restore {
        if p.direct {
            if Some(digest(&p.root, None)?) != j.folder_check {
                return Err("Folder changed after approval. Scratch retained.".into());
            }
        } else {
            let current = crate::completion::inspect(&p, &j, &core.wt(id)?)?;
            if !j.evidence.as_ref().is_some_and(|e| e.same(&current)) {
                return Err("Checkout changed after verification.".into());
            }
        }
    }
    core.change(|d| {
        if !unique(d, attempt) || d.job(id)?.event != j.event {
            return Err("Task changed.".into());
        }
        if !restore {
            eligible(d, d.job(id)?, &r)?
        }
        let policy = d.project(&p.id)?.retention.clone();
        let entry = &mut report_mut(d, id, attempt)?.cleanup;
        entry.automatic = if restore { None } else { policy.automatic };
        entry.location = if restore { Restoring } else { Moving };
        Ok(())
    })?;
    let result = transfer(&core.dir, &r, restore);
    core.change(|d| {
        let record = &mut report_mut(d, id, attempt)?.cleanup;
        record.problem = result.as_ref().err().cloned().unwrap_or_default();
        if restore || result.is_err() {
            record.automatic = None;
        }
        record.location = if result.is_err() {
            r.cleanup.location
        } else if restore {
            record.restored = Some(now());
            Restored
        } else {
            record.moved = Some(now());
            record.restored = None;
            Quarantined
        };
        Ok(())
    })?;
    result
}

pub fn after_accept(core: &Host, id: &str) -> Result<()> {
    project::automatic::after_accept(core, id)?;
    let turns = {
        let d = core.db.lock().map_err(err)?;
        let j = d.job(id)?;
        if !d.project(&j.project)?.auto_quarantine {
            return Ok(());
        }
        j.observations
            .iter()
            .filter(|r| r.cleanup.location == Location::Original && eligible(&d, j, r).is_ok())
            .map(|r| r.attempt.clone())
            .collect::<Vec<_>>()
    };
    for key in turns {
        if let Err(reason) = change(core, id, &key, false) {
            core.change(|d| {
                report_mut(d, id, &key)?.cleanup.problem = reason;
                Ok(())
            })?;
        }
    }
    Ok(())
}
