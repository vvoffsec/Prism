use super::*;
use crate::quota::{CLAUDE, GEMINI};

#[derive(Default)]
pub(super) struct Frame {
    pub data: String,
    pub buttons: HashSet<String>,
    pub inputs: HashMap<String, String>,
    pub decisions: Vec<Decision>,
    zone: &'static str,
}
fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.into()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}
fn stamp(t: u64) -> String {
    if t == 0 {
        return "unknown".into();
    }
    let Ok(d) = time::OffsetDateTime::from_unix_timestamp(t as i64) else {
        return "unknown".into();
    };
    format!(
        "{:02}/{:02}  {:02}:{:02} UTC",
        d.month() as u8,
        d.day(),
        d.hour(),
        d.minute()
    )
}
fn on(v: bool) -> &'static str {
    if v {
        "On"
    } else {
        "Off"
    }
}
fn label(j: &Job) -> String {
    clip(if j.planner { &j.prompt } else { &j.title }, 48)
}
fn health(j: &Job) -> &'static str {
    match j.state.as_str() {
        "Review" | "Accepted" | "Answered" => "good",
        "Held" | "Waiting" | "Failed" | "Interrupted" | "Approval" | "Proposed" | "No changes" => {
            "warn"
        }
        _ => "note",
    }
}
fn lane_label(id: &str) -> &'static str {
    LANES
        .iter()
        .find(|l| l.id == id)
        .map_or("Automatic", |l| l.label)
}
impl Frame {
    fn emit(&mut self, kind: &str, key: &str, text: &str) {
        for s in [self.zone, kind, key, text] {
            self.data.push_str(&s.replace('\0', "�"));
            self.data.push('\0');
        }
    }
    fn text(&mut self, kind: &str, s: impl AsRef<str>) {
        self.emit(kind, "", s.as_ref())
    }
    // Keep the original message for Copy. Render only text and fenced code.
    fn message(&mut self, author: &str, entry: &crate::chat::Entry) {
        let state = if entry.status == "incomplete" {
            "    /    Interrupted"
        } else {
            ""
        };
        self.emit(
            "speaker",
            &entry.text,
            &format!("{}    /    {}{}", author, stamp(entry.at), state),
        );
        if entry.kind == "user" || entry.text.matches("```").count() > 64 {
            self.text("body", &entry.text);
            return;
        }
        for (i, part) in entry.text.split("```").enumerate() {
            if part.is_empty() {
                continue;
            }
            if i % 2 == 1 {
                let code = part
                    .split_once('\n')
                    .filter(|(language, _)| {
                        language.len() <= 24
                            && language
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || "-+#_".contains(c))
                    })
                    .map_or(part, |(_, code)| code);
                self.text("copy", code.trim_end_matches('\n'));
            } else {
                self.text("body", part.trim());
            }
        }
    }
    fn line(&mut self) {
        self.text("line", "")
    }
    fn input(&mut self, d: &Desk, k: &str, label: &str, default: &str, long: bool) {
        let text = d.value(k, default);
        self.text("label", label);
        self.emit(if long { "compose" } else { "field" }, k, &text);
        self.inputs.insert(k.into(), text);
    }
    fn button(&mut self, key: &str, s: &str) {
        self.row(&[(key, s)])
    }
    fn row(&mut self, items: &[(&str, &str)]) {
        let mut keys = Vec::new();
        let mut labels = Vec::new();
        for (key, label) in items {
            if key.is_empty() {
                continue;
            }
            self.buttons.insert(key.trim_start_matches('*').to_string());
            keys.push(*key);
            labels.push(label.replace('\x1f', " "));
        }
        if !keys.is_empty() {
            self.emit("buttons", &keys.join("\x1f"), &labels.join("\x1f"))
        }
    }
    fn link(&mut self, key: &str, title: &str, sub: &str, picked: bool) {
        self.buttons.insert(key.into());
        self.emit(
            if picked { "picked" } else { "link" },
            key,
            &format!(
                "{}\x1f{}",
                title.replace('\x1f', " "),
                sub.replace('\x1f', " ")
            ),
        )
    }
    fn destination(&mut self, d: &Decision) {
        self.text(
            "label",
            format!(
                "{}   /   {}   /   {} risk{}",
                d.route.model,
                d.source,
                d.risk_level,
                d.confidence
                    .map_or(String::new(), |n| format!("   /   {:.0}%", n * 100.))
            ),
        );
        self.text("note", &d.reason);
        if d.needs_security_audit {
            self.text("warn", "Review requested before accepting changes")
        }
        if let Some(e) = &d.blocked {
            self.text("warn", e);
        }
    }
    fn lanes(&mut self, key: &str) {
        for l in lanes() {
            self.button(&format!("{key}:{}", l.id), l.label);
            if let Some(m) = l.unavailable {
                self.text("note", m);
            }
        }
    }
    fn queue(&mut self, j: &Job) {
        let id = &j.id;
        match j.state.as_str() {
            "Held" => self.button(&format!("retry:{id}"), "Check and retry"),
            "Queued" | "Waiting" => self.button(&format!("pause:{id}"), "Pause"),
            _ => {}
        }
    }
}
impl Desk {
    pub(super) fn view(&self, core: &Host, db: &Db) -> Result<Frame> {
        let mut f = Frame {
            zone: "meta",
            ..Default::default()
        };
        f.emit(
            &self.seq.to_string(),
            &db.theme,
            &format!(
                "{}-{}-{}-{}",
                self.project, self.thread, self.panel, self.page
            ),
        );
        #[cfg(any(test, feature = "live-fixtures"))]
        {
            f.zone = "fixture";
            f.emit("native", "", "");
        }
        f.zone = "bar";
        let updates = db
            .releases
            .iter()
            .any(|r| r.status.starts_with("New") && db.later.get(&r.name) != Some(&r.offered));
        f.row(&[
            ("home", "All projects"),
            ("add", "Add project"),
            ("panel:usage", "Usage"),
            (
                "panel:updates",
                if updates { "Updates  •" } else { "Updates" },
            ),
            ("theme", if db.theme == "dark" { "Light" } else { "Dark" }),
        ]);
        f.zone = "feed";
        if !self.message.is_empty() {
            f.text("warn", &self.message);
            f.button("dismiss", "Dismiss");
            f.line()
        }
        if !self.panel.is_empty() {
            f.button("panel:", "‹  Back");
            self.panel_view(&mut f, db)?;
        } else if self.project.is_empty() {
            self.home(&mut f, db)
        } else {
            let p = db.project(&self.project)?;
            if self.thread.is_empty() {
                self.coordinator(&mut f, p, db)
            } else {
                let j = db.job(&self.thread)?;
                self.job(&mut f, j, db, core)?;
            }
        }
        if !self.project.is_empty() && !matches!(self.panel.as_str(), "usage" | "updates" | "local")
        {
            f.zone = "rail";
            let p = db.project(&self.project)?;
            f.text("head", &p.name);
            f.button("thread:", "Coordinator");
            f.row(&[
                ("panel:rules", "Routing Rules"),
                ("panel:settings", "Settings"),
            ]);
            f.line();
            f.button(
                "archived",
                if self.archive {
                    "Show active threads"
                } else {
                    "View archive"
                },
            );
            for j in db
                .jobs
                .iter()
                .rev()
                .filter(|j| j.project == p.id && j.archived == self.archive)
            {
                let sub = format!(
                    "{}   /   {}",
                    if j.planner { "Plan" } else { &j.route.model },
                    j.state
                );
                f.link(
                    &format!("thread:{}", j.id),
                    &label(j),
                    &sub,
                    j.id == self.thread,
                )
            }
        } else if self.panel.is_empty() || self.panel == "usage" {
            f.zone = "rail";
            for (head, k) in [("Needs attention", "warn"), ("Ready to review", "good")] {
                f.text("head", head);
                let mut n = 0;
                for j in db.jobs.iter().rev().filter(|j| {
                    !j.archived
                        && if k == "good" {
                            j.state == "Review"
                        } else {
                            health(j) == k
                        }
                }) {
                    let p = db.project(&j.project)?;
                    f.link(
                        &format!("jump:{}", j.id),
                        &label(j),
                        &format!("{}   /   {}", p.name, j.state),
                        false,
                    );
                    n += 1;
                }
                if n == 0 {
                    f.text("note", "Nothing pending")
                }
                f.line();
            }
        } else {
            f.zone = "rail";
            f.text("head", "Preferences");
            f.button("panel:local", "Local models");
            f.button("panel:usage", "Usage and queue");
            f.button("panel:updates", "Updates");
            if !self.project.is_empty() {
                f.button("panel:settings", "Project settings");
                f.button("panel:rules", "Routing Rules");
            }
        }
        Ok(f)
    }
    fn home(&self, f: &mut Frame, db: &Db) {
        f.text("title", "All projects");
        if db.projects.is_empty() {
            f.text("head", "Start with a local repository");
            f.text("body","Choose a trusted Git repository with a commit. Each task gets a separate branch and worktree. Your uncommitted edits stay in the original checkout.");
            f.button("*add", "Add project");
        } else {
            f.text(
                "note",
                format!(
                    "{} projects    /    {} active threads",
                    db.projects.len(),
                    db.jobs.iter().filter(|j| j.live()).count()
                ),
            );
            f.line();
            let mut projects: Vec<_> = db.projects.iter().collect();
            projects.sort_by_key(|p| {
                std::cmp::Reverse(
                    db.jobs
                        .iter()
                        .filter(|j| j.project == p.id)
                        .map(|j| j.event)
                        .max()
                        .unwrap_or(0),
                )
            });
            for p in projects {
                let jobs: Vec<_> = db
                    .jobs
                    .iter()
                    .filter(|j| j.project == p.id && !j.archived)
                    .collect();
                let recent = jobs.iter().max_by_key(|j| j.event);
                let summary = recent.map_or_else(
                    || "No tasks yet".into(),
                    |j| {
                        let what = j.plan.as_ref().map_or(j.detail.as_str(), |p| &p.reply);
                        format!(
                            "{}  ·  {}    /    {}",
                            j.state,
                            clip(what, 115),
                            stamp(j.at)
                        )
                    },
                );
                f.link(&format!("project:{}", p.id), &p.name, &summary, false);
                if jobs.iter().any(|j| j.event > p.seen) {
                    f.text("good", "Updated since your last visit")
                }
                f.line();
            }
        }
        f.button("panel:local", "Local models and Kev");
    }
    fn coordinator(&self, f: &mut Frame, p: &Project, db: &Db) {
        f.text("title", &p.name);
        f.text("note", p.root.to_string_lossy());
        if self.picker != "model" {
            let mut count = 0;
            for j in db
                .jobs
                .iter()
                .rev()
                .filter(|j| j.project == p.id && j.planner && !j.archived)
            {
                count += 1;
                f.line();
                f.link(
                    &format!("thread:{}", j.id),
                    &clip(&j.prompt, 240),
                    &format!("{}   /   {}   /   {}", j.route.model, j.state, stamp(j.at)),
                    false,
                );
                f.text(health(j), j.plan.as_ref().map_or(&j.detail, |a| &a.reply));
                if j.state == "Proposed" {
                    f.button(&format!("*thread:{}", j.id), "Review tasks")
                }
                f.queue(j)
            }
            if count == 0 {
                f.line();
                f.text("head", "What should we work on?");
                f.text("note","Describe a goal, then review the proposed tasks and their destinations before dispatch.")
            }
        }
        if self.picker == "model" {
            f.text("label", "Choose a coordinator");
            let mut models = db
                .capacity
                .as_ref()
                .map(|c| c.models.clone())
                .unwrap_or_default();
            if models.is_empty() {
                models = vec![
                    "gpt-6-luna".into(),
                    "gpt-6-sol".into(),
                    "gpt-6.3-astra".into(),
                ]
            }
            let restricted = p.routing.current.ai_project || p.name.eq_ignore_ascii_case("Prism");
            if db.claude_enabled && !restricted {
                models.push(CLAUDE.into())
            }
            if !restricted {
                models.push(GEMINI.into());
            }
            if !restricted && db.selected_profile.is_some() {
                models.push("local/gguf".into());
            }
            for m in models {
                f.button(&format!("models:{m}"), &m)
            }
            f.button("pick:model", "Close list");
        } else {
            f.zone = "bottom";
            let k = format!("goal-{}", p.id);
            f.input(self, &k, "Message coordinator", "", true);
            let model = if (p.routing.current.ai_project || p.name.eq_ignore_ascii_case("Prism"))
                && !self.model.starts_with("gpt-")
                && self.model != "local/gguf"
            {
                "gpt-6-luna"
            } else {
                &self.model
            };
            f.row(&[
                ("pick:model", &format!("{model}  ▾")),
                (
                    "*plan",
                    if model == "local/gguf" {
                        "Preview local task"
                    } else {
                        "Plan"
                    },
                ),
            ]);
            f.text("note",if model=="local/gguf"{"Local execution only. Review before launch."}else{"Shares your goal and repository with the CLI. AI development uses GPT.    Ctrl+Enter to plan."});
        }
    }
    fn job(&self, f: &mut Frame, j: &Job, db: &Db, core: &Host) -> Result<()> {
        f.text("title", if j.planner { "Coordinator" } else { &j.title });
        f.text(
            health(j),
            format!(
                "{}    /    {}    /    {}",
                j.route.model,
                j.state,
                stamp(j.at)
            ),
        );
        if !j.detail.is_empty() {
            f.text("note", &j.detail)
        }
        if let Some(t) = j.reset {
            f.text("warn", format!("Recheck after {}", stamp(t)))
        }
        if j.live() {
            f.button("stop", "Stop turn")
        }
        if !j.archived {
            f.queue(j)
        }
        if j.planner {
            f.line();
            f.text("label", "You");
            f.text("body", &j.prompt);
            if let Some(plan) = &j.plan {
                f.text("label", "Coordinator");
                f.text("body", &plan.reply);
                if j.state == "Proposed" && !j.archived && !plan.tasks.is_empty() {
                    self.batch(f, j, db)?;
                }
            }
        } else {
            if let Some(d) = &j.decision {
                f.text("note", format!("{}    /    {}", d.source, d.reason))
            }
            if !j.after.is_empty() {
                f.text(
                    "note",
                    format!(
                        "Depends on {}",
                        j.after
                            .iter()
                            .filter_map(|id| db.job(id).ok())
                            .map(label)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )
            }
            self.chat(f, j, core)?;
        }
        f.zone = "feed";
        f.line();
        let showing = self.expanded.contains("checkout");
        f.button(
            "expand:checkout",
            if showing {
                "Hide worktree"
            } else {
                "Worktree and changes"
            },
        );
        if showing {
            f.text("mono", j.branch());
            if j.removed {
                f.text("note", "Checkout removed. Branch retained.")
            } else {
                f.text("copy", core.wt(&j.id)?.to_string_lossy());
                if !j.live() {
                    f.button("inspect", "Refresh changes");
                    if j.state == "Review" {
                        f.text(
                            "note",
                            "Commit the reviewed changes in this worktree before accepting.",
                        );
                        f.button("accept", "Accept revision");
                    }
                }
                f.text("mono", &j.changes);
                if j.archived && !j.live() {
                    if self.confirm == "remove" {
                        f.text(
                            "warn",
                            "Remove the verified clean checkout? The branch will be retained.",
                        );
                        f.row(&[("remove-now", "Confirm removal"), ("dismiss", "Cancel")]);
                    } else {
                        f.button("remove", "Remove checkout")
                    }
                }
            }
        }
        if !j.live() {
            f.button(
                "archive",
                if j.archived {
                    "Restore thread"
                } else {
                    "Archive thread"
                },
            );
        }
        Ok(())
    }
    fn chat(&self, f: &mut Frame, j: &Job, core: &Host) -> Result<()> {
        let log = match commands::read_chat(core, &j.id) {
            Ok(log) => log,
            Err(error) => {
                f.text("warn", format!("Cannot read this transcript. {error}"));
                return Ok(());
            }
        };
        for req in log.requests.iter().take(1) {
            f.text("warn", format!("Approval needed    /    {}", req.kind));
            f.text("mono", &req.cwd);
            f.text("body", &req.reason);
            f.text("mono", &req.action);
            f.row(&[
                (&format!("decide:no:{}", req.token), "Decline"),
                (&format!("*decide:once:{}", req.token), "Allow once"),
            ])
        }
        f.line();
        f.text("note", "Conversation    /    newest first");
        if log.entries.is_empty() {
            f.text("label", "You");
            f.text("body", &j.prompt)
        }
        if let Some(msg) = &j.followup {
            if !log
                .entries
                .last()
                .is_some_and(|e| e.kind == "user" && e.text == *msg)
            {
                f.text("label", "Pending message");
                f.text("body", msg);
            }
        }
        let start = self.page * 36;
        if start > 0 {
            f.button("newer", "Newer messages")
        }
        for (i, e) in log.entries.iter().enumerate().rev().skip(start).take(36) {
            match e.kind.as_str() {
                "user" | "assistant" => f.message(
                    if e.kind == "user" {
                        "You"
                    } else {
                        &j.route.model
                    },
                    e,
                ),
                "notice" | "decision" => f.text("note", format!("{}  {}", e.text, e.detail)),
                _ => {
                    let key = format!("entry-{i}");
                    let text = e
                        .text
                        .split_once(" -Command ")
                        .map_or(e.text.as_str(), |(_, s)| s);
                    let short = if e.kind == "edit" {
                        text.rsplit('\\').next().unwrap_or(text)
                    } else {
                        text
                    };
                    f.link(
                        &format!("expand:{key}"),
                        &format!("{}    /    {}    ›", e.kind, e.status),
                        &clip(short, 120),
                        false,
                    );
                    if self.expanded.contains(&key) {
                        f.text("mono", &e.text);
                        f.text("mono", &e.detail)
                    }
                }
            }
        }
        if log.entries.len() > start + 36 {
            f.button("older", "Earlier messages")
        }
        if log.cut {
            f.text("note", "Earlier entries were trimmed.")
        }
        if !j.archived
            && !j.removed
            && j.session.is_some()
            && matches!(
                j.state.as_str(),
                "Review" | "No changes" | "Stopped" | "Failed" | "Interrupted"
            )
        {
            f.zone = "bottom";
            f.input(self, &format!("reply-{}", j.id), "Message worker", "", true);
            if j.followup.is_some() {
                f.row(&[
                    ("*reply", "Send"),
                    ("restore-message", "Restore unsent message"),
                ]);
            } else {
                f.button("*reply", "Send");
            }
        }
        Ok(())
    }
    fn batch(&self, f: &mut Frame, j: &Job, db: &Db) -> Result<()> {
        let (items, choices) = self.items(j)?;
        f.line();
        f.text(
            "head",
            format!(
                "Review {} task{}",
                items.len(),
                if items.len() == 1 { "" } else { "s" }
            ),
        );
        f.row(&[
            ("preview", "Preview routes"),
            ("ask", "Ask Kev"),
            ("panel:rules", "Routing Rules"),
        ]);
        let preview = db.preview(&j.project, Some(&j.id), &items, &choices, None);
        match preview {
            Ok(ds) => f.decisions = ds,
            Err(e) => f.text("warn", e),
        }
        for (n, t) in items.iter().enumerate() {
            let k = format!("{}-{n}", j.id);
            f.line();
            f.input(
                self,
                &format!("title-{k}"),
                &format!("Task {}", n + 1),
                &t.title,
                false,
            );
            f.input(self, &format!("task-{k}"), "Instructions", &t.prompt, true);
            if !t.after.is_empty() {
                f.text(
                    "note",
                    format!(
                        "After tasks {:?}",
                        t.after.iter().map(|x| x + 1).collect::<Vec<_>>()
                    ),
                );
            }
            f.button(
                &format!("pick:lane-{n}"),
                &format!(
                    "Destination    /    {}  ▾",
                    lane_label(choices[n].as_deref().unwrap_or(""))
                ),
            );
            if self.picker == format!("lane-{n}") {
                f.button(&format!("choose:{n}:auto"), "Automatic");
                f.lanes(&format!("choose:{n}"));
            }
            if let Some(d) = f.decisions.get(n).cloned() {
                f.destination(&d)
            }
        }
        f.zone = "bottom";
        if f.decisions.len() == items.len() && f.decisions.iter().all(|d| d.blocked.is_none()) {
            use sha2::{Digest, Sha256};
            let stamp = format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&f.decisions).map_err(err)?)
            );
            if self.confirm == format!("risk:{stamp}") {
                f.text(
                    "warn",
                    "High risk. Verify the instructions, destination and checkout before dispatch.",
                );
                f.row(&[
                    (&format!("*risk:{stamp}"), "Confirm high-risk tasks"),
                    ("dismiss", "Cancel"),
                ])
            } else {
                f.button(&format!("*approve:{stamp}"), "Approve and start")
            }
        } else {
            f.text("warn", "Resolve blocked routes before dispatch.");
            f.row(&[("panel:usage", "Usage"), ("panel:local", "Local models")])
        }
        Ok(())
    }
}

