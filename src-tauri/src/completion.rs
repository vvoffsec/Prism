//! Trusted completion decisions come from the host. Model text is never a test result.
use crate::{
    core::Host,
    err, git, review,
    state::{now, Db, Job, Project},
    Result,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::Path};
#[cfg(any(test, not(feature = "webview")))]
use std::{
    process::Stdio,
    sync::atomic::Ordering,
    thread,
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Suite {
    #[default]
    Off,
    Node,
    Cargo,
}
impl Suite {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Built-in checks only",
            Self::Node => "node --test --test-reporter=tap",
            Self::Cargo => "cargo test --locked --offline",
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Evidence {
    pub at: u64,
    pub snapshot: String,
    /// Digest of base, paths, bytes and patch metadata. Unlike snapshot it
    /// treats an untracked file committed as a normal addition as unchanged.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pending_digest: String,
    pub head: String,
    pub committed: bool,
    pub files: Vec<String>,
    pub problem: String,
    pub suite: Suite,
    pub exit: Option<i32>,
    pub result: String,
    pub reviewed_by: Vec<String>,
}

fn checkout(p: &Project, j: &Job, wt: &Path) -> Result<()> {
    if p.direct
        || j.planner
        || j.review.is_some()
        || j.removed
        || git::identity(&p.root)?.1 != p.common
    {
        return Err("A registered task checkout is required.".into());
    }
    git::verify(&p.root, wt, &j.branch())
}

pub(crate) fn inspect(p: &Project, j: &Job, wt: &Path) -> Result<Evidence> {
    checkout(p, j, wt)?;
    let head = git::head(wt)?;
    let snap = review::diff::checked(wt, &j.base)?;
    if !j.fix_paths.is_empty()
        && snap.files.iter().any(|file| {
            file.renamed_from
                .as_ref()
                .is_some_and(|old| !j.fix_paths.contains(old))
        })
    {
        return Err("This fix renamed a file outside the reviewed scope.".into());
    }
    check_patch(
        git::Git::new(wt, &std::sync::atomic::AtomicBool::new(false)),
        &j.base,
        &snap,
    )?;
    let committed = git::status(wt, &head)?.is_empty();
    if git::head(wt)? != head {
        return Err("Commit changed during checks.".into());
    }
    Ok(Evidence {
        at: now(),
        head,
        committed,
        snapshot: snap.id,
        pending_digest: if committed {
            String::new()
        } else {
            snap.content
        },
        files: snap.files.into_iter().map(|file| file.path).collect(),
        ..Default::default()
    })
}

pub(crate) fn check_patch(g: git::Git, base: &str, snap: &review::diff::Snapshot) -> Result<()> {
    if snap.files.is_empty() {
        return Err("No patch to verify against the task base.".into());
    }
    if g.bytes(
        &[
            "diff",
            "--check",
            "--no-ext-diff",
            "--no-textconv",
            base,
            "--",
        ],
        &[],
        0,
    )
    .is_err()
    {
        return Err("Git patch check failed. Inspect whitespace and conflict markers with git diff --check against the task base.".into());
    }
    for file in &snap.files {
        if !file.omitted.is_empty() || file.patch.is_empty() {
            return Err(format!(
                "Incomplete patch for {}. {}",
                file.path, file.omitted
            ));
        }
        for line in file.patch.lines().filter_map(|s| s.strip_prefix('+')) {
            if line.starts_with("<<<<<<< ") || line == "=======" || line.starts_with(">>>>>>> ") {
                return Err(format!("Conflict marker in {}", file.path));
            }
            if file.new && line.ends_with([' ', '\t']) {
                return Err(format!("Trailing whitespace in {}", file.path));
            }
        }
    }
    Ok(())
}

pub fn automatic(p: &Project, j: &Job, wt: &Path) -> Evidence {
    inspect(p, j, wt).unwrap_or_else(|problem| Evidence {
        at: now(),
        problem,
        ..Default::default()
    })
}

impl Evidence {
    pub(crate) fn same(&self, other: &Self) -> bool {
        self.problem.is_empty()
            && other.problem.is_empty()
            && !self.snapshot.is_empty()
            && self.committed
            && other.committed
            && self.head == other.head
            && self.snapshot == other.snapshot
            && self.files == other.files
    }
    pub fn gate(&self, db: &Db, p: &Project, j: &Job) -> Result<Vec<String>> {
        let profile = db.verification.contains_key(&j.project);
        if profile && j.accepted_revision.is_none() {
            return Err("Review the project verification results before accepting.".into());
        }
        self.requirements(db, p, j, !profile)
    }
    pub(crate) fn requirements(
        &self,
        db: &Db,
        p: &Project,
        j: &Job,
        legacy: bool,
    ) -> Result<Vec<String>> {
        if !j.fix_paths.is_empty() && self.files.iter().any(|path| !j.fix_paths.contains(path)) {
            return Err("This fix changed files outside the reviewed scope. Revert those edits before acceptance.".into());
        }
        if !self.problem.is_empty() {
            return Err(self.problem.clone());
        }
        if self.snapshot.is_empty() || self.files.is_empty() {
            return Err("Run checks on the complete patch.".into());
        }
        if !self.committed {
            return Err("Commit changes in this worktree, then check the final revision.".into());
        }
        if legacy && self.suite != Suite::Off && self.exit != Some(0) && p.suite == Suite::Off {
            return Err(format!(
                "Tests did not pass on this revision. Re-enable {} and rerun, or revise the patch.",
                self.suite.label()
            ));
        }
        if legacy && p.suite != Suite::Off && (self.suite != p.suite || self.exit != Some(0)) {
            return Err(format!(
                "Required test command has not passed · {}",
                p.suite.label()
            ));
        }
        let mut required = p.require_review
            || j.decision
                .as_ref()
                .is_some_and(|d| d.needs_security_audit || d.risk_level == "high");
        let mut covered = BTreeSet::new();
        let mut ids = Vec::new();
        for child in db
            .jobs
            .iter()
            .filter(|x| x.parent == j.id && x.project == j.project)
        {
            let Some(record) = &child.review else {
                continue;
            };
            if child.live() || matches!(child.state.as_str(), "Queued" | "Waiting") {
                return Err("Wait for the pending review to finish.".into());
            }
            if record.disposition == "Dismissed" && record.decided.is_some() {
                continue;
            }
            required = true;
            if record.snapshot != self.snapshot {
                continue;
            }
            if record.disposition == "Changes requested" {
                return Err("Changes requested. Revise the patch and request a new review.".into());
            }
            // Failed or cancelled attempts cannot approve or permanently prevent a retry.
            if child.state != "Answered" {
                continue;
            }
            if record.decided.is_none() || record.disposition != "Approved" {
                return Err("Resolve the outstanding review before acceptance.".into());
            }
            if !record.independent()
                || !child.approved
                || child.base != j.base
                || record.author_publisher != review::publisher(&j.route, &record.author_publisher)
                || record.reviewer_publisher
                    != review::publisher(&child.route, &record.reviewer_publisher)
            {
                continue;
            }
            covered.extend(record.files.iter());
            ids.push(child.id.clone());
        }
        if required && !self.files.iter().all(|f| covered.contains(f)) {
            let missing = self.files.iter().filter(|f| !covered.contains(*f)).count();
            return Err(format!("Independent approval needed for {missing} of {} files. Review the current patch in Changes.", self.files.len()));
        }
        Ok(ids)
    }
}

// The caller holds the checkout mutex across all three steps.
pub fn refresh(core: &Host, j: &Job, p: &Project, wt: &Path, accept: bool) -> Result<()> {
    if j.state != "Review" || j.archived || j.removed || j.planner || j.review.is_some() {
        return Err("Finish the task before checking its patch.".into());
    }
    let mut next = automatic(p, j, wt);
    let previous = j.evidence.as_ref().filter(|e| e.same(&next));
    if let Some(old) = previous {
        next.suite = old.suite;
        next.exit = old.exit;
        next.result.clone_from(&old.result);
    }
    let mut blocked = None;
    if accept && next.problem.is_empty() && previous.is_none() {
        blocked =
            Some("New revision checked. Inspect the refreshed evidence before accepting.".into());
    }
    core.change(|d| {
        if d.verification.contains_key(&j.project) {
            return Err("Use the project verification review.".into());
        }
        let job = d.job(&j.id)?;
        if job.state != "Review" || job.archived || job.event != j.event {
            return Err("Task changed. Try again.".into());
        }
        let status = next.gate(d, d.project(&job.project)?, job);
        if let Err(reason) = &status {
            blocked = Some(reason.clone());
        }
        let accepting = accept && blocked.is_none();
        let label = if accepting {
            next.reviewed_by = status?;
            if next.reviewed_by.is_empty() {
                "Accepted · Checks passed without independent review"
            } else {
                "Verified · Checks and independent review passed"
            }
        } else if next.problem.is_empty() {
            "Patch checks passed"
        } else {
            "Patch checks failed"
        };
        let author = d.update(&j.id, if accepting { "Accepted" } else { "Review" }, label)?;
        if accepting {
            author.accepted_revision = Some(next.head.clone())
        }
        author.evidence = Some(next);
        Ok(())
    })?;
    if accept {
        if let Some(reason) = blocked {
            return Err(reason);
        }
    }
    Ok(())
}

// Read only bounded lines and discard raw output. A zero exit with no passing tests
// (including an all-skipped run) is insufficient to satisfy the suite policy.
#[cfg(any(test, not(feature = "webview")))]
fn passed_tests(suite: Suite, stdout: impl std::io::Read) -> std::io::Result<u64> {
    use std::io::{BufRead, BufReader, Read};
    let mut stream = BufReader::new(stdout);
    let mut line = Vec::new();
    let mut total = 0u64;
    loop {
        line.clear();
        if stream.by_ref().take(4096).read_until(b'\n', &mut line)? == 0 {
            break;
        }
        if !line.ends_with(b"\n") && line.len() == 4096 {
            stream.skip_until(b'\n')?;
            continue;
        }
        let Ok(text) = std::str::from_utf8(&line) else {
            continue;
        };
        let text = text.trim_end();
        match suite {
            Suite::Node => {
                if let Some(count) = text.strip_prefix("# pass ") {
                    total = count.parse().unwrap_or(0);
                }
            }
            Suite::Cargo => {
                if let Some((n, _)) = text
                    .strip_prefix("test result: ok. ")
                    .and_then(|s| s.split_once(" passed;"))
                {
                    total = total.saturating_add(n.parse().unwrap_or(0));
                }
            }
            Suite::Off => {}
        }
    }
    Ok(total)
}

#[cfg(any(test, not(feature = "webview")))]
pub(crate) const SUITE_TIMEOUT: Duration = Duration::from_secs(300);

#[cfg(any(test, not(feature = "webview")))]
pub(crate) fn suite_argv(suite: Suite, manifest: Option<&str>) -> Result<Vec<String>> {
    let mut args = match suite {
        Suite::Node if manifest.is_none() => vec!["node", "--test", "--test-reporter=tap"],
        Suite::Cargo => vec!["cargo", "test", "--locked", "--offline"],
        Suite::Node => return Err("Only Cargo accepts a manifest.".into()),
        Suite::Off => return Err("Select a test suite first.".into()),
    };
    if let Some(path) = manifest {
        args.extend(["--manifest-path", path]);
    }
    Ok(args.into_iter().map(String::from).collect())
}

#[cfg(any(test, not(feature = "webview")))]
pub(crate) fn run_suite(
    wt: &Path,
    suite: Suite,
    stop: &std::sync::atomic::AtomicBool,
    scratch: Option<&Path>,
    manifest: Option<&str>,
    timeout: Duration,
) -> Result<(i32, u64)> {
    let argv = suite_argv(suite, manifest)?;
    if stop.load(Ordering::Acquire) {
        return Err("Test run cancelled.".into());
    }
    let path = git::binary(&argv[0])?;
    if path.starts_with(wt) {
        return Err("Install the test runner outside this checkout.".into());
    }
    let mut cmd = git::hidden(path);
    cmd.env_remove("PRISM_SCRATCH");
    if let Some(private) = scratch {
        cmd.env("PRISM_SCRATCH", private)
            .env("TEMP", private)
            .env("TMP", private);
        if suite == Suite::Cargo {
            cmd.env("CARGO_TARGET_DIR", private.join("target"));
        }
    }
    let mut child = crate::runner::Managed(
        cmd.args(&argv[1..])
            .current_dir(wt)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(err)?,
    );
    let stdout = child.0.stdout.take().ok_or("Missing test output pipe.")?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    thread::spawn(move || {
        let _ = tx.send(passed_tests(suite, stdout));
    });
    let start = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err("Test run cancelled.".into());
        }
        if start.elapsed() >= timeout {
            return Err("Test command timed out after five minutes.".into());
        }
        if let Some(status) = child.0.try_wait().map_err(err)? {
            let code = status
                .code()
                .ok_or("Test command terminated without an exit code.")?;
            if code != 0 {
                return Ok((code, 0));
            }
            let count = rx
                .recv_timeout(Duration::from_secs(2))
                .map_err(|_| "Test output did not close.")?
                .map_err(err)?;
            if count == 0 {
                return Err(
                    "Exit 0 but no passing tests reported. Check test discovery and skipped tests."
                        .into(),
                );
            }
            return Ok((code, count));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(not(feature = "webview"))]
pub fn start_suite(core: &Host, id: &str, suite: Suite, snapshot: &str, head: &str) -> Result<()> {
    let _queue = core.queue.lock().map_err(err)?;
    let _git = core.git.lock().map_err(err)?;
    let (j, p) = {
        let db = core.db.lock().map_err(err)?;
        let j = db.job(id)?;
        if db.verification.contains_key(&j.project) || j.state != "Review" || j.archived {
            return Err("Wait for an available slot and a finished patch.".into());
        }
        let p = db.project(&j.project)?;
        db.ensure_source_free(id)?;
        db.check_verification_slot(p)?;
        (j.clone(), p.clone())
    };
    let wt = core.wt(id)?;
    let mut checked = inspect(&p, &j, &wt)?;
    if suite == Suite::Off
        || p.suite != suite
        || checked.head != head
        || checked.snapshot != snapshot
        || !checked.committed
    {
        return Err("Commit changes and check again before authorizing the test command.".into());
    }
    let (ctrl, pipes) = crate::chat::controls();
    let mut active = core.active.lock().map_err(err)?;
    if active.contains_key(id) {
        return Err("The task is still finishing.".into());
    }
    checked.suite = suite;
    let mut observation = crate::artifacts::Observation::start(&core.dir, &wt);
    observation.report.cleanup.tests = true;
    if observation.report.scratch.is_none() {
        return Err("Private test storage is unavailable.".into());
    }
    core.change(|d| {
        if d.verification.contains_key(&p.id) {
            return Err("Use project verification.".into());
        }
        d.check_verification_slot(d.project(&p.id)?)?;
        if d.job(id)?.state != "Review" || d.job(id)?.archived || d.project(&p.id)?.suite != suite {
            return Err("Test request changed.".into());
        }
        let task = d.update(id, "Testing", suite.label())?;
        task.evidence = Some(checked.clone());
        observation.report.record(task);
        Ok(())
    })?;
    active.insert(id.to_string(), ctrl);
    drop(active);
    let core = core.clone();
    thread::spawn(move || {
        let result = run_suite(
            &wt,
            suite,
            &pipes.stop,
            observation.report.scratch.as_deref(),
            None,
            SUITE_TIMEOUT,
        )
        .and_then(|code| {
            if !checked.same(&inspect(&p, &j, &wt)?) {
                return Err("Checkout changed during tests. Recheck before continuing.".into());
            }
            Ok(code)
        });
        checked.at = now();
        checked.exit = result.as_ref().ok().map(|v| v.0);
        checked.result = match result {
            Ok((0, n)) => format!("{} · {n} passed · Exit 0", suite.label()),
            Ok((code, _)) => format!("{} · Exit {code}", suite.label()),
            Err(e) => e,
        };
        let report = observation.finish(checked.exit == Some(0));
        let saved = core.change(|d| {
            let a = d.update(
                &j.id,
                "Review",
                "Test command finished. Inspect the result.",
            )?;
            a.evidence = Some(checked);
            let pending = a
                .observations
                .last_mut()
                .filter(|r| r.attempt == report.attempt)
                .ok_or("Test storage changed.")?;
            *pending = report;
            Ok(())
        });
        core.active.lock().unwrap().remove(&j.id);
        if let Err(e) = saved.and_then(|_| core.pump()) {
            let _ = core.app.emit("fault", e);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests;
