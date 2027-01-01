//! Installed tools own the actual upgrade. No downloaded command lines or model input.
use crate::{
    checks,
    core::Core,
    err, git,
    state::{now, Db, Release},
    Result,
};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    thread,
};

const TARGETS: [&str; 4] = ["Prism", "codex", "claude", "agy"];
const QUIET: u64 = 30;
pub fn warning(name: &str) -> &'static str {
    match name {
        "codex"=>"Codex may restart its managed server and interrupt active or queued work, including sessions outside Prism. Save your work first.",
        "agy"=>"Antigravity leaves its shared server running. A new CLI may require a server restart to reconnect. Prism will not restart it.",
        "claude"=>"Existing Claude sessions normally keep their version. Windows may lock the executable and prevent installation. New sessions use the update.",
        _=>"Download and verify the desktop now. The update will apply when you close Prism normally."
    }
}

#[derive(Default, Clone, Deserialize, Serialize)]
pub struct Update {
    pub version: String,
    pub status: String,
    // Never replay an immediate request after relaunch. Require a fresh check.
    #[serde(skip)]
    pub immediate: bool,
    #[serde(skip)]
    pub due: u64,
    #[serde(skip)]
    pub stage: Option<PathBuf>,
}
fn available(r: &Release) -> bool {
    TARGETS.contains(&r.name.as_str())
        && r.status.starts_with("New")
        && Version::parse(&r.offered).is_ok_and(|v| {
            v.pre.is_empty()
                && v.build.is_empty()
                && Version::parse(&r.installed).is_ok_and(|i| i.pre.is_empty() && i < v)
        })
}
impl Db {
    pub fn offer_update(&mut self, r: &Release) {
        if self.installing.as_ref() == Some(&r.name) {
            return;
        }
        if !available(r) {
            if r.status == "Current or newer" || r.status == "Not installed" {
                self.updates.remove(&r.name);
            } else if let Some(u) = self.updates.get_mut(&r.name) {
                u.due = 0;
            }
            return;
        }
        if self.later.get(&r.name) == Some(&r.offered) {
            return;
        }
        let u = self.updates.entry(r.name.clone()).or_default();
        if u.version != r.offered
            || (u.due == 0 && u.stage.is_none() && !u.status.starts_with("Failed"))
        {
            *u = Update {
                version: r.offered.clone(),
                status: "Queued".into(),
                due: now() + QUIET,
                ..Default::default()
            };
        }
    }
    pub fn queue_update(&mut self, name: &str, version: &str, immediate: bool) -> Result<()> {
        if self.installing.as_deref() == Some(name)
            || !self
                .releases
                .iter()
                .any(|r| r.name == name && r.offered == version && available(r))
        {
            return Err("Release changed. Check for updates again.".into());
        }
        self.later.remove(name);
        self.updates.insert(
            name.into(),
            Update {
                version: version.into(),
                status: if immediate { "Requested now" } else { "Queued" }.into(),
                immediate,
                due: now() + if immediate { 0 } else { QUIET },
                ..Default::default()
            },
        );
        Ok(())
    }
    fn ready(&mut self, at: u64) -> Option<String> {
        if self.installing.is_some() {
            return None;
        }
        let mut choice = None;
        for name in TARGETS {
            if name == "Prism" && (!self.integrating.is_empty() || !self.verifying.is_empty()) {
                continue;
            }
            let Some(u) = self.updates.get_mut(name) else {
                continue;
            };
            if u.due == 0 {
                continue;
            }
            let busy = self.jobs.iter().any(|j| {
                (name == "Prism" || j.route.cli() == name)
                    && (j.live() || (j.state == "Queued" && !j.archived))
            }) || (matches!(name, "codex" | "Prism") && self.testing.is_some());
            if busy && !u.immediate {
                u.due = u.due.max(at + QUIET);
                continue;
            }
            if at >= u.due {
                if u.immediate {
                    return Some(name.into());
                }
                choice.get_or_insert_with(|| name.to_string());
            }
        }
        choice
    }
}

