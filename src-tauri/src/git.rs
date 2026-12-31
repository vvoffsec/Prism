use crate::{err, Result};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

pub fn binary(name: &str) -> Result<PathBuf> {
    let paths = std::env::var_os("PATH").ok_or("Missing PATH")?;
    std::env::split_paths(&paths)
        .filter(|p| p.is_absolute())
        .map(|p| p.join(format!("{name}.exe")))
        .find(|p| p.is_file())
        .and_then(|p| dunce::canonicalize(p).ok())
        .ok_or_else(|| format!("Install {name} and restart Prism."))
}
pub fn hidden(exe: impl AsRef<Path>) -> Command {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new(exe.as_ref());
    cmd.creation_flags(0x08000000);
    cmd
}
pub(crate) fn transport(repo: &Path) -> Result<Command> {
    let mut cmd = hidden(binary("git")?);
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
    ] {
        cmd.env_remove(key);
    }
    cmd.current_dir(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0");
    Ok(cmd)
}
fn command(repo: &Path) -> Result<Command> {
    let mut cmd = transport(repo)?;
    cmd.args(["-c", "core.hooksPath=NUL", "-c", "core.fsmonitor=false"]);
    Ok(cmd)
}
pub(crate) fn run(repo: &Path, args: &[&str]) -> Result<String> {
    let out = command(repo)?.args(args).output().map_err(err)?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr)
            .trim()
            .chars()
            .take(600)
            .collect());
    }
    String::from_utf8(out.stdout)
        .map(|s| s.trim_end_matches(['\n', '\r']).to_owned())
        .map_err(err)
}

#[derive(Clone, Copy)]
pub(crate) struct Git<'a> {
    pub dir: &'a Path,
    pub stop: &'a AtomicBool,
    pub index: Option<&'a Path>,
    pub env: &'a [(&'a str, &'a str)],
}

fn pipe(reader: impl Read + Send + 'static, cap: usize) -> thread::JoinHandle<Result<Vec<u8>>> {
    thread::spawn(move || {
        let mut data = Vec::new();
        reader
            .take(cap as u64 + 1)
            .read_to_end(&mut data)
            .map_err(err)?;
        if data.len() > cap {
            return Err("Git output exceeded the limit. Split the changes.".into());
        }
        Ok(data)
    })
}

impl<'a> Git<'a> {
    pub fn new(dir: &'a Path, stop: &'a AtomicBool) -> Self {
        Self {
            dir,
            stop,
            index: None,
            env: &[],
        }
    }
    // Keep bytes intact for -z records and merge-tree's nonzero conflict status.
    // Diagnostics can contain private data. Do not pass stderr into saved state.
    pub fn raw(&self, args: &[&str], input: &[u8], cap: usize) -> Result<(i32, Vec<u8>)> {
        if self.stop.load(Ordering::Acquire) {
            return Err("Git operation cancelled.".into());
        }
        let mut cmd = command(self.dir)?;
        if let Some(index) = self.index {
            cmd.env("GIT_INDEX_FILE", index);
        }
        cmd.env("GIT_NO_REPLACE_OBJECTS", "1")
            .envs(self.env.iter().copied())
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_LITERAL_PATHSPECS", "1")
            .env_remove("GIT_PREFIX")
            .env_remove("GIT_EXTERNAL_DIFF")
            .env_remove("GIT_DIFF_OPTS")
            .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
            .args([
                "-c",
                "core.splitIndex=false",
                "-c",
                "core.untrackedCache=false",
            ])
            .args(args);
        run_bounded(cmd, input, cap, self.stop, false)
    }
}

// Both Git and the installed GitHub CLI need cancellable, capped pipes.
// Command construction stays separate. Only local reads override hooks.
pub(crate) fn bounded(
    cmd: Command,
    input: &[u8],
    cap: usize,
    stop: &AtomicBool,
) -> Result<(i32, Vec<u8>)> {
    run_bounded(cmd, input, cap, stop, true)
}

