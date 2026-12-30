//! Native Windows releases are pairs of immutable GitHub assets. Keep both old
//! files until both replacements have been verified and installed.
use super::*;
use std::{fs, time::Duration};
const REPO: &str = "github.com/vvoffsec/Prism";
const FILES: [&str; 2] = ["prism.exe", "Prism-UI.exe"];

fn gh() -> Result<PathBuf> {
    let path = PathBuf::from(std::env::var_os("ProgramFiles").ok_or("Missing Program Files")?)
        .join("GitHub CLI/gh.exe");
    if !path.is_file() {
        return Err("Install GitHub CLI to verify Prism releases.".into());
    }
    Ok(path)
}
fn verify(dir: &Path, tag: &str) -> Result<()> {
    for file in FILES {
        let meta = fs::symlink_metadata(dir.join(file)).map_err(err)?;
        if !meta.is_file() || meta.len() == 0 {
            return Err("Missing release file.".into());
        }
        run(
            &gh()?,
            dir,
            &["release", "verify-asset", tag, file, "--repo", REPO],
        )
        .map_err(|_| format!("Could not verify {file}. The current desktop is unchanged."))?;
    }
    Ok(())
}
fn tag(version: &str) -> Result<String> {
    let target = Version::parse(version).map_err(err)?;
    if !target.pre.is_empty()
        || !target.build.is_empty()
        || target <= Version::parse(env!("CARGO_PKG_VERSION")).map_err(err)?
    {
        return Err("Expected a newer stable release.".into());
    }
    Ok(format!("v{target}"))
}
pub fn stage(version: &str) -> Result<PathBuf> {
    let tag = tag(version)?;
    let exe = std::env::current_exe().map_err(err)?;
    let root = exe.parent().ok_or("Missing install folder")?;
    if !root.join(FILES[1]).is_file() {
        return Err("Native Prism installation required.".into());
    }
    let temp = tempfile::Builder::new()
        .prefix(".prism-stage-")
        .tempdir_in(root)
        .map_err(err)?;
    run(
        &gh()?,
        temp.path(),
        &[
            "release",
            "download",
            &tag,
            "--repo",
            REPO,
            "--pattern",
            FILES[0],
            "--pattern",
            FILES[1],
        ],
    )
    .map_err(|_| {
        "No downloadable Windows pair. Check the Prism release and GitHub CLI.".to_string()
    })?;
    verify(temp.path(), &tag)?;
    // The helper is this installed host, never an unverified download.
    fs::copy(exe, temp.path().join("apply.exe")).map_err(err)?;
    Ok(temp.keep())
}
#[cfg(not(feature = "live-fixtures"))]
pub fn on_close(core: &Core) -> Result<()> {
    let db = core.db.lock().map_err(err)?;
    if let Some(u) = db.updates.get("Prism") {
        if let Some(dir) = &u.stage {
            git::hidden(dir.join("apply.exe"))
                .arg("--finish-upgrade")
                .arg(&u.version)
                .current_dir(dir)
                .spawn()
                .map_err(err)?;
        }
    }
    Ok(())
}
fn swap(root: &Path, dir: &Path) -> Result<()> {
    let mut saved = Vec::new();
    let result = (|| {
        for file in FILES {
            let from = root.join(file);
            let old = dir.join(format!("previous-{file}"));
            if old.exists() {
                return Err("Backup already exists.".to_string());
            }
            fs::rename(&from, &old).map_err(err)?;
            saved.push((old, from.clone()));
            fs::rename(dir.join(file), &from).map_err(err)?;
        }
        Ok(())
    })();
    if result.is_err() {
        for (old, path) in saved.into_iter().rev() {
            fs::rename(old, path)
                .map_err(|e| format!("Recovery files in {}. {e}", dir.display()))?;
        }
    }
    result
}
pub fn finish(version: &str) -> Result<()> {
    let exe = std::env::current_exe().map_err(err)?;
    let dir = exe.parent().ok_or("Missing stage")?;
    let root = dir.parent().ok_or("Missing desktop")?;
    if !exe.ends_with("apply.exe")
        || !dir
            .file_name()
            .is_some_and(|s| s.to_string_lossy().starts_with(".prism-stage-"))
    {
        return Err("Unexpected updater location.".into());
    }
    let profile = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Missing local data")?)
        .join("dev.prism.workspace");
    // Do not race a newly opened desktop or an outstanding worker.
    for _ in 0..50 {
        thread::sleep(Duration::from_millis(200));
        if let Ok(_lock) = crate::profile_lock(&profile) {
            if !Db::open(&profile)?
                .updates
                .get("Prism")
                .is_some_and(|u| u.version == version)
            {
                return Err("Upgrade cancelled.".into());
            }
            verify(dir, &tag(version)?)?;
            return swap(root, dir);
        }
    }
    Err("Prism is open. Retry after closing it.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pair_is_restored_if_second_install_fails() {
        let root = tempfile::tempdir().unwrap();
        let temp = tempfile::tempdir_in(root.path()).unwrap();
        for file in FILES {
            fs::write(root.path().join(file), "original").unwrap();
        }
        fs::write(temp.path().join(FILES[0]), "new").unwrap();
        assert!(swap(root.path(), temp.path()).is_err());
        for file in FILES {
            assert_eq!(fs::read(root.path().join(file)).unwrap(), b"original");
            fs::write(temp.path().join(file), "new").unwrap();
        }
        swap(root.path(), temp.path()).unwrap();
        for file in FILES {
            assert_eq!(fs::read(root.path().join(file)).unwrap(), b"new");
        }
    }
}
