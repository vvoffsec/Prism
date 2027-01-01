use super::*;
use commands::apply;

impl Desk {
    pub(super) fn rules(&self) -> Result<Rules> {
        self.draft
            .as_ref()
            .map(|(_, _, r)| r.clone())
            .ok_or("Open Model rules first.".into())
    }
    fn rule_action(&mut self, op: &str, arg: &str, db: &Db, core: &Host) -> Result<()> {
        let p = db.project(&self.project)?;
        let (id, revision, mut rules) = self.draft.clone().ok_or("Missing rule draft")?;
        if p.id != id || p.routing.revision != revision {
            return Err("Rules changed. Reopen the rule editor.".into());
        }
        let index = || arg.parse::<usize>().map_err(err);
        match op {
            "save-rules" => {
                apply(
                    core.clone(),
                    Action::SaveRules {
                        id,
                        revision,
                        rules,
                    },
                )?;
                self.panel.clear();
                self.draft = None;
                self.proposal = None;
                return Ok(());
            }
            "propose" => {
                let text = self.value("request", "");
                let raw = apply(
                    core.clone(),
                    Action::ProposeRules {
                        id,
                        revision,
                        rules,
                        text,
                    },
                )?;
                self.proposal = Some(serde_json::from_str(&raw).map_err(err)?);
                return Ok(());
            }
            "use-proposal" => rules.rows = self.proposal.take().ok_or("No proposed rules")?.rows,
            "discard" => self.proposal = None,
            "restore" => rules = p.routing.previous.clone().ok_or("No previous rules")?,
            "defaults" => {
                rules.rows = Rules::default().rows;
            }
            "test-kev" => {
                let items = vec![Item {
                    title: "Preview".into(),
                    prompt: self.value("test", ""),
                    after: vec![],
                }];
                apply(
                    core.clone(),
                    Action::AskKev {
                        project: id,
                        parent: None,
                        items,
                        draft: Some(rules),
                    },
                )?;
                return Ok(());
            }
            "test" => {}
            "ai" => rules.ai_project = !rules.ai_project,
            "local-policy" => {
                rules.local_workers = match rules.local_workers {
                    LocalWorkers::Off => LocalWorkers::Manual,
                    LocalWorkers::Manual => LocalWorkers::Rules,
                    LocalWorkers::Rules => LocalWorkers::Off,
                }
            }
            "add-rule" if rules.rows.len() < 32 => rules.rows.push(Rule {
                enabled: true,
                mode: "coordinator".into(),
                phrases: String::new(),
            }),
            "rule-mode" => {
                let (i, dest) = arg.split_once(':').ok_or("Missing lane")?;
                let n = i.parse::<usize>().map_err(err)?;
                rules.rows.get_mut(n).ok_or("Missing rule")?.mode = dest.into();
                self.picker.clear();
            }
            _ => {
                let n = index()?;
                if n >= rules.rows.len() {
                    return Err("Missing rule".into());
                }
                match op {
                    "up" if n > 0 => rules.rows.swap(n - 1, n),
                    "down" if n + 1 < rules.rows.len() => rules.rows.swap(n, n + 1),
                    "delete-rule" => {
                        rules.rows.remove(n);
                    }
                    "enabled" => rules.rows[n].enabled = !rules.rows[n].enabled,
                    _ => return Err("Unknown rule operation".into()),
                }
            }
        }
        self.draft = Some((id, revision, rules));
        Ok(())
    }
    pub(super) fn act(&mut self, core: &Host, f: &Frame, key: &str) -> Result<()> {
        let db = core.db.lock().map_err(err)?.clone();
        let (op, arg) = key.split_once(':').unwrap_or((key, ""));
        let id = if matches!(
            op,
            "choose" | "approve" | "risk" | "ask" | "attach" | "detach"
        ) {
            f.batch_id.clone()
        } else {
            self.thread.clone()
        };
        let pid = self.project.clone();
        let run = |a| apply(core.clone(), a);
        let confirm = std::mem::take(&mut self.confirm);
        if op != "pick" {
            self.picker.clear()
        }
        match op {
            _ if op.starts_with("verify-") => self.verification_action(core, &db, f, op, arg)?,
            "back" if self.integration.is_some() => self.close_integration(),
            _ if op.starts_with("combine-") => {
                if !matches!(
                    op,
                    "combine-close" | "combine-cancel" | "combine-stop-publication"
                ) && f.integration_revision != db.revision
                {
                    return Err("The review changed. Check the current selection again.".into());
                }
                if matches!(confirm.as_str(), "combine-push" | "combine-draft")
                    && !matches!(
                        op,
                        "combine-publication" | "combine-cancel" | "combine-close"
                    )
                    && f.inputs.iter().any(|(k, v)| self.fields.get(k) != Some(v))
                {
                    return Err("The form changed. Review publication again.".into());
                }
                self.integration_action(core, &db, op, arg, &confirm)?
            }
            _ if op.starts_with("multi-") => {
                self.review_preferences(core, &db, op, arg, &confirm)?
            }
            "review-retry" => self.confirm = format!("review-retry:{arg}"),
            "review-retry-now" if confirm == format!("review-retry:{arg}") => {
                crate::review::panel::recovery::retry(core, &id, arg)?;
            }
            _ if op.starts_with("review-") => self.review_action(core, &db, op, arg)?,
            "home" => self.open("", ""),
            "back" | "forward" => {
                let (from, to) = if op == "back" {
                    (&mut self.back, &mut self.forward)
                } else {
                    (&mut self.forward, &mut self.back)
                };
                let (project, thread) = from.last().cloned().ok_or("No history")?;
                if !project.is_empty() {
                    if project != self.project {
                        run(Action::Open {
                            id: project.clone(),
                        })?;
                    }
                    if !thread.is_empty() && db.job(&thread)?.project != project {
                        return Err("Task no longer belongs to this project.".into());
                    }
                }
                from.pop();
                Self::remember(to, (&self.project, &self.thread));
                self.navigate(&project, &thread);
                self.archive = db.job(&thread).is_ok_and(|j| j.archived);
            }
            "test-model" => {
                let route = db.selected();
                if route.fingerprint.as_deref() != Some(arg) {
                    return Err("Profile changed. Check your selection.".into());
                }
                capability::start(core, route)?;
            }
            "stop-test" => core.stop(capability::KEY)?,
            "add" | "project" | "jump" | "inspect-storage" => {
                let (p, j) = match op {
                    "add" => (run(Action::Add)?, String::new()),
                    "jump" | "inspect-storage" => (db.job(arg)?.project.clone(), arg.into()),
                    _ => (arg.into(), String::new()),
                };
                if !p.is_empty() {
                    run(Action::Open { id: p.clone() })?;
                    self.open(&p, &j);
                    self.added_project = op == "add";
                    if op == "inspect-storage" {
                        self.expanded.insert("observations".into());
                    }
                }
            }
            "thread" => self.open(&pid, arg),
            "archived" => {
                self.open(&pid, "");
                self.archive = !self.archive;
            }
            "theme" => {
                run(Action::Theme {
                    dark: db.theme != "dark",
                })?;
            }
            "panel" => {
                if self.panel == "verification" {
                    self.close_verification_panel();
                }
                if arg == "rules" && self.draft.is_none() {
                    let p = db.project(&pid)?;
                    self.draft = Some((pid, p.routing.revision, p.routing.current.clone()));
                }
                self.panel = arg.into();
            }
            "reload-rules" => {
                let p = db.project(&pid)?;
                self.draft = Some((pid, p.routing.revision, p.routing.current.clone()));
                self.proposal = None;
            }
            "models" => self.model = arg.into(),
            "pick" => {
                self.picker = if self.picker == arg {
                    String::new()
                } else {
                    arg.into()
                }
            }
            "patch" => self.patch.pick(arg)?,
            "expand" => self.toggle(arg),
            "older" => self.page += 1,
            "newer" => self.page = self.page.saturating_sub(1),
            "plan" => {
                let k = format!("goal-{pid}");
                let prompt = self.value(&k, "");
                let project = db.project(&pid)?;
                let j = run(Action::Plan {
                    id: pid.clone(),
                    model: self.model.clone(),
                    base: project.head.clone(),
                    prompt,
                })?;
                self.fields.remove(&k);
                self.open(&pid, &j);
            }
            "restore-message" => {
                let k = format!("reply-{id}");
                if !self.value(&k, "").trim().is_empty() {
                    return Err("Clear your draft before restoring the unsent message.".into());
                }
                self.fields
                    .insert(k, db.job(&id)?.followup.clone().ok_or("No unsent message")?);
            }
            "reply" => {
                let k = format!("reply-{id}");
                let j = run(Action::Reply {
                    id: id.clone(),
                    text: self.value(&k, ""),
                })?;
                self.fields.remove(&k);
                self.open(&pid, if j.is_empty() { &id } else { &j });
            }
            "choose" => {
                let (n, dest) = arg.split_once(':').ok_or("Missing destination")?;
                self.attachments.remove(&n.parse::<usize>().map_err(err)?);
                let k = format!("{id}-{n}");
                if dest == "auto" {
                    self.choices.remove(&k);
                } else {
                    self.choices.insert(k, dest.into());
                }
            }
            "preview" | "dismiss" => {}
            "ask" => {
                let (items, _) = self.items(db.job(&id)?)?;
                run(Action::AskKev {
                    project: pid,
                    parent: Some(id),
                    items,
                    draft: None,
                })?;
            }
            "approve" | "risk" => {
                let job = db.job(&id)?;
                let (items, choices) = self.items(job)?;
                let expected = f.decisions.clone();
                if choices.len() != expected.len()
                    || expected.is_empty()
                    || self.approval_stamp(job, &items, &expected)? != arg
                {
                    return Err("Refresh the route preview".into());
                }
                if (expected.iter().any(|d| d.risk_level == "high")
                    || job.round.as_ref().is_some_and(|r| r.conflicted()))
                    && (op != "risk" || confirm != format!("risk:{arg}"))
                {
                    self.confirm = format!("risk:{arg}");
                    return Ok(());
                }
                let selections = choices
                    .into_iter()
                    .zip(expected)
                    .map(|(choice, expected)| Selection { choice, expected })
                    .collect();
                run(Action::Approve {
                    attachments: self
                        .attachments
                        .iter()
                        .map(|(i, s)| (*i, s.clone()))
                        .collect(),
                    id: id.clone(),
                    items,
                    selections,
                    confirm_risk: op == "risk",
                })?;
                self.fields.retain(|k, _| !k.contains(&id));
                self.attachments.clear();
                self.choices.retain(|k, _| !k.starts_with(&id));
            }
            "decide" => {
                let (a, token) = arg.split_once(':').ok_or("Expired decision")?;
                run(Action::Decide {
                    id,
                    token: token.into(),
                    allow: a == "once",
                })?;
            }
            "stop" => {
                run(Action::Stop { id })?;
            }
            "pause" => {
                run(Action::Pause { id: arg.into() })?;
            }
            "retry" => {
                run(Action::Retry { id: arg.into() })?;
            }
            "archive" => {
                run(Action::Archive { id })?;
                self.open(&pid, "");
            }
            "inspect" => {
                self.patch = Default::default();
                run(Action::Inspect { id })?;
            }
            "accept" => {
                run(Action::Accept { id: id.clone() })?;
                crate::artifacts::cleanup::after_accept(core, &id)?;
            }
            "ask-auto-files" => self.confirm = format!("auto-files:{pid}"),
            "stop-auto-files" | "enable-auto-files" => {
                let _queue = core.queue.lock().map_err(err)?;
                core.change(|d| {
                    let p = d
                        .projects
                        .iter_mut()
                        .find(|p| p.id == pid)
                        .ok_or("Unknown project.")?;
                    if op == "stop-auto-files" {
                        p.auto_files = None;
                    } else if confirm == format!("auto-files:{pid}")
                        && p.auto_files.is_none()
                        && matches!(arg, "edits" | "builds")
                    {
                        p.auto_files =
                            Some(crate::artifacts::cleanup::project::automatic::Policy::new(
                                arg == "builds",
                            ));
                    } else {
                        return Err("Review automatic file recovery again.".into());
                    }
                    Ok(())
                })?;
            }
            "cleanup-policy" => core.change(|db| {
                let project = db
                    .projects
                    .iter_mut()
                    .find(|p| p.id == pid)
                    .ok_or("Unknown project.")?;
                project.auto_quarantine = !project.auto_quarantine;
                Ok(())
            })?,
            "file-days" | "stop-file-expiry" | "enable-file-expiry" => {
                let _queue = core.queue.lock().map_err(err)?;
                core.change(|d| {
                    let project = d
                        .projects
                        .iter_mut()
                        .find(|p| p.id == pid)
                        .ok_or("Unknown project.")?;
                    let policy = &mut project.file_retention;
                    match op {
                        "file-days" => {
                            policy.days = match arg {
                                "0" => 0,
                                "7" => 7,
                                "30" => 30,
                                "90" => 90,
                                _ => return Err("Invalid retention period.".into()),
                            };
                            policy.automatic = None;
                        }
                        "stop-file-expiry" => policy.automatic = None,
                        _ if matches!(policy.days, 7 | 30 | 90)
                            && matches!(arg, "edits" | "builds")
                            && policy.automatic.is_none()
                            && confirm == format!("file-expiry:{pid}:{}", policy.days) =>
                        {
                            policy.automatic = Some(crate::state::id());
                        }
                        _ => return Err("Review project file retention again.".into()),
                    }
                    project.expire_builds = policy.automatic.is_some() && arg == "builds";
                    Ok(())
                })?;
            }
            "ask-file-expiry" => {
                self.confirm = format!(
                    "file-expiry:{pid}:{}",
                    db.project(&pid)?.file_retention.days
                )
            }
            "delete-file" | "delete-file-now" => {
                use crate::artifacts::cleanup::project::expiry;
                let j = db.job(&id)?;
                let p = db.project(&j.project)?;
                let choice = j
                    .observations
                    .iter()
                    .find_map(|r| {
                        r.outputs
                            .iter()
                            .find(|x| x.token == arg)
                            .and_then(|x| expiry::confirmation(p, j, r, x))
                    })
                    .ok_or("Recovery file is still protected.")?;
                if op == "delete-file" {
                    self.confirm = choice;
                } else if confirm == choice {
                    expiry::delete_confirmed(core, &id, arg, &confirm)?;
                } else {
                    return Err("Review the recovery copy again.".into());
                }
            }
            "keep-days" | "stop-expiry" | "enable-expiry" => core.change(|d| {
                let p = d
                    .projects
                    .iter_mut()
                    .find(|p| p.id == pid)
                    .ok_or("Unknown project.")?;
                let policy = &mut p.retention;
                if op == "keep-days" {
                    policy.days = match arg {
                        "7" => 7,
                        "30" => 30,
                        "90" => 90,
                        "0" => 0,
                        _ => return Err("Invalid period.".into()),
                    };
                    policy.automatic = None;
                } else if op == "stop-expiry" {
                    policy.automatic = None;
                } else if matches!(policy.days, 7 | 30 | 90)
                    && confirm == format!("enroll:{pid}:{}", policy.days)
                {
                    policy.automatic = Some(crate::state::id());
                } else {
                    return Err("Review the retention period again.".into());
                }
                Ok(())
            })?,
            "ask-expiry" => {
                self.confirm = format!("enroll:{pid}:{}", db.project(&pid)?.retention.days)
            }
            "hold-file" | "hold-file-now" | "return-file" | "return-file-now" => {
                let x = db
                    .job(&id)?
                    .observations
                    .iter()
                    .flat_map(|r| &r.outputs)
                    .find(|x| x.token == arg)
                    .ok_or("File selection expired.")?;
                let restore = op.starts_with("return");
                let choice = format!("file:{id}:{}:{restore}", x.token);
                if !op.ends_with("-now") {
                    self.confirm = choice;
                } else if confirm == choice {
                    crate::artifacts::cleanup::project::transfer_one(core, &id, arg, restore)?;
                } else {
                    return Err("Review this file again.".into());
                }
            }
            "reclaim" | "reclaim-now" => {
                let r = db
                    .job(&id)?
                    .observations
                    .iter()
                    .find(|r| r.attempt == arg)
                    .ok_or("Missing quarantine entry.")?;
                let deadline = db
                    .project(&pid)?
                    .retention
                    .deadline(r)
                    .filter(|t| *t <= now())
                    .ok_or("Retention period has not elapsed.")?;
                let token = format!("reclaim:{id}:{arg}:{deadline}:{}", r.cleanup.seal);
                if op == "reclaim" {
                    self.confirm = token
                } else if token == confirm {
                    crate::artifacts::cleanup::retention::reclaim(core, &id, arg, false)?
                } else {
                    return Err("Review the quarantine entry again.".into());
                }
            }
            "check-folder" => {
                let stamp = crate::artifacts::cleanup::folder(core, &id, None)?;
                self.confirm = format!("folder:{id}:{stamp}");
            }
            "accept-folder" => {
                let stamp = confirm
                    .strip_prefix(&format!("folder:{id}:"))
                    .ok_or("Check the folder again.")?;
                crate::artifacts::cleanup::folder(core, &id, Some(stamp))?;
                crate::artifacts::cleanup::after_accept(core, &id)?;
                core.pump()?;
            }
            "quarantine" => self.confirm = format!("stash:{id}:{arg}"),
            "quarantine-now" if confirm == format!("stash:{id}:{arg}") => {
                crate::artifacts::cleanup::change(core, &id, arg, false)?
            }
            "restore-scratch" => crate::artifacts::cleanup::change(core, &id, arg, true)?,
            "check-patch" => {
                self.patch = Default::default();
                run(Action::CheckPatch { id })?;
            }
            "approval-policy" | "suite-policy" => {
                core.change(|db| db.cycle_completion_policy(&pid, op == "approval-policy"))?
            }
            "test-patch" | "start-tests" => {
                let p = db.project(&pid)?;
                let evidence = db
                    .job(&id)?
                    .evidence
                    .as_ref()
                    .ok_or("Check the patch first.")?;
                let token = format!(
                    "run:{id}:{}:{}:{}",
                    evidence.snapshot,
                    evidence.head,
                    p.suite.label()
                );
                if op == "test-patch" {
                    self.confirm = token;
                } else if confirm == token {
                    crate::completion::start_suite(
                        core,
                        &id,
                        p.suite,
                        &evidence.snapshot,
                        &evidence.head,
                    )?;
                } else {
                    return Err("Test selection changed. Confirm again.".into());
                }
            }
            "remove" => self.confirm = "remove".into(),
            "remove-now" if confirm == "remove" => {
                run(Action::Remove { id })?;
            }
            "usage" => {
                if arg == "codex" {
                    run(Action::Usage)?;
                } else {
                    run(Action::ProviderUsage { cli: arg.into() })?;
                }
            }
            "resume" => {
                run(Action::AutoResume {
                    enabled: !db.auto_resume,
                })?;
            }
            "claude" => {
                run(Action::EnableClaude {
                    enabled: !db.claude_enabled,
                })?;
                if db.claude_enabled && self.model == crate::quota::CLAUDE {
                    self.model = "gpt-6-luna".into();
                }
            }
            "updates" => {
                run(Action::Updates)?;
            }
            "update-now" => self.confirm = format!("upgrade:{arg}"),
            "enqueue" | "upgrade" => {
                let (name, version) = arg.split_once(':').ok_or("Missing release")?;
                if op == "upgrade" && confirm != key {
                    return Err("Confirm this update first.".into());
                }
                run(Action::Update {
                    name: name.into(),
                    version: version.into(),
                    immediate: op == "upgrade",
                })?;
            }
            "later" => {
                run(Action::Later { name: arg.into() })?;
            }
            "save-memory" => {
                let key = format!("memory-{pid}");
                let text = self.value(&key, "");
                core.change(|db| {
                    let p = db
                        .projects
                        .iter_mut()
                        .find(|p| p.id == pid)
                        .ok_or("Project missing.")?;
                    p.memory = text;
                    Ok(())
                })?;
                self.attachments.clear();
                self.fields.remove(&key);
            }
            "attach" => {
                let (index, stamp) = arg.split_once(':').ok_or("Preview the attachment first.")?;
                self.attachments
                    .insert(index.parse().map_err(err)?, stamp.to_owned());
            }
            "detach" => {
                self.attachments.remove(&arg.parse::<usize>().map_err(err)?);
            }
            "chat-detail" if matches!(arg, "summary" | "standard" | "detailed") => {
                core.change(|db| {
                    let project = db
                        .projects
                        .iter_mut()
                        .find(|p| p.id == pid)
                        .ok_or("Project missing.")?;
                    project.chat_detail = arg.into();
                    Ok(())
                })?;
            }
            "settings" => {
                let p = db.project(&pid)?;
                let limit = self
                    .value(&format!("limit-{pid}"), &p.limit.to_string())
                    .parse()
                    .map_err(|_| "Allow 1 to 4 parallel tasks")?;
                let notes = self.value(&format!("notes-{pid}"), &p.notes);
                run(Action::Settings {
                    id: pid,
                    notes,
                    limit,
                })?;
                self.panel.clear();
            }
            "engine" => {
                run(Action::Engine)?;
                self.trusted = false;
            }
            "weights" => {
                run(Action::Weights)?;
                self.trusted = false;
            }
            "download" => {
                run(Action::DownloadEngine {
                    backend: arg.into(),
                })?;
                self.trusted = false;
            }
            "profile" => {
                let n = arg.parse::<usize>().map_err(err)?;
                run(Action::SelectProfile {
                    name: db.profiles.get(n).ok_or("Unknown profile")?.name.clone(),
                })?;
                self.trusted = false;
            }
            "trust" => self.trusted = !self.trusted,
            "save-profile" => {
                run(Action::SaveProfile {
                    name: self.value("profile-name", ""),
                    approved: self.trusted,
                })?;
                self.trusted = false;
                self.fields.remove("profile-name");
            }
            "install" => {
                run(Action::InstallKev {
                    download: arg == "get",
                })?;
            }
            "automatic" => {
                run(Action::AutoKev {
                    enabled: !db.auto_kev,
                })?;
            }
            _ if self.panel == "rules" => self.rule_action(op, arg, &db, core)?,
            _ => return Err("Action is no longer available".into()),
        }
        Ok(())
    }
}
