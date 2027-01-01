//! One already approved verification operation. Queue admission, reinspection
//! of the worker/combination and durable intent belong to the caller.
use super::{
    audit, discovery,
    state::{Outcome, Revision, Status},
    storage::{self, Receipt},
    Check, Kind, Preparation,
};
use crate::{
    artifacts::cleanup::pin,
    err,
    git::{self, Git},
    integration::capture,
    review::diff::Snapshot,
    Result,
};
use runtime::Tools;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

mod runtime;
#[cfg(test)]
mod verification_run;

pub struct Request<'a> {
    pub repo: &'a Path,
    pub home: &'a Path,
    pub receipt: &'a Receipt,
    pub check: &'a Check,
    pub revision: &'a Revision,
    pub snapshot: &'a Snapshot,
    pub stop: &'a AtomicBool,
    pub original: bool,
    pub prepare: bool,
    pub low_space: bool,
}

#[derive(Debug)]
pub struct Report {
    pub paused_for_space: bool,
    pub outcome: Outcome,
    pub runtime: String,
    pub diagnostic: Option<String>,
    pub retained: bool,
}

pub fn runtime(check: &Check, repo: &Path, head: &str, stop: &AtomicBool) -> Result<String> {
    Ok(Tools::resolve(check, Git::new(repo, stop), head)?.stamp)
}

fn drain(mut stream: impl Read + Send + 'static) -> thread::JoinHandle<std::io::Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut data = Vec::new();
        (&mut stream)
            .take(audit::STREAM_LIMIT as u64 + 1)
            .read_to_end(&mut data)?;
        std::io::copy(&mut stream, &mut std::io::sink())?;
        Ok(data)
    })
}

struct Exit {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn output_truncated(out: &Exit) -> bool {
    out.stdout.len() > audit::STREAM_LIMIT || out.stderr.len() > audit::STREAM_LIMIT
}

fn launch(
    mut cmd: Command,
    stop: &AtomicBool,
    limit: Duration,
) -> std::result::Result<Exit, Status> {
    if stop.load(Ordering::Acquire) {
        return Err(Status::Interrupted);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let (mut child, job) =
        prism_disposition::process::spawn(&mut cmd).map_err(|_| Status::Setup)?;
    let out = drain(child.stdout.take().unwrap());
    let diag = drain(child.stderr.take().unwrap());
    let start = Instant::now();
    let status = loop {
        if stop.load(Ordering::Acquire) || start.elapsed() >= limit {
            break None;
        }
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(_) => break None,
        }
    };
    drop(job);
    let _ = child.wait();
    let stdout = out.join();
    let stderr = diag.join();
    let status = status.ok_or(Status::Interrupted)?;
    let (Ok(Ok(stdout)), Ok(Ok(stderr))) = (stdout, stderr) else {
        return Err(Status::Incomplete);
    };
    Ok(Exit {
        code: status.code(),
        stdout,
        stderr,
    })
}

const SOURCE_LIMIT: usize = 64 << 20;
type Files = BTreeMap<String, [u8; 32]>;

fn materialize(g: Git, head: &str, source: &Path) -> Result<Files> {
    use sha2::{Digest, Sha256};
    let tree = capture::tree(g, head)?;
    capture::check_names(tree.keys())?;
    let mut input = String::new();
    for entry in tree.values() {
        input.push_str(&entry.blob);
        input.push('\n')
    }
    let data = g.bytes(&["cat-file", "--batch"], input.as_bytes(), SOURCE_LIMIT)?;
    let mut bytes = data.as_slice();
    let mut files = Files::new();
    for (path, entry) in tree {
        if g.stop.load(Ordering::Acquire) {
            return Err("Stopped.".into());
        }
        let i = bytes
            .iter()
            .position(|b| *b == b'\n')
            .ok_or("Missing blob.")?;
        let n = std::str::from_utf8(&bytes[..i])
            .map_err(err)?
            .strip_prefix(&format!("{} blob ", entry.blob))
            .and_then(|s| s.parse::<usize>().ok())
            .ok_or("Invalid blob.")?;
        bytes = &bytes[i + 1..];
        if bytes.get(n) != Some(&b'\n') {
            return Err("Truncated blob.".into());
        }
        let file = source.join(&path);
        let mut dirs = Vec::new();
        let mut dir = source.to_path_buf();
        for part in path.split('/').take(path.split('/').count() - 1) {
            dir.push(part);
            match fs::create_dir(&dir) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                other => other.map_err(err)?,
            }
            dirs.push(pin(&dir)?);
        }
        fs::File::create_new(&file)
            .map_err(err)?
            .write_all(&bytes[..n])
            .map_err(err)?;
        files.insert(path, Sha256::digest(&bytes[..n]).into());
        bytes = &bytes[n + 1..];
    }
    if !bytes.is_empty() {
        return Err("Unexpected Git data.".into());
    }
    Ok(files)
}

