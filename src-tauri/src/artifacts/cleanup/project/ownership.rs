//! Approval-time intent, a live CLI event, and the final observed bytes are
//! separate facts. Only the last two together can corroborate creation.
use super::*;
mod events;
use crate::artifacts::{Inventory, Observation};
pub(crate) use events::Events;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub enum Status {
    Pending,
    Declared,
    Confirmed,
    ClaudeWrite,
    GeminiWrite,
    GeminiPath,
    CompilerOutput,
    Esbuild,
    TypeScript,
    MsBuild,
    CMake,
    Missing,
    Unverified,
    Interrupted,
}
impl Status {
    pub(super) fn build_report(self) -> bool {
        matches!(
            self,
            Self::CompilerOutput | Self::Esbuild | Self::TypeScript | Self::MsBuild | Self::CMake
        )
    }
    pub fn content_matched(self) -> bool {
        matches!(
            self,
            Self::Confirmed | Self::ClaudeWrite | Self::GeminiWrite
        )
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Declared before launch",
            Self::Declared => "Declared · Creator unconfirmed",
            Self::Confirmed => "Declared · Creation matched a Codex edit",
            Self::ClaudeWrite => "Declared · Contents matched a Claude Code write",
            Self::GeminiWrite => "Declared · Contents matched an Antigravity write",
            Self::GeminiPath => "Antigravity reported this path · Contents unconfirmed",
            Self::CompilerOutput => "Declared · Matched a compiler artifact report",
            Self::Esbuild => "Declared · Matched esbuild output and size",
            Self::TypeScript => "Declared · Listed by the TypeScript compiler",
            Self::MsBuild => "Declared · Matched an MSBuild target result",
            Self::CMake => "Declared · Matched a new CMake Ninja log entry",
            Self::Missing => "Declared · No file found",
            Self::Unverified => "Declaration unverified · Keep",
            Self::Interrupted => "Declaration interrupted · Keep",
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Declaration {
    pub relative: PathBuf,
    pub status: Status,
    pub output: Option<String>,
    task: String,
    attempt: String,
    root: PathBuf,
    parents: Vec<(u64, u64)>,
    // Ephemeral corroboration. Never store CLI payloads or resume a pending claim.
    #[serde(skip)]
    edit: Option<(String, Status)>,
}

// A small, unambiguous Windows path vocabulary. No wildcard expansion,
// quoting, device names, streams, aliases, path normalization or shell syntax.
fn invalid_relative(raw: &str) -> bool {
    raw.is_empty()
        || raw.len() > 200
        || raw.split('/').count() > 13
        || raw.split('/').any(|part| {
            let stem = part
                .split('.')
                .next()
                .unwrap_or_default()
                .trim_end()
                .to_ascii_uppercase();
            part.is_empty()
                || part.starts_with([' ', '.'])
                || part.ends_with([' ', '.'])
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" _.-".contains(&b))
                || matches!(stem.as_str(), "CON" | "AUX" | "PRN" | "NUL")
                || (stem.len() == 4
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.as_bytes()[3].is_ascii_digit())
        })
}
pub fn paths(text: &str) -> Result<Vec<PathBuf>> {
    let mut result: Vec<PathBuf> = Vec::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|s| s.to_ascii_lowercase().starts_with("@temporary"))
    {
        let raw = line
            .strip_prefix("@temporary ")
            .ok_or("Use @temporary followed by one relative file path.")?
            .trim()
            .replace('\\', "/");
        if invalid_relative(&raw) || classify(Path::new(&raw)).is_none() {
            return Err("Declare only an exact new build output or temporary test, such as @temporary probe.tmp.test.js.".into());
        }
        if result.len() >= 12
            || result
                .iter()
                .any(|existing| overlap(existing, Path::new(&raw)))
        {
            return Err("Use up to 12 distinct, non-overlapping temporary paths per task.".into());
        }
        result.push(PathBuf::from(raw));
    }
    Ok(result)
}

fn prefix(root: &Path, relative: &Path, direct: bool) -> Result<Vec<(u64, u64)>> {
    let mut dir = root.to_path_buf();
    let mut pins = vec![pin(&dir)?];
    if direct && root.ancestors().any(|p| !absent(&p.join(".git"))) {
        return Err("Declare Git outputs in a registered worktree.".into());
    }
    for component in relative.parent().ok_or("Missing parent")?.components() {
        dir.push(component);
        if absent(&dir) {
            break;
        }
        pins.push(pin(&dir)?);
        if !absent(&dir.join(".git")) {
            return Err("Nested repository in temporary path.".into());
        }
    }
    if !absent(&root.join(relative)) {
        return Err(format!(
            "Temporary path already exists. No worker launched for {}.",
            relative.display()
        ));
    }
    identities(&pins)
}

impl Observation {
    pub fn declare(&mut self, job: &Job, direct: bool) -> Result<()> {
        if job.planner || job.review.is_some() || !self.report.declarations.is_empty() {
            return Err("Expected a new worker turn.".into());
        }
        let list = paths(job.followup.as_deref().unwrap_or(&job.prompt))?;
        if list.is_empty() {
            return Ok(());
        }
        if self.workspace.is_none()
            || self.before.truncated
            || self.before.excluded != 0
            || self.before.skipped != 0
        {
            return Err("Incomplete workspace inventory. Cannot reserve temporary paths.".into());
        }
        let mut declarations = Vec::new();
        for relative in list {
            if self
                .before
                .files
                .keys()
                .any(|p| p.as_os_str().eq_ignore_ascii_case(relative.as_os_str()) || p == &relative)
            {
                return Err("An existing project file cannot be claimed.".into());
            }
            let parents = prefix(&self.root, &relative, direct)?;
            if parents.first() != self.workspace.as_ref() {
                return Err("Workspace changed before dispatch.".into());
            }
            if !direct {
                untracked(&self.root, &relative)?;
            }
            declarations.push(Declaration {
                relative,
                task: job.id.clone(),
                attempt: self.report.attempt.clone(),
                root: self.root.clone(),
                parents,
                status: Status::Pending,
                edit: None,
                output: None,
            });
        }
        self.report.declarations = declarations;
        Ok(())
    }

