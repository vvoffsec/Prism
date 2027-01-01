//! Resolve installed tools without asking rustup, npm or Blood to install anything.
use super::*;
use sha2::{Digest, Sha256};
use std::{env, ffi::OsString};

pub(super) struct Tools {
    pub exe: PathBuf,
    pub npm: Option<PathBuf>,
    pub stamp: String,
    env: BTreeMap<String, OsString>,
}

fn home(key: &str, default: &str) -> Result<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .or_else(|| env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(default)))
        .filter(|p| p.is_absolute())
        .ok_or("Unknown tool home.".into())
}

fn installed_cargo(files: &mut Vec<PathBuf>) -> Result<PathBuf> {
    let cargo = git::binary("cargo")?;
    let rustup = cargo.with_file_name("rustup.exe");
    if !rustup.try_exists().map_err(err)? {
        return Ok(cargo);
    }
    let base = home("RUSTUP_HOME", ".rustup")?;
    let settings = base.join("settings.toml");
    let data = fs::read_to_string(&settings).map_err(err)?;
    let parsed = data.parse::<toml::Table>().map_err(err)?;
    let name = env::var("RUSTUP_TOOLCHAIN")
        .ok()
        .or_else(|| {
            parsed
                .get("default_toolchain")?
                .as_str()
                .map(str::to_string)
        })
        .filter(|n| {
            !n.is_empty()
                && n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                && !n.starts_with('.')
        })
        .ok_or("Unknown Rust toolchain.")?;
    files.extend([cargo, settings]);
    let dir = base.join("toolchains").join(name);
    files.push(dir.join("lib/rustlib/multirust-channel-manifest.toml"));
    Ok(dir.join("bin/cargo.exe"))
}

