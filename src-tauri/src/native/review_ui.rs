use super::view::{clip, label, stamp};
use super::*;
use crate::review::{
    self,
    diff::{self, Snapshot},
    panel, Comment, Record,
};
use std::collections::BTreeSet;
mod multi;

pub(super) fn record_verdict(
    db: &mut Db,
    id: &str,
    snapshot: &str,
    text: String,
    disposition: &str,
) -> Result<()> {
    db.ensure_source_free(id)?;
    let member = db
        .jobs
        .iter_mut()
        .find(|x| x.id == id && x.state == "Answered")
        .ok_or("No completed review.")?;
    let r = member.review.as_mut().ok_or("No completed review.")?;
    if r.decided.is_some() || snapshot != r.snapshot {
        return Err("Review outdated or already decided. Review the current changes.".into());
    }
    r.findings = text;
    r.disposition = disposition.into();
    r.decided = Some(now());
    member.event = db.revision;
    Ok(())
}

pub(super) fn can_open(j: &Job) -> bool {
    !j.planner
        && j.review.is_none()
        && !j.removed
        && !j.live()
        && !matches!(j.state.as_str(), "Queued" | "Waiting" | "Held")
}
pub(super) struct Changes {
    snapshot: Snapshot,
    selected: BTreeSet<usize>,
    file: usize,
    offset: usize,
    anchor: Option<usize>,
    packet: Option<Job>,
    feedback: Option<String>,
    setup: Option<Setup>,
    batch: Option<Box<panel::Batch>>,
}
enum Setup {
    Solo,
    Multi(panel::Settings),
}
fn targets(db: &Db) -> Vec<(String, Route)> {
    let mut rows = vec![(
        model_name("gpt-6-luna"),
        Route {
            model: "gpt-6-luna".into(),
            ..Default::default()
        },
    )];
    if db.claude_enabled {
        rows.push((
            format!("Claude Code · {}", model_name(crate::quota::CLAUDE)),
            Route {
                model: crate::quota::CLAUDE.into(),
                ..Default::default()
            },
        ))
    }
    rows.extend(
        db.profiles
            .iter()
            .map(|p| (format!("Local · {}", p.name), p.route.clone())),
    );
    rows
}
fn recipient(db: &Db, route: &Route) -> String {
    targets(db)
        .into_iter()
        .find(|(_, r)| r == route)
        .map_or_else(|| model_name(&route.model), |(name, _)| name)
}
fn file_count(n: usize) -> String {
    format!("{n} {}", if n == 1 { "file" } else { "files" })
}
fn publisher_label(name: &str) -> &str {
    if name.is_empty() {
        "Unknown"
    } else {
        name
    }
}
fn category(r: &Record) -> &'static str {
    if r.independent() {
        "Blind cross-vendor review"
    } else if !r.round.is_empty() {
        if !r.author_publisher.is_empty() && r.author_publisher == r.reviewer_publisher {
            "Advisory · Same publisher"
        } else {
            "Advisory · Publisher unknown"
        }
    } else {
        "Separate review · Publisher unknown"
    }
}
fn feedback(j: &Job, snap: &str) -> Result<String> {
    let mut text = String::new();
    for c in j
        .comments
        .iter()
        .filter(|c| c.snapshot == snap && c.sent.is_none())
    {
        text.push_str(&format!(
            "{} ({} line {})\n{}\n\n",
            c.path, c.side, c.line, c.text
        ))
    }
    if text.is_empty() || text.len() > 8000 {
        return Err("Feedback must fit in 8,000 bytes.".into());
    }
    if rule_request(&text) || (!j.route.local && local_only(&text)) {
        return Err(
            "This feedback cannot be sent to the original model under the current rules.".into(),
        );
    }
    Ok(text)
}
const PAGE: usize = 40;
impl Changes {
    pub(super) fn key(&self) -> String {
        format!(
            "patch-{}-{}-{:?}-{}-{}-{}",
            self.file,
            self.offset,
            self.anchor,
            match self.setup {
                None => "changes",
                Some(Setup::Solo) => "solo",
                Some(Setup::Multi(_)) => "multi",
            },
            self.packet.is_some() || self.batch.is_some(),
            self.feedback.is_some()
        )
    }
    fn load(snapshot: Snapshot) -> Self {
        let selected = snapshot
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.new && f.omitted.is_empty())
            .map(|(i, _)| i)
            .collect();
        Self {
            snapshot,
            selected,
            offset: 0,
            file: 0,
            anchor: None,
            packet: None,
            feedback: None,
            setup: None,
            batch: None,
        }
    }
    fn notes(&self, f: &mut Frame, j: &Job) {
        let mut ready = false;
        for (i, c) in j.comments.iter().enumerate() {
            let stale = c.snapshot != self.snapshot.id;
            let status = if stale {
                "Outdated"
            } else if c.sent.is_some() {
                "Sent"
            } else {
                ready = true;
                "Draft"
            };
            f.text(
                if stale { "warn" } else { "label" },
                format!(
                    "{status}    /    {} · {} {}    /    {}",
                    c.path,
                    c.side,
                    c.line,
                    stamp(c.at)
                ),
            );
            f.text("body", &c.text);
            if c.sent.is_none() {
                f.button(&format!("review-delete:{i}"), "Remove note")
            }
        }
        if ready && j.session.is_some() && !j.archived && j.followup.is_none() {
            f.button("*review-feedback", "Preview feedback")
        }
    }
    pub(super) fn render(&self, d: &Desk, f: &mut Frame, j: &Job, db: &Db) -> Result<()> {
        let snap = &self.snapshot;
        f.text(
            "label",
            format!(
                "Changes    /    {}    /    {}",
                file_count(snap.files.len()),
                clip(&snap.id, 10)
            ),
        );
        if let Some(text) = &self.feedback {
            f.text(
                "head",
                format!("Send to {} · {}", label(j), recipient(db, &j.route)),
            );
            f.text(
                "note",
                "Continues the original session. Only the following notes will be sent.",
            );
            f.text("mono", text);
            f.row(&[("review-back", "Back"), ("*review-send", "Send feedback")]);
            return Ok(());
        }
        if let Some(job) = &self.packet {
            let r = job.review.as_ref().unwrap();
            f.text("head", category(r));
            f.text(
                "body",
                format!(
                    "{}    /    {}    /    Read-only",
                    recipient(db, &job.route),
                    if job.route.local { "Local" } else { "Hosted" }
                ),
            );
            f.text(
                "note",
                format!(
                    "{} → {}{}",
                    publisher_label(&r.author_publisher),
                    publisher_label(&r.reviewer_publisher),
                    if j.route.local || job.route.local {
                        " · Local publisher names are self-reported."
                    } else {
                        ""
                    }
                ),
            );
            f.text("note","Only the text below goes into the prompt. Files, history or provider context could still identify the author.");
            for path in &r.files {
                f.text("label", path)
            }
            f.line();
            f.text("mono", &job.prompt);
            f.row(&[
                ("review-back", "Edit selection"),
                ("*review-start", "Start review"),
            ]);
            return Ok(());
        }
        if let Some(batch) = &self.batch {
            return multi::confirmation(f, db, batch);
        }
        if let Some(setup) = &self.setup {
            let mentioned = d.mentioned(db, &snap.id);
            f.button("review-back", "Back to changes");
            f.text(
                "head",
                match setup {
                    Setup::Solo => "Independent review",
                    Setup::Multi(_) => "Multi-model review",
                },
            );
            f.text("note","Include only files you want to share. New files start unchecked. Binary and oversized files are excluded.");
            for (i, file) in snap
                .files
                .iter()
                .enumerate()
                .filter(|(_, f)| f.omitted.is_empty())
            {
                let picked = self.selected.contains(&i);
                let flagged = mentioned.contains(&file.path);
                if flagged {
                    f.text("note", "Mentioned in failure");
                }
                f.link(
                    &format!("review-toggle:{i}"),
                    &clip(&file.label, 90),
                    if picked {
                        "Included"
                    } else if flagged {
                        "Add to review"
                    } else {
                        "Excluded"
                    },
                    picked,
                )
            }
            f.input(d, "rv-criteria", "Acceptance criteria", "", true);
            if let Setup::Multi(settings) = setup {
                multi::picker(f, db, j, settings);
                return Ok(());
            }
            if j.route.local {
                f.input(
                    d,
                    "rv-author",
                    "Author model publisher · optional",
                    "",
                    false,
                )
            }
            if !db.profiles.is_empty() {
                f.input(
                    d,
                    "rv-reader",
                    "Local reviewer publisher · optional",
                    "",
                    false,
                )
            }
            f.text("label", "Preview with");
            let mut count = 0;
            for (i, (name, route)) in targets(db).into_iter().enumerate() {
                if !route.local
                    && (j.route.local
                        || route.cli() == j.route.cli()
                        || (route.cli() == "claude"
                            && (db.project(&j.project)?.routing.current.ai_project
                                || is_ai(&j.prompt))))
                {
                    continue;
                }
                if route.local
                    && db.project(&j.project)?.routing.current.local_workers == LocalWorkers::Off
                {
                    continue;
                }
                f.button(&format!("review-preview:{i}"), &name);
                count += 1
            }
            if count == 0 {
                f.text(
                    "warn",
                    "No eligible reviewer. Enable a different read-only provider or local model.",
                )
            }
            f.text("note","For Antigravity, use Multi-model review. All hosted Codex models count as OpenAI. Reviews from unknown publishers are advisory only.");
            return Ok(());
        }
        f.row(&[
            ("review-close", "Chat"),
            ("review-open", "Refresh"),
            ("review-setup", "New review"),
        ]);
        f.review_rounds(db, j, db.project(&j.project)?);
        for other in db.jobs.iter().filter(|x| x.parent == j.id) {
            if let Some(r) = &other.review {
                let status = if r.snapshot != snap.id {
                    "Outdated · Review again"
                } else if r.disposition.is_empty() {
                    &other.state
                } else {
                    &r.disposition
                };
                f.link(
                    &format!("thread:{}", other.id),
                    category(r),
                    &format!("{} · {status}", recipient(db, &other.route)),
                    false,
                )
            }
        }
        if let Some(row) = self.anchor {
            let file = &snap.files[self.file];
            let (a, b, line) = file.lines()[row];
            f.text(
                "head",
                format!(
                    "{} · {} {}",
                    file.path,
                    if b.is_some() { "New" } else { "Old" },
                    b.or(a).unwrap()
                ),
            );
            f.text("mono", line);
            f.input(d, "rv-comment", "Inline note", "", true);
            f.row(&[("review-back", "Cancel"), ("*review-save", "Save note")]);
            return Ok(());
        }
        if snap.files.is_empty() {
            f.text("note", "No changes from the original base.")
        }
        for (i, file) in snap.files.iter().enumerate() {
            f.link(
                &format!("review-file:{i}"),
                &clip(&file.label, 100),
                &file.omitted,
                i == self.file,
            );
        }
        self.notes(f, j);
        if let Some(file) = snap.files.get(self.file) {
            f.line();
            if snap.files.len() > 1 {
                f.text("label", &file.label);
            }
            let lines = file.lines();
            if !lines.is_empty() {
                f.text("note", "Old     New     Select a line to add a note.")
            }
            for (i, (old, new, line)) in lines.iter().enumerate().skip(self.offset).take(PAGE) {
                if old.is_none() && new.is_none() {
                    f.text("mono", line);
                    continue;
                }
                let key = format!("review-line:{i}");
                let n = |x: &Option<usize>| x.map_or(String::new(), |v| v.to_string());
                f.buttons.insert(key.clone());
                f.emit(
                    if old.is_none() {
                        "added"
                    } else if new.is_none() {
                        "deleted"
                    } else {
                        "context"
                    },
                    &key,
                    &format!("{:>4} {:>4}  {}", n(old), n(new), line),
                );
                for c in j.comments.iter().filter(|c| {
                    c.snapshot == snap.id
                        && c.path == file.path
                        && Some(c.line) == if c.side == "old" { *old } else { *new }
                }) {
                    f.text("good", format!("    ↳ {}", c.text))
                }
            }
            if self.offset > 0 {
                f.button("review-prev", "Previous lines")
            }
            if self.offset + PAGE < lines.len() {
                f.button("review-next", "Next lines")
            }
        }
        Ok(())
    }
}