fn run_bounded(
    mut cmd: Command,
    input: &[u8],
    cap: usize,
    stop: &AtomicBool,
    publication: bool,
) -> Result<(i32, Vec<u8>)> {
    if stop.load(Ordering::Acquire) {
        return Err("Operation cancelled.".into());
    }
    cmd.stdin(if input.is_empty() {
        Stdio::null()
    } else {
        Stdio::piped()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    // Hold the private job until every exit path, including timeout and
    // cancellation. Local read helpers still use the ordinary spawn path.
    let (child, _job) = if publication {
        let (child, job) = prism_disposition::process::spawn(&mut cmd).map_err(err)?;
        (child, Some(job))
    } else {
        (cmd.spawn().map_err(err)?, None)
    };
    let mut child = crate::runner::Managed(child);
    let write = child.0.stdin.take().map(|mut stdin| {
        let input = input.to_vec();
        thread::spawn(move || stdin.write_all(&input))
    });
    let out = pipe(child.0.stdout.take().unwrap(), cap);
    let diag = pipe(child.0.stderr.take().unwrap(), 64 * 1024);
    let start = Instant::now();
    loop {
        if stop.load(Ordering::Acquire) || start.elapsed() > Duration::from_secs(30) {
            return Err("Git operation cancelled or timed out.".into());
        }
        if write.as_ref().is_none_or(thread::JoinHandle::is_finished)
            && out.is_finished()
            && diag.is_finished()
        {
            if let Some(status) = child.0.try_wait().map_err(err)? {
                let bytes = out.join().map_err(|_| "Git output failed.")??;
                diag.join().map_err(|_| "Git diagnostics failed.")??;
                if let Some(write) = write {
                    write
                        .join()
                        .map_err(|_| "Git input failed.")?
                        .map_err(err)?;
                }
                return Ok((status.code().ok_or("Git stopped unexpectedly.")?, bytes));
            }
        }
        thread::sleep(Duration::from_millis(2));
    }
}

impl Git<'_> {
    pub fn bytes(&self, args: &[&str], input: &[u8], cap: usize) -> Result<Vec<u8>> {
        let (status, bytes) = self.raw(args, input, cap)?;
        if status != 0 {
            return Err(format!(
                "Git {} failed (exit {status}).",
                args.first().unwrap_or(&"command")
            ));
        }
        Ok(bytes)
    }
    pub fn text(&self, args: &[&str]) -> Result<String> {
        let bytes = self.bytes(args, &[], 2 * 1024 * 1024)?;
        if args
            .iter()
            .copied()
            .take_while(|s| *s != "--")
            .any(|s| s == "-z")
            && !bytes.is_empty()
            && bytes.last() != Some(&0)
        {
            return Err("Incomplete Git record.".into());
        }
        String::from_utf8(bytes)
            .map(|s| s.trim_end_matches(['\n', '\r']).to_owned())
            .map_err(err)
    }
}
pub fn path(p: &Path) -> Result<&str> {
    p.to_str().ok_or("Path must be valid Unicode".into())
}
pub fn identity(dir: &Path) -> Result<(PathBuf, PathBuf)> {
    identity_with(dir, run)
}
fn identity_with(
    dir: &Path,
    read: impl Fn(&Path, &[&str]) -> Result<String>,
) -> Result<(PathBuf, PathBuf)> {
    let identity = read(
        dir,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ],
    )
    .map_err(|_| "Choose a trusted Git repository with a commit.")?;
    let (root, common) = identity
        .split_once('\n')
        .ok_or("Missing project identity.")?;
    Ok((
        dunce::canonicalize(root).map_err(err)?,
        dunce::canonicalize(common).map_err(err)?,
    ))
}
pub fn head(dir: &Path) -> Result<String> {
    run(dir, &["rev-parse", "--verify", "HEAD^{commit}"])
        .map_err(|_| "Create the first Git commit before starting a task.".into())
}
pub fn add(repo: &Path, wt: &Path, branch: &str, base: &str) -> Result<()> {
    if wt.exists() || wt.starts_with(repo) {
        return Err("Choose a separate, unused worktree path.".into());
    }
    run(repo, &["worktree", "add", "-b", branch, path(wt)?, base])?;
    verify(repo, wt, branch)?;
    if head(wt)? != base {
        return Err("Unexpected worktree base. Launch cancelled.".into());
    }
    Ok(())
}
pub fn verify(repo: &Path, wt: &Path, branch: &str) -> Result<()> {
    verify_with(repo, wt, branch, &identity(repo)?.1, run)
}
impl Git<'_> {
    pub fn verify(&self, repo: &Path, common: &Path, branch: &str) -> Result<()> {
        let read = |p: &Path, args: &[&str]| Git::new(p, self.stop).text(args);
        if identity_with(repo, read)? != (repo.to_owned(), common.to_owned()) {
            return Err("Project identity changed.".into());
        }
        verify_with(repo, self.dir, branch, common, read)
    }
}
fn verify_with(
    repo: &Path,
    wt: &Path,
    branch: &str,
    expected: &Path,
    read: impl Fn(&Path, &[&str]) -> Result<String> + Copy,
) -> Result<()> {
    let actual = dunce::canonicalize(wt).map_err(err)?;
    let (root, common) = identity_with(wt, read)?;
    if actual != wt || actual == repo || root != wt || common != expected {
        return Err("Worktree identity changed.".into());
    }
    let listing = read(repo, &["worktree", "list", "--porcelain", "-z"])?;
    for row in listing.split("\0\0") {
        let mut fields = row.split('\0');
        let Some(p) = fields.next().and_then(|x| x.strip_prefix("worktree ")) else {
            continue;
        };
        if dunce::canonicalize(p).ok().as_ref() != Some(&actual) {
            continue;
        }
        let mut matches = false;
        for f in fields {
            if f.starts_with("locked") || f.starts_with("prunable") {
                return Err("Worktree locked or stale.".into());
            }
            if f == format!("branch refs/heads/{branch}") {
                matches = true;
            }
        }
        if matches && read(wt, &["symbolic-ref", "--short", "HEAD"])? == branch {
            return Ok(());
        }
    }
    Err("Missing or mismatched worktree. Check Git before continuing.".into())
}
pub fn status(wt: &Path, base: &str) -> Result<String> {
    let list = run(
        wt,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    )?;
    let diff = run(
        wt,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--stat",
            base,
            "--",
        ],
    )?;
    Ok(format!("{}\n{}", diff, list.replace('\0', "\n"))
        .trim()
        .chars()
        .take(8000)
        .collect())
}
pub fn remove(repo: &Path, wt: &Path, branch: &str) -> Result<()> {
    verify(repo, wt, branch)?;
    let stop = AtomicBool::new(false);
    Git::new(wt, &stop).remove_clean(repo, || verify(repo, wt, branch))
}