impl Tools {
    pub fn resolve(check: &Check) -> Result<Self> {
        let mut files = Vec::new();
        let mut npm = None;
        let mut vars = BTreeMap::<String, OsString>::new();
        for key in [
            "PATH",
            "SystemRoot",
            "WINDIR",
            "ComSpec",
            "PATHEXT",
            "ProgramFiles",
            "ProgramFiles(x86)",
            "ProgramData",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "HOMEDRIVE",
            "HOMEPATH",
            "PROCESSOR_ARCHITECTURE",
            "NUMBER_OF_PROCESSORS",
            "INCLUDE",
            "LIB",
            "LIBPATH",
            "VCINSTALLDIR",
            "WindowsSdkDir",
            "WindowsSDKVersion",
            "CARGO_HOME",
            "RUSTUP_HOME",
            "PLAYWRIGHT_BROWSERS_PATH",
            "BLOOD_CACHE_DIR",
        ] {
            if let Some(v) = env::var_os(key) {
                vars.insert(key.into(), v);
            }
        }
        let exe = match check.kind {
            Kind::CargoCheck | Kind::CargoTest | Kind::CargoFmt => {
                let cargo = installed_cargo(&mut files)?;
                let bin = cargo.parent().ok_or("Missing Cargo location.")?;
                let paths = env::split_paths(vars.get("PATH").ok_or("Missing PATH.")?);
                let path =
                    env::join_paths(std::iter::once(bin.to_owned()).chain(paths)).map_err(err)?;
                vars.insert("PATH".into(), path);
                files.push(bin.join("rustc.exe"));
                vars.insert("RUSTC".into(), bin.join("rustc.exe").into());
                if check.kind == Kind::CargoFmt {
                    files.extend([bin.join("rustfmt.exe"), bin.join("cargo-fmt.exe")]);
                }
                if check.kind == Kind::CargoTest {
                    files.push(bin.join("rustdoc.exe"));
                }
                let dir = home("CARGO_HOME", ".cargo")?;
                for p in [dir.join("config"), dir.join("config.toml")] {
                    if p.try_exists().map_err(err)? {
                        files.push(p)
                    }
                }
                cargo
            }
            Kind::Blood | Kind::NativeBuild => {
                if !vars.contains_key("BLOOD_CACHE_DIR") {
                    vars.insert(
                        "BLOOD_CACHE_DIR".into(),
                        env::temp_dir().join("prism-blood-027").into(),
                    );
                }
                let blood = git::binary("blood")?;
                if check.kind == Kind::NativeBuild {
                    files.extend([blood, git::binary("clang")?, git::binary("lld-link")?]);
                    git::binary("pwsh")?
                } else {
                    blood
                }
            }
            Kind::Sampler => git::binary("pwsh")?,
            _ => {
                let node = git::binary("node")?;
                if check.preparation == Preparation::NpmOffline {
                    let root = node
                        .parent()
                        .ok_or("Unknown Node directory.")?
                        .join("node_modules/npm");
                    let cli = root.join("bin/npm-cli.js");
                    files.extend([cli.clone(), root.join("package.json")]);
                    npm = Some(cli);
                }
                node
            }
        };
        files.push(exe.clone());
        let mut hash = Sha256::new();
        hash.update(b"private-offline-v1");
        hash.update(check.setup.as_bytes());
        if check.kind == Kind::Playwright {
            let dir = vars
                .get("PLAYWRIGHT_BROWSERS_PATH")
                .map(PathBuf::from)
                .or_else(|| {
                    vars.get("LOCALAPPDATA")
                        .map(|s| PathBuf::from(s).join("ms-playwright"))
                })
                .ok_or("Missing Playwright browser location.")?;
            hash.update(browser_stamp(&dir)?);
        }
        for (key, v) in &vars {
            hash.update(key);
            hash.update([0]);
            hash.update(v.as_encoded_bytes());
            hash.update([0]);
        }
        // Content identity includes the executable's version, including local
        // replacements which advertise the same semantic version.
        for path in files {
            let mut file = fs::File::open(&path).map_err(err)?;
            let size = file.metadata().map_err(err)?.len();
            if size == 0 || size > 512 << 20 {
                return Err("Unsupported tool size.".into());
            }
            hash.update(path.as_os_str().as_encoded_bytes());
            hash.update([0]);
            hash.update(size.to_le_bytes());
            if std::io::copy(&mut (&mut file).take(size + 1), &mut hash).map_err(err)? != size {
                return Err("Tool changed during inspection.".into());
            }
        }
        Ok(Self {
            exe,
            npm,
            env: vars,
            stamp: format!("{:x}", hash.finalize()),
        })
    }
    pub fn command(&self, cwd: &Path, root: &Path) -> Command {
        let mut cmd = Command::new(&self.exe);
        cmd.current_dir(cwd)
            .env_clear()
            .envs(&self.env)
            .env("CI", "true")
            .env("NO_COLOR", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("CARGO_NET_OFFLINE", "true")
            .env("RUSTUP_AUTO_INSTALL", "0")
            .env("CARGO_BUILD_JOBS", "2")
            .env("CARGO_TARGET_DIR", root.join("target"))
            .env("TMP", root.join("temp"))
            .env("TEMP", root.join("temp"))
            .env("TMPDIR", root.join("temp"))
            .env("npm_config_offline", "true")
            .env("npm_config_workspaces", "false")
            .env("npm_config_ignore_scripts", "true")
            .env("npm_config_update_notifier", "false")
            .env("npm_config_audit", "false")
            .env("npm_config_userconfig", root.join("no-user-npmrc"))
            .env("npm_config_globalconfig", root.join("no-global-npmrc"))
            .env("npm_config_logs_dir", root.join("temp"))
            .env("PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD", "1");
        cmd
    }
}

// Browser downloads are external to the npm lock. A manual browser update
// invalidates evidence even if the Playwright package version stays fixed.
pub(super) fn browser_stamp(root: &Path) -> Result<[u8; 32]> {
    if !root.is_absolute() {
        return Err("Unknown browser directory.".into());
    }
    let mut hash = Sha256::new();
    if !root.try_exists().map_err(err)? {
        return Ok(hash.finalize().into());
    }
    let mut stack = vec![(root.to_owned(), 0)];
    let mut count = 0;
    let mut binaries = BTreeSet::new();
    while let Some((dir, depth)) = stack.pop() {
        if depth > 24 || fs::symlink_metadata(&dir).map_err(err)?.file_attributes() & 0x400 != 0 {
            return Err("Unsupported browser directory.".into());
        }
        for entry in fs::read_dir(dir).map_err(err)? {
            count += 1;
            let path = entry.map_err(err)?.path();
            let m = fs::symlink_metadata(&path).map_err(err)?;
            if count > 50_000 || m.file_attributes() & 0x400 != 0 {
                return Err("Unverified browser files.".into());
            }
            if m.is_dir() {
                stack.push((path, depth + 1))
            } else if path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("exe") || ext.eq_ignore_ascii_case("dll")
            }) {
                binaries.insert(path);
            }
        }
    }
    let mut left = 2u64 << 30;
    for path in binaries {
        let f = fs::File::open(&path).map_err(err)?;
        let size = f.metadata().map_err(err)?.len();
        left = left.checked_sub(size).ok_or("Excessive browser data.")?;
        hash.update(path.as_os_str().as_encoded_bytes());
        hash.update([0]);
        hash.update(size.to_le_bytes());
        if std::io::copy(&mut f.take(size + 1), &mut hash).map_err(err)? != size {
            return Err("Browser changed during inspection.".into());
        }
    }
    Ok(hash.finalize().into())
}