impl Core {
    pub fn maintain(self: &Arc<Self>) -> Result<()> {
        let Ok(_q) = self.queue.try_lock() else {
            return Ok(());
        };
        let Ok(_probe) = self.checking.try_lock() else {
            return Ok(());
        };
        let mut db = self.db.lock().map_err(err)?;
        let Some(name) = db.ready(now()) else {
            return Ok(());
        };
        let task = db.updates[&name].clone();
        db.installing = Some(name.clone());
        drop(db);
        #[cfg(feature = "webview")]
        use tauri::Emitter;
        let _ = self.app.emit("changed", ());
        let core = self.clone();
        thread::spawn(move || {
            let result = install(&core, &name, &task);
            let save = core.change(|d| {
                d.installing = None;
                if let Ok(Outcome::Done(version)) = &result {
                    if let Some(r) = d.releases.iter_mut().find(|r| r.name == name) {
                        r.installed = version.to_string();
                        r.checked = now();
                        r.status = "Current or newer".into();
                    }
                    d.updates.remove(&name);
                } else if let Some(u) = d.updates.get_mut(&name) {
                    u.immediate = false;
                    u.due = 0;
                    u.status = match result {
                        Ok(Outcome::Busy) => {
                            u.due = now() + 60;
                            "Queued · Waiting for the CLI to exit".into()
                        }
                        Ok(Outcome::Staged(path)) => {
                            u.stage = Some(path);
                            "Verified · Applies when Prism closes".into()
                        }
                        Err(e) => format!("Failed · {e}"),
                        _ => unreachable!(),
                    };
                }
                Ok(())
            });
            if let Err(e) = save {
                if let Ok(mut d) = core.db.lock() {
                    d.installing = None;
                    d.updates.remove(&name);
                }
                let _ = core.app.emit("fault", e);
            }
            core.resume_queue();
        });
        Ok(())
    }
}
enum Outcome {
    Busy,
    Done(Version),
    Staged(PathBuf),
}

// Restrict unattended installs to the official standalone Windows layouts.
// Never update a copy bundled with an IDE or a different desktop app.
fn standalone(name: &str) -> Result<(PathBuf, PathBuf)> {
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("Missing LocalAppData")?);
    let target = match name {
        "codex" => local.join(r"Programs\OpenAI\Codex\bin\codex.exe"),
        "claude" => PathBuf::from(std::env::var_os("USERPROFILE").ok_or("Missing home folder")?)
            .join(r".local\bin\claude.exe"),
        "agy" => local.join(r"agy\bin\agy.exe"),
        _ => return Err("Unknown updater".into()),
    };
    let path = git::binary(name)?;
    // Codex's bin junction points through "current" to a versioned release.
    // Compare resolved files, but check both spellings for external sessions.
    if dunce::canonicalize(&target).ok().as_ref() != Some(&path) {
        return Err("Use the original package manager for this installation.".into());
    }
    Ok((path, target))
}

fn in_use(path: &Path, launcher: &Path) -> Result<bool> {
    // Inspect executable paths only. Desktop-bundled tools have the same file names.
    let ps = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Missing Windows directory")?)
        .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let status=git::hidden(ps)
        .args(["-NoProfile","-NonInteractive","-Command",
            "$ErrorActionPreference='Stop'; foreach($p in (Get-Process)){if($p.ProcessName -eq $env:PRISM_TOOL_NAME -and (!$p.Path -or $p.Path -eq $env:PRISM_TOOL_PATH -or $p.Path -eq $env:PRISM_LAUNCHER)){exit 2}};exit 0"])
        .env("PRISM_LAUNCHER",launcher)
        .env("PRISM_TOOL_PATH",path).env("PRISM_TOOL_NAME",path.file_stem().unwrap())
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .status().map_err(err)?;
    match status.code() {
        Some(0) => Ok(false),
        Some(2) => Ok(true),
        _ => Err("Could not check for other CLI sessions.".into()),
    }
}

fn run(exe: &Path, dir: &Path, args: &[&str]) -> Result<()> {
    let mut child = git::hidden(exe)
        .current_dir(dir)
        .args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(err)?;
    checks::wait(&mut child, &false.into(), 300)
        .map_err(|_| "Updater failed or timed out. Check the installation and retry.".to_string())
}