impl Git<'_> {
    // The ignored-file scan can be slow. Recheck the expected owner after
    // that scan, immediately before Git's own non-forced worktree removal.
    pub(crate) fn remove_clean(
        &self,
        repo: &Path,
        verify_owner: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        if !self
            .text(&[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--ignored",
                "--ignore-submodules=none",
            ])?
            .is_empty()
        {
            return Err(
                "Checkout contains modified, untracked or ignored files. Preserve them first."
                    .into(),
            );
        }
        verify_owner()?;
        Git::new(repo, self.stop).text(&["worktree", "remove", path(self.dir)?])?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn parallel_worktrees_keep_source_and_reject_unsafe_cleanup() {
        let d = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(d.path()).unwrap();
        let repo = root.join("Vellum résumé");
        fs::create_dir(&repo).unwrap();
        assert!(identity(&repo).is_err());
        run(&repo, &["init", "-b", "main"]).unwrap();
        assert!(head(&repo).is_err());
        fs::write(repo.join(".gitignore"), "ignored\n").unwrap();
        fs::write(repo.join("note"), "base").unwrap();
        run(&repo, &["add", "."]).unwrap();
        run(
            &repo,
            &[
                "-c",
                "user.name=Prism",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-m",
                "Base",
            ],
        )
        .unwrap();
        let base = head(&repo).unwrap();
        fs::write(repo.join("note"), "source edit").unwrap();
        let before = status(&repo, &base).unwrap();
        let a = root.join("a space");
        let b = root.join("b");
        add(&repo, &a, "prism/a", &base).unwrap();
        add(&repo, &b, "prism/b", &base).unwrap();
        assert_eq!(identity(&a).unwrap().1, identity(&repo).unwrap().1);
        assert!(add(&repo, &a, "prism/a", &base).is_err());
        assert!(verify(&repo, &a, "prism/b").is_err());
        fs::write(a.join("note"), "left").unwrap();
        fs::write(b.join("note"), "right").unwrap();
        assert_eq!(fs::read_to_string(a.join("note")).unwrap(), "left");
        assert_eq!(status(&repo, &base).unwrap(), before);
        assert!(remove(&repo, &a, "prism/a").is_err());
        fs::write(a.join("note"), "base").unwrap();
        fs::write(a.join("ignored"), "keep").unwrap();
        assert!(remove(&repo, &a, "prism/a").is_err());
        fs::remove_file(a.join("ignored")).unwrap();
        run(&repo, &["worktree", "lock", path(&a).unwrap()]).unwrap();
        assert!(remove(&repo, &a, "prism/a").is_err());
        run(&repo, &["worktree", "unlock", path(&a).unwrap()]).unwrap();
        remove(&repo, &a, "prism/a").unwrap();
        assert!(verify(&repo, &a, "prism/a").is_err());
        assert!(run(&repo, &["rev-parse", "--verify", "prism/a"]).is_ok());
    }
}
