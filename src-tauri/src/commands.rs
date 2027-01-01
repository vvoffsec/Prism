#[cfg(feature = "webview")]
use crate::routing::{Decision, Lane};
use crate::routing::{Rules, Selection};
use crate::{chat::Chat, core::Host, err, git, state::*, Result};
use serde::Deserialize;
#[cfg(feature = "webview")]
use serde::Serialize;
#[cfg(feature = "webview")]
use tauri::State;

#[cfg(feature = "webview")]
#[derive(Serialize)]
pub struct Snapshot {
    db: Db,
    lanes: Vec<Lane>,
    defaults: Rules,
    worktrees: std::path::PathBuf,
}
#[cfg(feature = "webview")]
#[tauri::command]
pub fn snapshot(host: State<Host>) -> Result<Snapshot> {
    Ok(Snapshot {
        lanes: crate::routing::lanes(),
        defaults: Rules::default(),
        db: host.db.lock().map_err(err)?.clone(),
        worktrees: host.dir.join("wt"),
    })
}
#[cfg(feature = "webview")]
#[tauri::command]
pub fn preview(
    host: State<Host>,
    project: String,
    parent: Option<String>,
    items: Vec<Item>,
    choices: Vec<Option<String>>,
    draft: Option<Rules>,
) -> Result<Vec<Decision>> {
    host.db.lock().map_err(err)?.preview(
        &project,
        parent.as_deref(),
        &items,
        &choices,
        draft.as_ref(),
    )
}
#[cfg(feature = "webview")]
#[tauri::command]
pub fn conversation(host: State<Host>, id: String) -> Result<Chat> {
    read_chat(host.inner(), &id)
}
pub(crate) fn read_chat(host: &Host, id: &str) -> Result<Chat> {
    let path = host.chat_path(id)?;
    let active = host.active.lock().map_err(err)?;
    if let Some(worker) = active.get(id) {
        let chat = worker.chat.lock().map_err(err)?;
        if !chat.entries.is_empty() {
            return Ok(chat.clone());
        }
        return Chat::load(&path);
    }
    drop(active);
    Chat::load(&path)
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    Add,
    Open {
        id: String,
    },
    Theme {
        dark: bool,
    },
    Settings {
        id: String,
        notes: String,
        limit: usize,
    },
    Plan {
        id: String,
        prompt: String,
        model: String,
        base: String,
    },
    Approve {
        #[serde(skip)]
        attachments: Vec<(usize, String)>,
        id: String,
        items: Vec<Item>,
        selections: Vec<Selection>,
        confirm_risk: bool,
    },
    SaveRules {
        id: String,
        revision: u64,
        rules: Rules,
    },
    Reply {
        id: String,
        text: String,
    },
    Decide {
        id: String,
        token: String,
        allow: bool,
    },
    Stop {
        id: String,
    },
    Pause {
        id: String,
    },
    Retry {
        id: String,
    },
    Archive {
        id: String,
    },
    Remove {
        id: String,
    },
    Inspect {
        id: String,
    },
    Accept {
        id: String,
    },
    CheckPatch {
        id: String,
    },
    Usage,
    ProviderUsage {
        cli: String,
    },
    AutoKev {
        enabled: bool,
    },
    AutoResume {
        enabled: bool,
    },
    EnableClaude {
        enabled: bool,
    },
    Updates,
    Update {
        name: String,
        version: String,
        immediate: bool,
    },
    Later {
        name: String,
    },
    AskKev {
        project: String,
        parent: Option<String>,
        items: Vec<Item>,
        draft: Option<Rules>,
    },
    InstallKev {
        download: bool,
    },
    SaveProfile {
        name: String,
        approved: bool,
    },
    SelectProfile {
        name: String,
    },
    DownloadEngine {
        backend: String,
    },
    ProposeRules {
        id: String,
        revision: u64,
        rules: Rules,
        text: String,
    },
    Engine,
    Weights,
}
#[cfg(feature = "webview")]
#[tauri::command]
pub async fn act(host: State<'_, Host>, action: Action) -> Result<String> {
    let core = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || apply(core, action))
        .await
        .map_err(err)?
}
fn coordinator(model: &str, ai: bool) -> Result<Route> {
    let mut route = Route {
        model: model.into(),
        ..Default::default()
    };
    if ai && route.cli() != "codex" {
        route.model = "gpt-6-luna".into()
    }
    route.validate(ai, true)?;
    Ok(route)
}
pub(crate) fn add_folder(core: &Host, dir: &std::path::Path) -> Result<String> {
    let root = dunce::canonicalize(dir).map_err(err)?;
    if !root.is_dir() || root.starts_with(&core.dir) || core.dir.starts_with(&root) {
        return Err("Choose a folder separate from Prism's data directory.".into());
    }
    // Never widen a selected subdirectory to its parent repository.
    let git_root = root.join(".git").try_exists().map_err(err)?;
    let mut common = std::path::PathBuf::new();
    let mut head = String::new();
    if git_root && git::binary("git").is_ok() {
        let (actual, metadata) = git::identity(&root)?;
        if actual != root {
            return Err("Unexpected Git root.".into());
        }
        if let Ok(commit) = git::head(&root) {
            common = metadata;
            head = commit;
        } else {
            // An unborn branch has no worktree base. Do not silently grant
            // direct writes on a malformed or inaccessible checkout.
            let branch = git::run(&root, &["symbolic-ref", "HEAD"])?;
            if !git::run(&root, &["for-each-ref", "--format=%(refname)", &branch])?.is_empty() {
                return Err("Cannot read the current commit.".into());
            }
        }
    }
    let direct = head.is_empty();
    let name = root
        .file_name()
        .unwrap_or(root.as_os_str())
        .to_string_lossy()
        .into_owned();
    core.change(|db| {
        if let Some(p) = db
            .projects
            .iter()
            .find(|p| p.root == root || (!direct && p.common == common))
        {
            return Ok(p.id.clone());
        }
        let key = id();
        db.projects.push(Project {
            id: key.clone(),
            name,
            root,
            common,
            head,
            direct,
            limit: if direct { 1 } else { 2 },
            ..Default::default()
        });
        Ok(key)
    })
}
pub(crate) fn apply(core: Host, action: Action) -> Result<String> {
    use Action::*;
    match action {
        Add => {
            let Some(dir) = rfd::FileDialog::new()
                .set_title("Choose a trusted project folder")
                .pick_folder()
            else {
                return Ok(String::new());
            };
            return add_folder(&core, &dir);
        }
        Open { id } => {
            let p = core.db.lock().map_err(err)?.project(&id)?.clone();
            let head = if p.direct {
                p.verify_folder()?;
                String::new()
            } else {
                git::head(&p.root).unwrap_or_default()
            };
            core.change(|d| {
                let project = d
                    .projects
                    .iter_mut()
                    .find(|p| p.id == id)
                    .ok_or("Unknown project")?;
                project.seen = d.revision;
                project.head = head;
                Ok(())
            })?;
        }
        Theme { dark } => core.change(|d| {
            d.theme = if dark { "dark" } else { "light" }.into();
            Ok(())
        })?,
        Settings { id, notes, limit } => core.change(|d| {
            if !(1..=4).contains(&limit) || notes.len() > 24576 {
                return Err("Use 1–4 parallel tasks and up to 24 KB of notes.".into());
            }
            let p = d
                .projects
                .iter_mut()
                .find(|p| p.id == id)
                .ok_or("Unknown project")?;
            p.notes = notes;
            p.limit = if p.direct { 1 } else { limit };
            Ok(())
        })?,
        Plan {
            id: project,
            prompt,
            model,
            base,
        } => {
            if prompt.trim().is_empty() || prompt.len() > 8000 || prompt.contains('\0') {
                return Err("Enter a goal up to 8,000 bytes.".into());
            }
            let p = core.db.lock().map_err(err)?.project(&project)?.clone();
            if crate::routing::rule_request(&prompt) {
                return Err("Open Model rules to preview a persistent edit with Codex.".into());
            }
            let ai = p.routing.current.ai_project
                || p.name.eq_ignore_ascii_case("Prism")
                || is_ai(&prompt);
            let direct = model == "local/gguf";
            let route = if direct {
                if ai {
                    return Err("Select a GPT planning model for AI development, then choose your approved local model.".into());
                }
                let db = core.db.lock().map_err(err)?;
                let route = db.selected();
                route.validate(ai, false)?;
                route
            } else {
                coordinator(&model, ai)?
            };
            if route.cli() == "claude" && !core.db.lock().map_err(err)?.claude_enabled {
                return Err("Enable Claude Code in Usage first.".into());
            }
            if !direct && crate::routing::local_only(&prompt) {
                return Err("Local-only requests cannot be sent to a hosted planning model. Use the local task option.".into());
            }
            if p.direct {
                p.verify_folder()?;
                if !base.is_empty() {
                    return Err("Reopen this folder before planning.".into());
                }
            } else if git::head(&p.root)? != base {
                return Err("HEAD changed. Reopen the project to review the new base.".into());
            }
            let key = id();
            core.change(|d| {
                if d.jobs.iter().any(|j| {
                    j.project == project
                        && j.planner
                        && (j.live()
                            || matches!(j.state.as_str(), "Queued" | "Waiting")
                            || (j.state == "Held" && j.prompt == prompt))
                }) {
                    return Err("A plan is pending. Check the existing plan.".into());
                }
                d.jobs.push(Job {
                    id: key.clone(),
                    sharing: crate::integration::Sharing::NeedsApproval.restrict(&prompt),
                    project,
                    plan: direct.then(|| crate::state::Plan {
                        reply: "Local task · no hosted planning call".into(),
                        tasks: vec![Item {
                            title: "Local task".into(),
                            prompt: prompt.clone(),
                            after: vec![],
                        }],
                    }),
                    prompt,
                    route,
                    base,
                    planner: true,
                    title: "Project brief".into(),
                    state: if direct { "Proposed" } else { "Queued" }.into(),
                    at: now(),
                    event: d.revision,
                    ..Default::default()
                });
                Ok(())
            })?;
            core.pump()?;
            return Ok(key);
        }
        Approve {
            attachments,
            id,
            items,
            selections,
            confirm_risk,
        } => {
            crate::review::panel::verify_approval(&core, &id)?;
            core.change(|d| {
                let first = d.jobs.len();
                d.approve_routes(&id, items, selections, confirm_risk)?;
                for (index, fingerprint) in attachments {
                    let worker = d.jobs[first..].get(index).ok_or("Missing task.")?;
                    let memory = &d.project(&worker.project)?.memory;
                    let route = &worker.route;
                    if memory.trim().is_empty()
                        || memory.len() > MEMORY_LIMIT
                        || memory_stamp(memory, route)? != fingerprint
                    {
                        return Err(
                            "Reference notes or model changed. Preview the attachment again."
                                .into(),
                        );
                    }
                    check_memory(memory, route)?;
                    d.jobs[first + index].memory = memory.clone();
                }
                for worker in &mut d.jobs[first..] {
                    worker.sharing = worker.sharing.restrict(&worker.memory);
                }
                Ok(())
            })?
        }
        SaveRules {
            id,
            revision,
            rules,
        } => {
            core.change(|d| d.save_rules(&id, revision, rules))?;
            return Ok(id);
        }
        Reply { id, text } => {
            crate::artifacts::ownership::paths(&text)?;
            let redirect = {
                let d = core.db.lock().map_err(err)?;
                d.ensure_source_free(&id)?;
                let j = d.job(&id)?;
                if j.review.is_some() {
                    return Err("Reviewer sessions are read-only.".into());
                }
                let p = d.project(&j.project)?;
                if crate::routing::rule_request(&text) {
                    return Err("Use Model rules to preview this edit with Codex.".into());
                }
                if !j.route.local && crate::routing::local_only(&text) {
                    return Err("This conversation is hosted. Start a local task.".into());
                }
                (j.route.cli() == "claude"
                    && (is_ai(&text)
                        || p.routing.current.ai_project
                        || p.name.eq_ignore_ascii_case("Prism")))
                .then(|| (p.id.clone(), p.head.clone()))
            };
            if let Some((id, base)) = redirect {
                return apply(
                    core,
                    Plan {
                        id,
                        prompt: text,
                        base,
                        model: "gpt-6-luna".into(),
                    },
                );
            }
            let _guard = core.git.lock().map_err(err)?;
            if core.active.lock().map_err(err)?.contains_key(&id) {
                return Err("Still finishing the previous turn. Try again.".into());
            }
            core.change(|d| d.reply(&id, text))?;
        }
        Decide { id, token, allow } => {
            let active = core.active.lock().map_err(err)?;
            let worker = active.get(&id).ok_or("This turn has ended.")?;
            worker.decide(token, allow)?;
            return Ok(id);
        }
        Stop { id } => {
            core.stop(&id)?;
            return Ok(id);
        }
        Pause { id } => {
            let _queue = core.queue.lock().map_err(err)?;
            core.change(|d| d.queue_hold(&id, true))?;
            return Ok(id);
        }
        Retry { id } => core.change(|d| d.queue_hold(&id, false))?,
        Archive { id } => core.change(|d| {
            d.ensure_source_free(&id)?;
            if d.job(&id)?.live() {
                return Err("Stop this task first.".into());
            }
            let j = d.jobs.iter_mut().find(|j| j.id == id).unwrap();
            j.archived = !j.archived;
            j.event = d.revision;
            if matches!(j.state.as_str(), "Queued" | "Waiting") {
                j.reset = None;
                j.state = "Held".into();
                j.detail = "Paused".into()
            }
            Ok(())
        })?,
        Remove { ref id } | Inspect { ref id } | Accept { ref id } | CheckPatch { ref id } => {
            let _git = core.git.lock().map_err(err)?;
            let (j, p) = {
                let d = core.db.lock().map_err(err)?;
                d.ensure_source_free(id)?;
                let j = d.job(id)?.clone();
                let p = d.project(&j.project)?.clone();
                (j, p)
            };
            if (j.review.is_some() && !matches!(action, Remove { .. }))
                || j.live()
                || j.state == "Queued"
                || j.removed
                || j.state == "Interrupted" && matches!(action, Remove { .. })
            {
                return Err("Cannot modify this checkout. Verify its state in Git.".into());
            }
            if p.direct {
                p.verify_folder()?;
                if !matches!(action, Accept { .. }) || j.planner || j.state != "Review" {
                    return Err("Folder projects have no Git checkout to inspect or remove.".into());
                }
                core.change(|d| {
                    d.update(
                        id,
                        "Accepted",
                        "Folder accepted manually · No verified patch",
                    )?;
                    Ok(())
                })?;
                drop(_git);
                core.pump()?;
                return Ok(String::new());
            }
            if matches!(action, Accept { .. } | CheckPatch { .. })
                && core
                    .db
                    .lock()
                    .map_err(err)?
                    .verification
                    .contains_key(&p.id)
            {
                drop(_git);
                #[cfg(not(feature = "webview"))]
                if matches!(action, CheckPatch { .. }) {
                    let core = core.clone();
                    let id = id.clone();
                    std::thread::Builder::new()
                        .spawn(move || {
                            let _ = crate::verification::targets::check_again(
                                &core,
                                crate::verification::state::Target::Worker,
                                &id,
                                &std::sync::atomic::AtomicBool::new(false),
                            );
                        })
                        .map_err(err)?;
                    return Ok(String::new());
                }
                return Err("Inspect the current project checks before accepting.".into());
            }
            let wt = core.wt(id)?;
            if git::identity(&p.root)?.1 != p.common {
                return Err("Repository identity changed.".into());
            }
            git::verify(&p.root, &wt, &j.branch())?;
            if matches!(action, Remove { .. }) {
                if !j.archived {
                    return Err("Archive before cleanup.".into());
                }
                if j.observations
                    .iter()
                    .flat_map(|r| &r.outputs)
                    .any(|x| x.held())
                {
                    return Err("Restore or resolve project files held in recovery before removing this worktree.".into());
                }
                git::remove(&p.root, &wt, &j.branch())?;
                core.change(|d| {
                    d.jobs.iter_mut().find(|x| x.id == *id).unwrap().removed = true;
                    Ok(())
                })?;
            } else if matches!(action, Accept { .. } | CheckPatch { .. }) {
                crate::completion::refresh(&core, &j, &p, &wt, matches!(action, Accept { .. }))?;
            } else {
                let status = git::status(&wt, &j.base)?;
                core.change(|d| {
                    d.jobs.iter_mut().find(|x| x.id == *id).unwrap().changes = status;
                    Ok(())
                })?;
            }
        }
        Usage => {
            core.capacity("codex", true)?;
        }
        ProviderUsage { cli } => {
            core.capacity(&cli, true)?;
        }
        EnableClaude { enabled } => core.change(|db| {
            db.claude_enabled = enabled;
            Ok(())
        })?,
        AutoKev { enabled } => core.change(|db| {
            db.auto_kev = enabled;
            Ok(())
        })?,
        AutoResume { enabled } => core.change(|db| {
            db.auto_resume = enabled;
            if !enabled {
                for j in &mut db.jobs {
                    if j.state == "Waiting" {
                        j.state = "Held".into();
                        j.reset = None;
                        j.detail = "Automatic resume off".into()
                    }
                }
            }
            Ok(())
        })?,
        Updates => core.releases(),
        Update {
            name,
            version,
            immediate,
        } => {
            core.change(|d| d.queue_update(&name, &version, immediate))?;
            core.maintain()?;
        }
        Later { name } => core.change(|d| {
            if d.installing.as_ref() == Some(&name) {
                return Err("Update already started.".into());
            }
            d.updates.remove(&name);
            if let Some(r) = d.releases.iter().find(|x| x.name == name) {
                d.later.insert(name, r.offered.clone());
            }
            Ok(())
        })?,
        AskKev {
            project,
            parent,
            items,
            draft,
        } => crate::kev::ask(&core, project, parent, items, draft)?,
        InstallKev { download } => crate::kev::install(&core, download)?,
        DownloadEngine { backend } => {
            let path = crate::profiles::download(&core.dir, &backend)?;
            core.change(|d| {
                d.engine = Some(path);
                d.selected_profile = None;
                d.suggestions.clear();
                Ok(())
            })?
        }
        SaveProfile { name, approved } => {
            let name = name.trim().to_owned();
            if name.is_empty() || name.len() > 60 {
                return Err("Enter a short profile name.".into());
            }
            let mut route = core.db.lock().map_err(err)?.selected();
            route.validate(false, false)?;
            route.fingerprint = Some(crate::profiles::inspect(&route)?);
            route.approved_non_claude = approved;
            core.change(|d| {
                if d.engine != route.engine || d.weights != route.weights {
                    return Err("Model selection changed.".into());
                }
                d.profiles.retain(|p| p.name != name);
                d.profiles.push(crate::profiles::Profile {
                    name: name.clone(),
                    route,
                });
                d.select_profile(name)
            })?
        }
        SelectProfile { name } => core.change(|db| db.select_profile(name))?,
        ProposeRules {
            id,
            revision,
            rules,
            text,
        } => {
            static PROPOSAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
            let _lock = PROPOSAL
                .try_lock()
                .map_err(|_| "Already drafting a proposal.")?;
            rules.check()?;
            let current = || -> Result<()> {
                if core.db.lock().map_err(err)?.project(&id)?.routing.revision != revision {
                    return Err("Rules changed. Reopen the drawer.".into());
                }
                Ok(())
            };
            current()?;
            if text.trim().is_empty() || text.len() > 2000 {
                return Err("Enter a request up to 2,000 bytes.".into());
            }
            core.capacity("codex", false)?.check(Some("gpt-6-luna"))?;
            let _probe = core.checking.lock().map_err(err)?;
            if core.db.lock().map_err(err)?.installing.as_deref() == Some("codex") {
                return Err("Codex is updating. Try again when it finishes.".into());
            }
            let proposal = crate::runner::propose(rules, &text)?;
            current()?;
            return serde_json::to_string(&proposal).map_err(err);
        }
        Engine | Weights => {
            let engine = matches!(action, Engine);
            let Some(path) = rfd::FileDialog::new()
                .add_filter(
                    if engine {
                        "Trusted llama-server.exe"
                    } else {
                        "GGUF model"
                    },
                    &[if engine { "exe" } else { "gguf" }],
                )
                .pick_file()
            else {
                return Ok(String::new());
            };
            let path = dunce::canonicalize(path).map_err(err)?;
            core.change(|d| {
                d.selected_profile = None;
                d.suggestions.clear();
                if engine {
                    let server=path.file_name().is_some_and(|n| n.eq_ignore_ascii_case("llama-server.exe"));
                    if !server || d.projects.iter().any(|p| path.starts_with(&p.root)) {
                        return Err("Choose a trusted llama-server.exe outside repositories.".into())
                    }
                    d.engine=Some(path)
                } else {d.weights=Some(path)}
                Ok(())
            })?;
        }
    }
    core.pump()?;
    Ok(String::new())
}
#[test]
fn ai_coordination_never_substitutes_claude_or_a_gemini_alias() {
    for model in [crate::quota::CLAUDE, crate::quota::GEMINI] {
        assert_eq!(coordinator(model, true).unwrap().model, "gpt-6-luna");
        assert_eq!(coordinator(model, false).unwrap().model, model);
    }
    assert!(coordinator("gemini-claude", true).is_err());
    assert!(coordinator("claude", false).is_err());
}