    // Called only for completed items in the currently bound CLI turn. A
    // command string, model answer or replayed chat entry is never evidence.
    pub fn codex_edit(&mut self, item: &serde_json::Value) {
        if self.report.declarations.is_empty() || item["type"] != "fileChange" {
            return;
        }
        for delta in item["changes"].as_array().into_iter().flatten() {
            let Some(path) = delta["path"].as_str().map(Path::new) else {
                continue;
            };
            let rel = path.strip_prefix(&self.root).unwrap_or(path);
            let Some(d) = self
                .report
                .declarations
                .iter_mut()
                .find(|d| d.relative == rel)
            else {
                continue;
            };
            if d.edit.is_some() || item["status"] != "completed" || delta["kind"]["type"] != "add" {
                d.status = Status::Unverified;
                continue;
            }
            let Some(bytes) = delta["diff"].as_str().map(str::as_bytes) else {
                d.status = Status::Unverified;
                continue;
            };
            d.capture(&self.root, Some(bytes), Status::Confirmed);
        }
    }
}

// Run inside the same state transaction which records the pending turn.
// Separate worktrees can use the same relative names. A held file continues
// to reserve its return path even after the originating worker exits.
pub fn reserve(db: &Db, report: &Report) -> Result<()> {
    for d in &report.declarations {
        let requested = d.root.join(&d.relative);
        if !absent(&requested) {
            return Err("Declared path became occupied before launch.".into());
        }
        for j in &db.jobs {
            for r in &j.observations {
                let overlaps = r.declarations.iter().any(|old| {
                    let pending = j.live() && !r.complete && old.status == Status::Pending;
                    let held = r
                        .outputs
                        .iter()
                        .any(|x| x.held() && x.relative == old.relative);
                    (pending || held) && overlap(&old.root.join(&old.relative), &requested)
                });
                if overlaps
                    || r.outputs.iter().any(|x| {
                        x.held()
                            && (x.parents.first() == d.parents.first()
                                && overlap(&x.relative, &d.relative)
                                || db.project(&j.project).is_ok_and(|p| {
                                    p.direct && overlap(&p.root.join(&x.relative), &requested)
                                }))
                    })
                {
                    return Err(format!(
                        "Another turn has reserved {}. Choose a different temporary path.",
                        d.relative.display()
                    ));
                }
            }
        }
    }
    Ok(())
}
// A file and a directory of that name cannot both be reserved.
fn overlap(a: &Path, b: &Path) -> bool {
    let a = PathBuf::from(a.as_os_str().to_ascii_lowercase());
    let b = PathBuf::from(b.as_os_str().to_ascii_lowercase());
    a.starts_with(&b) || b.starts_with(&a)
}
fn same(a: &Path, b: &Path) -> bool {
    a == b
        || a.to_string_lossy()
            .replace('\\', "/")
            .eq_ignore_ascii_case(&b.to_string_lossy().replace('\\', "/"))
}

pub(in crate::artifacts) fn finish(r: &mut Report, root: &Path, after: &Inventory) {
    for d in &mut r.declarations {
        let proof = d.edit.take();
        let observed = r.outputs.iter().find(|x| x.relative == d.relative);
        let valid = r.succeeded
            && r.skipped == 0
            && r.missing == 0
            && d.root == root
            && d.attempt == r.attempt
            && d.status == Status::Pending;
        d.status = match observed {
            Some(output)
                if valid
                    && output.parents.starts_with(&d.parents)
                    && proof.as_ref().is_none_or(|(s, _)| s == &output.seal) =>
            {
                d.output = Some(output.token.clone());
                proof.map_or(Status::Declared, |(_, source)| source)
            }
            None if valid
                && proof.is_none()
                && !after.files.keys().any(|p| same(p, &d.relative))
                && absent(&root.join(&d.relative)) =>
            {
                Status::Missing
            }
            _ => Status::Unverified,
        };
        if d.status == Status::Unverified {
            r.outputs.retain(|x| !same(&x.relative, &d.relative));
        }
    }
}
pub fn interrupt(report: &mut Report) {
    for d in &mut report.declarations {
        if d.status == Status::Pending {
            d.status = Status::Interrupted
        }
    }
}
pub fn verify_binding(r: &Report, job: &Job, x: &Output, root: &Path) -> Result<()> {
    if report_only(&x.relative)
        && !r.declarations.iter().any(|d| {
            d.relative == x.relative
                && d.status.build_report()
                && d.output.as_deref() == Some(&x.token)
        })
    {
        return Err("Missing build report. Keep the file.".into());
    }
    for d in &r.declarations {
        if same(&d.relative, &x.relative) || d.output.as_deref() == Some(&x.token) {
            if d.task != job.id
                || d.root != root
                || d.attempt != r.attempt
                || d.relative != x.relative
                || d.output.as_deref() != Some(&x.token)
                || !(d.status.content_matched()
                    || d.status.build_report()
                    || matches!(d.status, Status::Declared | Status::GeminiPath))
                || !x.parents.starts_with(&d.parents)
            {
                return Err("Temporary file ownership changed. Keep the file.".into());
            }
        }
    }
    Ok(())
}