fn regular(source: &Path, path: &str) -> Result<fs::File> {
    let mut dir = source.to_path_buf();
    let mut dirs = Vec::new();
    for part in path.split('/').take(path.split('/').count() - 1) {
        dir.push(part);
        dirs.push(pin(&dir)?);
    }
    let path = source.join(path);
    let file = fs::File::options()
        .read(true)
        .share_mode(1)
        .custom_flags(0x00200000)
        .open(&path)
        .map_err(err)?;
    let m = file.metadata().map_err(err)?;
    if !m.is_file()
        || m.file_attributes() & 0x400 != 0
        || winapi_util::file::information(&file)
            .map_err(err)?
            .number_of_links()
            != 1
        || dunce::canonicalize(&path).map_err(err)? != path
    {
        return Err("Unsupported private link or alias.".into());
    }
    Ok(file)
}

fn verify(source: &Path, files: &Files) -> Result<()> {
    use sha2::{Digest, Sha256};
    let mut left = SOURCE_LIMIT as u64;
    for (path, digest) in files {
        let file = regular(source, path)?;
        let mut hash = Sha256::new();
        let read = std::io::copy(&mut file.take(left + 1), &mut hash).map_err(err)?;
        left = left.checked_sub(read).ok_or("Private source grew.")?;
        if hash.finalize().as_slice() != digest {
            return Err("Private source changed.".into());
        }
    }
    Ok(())
}

fn validate_package(pkg: &Value) -> Result<()> {
    if !pkg.is_object() || pkg.get("workspaces").is_some() || pkg.get("overrides").is_some() {
        return Err("Review workspace dependencies manually.".into());
    }
    for key in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        if let Some(deps) = pkg.get(key) {
            for spec in deps
                .as_object()
                .ok_or("Invalid package metadata.")?
                .values()
            {
                if !spec.as_str().is_some_and(|s| !s.contains([':', '/', '\\'])) {
                    return Err("Unsupported indirect package source.".into());
                }
            }
        }
    }
    Ok(())
}

fn validate_lock(bytes: &[u8]) -> Result<()> {
    let lock: Value = serde_json::from_slice(bytes).map_err(err)?;
    if !matches!(lock["lockfileVersion"].as_u64(), Some(2 | 3)) {
        return Err("Use a current tracked npm lock.".into());
    }
    for (path, pkg) in lock["packages"]
        .as_object()
        .ok_or("Missing package inventory.")?
    {
        validate_package(pkg)?;
        if path.is_empty() {
            continue;
        }
        if !path.starts_with("node_modules/")
            || path.contains(['\\', ':'])
            || path.split('/').any(|p| matches!(p, "" | "." | ".."))
            || !pkg["resolved"].as_str().is_some_and(|url| {
                url.starts_with("https://registry.npmjs.org/") && url.ends_with(".tgz")
            })
            || !pkg["integrity"]
                .as_str()
                .is_some_and(|s| s.starts_with("sha512-"))
        {
            return Err("Only integrity-pinned registry archives can be prepared offline.".into());
        }
    }
    Ok(())
}