impl Desk {
    pub(super) fn commands(&self, f: &mut Frame, db: &Db) {
        f.text("title", "Commands");
        f.text(
            "note",
            "Ctrl+Shift+P    /    Enter to choose    /    Esc to close",
        );
        f.text("search", "Find an action, project or task");
        f.emit("field", "command-query", "");
        f.inputs.insert("command-query".into(), String::new());
        if !self.project.is_empty() {
            f.button("thread:", "Start a brief");
            if db
                .job(&self.thread)
                .is_ok_and(|j| can_open(j) && db.project(&j.project).is_ok_and(|p| !p.direct))
            {
                f.button("review-open", "Changes")
            }
            f.button("panel:memory", "Reference notes");
            f.button("panel:rules", "Model rules");
            f.button("panel:local", "Local models");
        }
        f.button("home", "All Projects");
        f.button("panel:usage", "Usage and queue");

        for p in &db.projects {
            f.button(&format!("project:{}", p.id), &clip(&p.name, 54))
        }
        for j in db
            .jobs
            .iter()
            .filter(|j| !j.archived && j.project == self.project)
        {
            f.link(&format!("thread:{}", j.id), &label(j), &j.state, false)
        }
    }
    pub(super) fn verdict(&self, f: &mut Frame, j: &Job, r: &Record) {
        f.text(
            "head",
            if j.candidate.is_some() {
                "Combined fixes review"
            } else {
                category(r)
            },
        );
        f.text(
            "note",
            format!(
                "{}    /    {}    /    {}",
                file_count(r.files.len()),
                clip(&r.snapshot, 10),
                stamp(r.created)
            ),
        );
        f.button(
            &format!("thread:{}", j.parent),
            if j.candidate.is_some() {
                "Combined review"
            } else {
                "Original task"
            },
        );
        if !r.round.is_empty() {
            f.button(&format!("thread:{}", r.round), "Combined review");
        }
        if j.state == "Answered" {
            if let Some(at) = r.decided {
                f.text("good", format!("{} · {}", r.disposition, stamp(at)));
                f.text("body", &r.findings);
            } else if j.candidate.is_some() && self.combining.is_some() {
                f.text("note", "Checking the combined checkout…");
            } else {
                f.input(
                    self,
                    &format!("findings-{}", j.id),
                    "Your findings · stored locally, never forwarded",
                    "",
                    true,
                );
                f.row(&[
                    ("review-verdict:Approved", "Approve"),
                    ("review-verdict:Changes requested", "Request changes"),
                    ("review-verdict:Dismissed", "Dismiss"),
                ]);
            }
        }
    }
    pub(super) fn clear_changes(&mut self) {
        self.changes = None;
        self.fields.retain(|key, _| !key.starts_with("rv-"))
    }
    pub(super) fn review_action(
        &mut self,
        core: &Host,
        db: &Db,
        op: &str,
        arg: &str,
    ) -> Result<()> {
        let j = db.job(&self.thread)?;
        let index = || arg.parse::<usize>().map_err(err);
        if op == "review-close" {
            self.clear_changes();
            return Ok(());
        }
        if op == "review-open" || (op == "review-multi" && self.changes.is_none()) {
            let snapshot = diff::snapshot(core, &j.id)?;
            self.panel.clear();
            self.clear_changes();
            let mut changes = Changes::load(snapshot);
            if let Some(name) = self.patch.selected_path() {
                changes.file = changes
                    .snapshot
                    .files
                    .iter()
                    .position(|f| f.path == name)
                    .unwrap_or(0);
            }
            self.patch = Default::default();
            self.changes = Some(changes);
            if op == "review-open" {
                return Ok(());
            }
        }
        if op == "review-check-commit" {
            panel::check_commit(core, &j.id)?;
            return core.pump();
        }
        if op == "review-cancel" {
            return panel::cancel(core, &j.id);
        }
        if op == "review-verdict" {
            let text = self.value(&format!("findings-{}", j.id), "");
            if text.trim().is_empty() || text.len() > 8000 {
                return Err("Enter findings up to 8,000 bytes.".into());
            }
            if j.candidate.is_some() {
                return self.integration_verdict(core, db, j, text, arg);
            }
            let snap = diff::snapshot(core, &j.parent)?;
            core.change(|d| record_verdict(d, &j.id, &snap.id, text, arg))?;
            self.fields.remove(&format!("findings-{}", j.id));
            return Ok(());
        }
        let c = self.changes.as_mut().ok_or("Open Changes first.")?;
        let sid = &c.snapshot.id;
        match op {
            "review-back" => {
                if c.packet.take().is_none() && c.batch.take().is_none() {
                    c.setup = None
                }
                c.anchor = None;
                c.feedback = None;
                self.fields.remove("rv-comment");
            }
            "review-file" => {
                c.file = index()?;
                c.offset = 0
            }
            "review-line" => c.anchor = Some(index()?),
            "review-next" => c.offset += PAGE,
            "review-prev" => c.offset = c.offset.saturating_sub(PAGE),
            "review-setup" => c.setup = Some(Setup::Solo),
            "review-multi" => c.setup = Some(Setup::Multi(multi::defaults(db, j)?)),
            "review-model" => {
                let Some(Setup::Multi(settings)) = &mut c.setup else {
                    return Err("Choose multi-model review first.".into());
                };
                multi::toggle(db, settings, index()?, Some(j))?;
            }
            "review-combine" => {
                let Some(Setup::Multi(settings)) = &c.setup else {
                    return Err("Choose multi-model review first.".into());
                };
                c.batch = Some(Box::new(panel::preview(
                    db,
                    j,
                    &c.snapshot,
                    &c.selected,
                    self.fields.get("rv-criteria").map_or("", String::as_str),
                    &settings.models,
                )?));
            }
            "review-start-round" => {
                let lead = panel::start(core, c.batch.as_deref().ok_or("Preview first.")?)?;
                self.open(&j.project, &lead);
                core.pump()?;
            }
            "review-toggle" => {
                let i = index()?;
                if !c.selected.remove(&i) {
                    c.selected.insert(i);
                }
            }
            "review-save" => {
                let text = self.fields.get("rv-comment").ok_or("Enter a note.")?.trim();
                if text.is_empty() || text.len() > 2000 {
                    return Err("Enter a note up to 2,000 bytes.".into());
                }
                let file = &c.snapshot.files[c.file];
                let (a, b, _) = file.lines()[c.anchor.ok_or("Select a line.")?];
                let note = Comment {
                    snapshot: sid.clone(),
                    path: file.path.clone(),
                    side: if b.is_some() { "new" } else { "old" }.into(),
                    line: b.or(a).ok_or("No line.")?,
                    text: text.into(),
                    at: now(),
                    sent: None,
                };
                core.change(|d| {
                    let x = d
                        .jobs
                        .iter_mut()
                        .find(|x| x.id == j.id)
                        .ok_or("Missing author.")?;
                    if x.comments.len() >= 256 {
                        return Err("Task note limit reached.".into());
                    }
                    x.comments.push(note);
                    Ok(())
                })?;
                c.anchor = None;
                self.fields.remove("rv-comment");
            }
            "review-delete" => core.change(|d| {
                let x = d
                    .jobs
                    .iter_mut()
                    .find(|x| x.id == j.id)
                    .ok_or("Missing author.")?;
                let i = index()?;
                if x.comments.get(i).is_none_or(|c| c.sent.is_some()) {
                    return Err("Cannot remove this note.".into());
                }
                x.comments.remove(i);
                Ok(())
            })?,
            "review-feedback" => c.feedback = Some(feedback(j, sid)?),
            "review-preview" => {
                let (_, route) = targets(db)
                    .get(index()?)
                    .cloned()
                    .ok_or("Choose a reviewer.")?;
                let field = |k: &str| self.fields.get(k).map_or("", String::as_str);
                let (files, prompt) = c.snapshot.packet(&c.selected, field("rv-criteria"))?;
                let record = Record {
                    snapshot: sid.clone(),
                    files,
                    created: now(),
                    author_publisher: review::publisher(&j.route, field("rv-author")),
                    reviewer_publisher: review::publisher(&route, field("rv-reader")),
                    ..Default::default()
                };
                let job = Job {
                    id: id(),
                    project: j.project.clone(),
                    parent: j.id.clone(),
                    title: "Patch review".into(),
                    prompt,
                    route,
                    base: j.base.clone(),
                    review: Some(record),
                    at: now(),
                    state: "Queued".into(),
                    ..Default::default()
                };
                review::validate_job(db, &job)?;
                c.packet = Some(job);
            }
            "review-start" | "review-send" => {
                let latest = diff::snapshot(core, &j.id)?;
                if latest.id != *sid {
                    self.clear_changes();
                    self.changes = Some(Changes::load(latest));
                    return Err(
                        "Patch changed. Review the refreshed changes before sending.".into(),
                    );
                }
                let next = if op == "review-start" {
                    let mut job = c.packet.clone().ok_or("Preview first.")?;
                    job.at = now();
                    job.review.as_mut().unwrap().created = job.at;
                    job.approved = true;
                    let dest = job.id.clone();
                    core.change(|d| {
                        review::validate_job(d, &job)?;
                        d.jobs.push(job);
                        Ok(())
                    })?;
                    dest
                } else {
                    if core.active.lock().map_err(err)?.contains_key(&j.id) {
                        return Err("Task is still finishing.".into());
                    }
                    core.change(|d| {
                        let x = d.job(&j.id)?;
                        let text = feedback(x, sid)?;
                        if c.feedback.as_ref() != Some(&text) || x.followup.is_some() {
                            return Err("Feedback changed. Preview again.".into());
                        }
                        d.reply(&j.id, text)?;
                        for note in &mut d.jobs.iter_mut().find(|x| x.id == j.id).unwrap().comments
                        {
                            if note.snapshot == *sid && note.sent.is_none() {
                                note.sent = Some(now())
                            }
                        }
                        Ok(())
                    })?;
                    j.id.clone()
                };
                self.open(&j.project, &next);
                core.pump()?
            }
            _ => return Err("Unknown review action.".into()),
        }
        Ok(())
    }
}