impl Desk {
    fn panel_view(&self, f: &mut Frame, db: &Db) -> Result<()> {
        match self.panel.as_str() {
            "settings" => {
                let p = db.project(&self.project)?;
                f.text("title", "Project settings");
                f.text("head", &p.name);
                f.text("copy", p.root.to_string_lossy());
                f.input(
                    self,
                    &format!("limit-{}", p.id),
                    "Parallel workers    /    1 to 4",
                    &p.limit.to_string(),
                    false,
                );
                let k = format!("notes-{}", p.id);
                f.input(self, &k, "Project notes", &p.notes, true);

                f.row(&[
                    ("*settings", "Save settings"),
                    ("panel:rules", "Routing Rules"),
                    ("panel:local", "Local models"),
                ]);
            }
            "usage" => {
                f.text("title", "Usage and queue");
                f.button(
                    "resume",
                    &format!("Automatic resume    /    {}", on(db.auto_resume)),
                );
                f.text("note","Prism checks capacity again after reset while open. A retry stays on the original provider and model.");
                for (cli, name) in [
                    ("codex", "Codex"),
                    ("claude", "Claude Code"),
                    ("agy", "Antigravity"),
                ] {
                    f.line();
                    f.text("head", name);
                    if cli == "claude" {
                        f.text("note","Enable only for your own authorized CLI account. AI development excludes Claude.");
                        f.button(
                            "claude",
                            &format!("Claude Code    /    {}", on(db.claude_enabled)),
                        );
                    }
                    if let Some(cap) = db.allowance(cli) {
                        if cap.windows.is_empty() {
                            f.text("warn", "No confirmed usage windows");
                        }
                        if cap.models.is_empty() {
                            f.text("warn", "Model unconfirmed");
                        }
                        for (i, (used, len, reset)) in cap.windows.iter().enumerate() {
                            let window = match len {
                                Some(10080) => "Weekly".into(),
                                Some(m) => format!("{:.1} hours", *m as f64 / 60.),
                                None => format!("Window {}", i + 1),
                            };
                            f.emit(
                                "meter",
                                &used.min(&100).to_string(),
                                &format!(
                                    "{window}   /   {used}% used    ·    Reset {}",
                                    reset.map(stamp).unwrap_or_else(|| "unknown".into())
                                ),
                            );
                        }
                        f.text("note", format!("Last checked {}", stamp(cap.checked)));
                    } else {
                        f.text("note", "No confirmed usage data")
                    }
                    if cli != "claude" || db.claude_enabled {
                        f.button(&format!("usage:{cli}"), "Check usage");
                    }
                }
                f.line();
                f.text("head", "Pending tasks");
                let mut n = 0;
                for j in db.jobs.iter().filter(|j| {
                    !j.archived && matches!(j.state.as_str(), "Queued" | "Waiting" | "Held")
                }) {
                    n += 1;
                    f.link(
                        &format!("jump:{}", j.id),
                        &label(j),
                        &format!("{}  /  {}  /  {}", j.route.model, j.state, j.detail),
                        false,
                    );
                    if let Some(t) = j.reset {
                        f.text("warn", format!("Next check {}", stamp(t)))
                    }
                    f.queue(j);
                }
                if n == 0 {
                    f.text("note", "The queue is empty.")
                }
            }
            "updates" => {
                f.text("title", "Updates");
                f.text(
                    "body",
                    "Checks run at startup. You can keep working on the installed versions.",
                );
                f.button("updates", "Check again");
                for r in &db.releases {
                    f.line();
                    f.text("head", format!("{}    {}", r.name, r.installed));
                    f.text("body", format!("{}   {}", r.status, r.offered));
                    f.text("note", format!("Checked {}", stamp(r.checked)));
                    if !r.url.is_empty() {
                        f.text("copy", &r.url);
                    }
                    if r.status.starts_with("New") {
                        if db.later.get(&r.name) == Some(&r.offered) {
                            f.text("note", "Deferred")
                        } else {
                            f.button(&format!("later:{}", r.name), "Later");
                        }
                    }
                }
            }
            "local" => {
                f.text("title", "Local models");
                f.text("note","Coding models run through the official Codex CLI and a trusted llama.cpp-compatible server.");
                for (i, p) in db.profiles.iter().enumerate() {
                    f.link(
                        &format!("profile:{i}"),
                        &p.name,
                        if p.route.approved_non_claude {
                            "Approved non-Claude model"
                        } else {
                            "Standard worker"
                        },
                        db.selected_profile.as_ref() == Some(&p.name),
                    );
                }
                f.line();
                f.text("head", "Inference engine");
                f.text("note", "llama.cpp b13810    /    Windows x64    /    MIT");
                f.row(&[
                    ("download:cpu", "CPU · 28 MB"),
                    ("download:vulkan", "Vulkan · 31 MB"),
                    ("download:sycl", "SYCL · 187 MB"),
                ]);
                f.button("engine", "Choose llama-server.exe");
                if let Some(p) = &db.engine {
                    f.text("mono", p.to_string_lossy())
                }
                f.button("weights", "Choose GGUF weights");
                if let Some(p) = &db.weights {
                    f.text("mono", p.to_string_lossy())
                }
                f.input(self, "profile-name", "Profile name", "", false);
                f.button(
                    "trust",
                    &format!(
                        "I verified this is a non-Claude model    /    {}",
                        on(self.trusted)
                    ),
                );
                f.button("*save-profile", "Verify and save profile");
                f.line();
                f.text("head", "Kev 4B");
                f.text("note","Optional local routing on a separate CPU runtime. Phrase rules work without it.");
                if let Some(p) = &db.kev {
                    f.text("mono", p.to_string_lossy())
                }
                f.row(&[
                    ("install:get", "Download Kev 4B"),
                    ("install:pick", "Choose model folder"),
                ]);
                f.button(
                    "automatic",
                    &format!(
                        "Consult Kev for unmatched tasks    /    {}",
                        on(db.auto_kev)
                    ),
                );
            }
            "rules" => {
                let p = db.project(&self.project)?;
                let rules = self.rules()?;
                f.text("title", "Routing Rules");
                f.text(
                    "note",
                    format!(
                        "{}    /    Revision {}    /    First enabled match wins",
                        p.name, p.routing.revision
                    ),
                );
                f.row(&[
                    (
                        "ai",
                        &format!("AI development    /    {}", on(rules.ai_project)),
                    ),
                    (
                        "local-policy",
                        &format!("Local workers    /    {:?}", rules.local_workers),
                    ),
                ]);
                f.text("note","AI projects require GPT coordination. Claude is excluded in every role. Use Manual to require an explicit local selection.");
                f.input(self, "test", "Test an instruction", "", false);
                f.row(&[("test", "Preview"), ("test-kev", "Ask Kev")]);
                let text = self.value("test", "");
                if !text.trim().is_empty() {
                    let items = [Item {
                        title: "Preview".into(),
                        prompt: text,
                        after: vec![],
                    }];
                    match db.preview(&p.id, None, &items, &[None], Some(&rules)) {
                        Ok(ds) => f.destination(&ds[0]),
                        Err(e) => f.text("warn", e),
                    }
                }
                f.line();
                f.text("head", "Draft with Codex");
                f.text("note","Only the request and phrase list go to GPT-6 Luna. Review changes before saving.");
                f.input(self, "request", "Describe the rule change", "", false);
                f.button("propose", "Draft a rule with Codex");
                if let Some(proposal) = &self.proposal {
                    for r in &proposal.rows {
                        f.text(
                            "body",
                            format!(
                                "{}   /   {}   /   {}",
                                lane_label(&r.mode),
                                on(r.enabled),
                                r.phrases
                            ),
                        )
                    }
                    f.row(&[("use-proposal", "Apply to draft"), ("discard", "Discard")]);
                }
                for (i, r) in rules.rows.iter().enumerate() {
                    f.line();
                    f.input(
                        self,
                        &format!("phrase-{i}"),
                        &format!("Rule {}    /    Comma-separated phrases", i + 1),
                        &r.phrases,
                        false,
                    );
                    f.row(&[
                        (
                            &format!("pick:rule-{i}"),
                            &format!("{}  ▾", lane_label(&r.mode)),
                        ),
                        (&format!("enabled:{i}"), on(r.enabled)),
                        (
                            &if i > 0 {
                                format!("up:{i}")
                            } else {
                                String::new()
                            },
                            "Up",
                        ),
                        (
                            &if i + 1 < rules.rows.len() {
                                format!("down:{i}")
                            } else {
                                String::new()
                            },
                            "Down",
                        ),
                        (&format!("delete-rule:{i}"), "Delete"),
                    ]);
                    if self.picker == format!("rule-{i}") {
                        f.lanes(&format!("rule-mode:{i}"));
                    }
                }
                f.row(&[
                    ("add-rule", "Add rule"),
                    ("defaults", "Default phrases"),
                    ("reload-rules", "Discard draft"),
                ]);
                if p.routing.previous.is_some() {
                    f.button("restore", "Load previous revision")
                }
                f.zone = "bottom";
                f.button("*save-rules", "Save rules");
            }
            _ => return Err("Unknown panel".into()),
        }
        Ok(())
    }
}
