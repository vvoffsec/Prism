//! Workspace observations stay read-only. Project moves need separate confirmation.
//! A workspace delta is not proof of ownership, even in an isolated checkout.
use crate::{
    err,
    state::{self, Job},
    Result,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const MAX_ENTRIES: usize = 4096;
const MAX_SAMPLES: usize = 6;
const MAX_REPORTS: usize = 5;
const REPARSE_POINT: u32 = 0x400;
pub mod cleanup;
pub use cleanup::project::ownership;

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Report {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_files: Option<cleanup::project::automatic::Policy>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declarations: Vec<ownership::Declaration>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<cleanup::project::Output>,
    #[serde(default)]
    pub cleanup: cleanup::Record,
    pub attempt: String,
    pub at: u64,
    pub scratch: Option<PathBuf>,
    pub complete: bool,
    pub succeeded: bool,
    pub added: usize,
    pub changed: usize,
    pub missing: usize,
    pub scratch_files: usize,
    pub scratch_bytes: u64,
    #[serde(default)]
    pub output_hints: usize,
    pub skipped: usize,
    pub samples: Vec<String>,
}

#[derive(Default)]
struct Inventory {
    files: BTreeMap<PathBuf, (u64, u64)>,
    excluded: usize,
    skipped: usize,
    truncated: bool,
}

fn ordinary(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.file_attributes() & REPARSE_POINT == 0)
        && dunce::canonicalize(path).is_ok_and(|p| p == path)
}

fn inventory(root: &Path) -> Inventory {
    let mut result = Inventory::default();
    let deadline = Instant::now() + Duration::from_millis(350);
    let mut pending = VecDeque::from([(root.to_owned(), 0)]);
    let mut budget = MAX_ENTRIES;
    'scan: while let Some((dir, depth)) = pending.pop_front() {
        if Instant::now() >= deadline {
            result.truncated = true;
            break;
        }
        if !ordinary(&dir) {
            result.skipped += 1;
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            result.skipped += 1;
            continue;
        };
        for entry in entries {
            if budget == 0 || Instant::now() >= deadline {
                result.truncated = true;
                break 'scan;
            }
            budget -= 1;
            let Ok(entry) = entry else {
                result.skipped += 1;
                continue;
            };
            if entry.file_name().eq_ignore_ascii_case(".git") {
                continue;
            }
            let Ok(m) = entry.metadata() else {
                result.skipped += 1;
                continue;
            };
            if m.file_attributes() & REPARSE_POINT != 0 {
                result.skipped += 1;
            } else if m.is_file() {
                let path = entry.path();
                if let Ok(relative) = path.strip_prefix(root) {
                    result
                        .files
                        .insert(relative.to_owned(), (m.len(), m.last_write_time()));
                }
            } else if m.is_dir() {
                if depth >= 12 || entry.file_name().eq_ignore_ascii_case("node_modules") {
                    result.excluded += 1;
                } else {
                    pending.push_back((entry.path(), depth + 1));
                }
            }
        }
    }
    result
}

fn allocate(profile: &Path, attempt: &str) -> Result<PathBuf> {
    let parent = profile.join("scratch");
    if !ordinary(profile) {
        return Err("Profile unavailable".into());
    }
    if !parent.try_exists().map_err(err)? {
        if let Err(e) = fs::create_dir(&parent) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(err(e));
            }
        }
    }
    if !ordinary(&parent) {
        return Err("Scratch root changed".into());
    }
    let leaf = parent.join(attempt);
    fs::create_dir(&leaf).map_err(err)?;
    if !ordinary(&leaf) {
        return Err("Scratch folder changed".into());
    }
    Ok(leaf)
}

