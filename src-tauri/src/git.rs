use crate::{err, Result};
use std::{
    path::{Path, PathBuf},
    process::Command,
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
pub(crate) fn run(repo: &Path, args: &[&str]) -> Result<String> {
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
    let out = cmd
        .current_dir(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(["-c", "core.hooksPath=NUL", "-c", "core.fsmonitor=false"])
        .args(args)
        .output()
        .map_err(err)?;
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
pub fn path(p: &Path) -> Result<&str> {
    p.to_str().ok_or("Path must be valid Unicode".into())
}
pub fn identity(dir: &Path) -> Result<(PathBuf, PathBuf)> {
    let common = run(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .map_err(|_| "Choose a trusted Git repository with a commit.")?;
    let root = run(dir, &["rev-parse", "--show-toplevel"])?;
    Ok((
        dunce::canonicalize(root).map_err(err)?,
        dunce::canonicalize(common).map_err(err)?,
    ))
}
pub fn head(dir: &Path) -> Result<String> {
    run(dir, &["rev-parse", "--verify", "HEAD^{commit}"])
        .map_err(|_| "Create the first Git commit before starting a thread.".into())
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
    let actual = dunce::canonicalize(wt).map_err(err)?;
    if actual != wt || actual == repo || identity(wt)?.1 != identity(repo)?.1 {
        return Err("Worktree identity changed.".into());
    }
    let listing = run(repo, &["worktree", "list", "--porcelain", "-z"])?;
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
        if matches && run(wt, &["symbolic-ref", "--short", "HEAD"])? == branch {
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
    if !run(
        wt,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored",
            "--ignore-submodules=none",
        ],
    )?
    .is_empty()
    {
        return Err(
            "Checkout contains modified, untracked or ignored files. Preserve them first.".into(),
        );
    }
    run(repo, &["worktree", "remove", path(wt)?])?;
    Ok(())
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