fn relative(cwd: &str, path: &str) -> String {
    if cwd == "." {
        path.into()
    } else {
        format!("{cwd}/{path}")
    }
}

// Check the original report, before removing private prefixes for the audit.
// Absolute names have exactly one interpretation. Relative names start at cwd.
fn owned_report(
    kind: Kind,
    source: &Path,
    cwd: &str,
    tracked: &BTreeSet<String>,
    bytes: &[u8],
) -> bool {
    let Ok(report) = serde_json::from_slice::<Value>(bytes) else {
        return false;
    };
    let prefix = format!("{}/", source.display()).replace('\\', "/");
    let owned = |value: &Value| {
        value.as_str().is_some_and(|raw| {
            let path = raw.replace('\\', "/");
            if let Some(rel) = path.strip_prefix(&prefix) {
                super::contains(cwd, rel) && tracked.contains(rel)
            } else {
                tracked.contains(&relative(cwd, &path))
            }
        })
    };
    if kind != Kind::Playwright {
        return report["testResults"]
            .as_array()
            .is_some_and(|files| files.iter().all(|f| owned(&f["name"])));
    }
    let Some(suites) = report["suites"].as_array() else {
        return false;
    };
    let mut pending = suites.iter().collect::<Vec<_>>();
    while let Some(suite) = pending.pop() {
        if !owned(&suite["file"]) {
            return false;
        }
        if let Some(children) = suite["suites"].as_array() {
            pending.extend(children)
        }
        if let Some(specs) = suite["specs"].as_array() {
            if specs.iter().any(|s| !owned(&s["file"])) {
                return false;
            }
        }
    }
    true
}

fn evaluate(
    kind: Kind,
    source: &Path,
    cwd: &str,
    tracked: &BTreeSet<String>,
    output: audit::Output<'_>,
) -> (Outcome, Option<String>) {
    let prefix = format!("{}\\", source.display());
    let clean = |bytes: &[u8]| {
        std::str::from_utf8(bytes).ok().map(|s| {
            s.replace(&prefix.replace('\\', "\\\\"), "")
                .replace(&prefix, "")
                .replace(&prefix.replace('\\', "/"), "")
        })
    };
    let stdout = clean(output.stdout);
    let stderr = clean(output.stderr);
    let mut out = audit::Output {
        stdout: stdout.as_ref().map_or(output.stdout, |s| s.as_bytes()),
        stderr: stderr.as_ref().map_or(output.stderr, |s| s.as_bytes()),
        ..output
    };
    if matches!(kind, Kind::Jest | Kind::Vitest | Kind::Playwright) {
        if !owned_report(kind, source, cwd, tracked, output.stdout) {
            out.truncated = true;
        }
    }
    audit::evaluate(kind, out, tracked)
}

const FULL: Duration = Duration::from_secs(20 * 60);
const QUICK: Duration = Duration::from_secs(5 * 60);

fn deadline(kind: Kind) -> Duration {
    match kind {
        Kind::CargoFmt | Kind::CargoCheck | Kind::Blood => QUICK,
        Kind::CargoTest => Duration::from_secs(45 * 60),
        _ => FULL,
    }
}