pub struct Observation {
    workspace: Option<(u64, u64)>,
    identity: Option<(u64, u64)>,
    before: Inventory,
    root: PathBuf,
    pub report: Report,
}
impl Observation {
    pub fn start(profile: &Path, root: &Path) -> Self {
        let attempt = state::id();
        let scratch = allocate(profile, &attempt).ok();
        let report = Report {
            attempt,
            at: state::now(),
            scratch,
            ..Report::default()
        };
        Self {
            workspace: cleanup::identity(root).ok(),
            identity: report
                .scratch
                .as_deref()
                .and_then(|dir| cleanup::identity(dir).ok()),
            before: inventory(root),
            root: root.to_owned(),
            report,
        }
    }
    pub fn finish(self, succeeded: bool) -> Report {
        let mut r = self.report;
        r.complete = true;
        r.succeeded = succeeded;
        let after = inventory(&self.root);
        r.skipped = self.before.skipped
            + after.skipped
            + usize::from(after.truncated)
            + usize::from(self.before.truncated);
        r.skipped += self.before.excluded + after.excluded;
        if let Some(dir) = &r.scratch {
            let scratch = inventory(dir);
            r.skipped += scratch.skipped + scratch.excluded + usize::from(scratch.truncated);
            r.scratch_files = scratch.files.len();
            if succeeded && r.skipped == 0 && r.scratch_files > 0 {
                if let Some(id) = self.identity {
                    let seal = cleanup::seal(dir, id, r.scratch_files);
                    #[cfg(test)]
                    let seal = seal.inspect_err(|e| eprintln!("Scratch seal failed: {e}"));
                    r.cleanup.seal = seal.unwrap_or_default();
                }
            }
            for (path, (size, _)) in scratch.files {
                r.scratch_bytes = r.scratch_bytes.saturating_add(size);
                r.sample("Scratch", &path);
            }
        }
        if succeeded
            && r.skipped == 0
            && self.workspace.is_some()
            && self.workspace == cleanup::identity(&self.root).ok()
        {
            r.outputs =
                cleanup::project::observe(&self.root, &self.before, &after, &r.declarations);
        }
        // Never infer additions or disappearances from a partial baseline.
        for (path, stamp) in &after.files {
            match self.before.files.get(path) {
                None if !self.before.truncated && self.before.skipped == 0 => {
                    r.added += 1;
                    let output = output_path(path);
                    r.output_hints += usize::from(output);
                    r.sample(if output { "Possible output" } else { "New" }, path);
                }
                Some(old) if old != stamp => {
                    r.changed += 1;
                    r.sample("Changed", path);
                }
                _ => {}
            }
        }
        if !after.truncated && after.skipped == 0 {
            for path in self
                .before
                .files
                .keys()
                .filter(|p| !after.files.contains_key(*p))
            {
                r.missing += 1;
                r.sample("Missing", path);
            }
        }
        ownership::finish(&mut r, &self.root, &after);
        r
    }
}
impl Report {
    pub fn retention(&self, job: &Job, db: &state::Db) -> &'static str {
        if !self.complete || job.live() {
            return "Keep · Observation incomplete";
        }
        if job.reset.is_some() || matches!(job.state.as_str(), "Queued" | "Waiting" | "Held") {
            return "Keep · A continuation may need these files";
        }
        if !self.succeeded || matches!(job.state.as_str(), "Stopped" | "Failed" | "Interrupted") {
            return "Keep · Turn stopped or failed";
        }
        if db.jobs.iter().any(|child| {
            child.parent == job.id
                && child
                    .review
                    .as_ref()
                    .is_some_and(|r| r.decided.is_none() || r.disposition == "Changes requested")
        }) {
            return "Keep · Review or fixes outstanding";
        }
        if db.jobs.iter().any(|child| {
            child.after.contains(&job.id)
                && !matches!(child.state.as_str(), "Accepted" | "No changes")
        }) {
            return "Keep · A dependent task may still need this output";
        }
        if self.skipped > 0 || self.scratch.is_none() {
            return "Keep · Incomplete coverage";
        }
        if job.state == "Review" {
            return "Keep · Awaiting acceptance";
        }
        if self.scratch_files > 0 && matches!(job.state.as_str(), "Accepted" | "No changes") {
            return "Keep · Completion or scratch unverified";
        }
        "Keep · No confirmed disposable files"
    }
    fn sample(&mut self, kind: &str, path: &Path) {
        if self.samples.len() < MAX_SAMPLES {
            let name: String = path
                .to_string_lossy()
                .chars()
                .map(|c| if c.is_control() { '�' } else { c })
                .take(160)
                .collect();
            self.samples.push(format!("{kind} · {name}"));
        }
    }
    pub fn record(&self, job: &mut Job) {
        // A follow-up must never evict the only restore handle or an
        // interrupted operation from the bounded observation history.
        use cleanup::Location::*;
        let mut older = job.observations.len().saturating_sub(MAX_REPORTS - 1);
        job.observations.retain(|r| {
            let keep = older == 0
                || r.outputs.iter().any(|x| x.held())
                || matches!(
                    r.cleanup.location,
                    Moving | Quarantined | Restoring | Reclaiming | Conflict
                );
            older = older.saturating_sub(1);
            keep
        });
        job.observations.push(self.clone());
    }
}
pub fn environment(cmd: &mut Command, job: &Job) {
    cmd.env_remove("PRISM_SCRATCH");
    if let Some(path) = job
        .observations
        .last()
        .filter(|r| !r.complete)
        .and_then(|r| r.scratch.as_ref())
    {
        cmd.env("PRISM_SCRATCH", path);
    }
}

// Hints only. In particular, a build directory can contain a shipped executable.
fn output_path(path: &Path) -> bool {
    path.parent().is_some_and(|p| {
        p.iter().any(|part| {
            [
                "target",
                "build",
                "dist",
                "coverage",
                "test-results",
                "playwright-report",
                "__pycache__",
                ".pytest_cache",
            ]
            .iter()
            .any(|name| part.eq_ignore_ascii_case(name))
        })
    })
}

#[cfg(all(test, not(feature = "webview")))]
pub(crate) mod build_fixtures;
#[cfg(test)]
mod tests;
