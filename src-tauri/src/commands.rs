use crate::routing::{Decision, Lane, Rules, Selection};
use crate::{chat::Chat, core::Host, err, git, state::*, Result};
use serde::{Deserialize, Serialize};
use tauri::State;

#[derive(Serialize)]
pub struct Snapshot {
    db: Db,
    lanes: Vec<Lane>,
    defaults: Rules,
    worktrees: std::path::PathBuf,
}
#[tauri::command]
pub fn snapshot(host: State<Host>) -> Result<Snapshot> {
    Ok(Snapshot {
        lanes: crate::routing::lanes(),
        defaults: Rules::default(),
        db: host.db.lock().map_err(err)?.clone(),
        worktrees: host.dir.join("wt"),
    })
}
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
#[tauri::command]
pub fn conversation(host: State<Host>, id: String) -> Result<Chat> {
    let path = host.chat_path(&id)?;
    let active = host.active.lock().map_err(err)?;
    if let Some(worker) = active.get(&id) {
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
    Usage,
    Updates,
    Later {
        name: String,
    },
    Engine,
    Weights,
}
#[tauri::command]
pub async fn act(host: State<'_, Host>, action: Action) -> Result<String> {
    let core = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || apply(core, action))
        .await
        .map_err(err)?
}
fn apply(core: Host, action: Action) -> Result<String> {
    use Action::*;
    match action {
        Add => {
            let Some(dir) = rfd::FileDialog::new()
                .set_title("Choose a trusted Git checkout")
                .pick_folder()
            else {
                return Ok(String::new());
            };
            let (root, common) = git::identity(&dir)?;
            let head = git::head(&root)?;
            if root.starts_with(&core.dir) || core.dir.starts_with(&root) {
                return Err("Choose a repository outside Prism data.".into());
            }
            let name = root
                .file_name()
                .ok_or("Select a repository folder.")?
                .to_string_lossy()
                .into_owned();
            return core.change(|d| {
                if let Some(p) = d.projects.iter().find(|p| p.common == common) {
                    return Ok(p.id.clone());
                }
                let key = id();
                d.projects.push(Project {
                    id: key.clone(),
                    name,
                    root,
                    common,
                    head,
                    limit: 2,
                    ..Default::default()
                });
                Ok(key)
            });
        }
        Open { id } => {
            let p = core.db.lock().map_err(err)?.project(&id)?.clone();
            let head = git::head(&p.root).unwrap_or_default();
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
                return Err("Use 1–4 workers and up to 24 KB of notes.".into());
            }
            let p = d
                .projects
                .iter_mut()
                .find(|p| p.id == id)
                .ok_or("Unknown project")?;
            p.notes = notes;
            p.limit = limit;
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
            let route = Route {
                model,
                ..Default::default()
            };
            route.validate(true, true)?;
            let p = core.db.lock().map_err(err)?.project(&project)?.clone();
            if git::head(&p.root)? != base {
                return Err("HEAD changed. Reopen the project to review the new base.".into());
            }
            let key = id();
            core.change(|d| {
                if d.jobs.iter().any(|j| {
                    j.project == project
                        && j.planner
                        && (j.live()
                            || j.state == "Queued"
                            || (j.state == "Held" && j.prompt == prompt))
                }) {
                    return Err("A plan is pending. Check the existing thread.".into());
                }
                d.jobs.push(Job {
                    id: key.clone(),
                    project,
                    prompt,
                    route,
                    base,
                    planner: true,
                    title: "Coordinator".into(),
                    state: "Queued".into(),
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
            id,
            items,
            selections,
            confirm_risk,
        } => core.change(|d| d.approve_routes(&id, items, selections, confirm_risk))?,
        SaveRules {
            id,
            revision,
            rules,
        } => {
            core.change(|d| d.save_rules(&id, revision, rules))?;
            return Ok(id);
        }
        Reply { id, text } => {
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
            if d.job(&id)?.live() {
                return Err("Stop this thread first.".into());
            }
            let j = d.jobs.iter_mut().find(|j| j.id == id).unwrap();
            j.archived = !j.archived;
            if j.state == "Queued" {
                j.state = "Held".into();
                j.detail = "Paused".into()
            }
            Ok(())
        })?,
        Remove { ref id } | Inspect { ref id } | Accept { ref id } => {
            let _git = core.git.lock().map_err(err)?;
            let (j, p) = {
                let d = core.db.lock().map_err(err)?;
                let j = d.job(id)?.clone();
                let p = d.project(&j.project)?.clone();
                (j, p)
            };
            if j.live()
                || j.state == "Queued"
                || j.removed
                || j.state == "Interrupted" && matches!(action, Remove { .. })
            {
                return Err("Cannot modify this checkout. Verify its state in Git.".into());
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
                git::remove(&p.root, &wt, &j.branch())?;
                core.change(|d| {
                    d.jobs.iter_mut().find(|x| x.id == *id).unwrap().removed = true;
                    Ok(())
                })?;
            } else if matches!(action, Accept { .. }) {
                if j.state != "Review" {
                    return Err("Only completed workers can be accepted.".into());
                }
                let head = git::head(&wt)?;
                if !git::status(&wt, &head)?.is_empty() {
                    return Err("Commit the reviewed changes in this worktree before releasing dependencies.".into());
                }
                core.change(|d| {
                    let accepted = d.update(id, "Accepted", &format!("Accepted {head}"))?;
                    accepted.accepted_revision = Some(head);
                    Ok(())
                })?;
            } else {
                let status = git::status(&wt, &j.base)?;
                core.change(|d| {
                    d.jobs.iter_mut().find(|x| x.id == *id).unwrap().changes = status;
                    Ok(())
                })?;
            }
        }
        Usage => core.capacity(None)?,
        Updates => core.releases(),
        Later { name } => core.change(|d| {
            if let Some(r) = d.releases.iter().find(|x| x.name == name) {
                d.later.insert(name, r.offered.clone());
            }
            Ok(())
        })?,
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
            core.change(|d|{
       if engine{
         if !path.file_name().is_some_and(|n|n.eq_ignore_ascii_case("llama-server.exe"))||d.projects.iter().any(|p|path.starts_with(&p.root)){return Err("Choose a trusted llama-server.exe outside repositories.".into())}
         d.engine=Some(path)
       }else{d.weights=Some(path)}
       Ok(())
    })?;
        }
    }
    core.pump()?;
    Ok(String::new())
}