fn prepare(
    req: &Request,
    tools: &Tools,
    root: &Path,
    source: &Path,
    files: &Files,
    current: &dyn Fn() -> bool,
) -> std::result::Result<(), Status> {
    let check = req.check;
    if check.preparation == Preparation::None {
        return Ok(());
    }
    let cwd = &check.cwd;
    if !req.prepare
        || check.preparation != Preparation::NpmOffline
        || files.keys().any(|p| {
            p.split('/').any(|s| s.eq_ignore_ascii_case("node_modules"))
                || p.split('/').any(|s| {
                    s.eq_ignore_ascii_case(".npmrc")
                        || s.eq_ignore_ascii_case("npm-shrinkwrap.json")
                })
        })
    {
        return Err(Status::Setup);
    }
    for path in files.keys().filter(|p| {
        p.rsplit('/')
            .next()
            .is_some_and(|f| f.eq_ignore_ascii_case("package.json"))
    }) {
        let dir = path.rsplit_once('/').map_or(".", |p| p.0);
        if super::contains(dir, cwd) {
            let pkg: Value =
                serde_json::from_slice(&fs::read(source.join(path)).map_err(|_| Status::Setup)?)
                    .map_err(|_| Status::Setup)?;
            validate_package(&pkg).map_err(|_| Status::Setup)?;
        }
    }
    let lock = relative(cwd, "package-lock.json");
    if !files.contains_key(&lock) {
        return Err(Status::Setup);
    }
    validate_lock(&fs::read(source.join(lock)).map_err(|_| Status::Setup)?)
        .map_err(|_| Status::Setup)?;
    let mut cmd = tools.command(&source.join(cwd), root);
    cmd.arg(tools.npm.as_ref().ok_or(Status::Setup)?).args([
        "ci",
        "--offline",
        "--ignore-scripts",
        "--no-audit",
        "--no-fund",
    ]);
    if !current() {
        return Err(Status::Interrupted);
    }
    let out = launch(cmd, req.stop, FULL)?;
    if out.code != Some(0) || output_truncated(&out) {
        return Err(Status::Setup);
    }
    regular(source, &relative(cwd, &check.argv[1])).map_err(|_| Status::Setup)?;
    Ok(())
}