fn install(core: &Core, name: &str, task: &Update) -> Result<Outcome> {
    if cfg!(any(test, feature = "live-fixtures")) {
        return Err("Installation disabled in test profiles.".into());
    }
    if name == "Prism" {
        return stage_prism(&task.version).map(Outcome::Staged);
    }
    let (path, launcher) = standalone(name)?;
    if core
        .db
        .lock()
        .map_err(err)?
        .projects
        .iter()
        .any(|p| path.starts_with(&p.root) || launcher.starts_with(&p.root))
    {
        return Err("Install the CLI outside project folders.".into());
    }
    let target = Version::parse(&task.version).map_err(err)?;
    let installed = checks::installed(name)?;
    if !installed.pre.is_empty() {
        return Err("Preview channel. Use the original installer.".into());
    }
    if installed >= target {
        return Ok(Outcome::Done(installed));
    }
    if !task.immediate && in_use(&path, &launcher)? {
        return Ok(Outcome::Busy);
    }
    let tmp = tempfile::tempdir().map_err(err)?;
    run(&path, tmp.path(), &["update"])?;
    let after = checks::installed(name)?;
    if after < target {
        return Err(format!(
            "Still on {after}. Check the CLI release channel or package manager."
        ));
    }
    Ok(Outcome::Done(after))
}
#[cfg(feature = "webview")]
fn stage_prism(_: &str) -> Result<PathBuf> {
    Err("Use the native desktop to install Prism updates.".into())
}
#[cfg(not(feature = "webview"))]
fn stage_prism(version: &str) -> Result<PathBuf> {
    portable::stage(version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Job, Project, Route};
    #[test]
    #[ignore = "requires the three standalone Windows CLIs, never installs anything"]
    fn standalone_preflight() {
        for name in ["codex", "claude", "agy"] {
            let (path, launcher) = standalone(name).unwrap_or_else(|e| panic!("{name}: {e}"));
            let running = in_use(&path, &launcher).unwrap();
            eprintln!(
                "{name} {} in use: {running}",
                checks::installed(name).unwrap()
            );
        }
    }
    fn offer(name: &str) -> Release {
        Release {
            name: name.into(),
            installed: "1.0.0".into(),
            offered: "1.1.0".into(),
            status: "New upstream release".into(),
            checked: 10,
            ..Default::default()
        }
    }
    #[test]
    fn queue_is_version_scoped_and_requires_fresh_checks_after_restart() {
        for name in TARGETS {
            let mut d = Db::default();
            let mut r = offer(name);
            d.record_release(r.clone());
            let due = d.updates[name].due;
            assert!(d.ready(due - 1).is_none());
            assert_eq!(d.ready(due).as_deref(), Some(name));
            assert!(d.queue_update(name, "1.0.9", true).is_err());
            d.queue_update(name, &r.offered, true).unwrap();
            let mut reopened: Db =
                serde_json::from_slice(&serde_json::to_vec(&d).unwrap()).unwrap();
            assert!(reopened.ready(due + 60).is_none());
            reopened.record_release(r.clone());
            assert!(!reopened.updates[name].immediate);
            reopened.updates.clear();
            reopened.later.insert(name.into(), r.offered.clone());
            reopened.record_release(r.clone());
            assert!(reopened.updates.is_empty());
            r.offered = "1.2.0".into();
            reopened.record_release(r.clone());
            assert_eq!(reopened.updates[name].version, r.offered);
            r.installed = r.offered.clone();
            r.status = "Current or newer".into();
            reopened.record_release(r);
            assert!(reopened.updates.is_empty());
        }
    }
    #[test]
    fn waits_for_correct_cli_and_fences_launches_only_while_installing() {
        let mut d = Db::default();
        d.record_release(offer("codex"));
        d.record_release(offer("Prism"));
        d.projects.push(Project {
            id: "folder".into(),
            limit: 2,
            ..Default::default()
        });
        d.jobs.push(Job {
            id: "a".into(),
            project: "folder".into(),
            state: "Running".into(),
            route: Route {
                model: "gpt-6-luna".into(),
                ..Default::default()
            },
            ..Default::default()
        });
        let at = now() + 60;
        assert!(d.ready(at).is_none());
        d.record_release(offer("agy"));
        assert_eq!(d.ready(at).as_deref(), Some("agy"));
        d.updates.remove("agy");
        d.jobs[0].state = "Queued".into();
        assert!(d.ready(at + QUIET).is_none());
        assert_eq!(d.next().as_deref(), Some("a"));
        d.queue_update("codex", "1.1.0", true).unwrap();
        assert_eq!(d.ready(at + QUIET).as_deref(), Some("codex"));
        d.installing = Some("codex".into());
        assert!(d.next().is_none());
        d.jobs[0].route.model = crate::quota::GEMINI.into();
        assert_eq!(d.next().as_deref(), Some("a"));
        assert!(d.ready(at + QUIET + 1).is_none());
        d.installing = None;
        d.updates.remove("codex");
        d.jobs[0].state = "Review".into();
        assert!(d.ready(at + QUIET + 1).is_none());
        assert_eq!(d.ready(at + 2 * QUIET).as_deref(), Some("Prism"));
    }
    #[test]
    fn integration_operations_defer_even_an_immediate_replacement() {
        let mut d = Db::default();
        d.record_release(offer("Prism"));
        d.queue_update("Prism", "1.1.0", true).unwrap();
        d.integrating.insert("candidate".into(), "running".into());
        assert_eq!(d.ready(now()), None);
        d.integrating.clear();
        assert_eq!(d.ready(now()).as_deref(), Some("Prism"));
    }
    #[test]
    fn never_install_unknown_preview_or_downgrade() {
        let mut d = Db::default();
        for (name, v) in [
            ("unknown", "1.1.0"),
            ("codex", "1.1.0-rc.1"),
            ("claude", "0.9.0"),
            ("agy", "1.0.0"),
        ] {
            let mut r = offer(name);
            r.offered = v.into();
            d.record_release(r);
            assert!(d.queue_update(name, v, true).is_err());
        }
        assert!(d.updates.is_empty());
    }
}

#[cfg(not(feature = "webview"))]
pub mod portable;

#[cfg(not(feature = "webview"))]
pub(crate) fn gh() -> Result<PathBuf> {
    let path = PathBuf::from(std::env::var_os("ProgramFiles").ok_or("Missing Program Files")?)
        .join("GitHub CLI/gh.exe");
    if !path.is_file() {
        return Err("Install GitHub CLI to verify Prism releases.".into());
    }
    Ok(path)
}