fn inspect(req: &Request) -> Result<String> {
    let r = req.revision;
    let g = Git::new(req.repo, req.stop);
    let head = if req.original { &r.base } else { &r.head };
    if r.patch.is_empty()
        || r.patch != req.snapshot.id
        || r.head.is_empty()
        || r.tree.is_empty()
        || ![&r.base, &r.head]
            .iter()
            .all(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
        || g.text(&["rev-parse", "--verify", &format!("{}^{{tree}}", r.head)])? != r.tree
    {
        return Err("Source identity changed.".into());
    }
    audit::guard(req.snapshot)?;
    let inventory = discovery::scan(req.repo, head, req.stop)?;
    if inventory.head != *head
        || req.check.blocked.is_some()
        || !inventory.checks.contains(req.check)
    {
        return Err("Check definition changed.".into());
    }
    if matches!(
        req.check.kind,
        Kind::CargoCheck | Kind::CargoTest | Kind::CargoFmt
    ) && inventory
        .files
        .iter()
        .any(|p| matches!(p.as_str(), "rust-toolchain" | "rust-toolchain.toml"))
    {
        return Err("Review pinned toolchain manually.".into());
    }
    Ok(inventory.head)
}

fn attempt(
    req: &Request,
    report: &mut Report,
    free_space: &dyn Fn() -> Option<u64>,
    current: &dyn Fn() -> bool,
) -> std::result::Result<(), Status> {
    let setup = |_: String| Status::Setup;
    if req.stop.load(Ordering::Acquire) {
        return Err(Status::Interrupted);
    }
    let head = inspect(req).map_err(setup)?;
    let _pins = req.receipt.verify(req.home).map_err(setup)?;
    if !storage::allowed(free_space(), req.low_space) {
        report.paused_for_space = true;
        return Err(Status::Setup);
    }
    let root = req.receipt.path(req.home);
    if fs::read_dir(&root)
        .map_err(|_| Status::Setup)?
        .next()
        .is_some()
    {
        return Err(Status::Setup);
    }
    let check = req.check;
    let tools = Tools::resolve(check, Git::new(req.repo, req.stop), &head).map_err(setup)?;
    report.runtime = tools.stamp.clone();
    let source = root.join("source");
    for dir in [&source, &root.join("temp"), &root.join("target")] {
        fs::create_dir(dir).map_err(|_| Status::Setup)?;
    }
    let _source = pin(&source).map_err(setup)?;
    let files = materialize(Git::new(req.repo, req.stop), &head, &source).map_err(setup)?;
    verify(&source, &files).map_err(setup)?;
    if check.preparation != Preparation::None {
        prepare(req, &tools, &root, &source, &files, current)?;
        verify(&source, &files).map_err(|_| Status::Incomplete)?;
    }
    let mut cmd = tools.command(&source.join(&check.cwd), &root);
    cmd.args(&check.argv[1..]);
    let limit = deadline(check.kind);
    if !current() {
        return Err(Status::Interrupted);
    }
    let exit = launch(cmd, req.stop, limit)?;
    let output = audit::Output {
        stdout: &exit.stdout,
        stderr: &exit.stderr,
        success: exit.code == Some(0),
        truncated: output_truncated(&exit),
        ..Default::default()
    };
    (report.outcome, report.diagnostic) = evaluate(
        check.kind,
        &source,
        &check.cwd,
        &files.keys().cloned().collect(),
        output,
    );
    report.outcome.code = exit.code;
    let stderr = String::from_utf8_lossy(&exit.stderr);
    if matches!(check.kind, Kind::CargoCheck | Kind::CargoTest)
        && report.outcome.status == Status::Failed
        && exit.stdout.is_empty()
        && exit.code == Some(101)
        && !output_truncated(&exit)
        && ((stderr.starts_with("error: no matching package named ")
            && stderr.contains("offline mode"))
            || (stderr.starts_with("error: failed to download ")
                && stderr
                    .contains("attempting to make an HTTP request, but --offline was specified")))
    {
        report.outcome.status = Status::Setup;
        report.diagnostic = Some("Prepare the missing Cargo dependency manually.".into());
    }
    if report.outcome.status == Status::Passed
        && (verify(&source, &files).is_err()
            || runtime(check, req.repo, &head, req.stop).as_ref() != Ok(&report.runtime)
            || inspect(req).is_err())
    {
        return Err(Status::Incomplete);
    }
    Ok(())
}

pub fn execute(req: Request<'_>) -> Report {
    let home = req.home;
    execute_checked(req, &|| storage::free_space(home), &|| true)
}

pub(super) fn execute_checked(
    req: Request<'_>,
    free_space: &dyn Fn() -> Option<u64>,
    current: &dyn Fn() -> bool,
) -> Report {
    let start = Instant::now();
    let mut report = Report {
        paused_for_space: false,
        outcome: Outcome::default(),
        runtime: String::new(),
        diagnostic: None,
        retained: true,
    };
    let result = attempt(&req, &mut report, free_space, current);
    if let Err(status) = result {
        report.outcome.status = if req.stop.load(Ordering::Acquire) {
            Status::Interrupted
        } else {
            status
        };
        report.diagnostic = Some(
            match report.outcome.status {
                Status::Interrupted => "Verification stopped or timed out.",
                Status::Setup if matches!(req.check.kind, Kind::Blood | Kind::NativeBuild) => {
                    "Review the Blood toolchain, tracked lock and pinned offline cache."
                }
                Status::Setup if req.check.preparation != Preparation::None => {
                    "Review preparation permission, the package lock and offline cache."
                }
                Status::Setup => "Check the approved inputs, storage and installed tools.",
                _ => "Private source, report or runtime could not be verified.",
            }
            .into(),
        );
    }
    if report.outcome.status == Status::Passed {
        if req.stop.load(Ordering::Acquire) || !current() {
            report.outcome.status = Status::Interrupted;
        } else {
            report.retained = req.receipt.reclaim(req.home).is_err();
        }
    }
    report.outcome.elapsed_ms = start.elapsed().as_millis() as u64;
    report
}
