use super::*;
use crate::quota::{CLAUDE, GEMINI};

#[derive(Default)]
pub(super) struct Frame {
    pub data: String,
    pub buttons: HashSet<String>,
    pub inputs: HashMap<String, String>,
    pub decisions: Vec<Decision>,
    pub batch_id: String,
    pub integration_revision: u64,
    pub presented: crate::verification::targets::Presentation,
    zone: &'static str,
}
pub(super) fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.into()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}
pub(super) fn stamp(t: u64) -> String {
    if t == 0 {
        return "unknown".into();
    }
    let Ok(d) = time::OffsetDateTime::from_unix_timestamp(t as i64) else {
        return "unknown".into();
    };
    let Ok(offset) = time::UtcOffset::local_offset_at(d) else {
        return format!(
            "{:02}/{:02}  {:02}:{:02} UTC",
            d.month() as u8,
            d.day(),
            d.hour(),
            d.minute()
        );
    };
    let d = d.to_offset(offset);
    format!(
        "{} {}, {}:{:02} {}",
        &d.month().to_string()[..3],
        d.day(),
        (d.hour() + 11) % 12 + 1,
        d.minute(),
        if d.hour() < 12 { "AM" } else { "PM" }
    )
}
fn on(v: bool) -> &'static str {
    if v {
        "On"
    } else {
        "Off"
    }
}
pub(super) fn label(j: &Job) -> String {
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
    fn completion(
        &mut self,
        desk: &Desk,
        j: &Job,
        p: &Project,
        db: &Db,
        core: &Host,
    ) -> Result<()> {
        if j.planner
            || j.review.is_some()
            || j.removed
            || !matches!(j.state.as_str(), "Review" | "Testing" | "Accepted")
        {
            return Ok(());
        }
        let open = desk.expanded.contains("completion");
        if db.verification.contains_key(&p.id) && j.state == "Review" && !j.archived {
            desk.verification_summary(self, db, &j.id);
            self.button("review-open", "Open changes");
            return Ok(());
        }
        let gate = j
            .evidence
            .as_ref()
            .ok_or_else(|| "Run checks on this patch.".to_string())
            .and_then(|e| e.gate(db, p, j));
        let status = match (&j.state[..], &gate) {
            ("Testing", _) => "Tests running",
            ("Accepted", _)
                if j.evidence
                    .as_ref()
                    .is_some_and(|e| !e.reviewed_by.is_empty()) =>
            {
                "Verified"
            }
            ("Accepted", _) => "Accepted",
            (_, Err(_)) => "Needs attention",
            (_, Ok(ids)) if ids.is_empty() => "Checks passed · No independent approval",
            _ => "Checks and review passed",
        };
        self.buttons.insert("expand:completion".into());
        self.emit(
            if open { "activity-open" } else { "activity" },
            "expand:completion",
            &format!("Completion\x1f{status}"),
        );
        if j.state == "Accepted"
            && db
                .verification
                .get(&p.id)
                .and_then(|profile| profile.records.get(&j.id))
                .is_some_and(|record| !record.history.is_empty())
        {
            self.button("verify-recent", "Recent runs");
        }
        if !open {
            return Ok(());
        }
        if let Some(e) = &j.evidence {
            if e.problem.is_empty() {
                self.text(
                    "good",
                    format!(
                        "Patch checks passed · {} · {}",
                        if e.committed {
                            format!("Commit {}", clip(&e.head, 9))
                        } else {
                            "Uncommitted".into()
                        },
                        stamp(e.at)
                    ),
                );
                self.text(
                    "note",
                    format!(
                        "{} paths checked for patch errors, conflicts and invalid JSON",
                        e.files.len()
                    ),
                );
            }
            if !e.result.is_empty() {
                self.text(if e.exit == Some(0) { "good" } else { "warn" }, &e.result)
            }
            let ids = if j.state == "Accepted" {
                Some(&e.reviewed_by)
            } else {
                gate.as_ref().ok()
            };
            for id in ids.into_iter().flatten() {
                if let Ok(reviewer) = db.job(id) {
                    self.button(
                        &format!("thread:{id}"),
                        &format!("Approved review · {}", model_name(&reviewer.route.model)),
                    );
                }
            }
        }
        if j.state != "Review" || j.archived {
            return Ok(());
        }
        if let Err(reason) = &gate {
            self.text("warn", reason)
        }
        self.row(&[
            ("check-patch", "Check again"),
            ("review-open", "Open changes"),
        ]);
        if p.suite != crate::completion::Suite::Off
            && j.evidence
                .as_ref()
                .is_some_and(|e| e.problem.is_empty() && e.committed)
        {
            if desk.confirm.starts_with("run:") {
                self.text("warn","This runs project code with your Windows permissions outside the agent sandbox. Only run trusted tests.");
                self.text(
                    "note",
                    "Prism directs test temp files and Cargo build output to private scratch.",
                );
                self.text("mono", p.suite.label());
                self.text("copy", core.wt(&j.id)?.to_string_lossy());
                self.row(&[("*start-tests", "Run tests"), ("dismiss", "Cancel")]);
            } else {
                self.button(
                    "test-patch",
                    &format!("Review test command · {}", p.suite.label()),
                );
            }
        }
        if gate.is_ok() {
            self.button("accept", "Accept revision");
        }
        Ok(())
    }
    fn observations(&mut self, j: &Job, db: &Db, desk: &Desk, core: &Host) {
        use crate::artifacts::cleanup::project::automatic::{self, Outcome};
        use crate::artifacts::cleanup::{eligible, Location};
        let open = desk.expanded.contains("observations");
        let Some(last) = j.observations.last() else {
            return;
        };
        let held = j
            .observations
            .iter()
            .filter(|r| r.cleanup.location == Location::Quarantined)
            .count();
        let reclaimed = j
            .observations
            .iter()
            .filter(|r| r.cleanup.location == Location::Reclaimed)
            .count();
        let files = j
            .observations
            .iter()
            .flat_map(|r| &r.outputs)
            .filter(|x| x.held())
            .count();
        let policy = db.project(&j.project).ok();
        let planned = policy
            .and_then(|p| {
                automatic::planned(p, j).map(|(r, _)| {
                    r.outputs
                        .iter()
                        .filter(|x| automatic::includes(p, j, r, x))
                        .count()
                })
            })
            .unwrap_or(0);
        let kept = j
            .observations
            .iter()
            .flat_map(|r| &r.outputs)
            .filter(|x| matches!(x.automatic, Some(Outcome::Kept(_))))
            .count();
        let summary = if files > 0 && kept > 0 {
            format!("{files} in recovery · {kept} kept in project")
        } else if files > 0 {
            format!("Project files in recovery · {files}")
        } else if kept > 0 {
            format!("Automatic recovery skipped · {kept} kept in project")
        } else if j.state == "Review" && planned > 0 {
            format!("Verified acceptance can move {planned} to recovery")
        } else if held > 0 {
            format!("{held} in quarantine · Restore available")
        } else if reclaimed > 0 {
            format!("{reclaimed} permanently deleted")
        } else if !last.complete {
            if j.live() {
                "Observing this turn"
            } else {
                "Incomplete observation"
            }
            .to_string()
        } else {
            format!(
                "{} new · {} changed · {} scratch",
                last.added, last.changed, last.scratch_files
            )
        };
        self.buttons.insert("expand:observations".into());
        self.emit(
            if open { "activity-open" } else { "activity" },
            "expand:observations",
            &format!("Cleanup preview\x1f{summary}"),
        );
        if !open {
            return;
        }
        if j.observations
            .iter()
            .all(|r| r.outputs.is_empty() && r.declarations.is_empty())
        {
            self.text(
                "note",
                "Observation only · No project files available to move.",
            );
        }
        for r in j.observations.iter().rev() {
            self.text(
                "label",
                format!(
                    "{}   ·   {}   ·   {}",
                    if r.cleanup.tests { "Tests" } else { "Task" },
                    stamp(r.at),
                    clip(&r.attempt, 8)
                ),
            );
            for d in r.declarations.iter().filter(|d| d.output.is_none()) {
                self.text("mono", d.relative.to_string_lossy());
                self.text("note", d.status.label());
            }
            if !r.outputs.is_empty() {
                self.text(
                    "note",
                    "New during this turn · Only move files you know are temporary.",
                );
                let gate = crate::artifacts::cleanup::verified(db, j, r);
                if let Err(reason) = &gate {
                    self.text("note", reason);
                } else if db.project(&j.project).is_ok_and(|p| !p.direct) {
                    self.text("note", "Only ignored, untracked files can move.");
                }
                for x in &r.outputs {
                    self.text("mono", x.relative.to_string_lossy());
                    let source = r
                        .declarations
                        .iter()
                        .find(|d| d.output.as_deref() == Some(&x.token));
                    self.text(
                        "note",
                        source
                            .map(|d| d.status.label())
                            .unwrap_or("Observed only · Creator unknown"),
                    );
                    let tracked = j.evidence.as_ref().is_some_and(|e| {
                        e.files
                            .iter()
                            .any(|name| std::path::Path::new(name) == x.relative)
                    });
                    let restore = x.location == Location::Quarantined;
                    use crate::artifacts::cleanup::project::expiry;
                    let due = policy.and_then(|p| expiry::deadline(p, r, x));
                    let status = match x.location {
                        Location::Reclaimed => "Permanently deleted from recovery",
                        Location::Quarantined if due.is_some() => "In recovery",
                        Location::Quarantined => "In recovery · No expiry",
                        Location::Restored => "Restored",
                        Location::Original if tracked => "Part of the approved patch · Keep",
                        Location::Original => "In project at last check",
                        _ => "Interrupted · Check both locations",
                    };
                    match &x.automatic {
                        Some(Outcome::Moved) => {
                            self.text("note", "Moved automatically after verification")
                        }
                        Some(Outcome::Kept(reason)) => {
                            self.text("warn", format!("Kept in project · {reason}"))
                        }
                        None if !tracked
                            && j.state == "Review"
                            && policy.is_some_and(|p| automatic::includes(p, j, r, x)) =>
                        {
                            self.text("note", "Automatic recovery after verified acceptance")
                        }
                        _ => {}
                    }
                    self.text(
                        "note",
                        format!("{} · {} bytes · {status}", x.kind(), x.bytes),
                    );
                    if let Some(record) = &x.recovery {
                        if let Some(at) = record.reclaimed {
                            self.text("note", format!("Deleted · {}", stamp(at)));
                        } else if let Some(at) = due {
                            let action = if policy.is_some_and(|p| record.enrolled(p)) {
                                "Automatic deletion eligible"
                            } else {
                                "Manual deletion available"
                            };
                            self.text(
                                "note",
                                format!("Moved {} · {action} {}", stamp(record.moved), stamp(at)),
                            );
                        }
                        if !record.problem.is_empty() {
                            self.text("warn", &record.problem);
                        }
                    }
                    if x.held() {
                        self.text(
                            "copy",
                            core.dir
                                .join("project-recovery")
                                .join(&x.token)
                                .to_string_lossy(),
                        );
                    }
                    if restore && gate.is_ok() {
                        if let Some(choice) = policy.and_then(|p| expiry::confirmation(p, j, r, x))
                        {
                            if desk.confirm == choice {
                                self.row(&[
                                    ("dismiss", "Cancel"),
                                    (
                                        &format!("delete-file-now:{}", x.token),
                                        "Delete permanently",
                                    ),
                                ]);
                                self.text(
                                    "warn",
                                    format!(
                                        "Delete {} ({} bytes) from recovery? This cannot be undone.",
                                        x.relative.display(),
                                        x.bytes
                                    ),
                                );
                                continue;
                            }
                            self.button(&format!("delete-file:{}", x.token), "Review deletion…");
                        }
                    }
                    if restore
                        || (gate.is_ok()
                            && !tracked
                            && matches!(x.location, Location::Original | Location::Restored))
                    {
                        let op = if restore { "return-file" } else { "hold-file" };
                        if desk.confirm == format!("file:{}:{}:{restore}", j.id, x.token) {
                            self.text("warn",if restore {"Return this file to its original path? Existing files stay in place."}else{"Move this file out of the project? Check the recovery period in Project settings first."});
                            self.row(&[
                                (
                                    &format!("{op}-now:{}", x.token),
                                    if restore {
                                        "Return file"
                                    } else {
                                        "Move to recovery"
                                    },
                                ),
                                ("dismiss", "Cancel"),
                            ]);
                        } else {
                            self.button(
                                &format!("{op}:{}", x.token),
                                if restore {
                                    "Restore file…"
                                } else {
                                    "Review move…"
                                },
                            );
                        }
                    }
                }
                self.line();
            }
            let policy = eligible(db, j, r);
            let archived = r.cleanup.location == Location::Quarantined;
            if r.cleanup.location == Location::Reclaimed {
                self.text(
                    "note",
                    format!(
                        "Permanently deleted · {} bytes · {}",
                        r.scratch_bytes,
                        stamp(r.cleanup.reclaimed.unwrap_or(r.at))
                    ),
                );
                continue;
            }
            if matches!(
                r.cleanup.location,
                Location::Conflict | Location::Reclaiming
            ) {
                self.text(
                    "warn",
                    "Cleanup interrupted. Check both locations manually.",
                );
                if !r.cleanup.problem.is_empty() {
                    self.text("warn", &r.cleanup.problem)
                }
                self.text(
                    "copy",
                    core.dir
                        .join("quarantine")
                        .join(&r.attempt)
                        .to_string_lossy(),
                );
                if let Some(src) = &r.scratch {
                    self.text("copy", src.to_string_lossy())
                }
                continue;
            }
            if archived {
                self.text(
                    "good",
                    format!("Quarantined · {}", stamp(r.cleanup.moved.unwrap_or(r.at))),
                );
            } else if matches!(
                r.cleanup.location,
                Location::Conflict | Location::Moving | Location::Restoring
            ) {
                self.text(
                    "warn",
                    "Cleanup interrupted. Inspect scratch and quarantine before continuing.",
                );
            } else {
                if let Some(at) = r.cleanup.restored {
                    self.text("good", format!("Restored · {}", stamp(at)))
                }
                if let Err(reason) = &policy {
                    self.text(
                        "note",
                        if j.state == "Accepted" && r.scratch_files > 0 {
                            reason.as_str()
                        } else {
                            r.retention(j, db)
                        },
                    );
                }
            }
            if !r.cleanup.problem.is_empty() {
                self.text("warn", &r.cleanup.problem)
            }
            if r.complete {
                if !r.declarations.is_empty() {
                    let matched = r
                        .declarations
                        .iter()
                        .filter(|d| d.status.content_matched())
                        .count();
                    self.text(
                        "note",
                        format!(
                            "Temporary paths declared · {}   /   File contents matched · {matched}",
                            r.declarations.len()
                        ),
                    );
                } else if r.output_hints > 0 {
                    self.text(
                        "note",
                        format!(
                            "Possible build or test output · {} · Ownership unknown",
                            r.output_hints
                        ),
                    );
                }
                self.text(
                    "note",
                    format!(
                        "Workspace · {} new, {} changed, {} missing",
                        r.added, r.changed, r.missing
                    ),
                );
                self.text(
                    "note",
                    format!(
                        "Private scratch · {} {}, {} {} retained",
                        r.scratch_files,
                        if r.scratch_files == 1 {
                            "file"
                        } else {
                            "files"
                        },
                        r.scratch_bytes,
                        if r.scratch_bytes == 1 {
                            "byte"
                        } else {
                            "bytes"
                        }
                    ),
                );
                if r.skipped != 0 {
                    self.text("warn","Partial inventory · Some entries were skipped or the scan limit was reached.");
                }
                if !r.samples.is_empty() {
                    self.text("mono", r.samples.join("\n"));
                }
            }
            if archived {
                self.text(
                    "copy",
                    core.dir
                        .join("quarantine")
                        .join(&r.attempt)
                        .to_string_lossy(),
                );
                self.button(&format!("restore-scratch:{}", r.attempt), "Restore scratch");
                if let Ok(p) = db.project(&j.project) {
                    if let Some(t) = p.retention.deadline(r) {
                        let automatic = p.retention.automatic.is_some()
                            && p.retention.automatic == r.cleanup.automatic;
                        self.text(
                            "note",
                            format!(
                                "{} · {}",
                                if automatic {
                                    "Automatic deletion eligible"
                                } else {
                                    "Manual deletion eligible"
                                },
                                stamp(t)
                            ),
                        );
                        if let Err(reason) = &policy {
                            self.text("note", reason);
                        } else if t <= now() {
                            let key = &r.attempt;
                            if desk
                                .confirm
                                .starts_with(&format!("reclaim:{}:{key}:", j.id))
                            {
                                self.text("warn",format!("Permanently delete {} bytes of quarantined scratch? This bypasses the Recycle Bin and cannot be undone.",r.scratch_bytes));
                                self.row(&[
                                    (&format!("reclaim-now:{key}"), "Delete permanently"),
                                    ("dismiss", "Cancel"),
                                ]);
                            } else {
                                self.button(&format!("reclaim:{key}"), "Free disk space…");
                            }
                        }
                    } else {
                        self.text("note", "Kept indefinitely")
                    }
                }
            } else if let Some(path) = &r.scratch {
                self.text("copy", path.to_string_lossy());
                if policy.is_ok()
                    && matches!(r.cleanup.location, Location::Original | Location::Restored)
                {
                    if desk.confirm == format!("stash:{}:{}", j.id, r.attempt) {
                        self.text("note","Move this entire scratch folder into Prism quarantine? Restore returns it to this path without overwriting files.");
                        self.row(&[
                            (
                                &format!("*quarantine-now:{}", r.attempt),
                                "Move to quarantine",
                            ),
                            ("dismiss", "Cancel"),
                        ]);
                    } else {
                        self.button(&format!("quarantine:{}", r.attempt), "Quarantine scratch");
                    }
                }
            } else {
                self.text("warn", "Private scratch unavailable. Workspace only.");
            }
        }
    }
    pub(super) fn emit(&mut self, kind: &str, key: &str, text: &str) {
        for s in [self.zone, kind, key, text] {
            self.data.push_str(&s.replace('\0', "�"));
            self.data.push('\0');
        }
    }
    pub(super) fn text(&mut self, kind: &str, s: impl AsRef<str>) {
        self.emit(kind, "", s.as_ref())
    }
    fn prose(&mut self, text: &str) {
        markdown::render(self, text);
    }
    // The speaker's Copy command always has the original source.
    fn message(&mut self, author: &str, entry: &crate::chat::Entry) {
        let state = if entry.status == "incomplete" {
            "   Interrupted"
        } else {
            ""
        };
        let time = stamp(entry.at);
        let time = time.split_once(", ").map_or(time.as_str(), |(_, t)| t);
        if entry.kind == "user" {
            self.emit("prompt", &entry.text, &format!("{time}{state}"));
            return;
        }
        self.emit(
            "speaker",
            &entry.text,
            &format!("{}\x1f{time}{state}", author.replace('\x1f', " ")),
        );
        self.prose(&entry.text);
    }
    pub(super) fn line(&mut self) {
        self.text("line", "")
    }
    pub(super) fn input(&mut self, d: &Desk, k: &str, label: &str, default: &str, long: bool) {
        let text = d.value(k, default);
        self.text("label", label);
        self.emit(if long { "compose" } else { "field" }, k, &text);
        self.inputs.insert(k.into(), text);
    }
    pub(super) fn button(&mut self, key: &str, s: &str) {
        self.row(&[(key, s)])
    }
    pub(super) fn row(&mut self, items: &[(&str, &str)]) {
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
    pub(super) fn link(&mut self, key: &str, title: &str, sub: &str, picked: bool) {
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
                model_name(&d.route.model),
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
            integration_revision: db.revision,
            ..Default::default()
        };
        f.emit(
            &self.seq.to_string(),
            &db.theme,
            &format!(
                "{}-{}-{}-{}",
                self.project,
                self.thread,
                if self.panel == "verification" {
                    ""
                } else {
                    &self.panel
                },
                if let Some(v) = &self.integration {
                    v.key(&self.confirm)
                } else {
                    self.changes
                        .as_ref()
                        .map_or_else(|| self.page.to_string(), |c| c.key())
                }
            ),
        );
        #[cfg(any(test, feature = "live-fixtures"))]
        {
            f.zone = "fixture";
            f.emit("native", "", "");
        }
        let p = (!self.project.is_empty())
            .then(|| db.project(&self.project))
            .transpose()?;
        let mode = if p.is_some() {
            "workspace"
        } else if db.projects.is_empty() {
            "empty"
        } else {
            "home"
        };
        f.emit(
            "layout",
            mode,
            &p.map_or_else(String::new, |p| clip(&p.name, 28)),
        );
        f.zone = "bar";
        let updates = db
            .releases
            .iter()
            .filter(|r| {
                !r.offered.is_empty()
                    && r.status.starts_with("New")
                    && db.later.get(&r.name) != Some(&r.offered)
            })
            .count();
        // The View menu always offers Updates, even with no pending release.
        for key in [
            "home",
            "panel:commands",
            "panel:usage",
            "panel:updates",
            "theme",
            "add",
        ] {
            f.buttons.insert(key.into());
        }
        if updates > 0 {
            f.text("pending-updates", format!("Updates  {updates}"));
        }
        for (name, stack) in [("back", &self.back), ("forward", &self.forward)] {
            if self.panel.is_empty()
                && (if self.integration.is_some() {
                    name == "back"
                } else {
                    !stack.is_empty()
                })
            {
                f.buttons.insert(name.into());
                f.emit(name, "", "");
            }
        }
        f.zone = "feed";
        if self.panel.is_empty() && !self.message.is_empty() {
            f.text("warn", &self.message);
            f.button("dismiss", "Dismiss");
            f.line()
        }
        if let Some(p) = p {
            f.zone = "nav";
            for project in &db.projects {
                f.link(
                    &format!("project:{}", project.id),
                    &clip(&project.name, 20),
                    "",
                    project.id == p.id,
                );
            }
            f.zone = "prefs";
            f.button("panel:memory", "Reference notes");
            f.button("panel:rules", "Model rules");
            f.button("panel:settings", "Project settings");
            f.zone = "heading";
            if self.thread.is_empty() || db.job(&self.thread).is_err() {
                f.text("heading", clip(&p.name, 32));
                f.zone = "feed";
                self.coordinator(&mut f, p, db)?;
            } else {
                let j = db.job(&self.thread)?;
                if self.integration.is_some() {
                    f.emit("integration", "", "");
                    f.button("combine-close", "Back to review");
                } else {
                    f.button("thread:", "Project brief");
                }
                f.text(
                    "heading",
                    if let Some(v) = &self.integration {
                        v.title().to_string()
                    } else if j.round.is_some() {
                        "Combined review".to_string()
                    } else if j.planner {
                        "Plan".to_string()
                    } else {
                        clip(&j.title, 28)
                    },
                );
                f.zone = "feed";
                if self.integration.is_some() {
                    if let Err(reason) = self.render_integration(&mut f, db) {
                        f.text("warn", reason);
                    }
                } else if let Some(changes) = &self.changes {
                    changes.render(self, &mut f, j, db)?
                } else {
                    self.job(&mut f, j, db, core)?;
                }
            }
            f.zone = "rail";
            f.buttons.insert("archived".into());
            f.text(
                "threads",
                if self.archive { "Archived" } else { "Worklist" },
            );
            if !self.archive {
                f.link("thread:", "Project brief", "", self.thread.is_empty());
            }
            let jobs: Vec<_> = db.jobs.iter().filter(|j| j.project == p.id).collect();
            // Completed panel replies are available through the combined review.
            // Keep live, blocked, selected and orphaned readers in the worklist.
            let rounds: HashSet<_> = jobs
                .iter()
                .filter(|j| j.round.is_some() && j.archived == self.archive)
                .map(|j| j.id.as_str())
                .collect();
            let mut thread = |j: &Job| {
                if j.candidate.is_some()
                    && j.id != self.thread
                    && rounds.contains(j.parent.as_str())
                {
                    return;
                }
                if j.state == "Answered"
                    && j.id != self.thread
                    && j.review
                        .as_ref()
                        .is_some_and(|r| rounds.contains(r.round.as_str()))
                {
                    return;
                }
                let sub = format!("{} · {}", j.state, model_name(&j.route.model));
                f.link(
                    &format!("thread:{}", j.id),
                    &clip(&label(j), 54),
                    &sub,
                    j.id == self.thread,
                );
                if !j.planner {
                    f.text("child", "");
                }
            };
            for j in jobs
                .iter()
                .filter(|j| j.planner || !jobs.iter().any(|p| p.id == j.parent))
            {
                if j.archived == self.archive {
                    thread(j)
                }
                for child in jobs
                    .iter()
                    .filter(|c| c.parent == j.id && c.round.is_none())
                {
                    if child.archived == self.archive {
                        thread(child)
                    }
                    for review in jobs.iter().filter(|r| {
                        r.parent == child.id && r.round.is_none() && r.archived == self.archive
                    }) {
                        thread(review)
                    }
                }
            }
            if jobs.iter().all(|j| j.archived != self.archive) {
                f.text(
                    "note",
                    if self.archive {
                        "No archived tasks."
                    } else {
                        "Approved tasks will appear here."
                    },
                );
            }
            f.zone = "limit";
            f.text(
                "note",
                format!(
                    "{} active · limit {}",
                    jobs.iter().filter(|j| j.live()).count(),
                    p.limit
                ),
            );
        } else {
            self.home(&mut f, db);
            f.zone = "rail";
            let mut jobs: Vec<_> = db.jobs.iter().filter(|j| !j.archived).collect();
            jobs.sort_by_key(|j| std::cmp::Reverse(j.event));
            for (head, k) in [("Needs attention", "warn"), ("Ready for review", "good")] {
                let list: Vec<_> = jobs
                    .iter()
                    .filter(|j| {
                        if k == "good" {
                            j.state == "Review"
                        } else {
                            health(j) == k
                        }
                    })
                    .collect();
                f.text("head", format!("{}  {}", head, list.len()));
                if list.is_empty() {
                    f.text(
                        "note",
                        if k == "warn" {
                            "No decisions pending."
                        } else {
                            "No changes awaiting review."
                        },
                    )
                }
                for j in list {
                    let p = db.project(&j.project)?;
                    f.link(
                        &format!("jump:{}", j.id),
                        &clip(&label(j), 68),
                        &format!("{} · {}", p.name, j.state),
                        k == "good",
                    );
                    f.line()
                }
                f.text("gap", "");
            }
        }
        if !self.panel.is_empty() {
            // Draw the actual underlying view. Its controls are excluded from
            // the active IPC form as well as the native modal focus scope.
            f.inputs.clear();
            f.buttons.clear();
            f.presented = Default::default();
            f.buttons.insert("panel:".into());
            f.zone = "dialog";
            f.emit("modal", &self.verification_drawer(), "");
            if !self.message.is_empty() {
                f.text("warn", &self.message);
                f.button("dismiss", "Dismiss");
            }
            self.panel_view(&mut f, db, core)?;
        }
        Ok(f)
    }
    fn home(&self, f: &mut Frame, db: &Db) {
        let today =
            time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
        f.text(
            "date",
            format!("{}, {} {}", today.weekday(), today.month(), today.day()),
        );
        if db.projects.is_empty() {
            f.buttons.insert("add".into());
        } else {
            f.text("note", "Since your last visit");
            for p in &db.projects {
                let jobs: Vec<_> = db
                    .jobs
                    .iter()
                    .filter(|j| j.project == p.id && !j.archived)
                    .collect();
                let last = jobs.iter().max_by_key(|j| j.event);
                let unread = jobs.iter().filter(|j| j.event > p.seen).count();
                let live = jobs.iter().filter(|j| j.live()).count();
                let sub = last.map_or_else(
                    || p.root.to_string_lossy().into_owned(),
                    |j| {
                        if j.plan.is_some() && j.round.as_ref().is_some_and(|r| r.conflicted()) {
                            return format!("{} · Unresolved reviews", j.state);
                        }
                        format!(
                            "{} · {}",
                            j.state,
                            j.plan
                                .as_ref()
                                .map_or_else(|| label(j), |a| a.reply.clone())
                        )
                    },
                );
                let at = if live > 0 {
                    format!("{live} live")
                } else {
                    last.map_or("No tasks yet".into(), |j| stamp(j.at))
                };
                let count = if unread > 0 {
                    format!("{unread} new")
                } else {
                    String::new()
                };
                let key = format!("project:{}", p.id);
                f.buttons.insert(key.clone());
                f.emit(
                    "story",
                    &key,
                    &[clip(&p.name, 35), clip(&sub, 150), count, at]
                        .map(|v| v.replace('\x1f', " "))
                        .join("\x1f"),
                );
                f.line();
            }
        }
    }
    fn coordinator(&self, f: &mut Frame, p: &Project, db: &Db) -> Result<()> {
        if self.added_project && !p.direct && !db.verification.contains_key(&p.id) {
            f.button("verify-scan", "Review suggested checks");
        }
        if self.picker != "model" {
            let mut count = 0;
            for j in db
                .jobs
                .iter()
                .rev()
                .filter(|j| j.project == p.id && j.planner && j.round.is_none() && !j.archived)
            {
                count += 1;
                if count > 1 {
                    f.line();
                }
                f.emit("prompt", &j.prompt, &stamp(j.at));
                f.button(
                    &format!("thread:{}", j.id),
                    &format!("Plan  ·  {}", model_name(&j.route.model)),
                );
                f.prose(j.plan.as_ref().map_or(&j.detail, |p| &p.reply));
                if j.state == "Proposed"
                    && f.batch_id.is_empty()
                    && j.plan.as_ref().is_some_and(|p| !p.tasks.is_empty())
                {
                    self.batch(f, j, db)?;
                } else if j.state == "Proposed" {
                    f.button(&format!("*thread:{}", j.id), "Review tasks");
                } else if j.approved {
                    f.text(
                        "note",
                        format!(
                            "{} tasks dispatched",
                            db.jobs.iter().filter(|c| c.parent == j.id).count()
                        ),
                    );
                }
                f.queue(j)
            }
            if count == 0 {
                f.text("gap", "");
                f.text("head", "Start a project brief");
                f.text("body",if p.direct {"Describe the change. Review the proposed tasks before edits begin in this folder."}else{"Describe the change. Review the proposed tasks before they start in separate worktrees."});
                f.text("note", p.root.to_string_lossy());
            }
        }
        if self.picker == "model" {
            f.text("label", "Choose a planning model");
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
                f.button(&format!("models:{m}"), &model_name(&m))
            }
            f.button("pick:model", "Close list");
        } else {
            f.zone = "bottom";
            f.text("composer", "");
            let k = format!("goal-{}", p.id);
            f.input(self, &k, "Project request", "", true);
            let model = if (p.routing.current.ai_project || p.name.eq_ignore_ascii_case("Prism"))
                && !self.model.starts_with("gpt-")
                && self.model != "local/gguf"
            {
                "gpt-6-luna"
            } else {
                &self.model
            };
            f.row(&[
                ("pick:model", &format!("{}  ▾", model_name(model))),
                (
                    "*plan",
                    if model == "local/gguf" {
                        "Preview local task"
                    } else {
                        "Plan"
                    },
                ),
            ]);
            f.text("note",if p.direct {"Folder mode · Tasks edit this folder one at a time. No automatic rollback."}else if model=="local/gguf"{"Local execution only. Review before launch."}else{"Shares your goal and repository with the CLI. AI development uses GPT.    Ctrl+Enter to plan."});
        }
        Ok(())
    }
    fn job(&self, f: &mut Frame, j: &Job, db: &Db, core: &Host) -> Result<()> {
        f.text(
            health(j),
            format!(
                "{}    /    {}    /    {}",
                model_name(&j.route.model),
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
            f.button(
                "stop",
                if j.state == "Testing" {
                    "Stop tests"
                } else {
                    "Stop turn"
                },
            )
        }
        if !j.archived {
            f.queue(j)
        }
        let project = db.project(&j.project)?;
        if !project.direct {
            if let Some(round) = &j.round {
                f.combined_review(db, j, round, self);
            } else {
                f.review_rounds(db, j, project);
            }
        }
        if j.planner {
            f.line();
            if j.round.is_none() || self.expanded.contains("reviewers") {
                f.emit("prompt", &j.prompt, &stamp(j.at));
            }
            if let Some(plan) = &j.plan {
                f.text(
                    "label",
                    if j.round.is_some() {
                        "Combined review · Planner’s interpretation"
                    } else {
                        "Project brief"
                    },
                );
                let disputed = j.round.as_ref().is_some_and(|r| r.conflicted());
                let open = self.expanded.contains("interpretation");
                if disputed && !plan.reply.trim().is_empty() {
                    f.text("warn", "The planner may misstate reviewer consensus. Check the decisions and open the original replies for details.");
                    f.button(
                        "expand:interpretation",
                        if open {
                            "Hide interpretation"
                        } else {
                            "Show interpretation"
                        },
                    );
                }
                if !disputed || open {
                    f.prose(&plan.reply);
                }
                if j.state == "Proposed" && !j.archived && !plan.tasks.is_empty() {
                    self.batch(f, j, db)?;
                }
            }
        } else {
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

            if let Some(record) = &j.review {
                self.verdict(f, j, record);
            }
            self.chat(f, j, core, &project.chat_detail)?;
        }
        f.zone = "feed";
        if !project.direct {
            f.completion(self, j, project, db, core)?;
        }
        f.observations(j, db, self, core);
        if project.direct {
            f.line();
            f.text("label", "Project folder");
            f.text("copy", project.root.to_string_lossy());
            f.text(
                "note",
                "Edits apply directly to this folder. Review changes in your editor.",
            );
            if !j.live() {
                if !j.planner && j.state == "Review" {
                    if !j.archived
                        && j.observations.last().is_some_and(|r| {
                            r.succeeded && r.complete && r.skipped == 0 && r.added + r.changed > 0
                        })
                    {
                        if self.confirm.starts_with(&format!("folder:{}:", j.id)) {
                            f.text("note","Confirm you reviewed the work. Prism will compare the folder again before accepting. This records your approval without a Git or cross-vendor review.");
                            f.row(&[
                                ("*accept-folder", "Approve checked folder"),
                                ("dismiss", "Cancel"),
                            ]);
                        } else {
                            f.text("note","Review the work and check the folder to allow verified cleanup. Prism reads files locally up to 64 MiB total and stores a fingerprint. Manual acceptance keeps all files.");
                            f.button("check-folder", "Check folder");
                        }
                    }
                    f.button("accept", "Accept manually");
                }
                f.button(
                    "archive",
                    if j.archived {
                        "Restore task"
                    } else {
                        "Archive task"
                    },
                );
            }
            return Ok(());
        }
        if self.page == 0 && review_ui::can_open(j) {
            self.patch.render(f, j, core);
        } else {
            f.line()
        }
        let showing = self.expanded.contains("checkout");
        f.buttons.insert("expand:checkout".into());
        f.emit(
            if showing { "branch-open" } else { "branch" },
            "expand:checkout",
            &clip(&j.branch(), 14),
        );
        if showing {
            f.text("mono", j.branch());
            if let Some(d) = &j.decision {
                f.text("note", format!("{}    /    {}", d.source, d.reason))
            }
            if j.removed {
                f.text("note", "Checkout removed. Branch retained.")
            } else {
                f.text("copy", core.wt(&j.id)?.to_string_lossy());
                if !j.live() && j.review.is_none() {
                    f.button("inspect", "Refresh changes");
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
        if showing && !j.live() {
            f.button(
                "archive",
                if j.archived {
                    "Restore task"
                } else {
                    "Archive task"
                },
            );
        }
        Ok(())
    }
    fn chat(&self, f: &mut Frame, j: &Job, core: &Host, detail: &str) -> Result<()> {
        let log = match commands::read_chat(core, &j.id) {
            Ok(log) => log,
            Err(error) => {
                f.text("warn", format!("Cannot read this transcript. {error}"));
                return Ok(());
            }
        };
        f.line();
        if self.page == 0 {
            f.text("history", "");
        }
        if log.entries.is_empty() {
            f.emit("prompt", &j.prompt, &stamp(j.at))
        }
        let start = self.page * 36;
        if log.cut {
            f.text("note", "Earlier entries were trimmed.")
        }
        if log.entries.len() > start + 36 {
            f.button("older", "Earlier messages")
        }
        let author = model_name(&j.route.model);
        let end = log.entries.len().saturating_sub(start);
        let first = end.saturating_sub(36);
        // Claude saves requests and results as separate tool rows without a
        // shared ID. A "completed" request may still have a failed result.
        let separate_results = j.route.cli() == "claude";
        let foldable = |e: &crate::chat::Entry| {
            detail != "detailed"
                && e.status == "completed"
                && (e.kind == "command" || e.kind == "tool" && !separate_results)
        };
        let mut next = first;
        for group in log.entries[first..end].chunk_by(|a, b| foldable(a) && foldable(b)) {
            let index = next;
            next += group.len();
            if group.len() > 1 || (detail == "summary" && foldable(&group[0])) {
                let key = format!("entry-group-{index}");
                let open = self.expanded.contains(&key);
                let verb = if open { "Hide" } else { "Show" };
                let noun = if group.len() == 1 { "call" } else { "calls" };
                f.button(
                    &format!("expand:{key}"),
                    &format!("{verb} {} completed tool {noun}", group.len()),
                );
                if !open {
                    continue;
                }
            }
            for (i, e) in (index..).zip(group) {
                match e.kind.as_str() {
                    "user" | "assistant" => f.message(&author, e),
                    "notice" | "decision" => f.text("note", format!("{}  {}", e.text, e.detail)),
                    _ => {
                        let key = format!("entry-{i}");
                        let text = e
                            .text
                            .split_once(" -Command ")
                            .map_or(e.text.as_str(), |(_, s)| s);
                        let op = format!("expand:{key}");
                        let summary = if e.kind == "edit" {
                            text.rsplit(['\\', '/']).next().unwrap_or(text)
                        } else {
                            text
                        };
                        let verb = match (e.status.as_str(), e.kind.as_str()) {
                            ("completed", "command") => "Ran",
                            ("completed", "edit") => "Edited",
                            ("completed", _) => "Used",
                            ("running", "command") => "Running",
                            ("running", "edit") => "Editing",
                            ("running", _) => "Using",
                            ("failed", _) => "Failed",
                            _ => "Interrupted",
                        };
                        f.buttons.insert(op.clone());
                        f.emit(
                            if self.expanded.contains(&key) {
                                "activity-open"
                            } else {
                                "activity"
                            },
                            &op,
                            &format!(
                                "{verb}\x1f{}",
                                clip(&summary.replace(['\r', '\n', '\x1f'], " "), 94)
                            ),
                        );
                        if self.expanded.contains(&key) {
                            f.text("mono", &e.text);
                            f.text("mono", &e.detail)
                        }
                    }
                }
            }
        }
        if start > 0 {
            f.button("newer", "Newer messages")
        }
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
        if j.review.is_none()
            && !j.archived
            && !j.removed
            && j.session.is_some()
            && matches!(
                j.state.as_str(),
                "Review" | "No changes" | "Stopped" | "Failed" | "Interrupted"
            )
        {
            f.zone = "bottom";
            f.text("composer", "");
            f.input(self, &format!("reply-{}", j.id), "Task reply", "", true);
            if j.followup.is_some() {
                f.row(&[
                    ("*reply", "Send"),
                    ("restore-message", "Restore unsent message"),
                ]);
            } else {
                f.buttons.insert("reply".into());
                f.text("send", "");
            }
        }
        Ok(())
    }
    pub(super) fn approval_stamp(
        &self,
        j: &Job,
        items: &[Item],
        decisions: &[Decision],
    ) -> Result<String> {
        use sha2::{Digest, Sha256};
        let data = serde_json::to_vec(&(&j.id, j.event, items, decisions, &self.attachments))
            .map_err(err)?;
        Ok(format!("{:x}", Sha256::digest(data)))
    }
    fn batch(&self, f: &mut Frame, j: &Job, db: &Db) -> Result<()> {
        f.batch_id = j.id.clone();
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
            ("panel:rules", "Model rules"),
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
            match crate::artifacts::ownership::paths(&t.prompt) {
                Ok(paths) if !paths.is_empty() => {
                    let mode=db.project(&j.project)?.auto_files.as_ref().map(|policy|policy.label()).unwrap_or("Review each move");
                    f.text("note", format!("Temporary files · {} declared · {mode}", paths.len()));
                    for path in paths {
                        f.text("mono", path.to_string_lossy());
                    }
                }
                Ok(_) if n == 0 => f.text(
                    "note",
                    "Optional · Declare a temporary file on its own line, e.g. @temporary build/check.obj",
                ),
                Err(e) => f.text("warn", e),
                _ => {}
            }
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
                f.destination(&d);
                let memory = &db.project(&j.project)?.memory;
                if self.attachment_plan == j.id && self.attachments.contains_key(&n) {
                    if self.attachments[&n] == memory_stamp(memory, &d.route)? {
                        f.text(
                            "good",
                            format!("Reference notes attached · {} bytes", memory.len()),
                        );
                    } else {
                        f.text(
                            "warn",
                            "The model or notes changed. Remove and preview again.",
                        );
                    }
                    f.button(&format!("detach:{n}"), "Detach notes");
                } else if !memory.trim().is_empty() && d.blocked.is_none() {
                    if memory.len() > MEMORY_LIMIT {
                        f.button("panel:memory", "Shorten the notes before attaching them");
                    } else if self.picker == format!("memory-{n}") {
                        f.text(
                            "label",
                            format!(
                                "Reference notes · {} bytes to {}",
                                memory.len(),
                                model_name(&d.route.model)
                            ),
                        );
                        f.text("body", memory);
                        if let Err(reason) = check_memory(memory, &d.route) {
                            f.text("warn", reason);
                        } else {
                            f.button(
                                &format!("attach:{n}:{}", memory_stamp(memory, &d.route)?),
                                "Attach to this task",
                            );
                        }
                        f.button("dismiss", "Cancel");
                    } else {
                        f.button(&format!("pick:memory-{n}"), "Preview reference notes");
                    }
                }
            }
        }
        if !self.thread.is_empty() {
            f.zone = "bottom";
        }
        if f.decisions.len() == items.len() && f.decisions.iter().all(|d| d.blocked.is_none()) {
            let stamp = self.approval_stamp(j, &items, &f.decisions)?;
            let conflicted = j.round.as_ref().is_some_and(|r| r.conflicted());
            if self.confirm == format!("risk:{stamp}") {
                if conflicted {
                    f.text("warn", "Resolve conflicting or incomplete reviews before confirming. Check the original replies and verify that the tasks reflect your decision.");
                }
                if f.decisions.iter().any(|d| d.risk_level == "high") {
                    f.text(
                        "warn",
                        "High risk. Verify the instructions, destination and checkout before dispatch.",
                    );
                }
                f.row(&[
                    (
                        &format!("*risk:{stamp}"),
                        if conflicted {
                            "Confirm resolution and start"
                        } else {
                            "Confirm high-risk tasks"
                        },
                    ),
                    ("dismiss", "Cancel"),
                ])
            } else {
                f.button(
                    &format!("*approve:{stamp}"),
                    if conflicted {
                        "Resolve reviews…"
                    } else {
                        "Approve and start"
                    },
                )
            }
        } else {
            f.text("warn", "Resolve blocked routes before dispatch.");
            f.row(&[("panel:usage", "Usage"), ("panel:local", "Local models")])
        }
        Ok(())
    }
}

impl Desk {
    fn panel_view(&self, f: &mut Frame, db: &Db, core: &Host) -> Result<()> {
        match self.panel.as_str() {
            "verification" => self.verification_panel(f, db),
            "commands" => self.commands(f, db),
            "memory" => {
                let p = db.project(&self.project)?;
                f.text("title", "Reference notes");
                f.text("note",format!("{} · Saved on this device. Preview and attach to individual tasks before approval.",p.name));
                let k = format!("memory-{}", p.id);
                f.input(self, &k, "Project context", &p.memory, true);
                f.button("*save-memory", "Save reference notes");
                if self.value(&k, &p.memory) == p.memory && !p.memory.is_empty() {
                    f.text(
                        "good",
                        if p.memory.len() > MEMORY_LIMIT {
                            "Draft saved · Too long to attach"
                        } else {
                            "Saved locally"
                        },
                    );
                }
                f.line();
                f.text("note","Edits only affect future attachments. Model rules and private project notes stay separate.");
            }
            "settings" => {
                let p = db.project(&self.project)?;
                f.text("title", "Project settings");
                f.text("head", &p.name);
                f.text("copy", p.root.to_string_lossy());
                let detail = match p.chat_detail.as_str() {
                    "summary" => "Summary",
                    "detailed" => "Detailed",
                    _ => "Standard",
                };
                f.text("label", format!("Chat detail · {detail}"));
                f.row(&[
                    ("chat-detail:summary", "Summary"),
                    ("chat-detail:standard", "Standard"),
                    ("chat-detail:detailed", "Detailed"),
                ]);
                if !p.direct {
                    self.review_settings(f, db, p);
                }
                f.text("label", "Project file recovery");
                if let Some(policy) = &p.auto_files {
                    f.text("note", format!("Automatic moves · {}", policy.label()));
                    f.button("stop-auto-files", "Turn off automatic moves");
                } else if self.confirm == format!("auto-files:{}", p.id) {
                    f.text("warn","For future turns, move declared temporary files to recovery after verified acceptance? Exact edits must match the reported bytes. Build reports identify paths and cannot prove who wrote every byte.");
                    f.row(&[
                        ("enable-auto-files:edits", "Exact edits only"),
                        ("enable-auto-files:builds", "Edits and builds"),
                        ("dismiss", "Cancel"),
                    ]);
                } else {
                    f.button("ask-auto-files", "Set up automatic moves…");
                }
                f.text("note",if p.direct {"Requires Check folder and approval. Restore files from Cleanup preview."}else{"Requires independent approval and an accepted revision. Only ignored, untracked files can move. Restore from Cleanup preview."});
                let files = &p.file_retention;
                f.text("label", format!("Recovered files · {}", files.label()));
                f.row(&[
                    ("file-days:0", "Forever"),
                    ("file-days:7", "7 days"),
                    ("file-days:30", "30 days"),
                    ("file-days:90", "90 days"),
                ]);
                f.text("note","Changing the period updates dated copies and turns off automatic deletion. Undated files stay protected.");
                if files.days != 0 {
                    if files.automatic.is_some() {
                        f.text(
                            "note",
                            if p.expire_builds {
                                "Automatic deletion · Exact edits and build reports"
                            } else {
                                "Automatic deletion · Exact edits only"
                            },
                        );
                        f.button("stop-file-expiry", "Turn off automatic file deletion");
                    } else if self.confirm == format!("file-expiry:{}:{}", p.id, files.days) {
                        f.text("warn",format!("Permanently delete copies after {} while idle? Applies to future moves, including manual moves. Build reports identify paths but cannot prove authorship. Deletion cannot be undone.",files.label()));
                        f.row(&[
                            ("enable-file-expiry:edits", "Delete exact edits"),
                            ("enable-file-expiry:builds", "Delete edits and builds"),
                            ("dismiss", "Cancel"),
                        ]);
                    } else {
                        f.button("ask-file-expiry", "Set up automatic file deletion…");
                    }
                }
                f.text("label", "Quarantine and storage");
                self.verification_storage(f, db, core);
                f.button(
                    "cleanup-policy",
                    &format!("Quarantine verified scratch · {}", on(p.auto_quarantine)),
                );
                f.text("note",if p.direct {"Applies immediately to future folder approvals after Check folder. Manual acceptance keeps scratch."}else{"Applies immediately to future acceptances with independent approval. Restore from Cleanup preview."});
                let policy = &p.retention;
                f.text("label", format!("Scratch retention · {}", policy.label()));
                f.row(&[
                    ("keep-days:0", "Forever"),
                    ("keep-days:7", "7 days"),
                    ("keep-days:30", "30 days"),
                    ("keep-days:90", "90 days"),
                ]);
                f.text("note","Changing this period applies immediately to existing entries and turns off automatic deletion.");
                if policy.days != 0 {
                    if policy.automatic.is_some() {
                        f.button("stop-expiry", "Turn off automatic deletion");
                    } else if self.confirm == format!("enroll:{}:{}", p.id, policy.days) {
                        f.text("warn",format!("Permanently delete future quarantined scratch after {} when Prism is idle? Existing entries stay manual. Deletion cannot be undone.",policy.label()));
                        f.row(&[
                            ("enable-expiry", "Enable automatic deletion"),
                            ("dismiss", "Cancel"),
                        ]);
                    } else {
                        f.button("ask-expiry", "Set up automatic deletion…");
                    }
                }
                let mut held = 0;
                let mut bytes = 0u64;
                let mut recovery = 0;
                let mut file_bytes = 0u64;
                let mut deleted_bytes = 0u64;
                for job in db.jobs.iter().filter(|j| j.project == p.id) {
                    for r in &job.observations {
                        recovery += r.outputs.iter().filter(|x| x.held()).count();
                        for x in &r.outputs {
                            if x.location == crate::artifacts::cleanup::Location::Quarantined {
                                file_bytes = file_bytes.saturating_add(x.bytes);
                            }
                            if x.location == crate::artifacts::cleanup::Location::Reclaimed {
                                deleted_bytes = deleted_bytes.saturating_add(x.bytes);
                            }
                        }
                        if r.cleanup.location == crate::artifacts::cleanup::Location::Quarantined {
                            held += 1;
                            bytes = bytes.saturating_add(r.scratch_bytes);
                        }
                    }
                }
                f.text(
                    "note",
                    format!("Scratch in quarantine · {held} entries · {bytes} bytes"),
                );
                if recovery > 0 {
                    f.text(
                        "note",
                        format!("Project files held · {recovery} · {file_bytes} bytes in recovery"),
                    );
                }
                if deleted_bytes > 0 {
                    f.text(
                        "note",
                        format!("Deleted from recovery · {deleted_bytes} bytes in task history"),
                    );
                }
                for j in db.jobs.iter().filter(|j| {
                    j.project == p.id
                        && j.observations.iter().any(|r| {
                            r.cleanup.location == crate::artifacts::cleanup::Location::Quarantined
                                || r.outputs.iter().any(|x| x.held())
                        })
                }) {
                    f.button(
                        &format!("inspect-storage:{}", j.id),
                        &format!("Inspect · {}", label(j)),
                    );
                }
                if p.direct {
                    f.text("note", "Folder mode · One task at a time");
                } else {
                    f.text("label", "Completion requirements");
                    f.button(
                        "approval-policy",
                        &format!("Require independent approval · {}", on(p.require_review)),
                    );
                    if db.verification.contains_key(&p.id) {
                        f.text("note", "Patch checks and approved baseline checks run automatically. Flagged tasks require independent review.");
                    } else {
                        f.button("suite-policy", &format!("Tests · {}", p.suite.label()));
                        f.text("note","These choices apply immediately. Patch checks run automatically. Test commands always need confirmation. Flagged tasks require independent review.");
                    }
                    f.button("verify-scan", "Rescan project checks");
                    f.input(
                        self,
                        &format!("limit-{}", p.id),
                        "Parallel tasks    /    1 to 4",
                        &p.limit.to_string(),
                        false,
                    );
                }
                let k = format!("notes-{}", p.id);
                f.input(self, &k, "Project notes", &p.notes, true);

                f.row(&[
                    ("*settings", "Save settings"),
                    ("panel:rules", "Model rules"),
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
                        &format!(
                            "{}  /  {}  /  {}",
                            model_name(&j.route.model),
                            j.state,
                            j.detail
                        ),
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
                    "Updates queue on launch and wait for 30 idle seconds. Defer skips this version.",
                );
                f.button("updates", "Check again");
                for name in ["Prism", "codex", "claude", "agy"] {
                    let Some(r) = db.releases.iter().find(|r| r.name == name) else {
                        f.emit("release", name, "\x1fChecking…");
                        continue;
                    };
                    let label = match r.name.as_str() {
                        "claude" => "Claude Code",
                        "agy" => "Antigravity",
                        "codex" => "Codex",
                        other => other,
                    };
                    let queued = db.updates.get(&r.name);
                    let installing = db.installing.as_ref() == Some(&r.name);
                    let new = r.status.starts_with("New");
                    let version = if new {
                        format!("{} → {}", r.installed, r.offered)
                    } else {
                        r.installed.clone()
                    };
                    let status = if installing {
                        "Updating…"
                    } else if new && db.later.get(&r.name) == Some(&r.offered) {
                        "Deferred"
                    } else if !new {
                        &r.status
                    } else if let Some(u) = queued {
                        u.status.split(" · ").next().unwrap_or("Queued")
                    } else {
                        "Available"
                    };
                    let time = if r.checked == 0 {
                        String::new()
                    } else {
                        format!("Checked {}", stamp(r.checked))
                    };
                    f.emit(
                        "release",
                        label,
                        &format!("{version}\x1f{status}\x1f{time}"),
                    );
                    if installing {
                        continue;
                    }
                    if let Some(u) = queued {
                        if let Some((_, why)) = u.status.split_once(" · ") {
                            f.text(
                                if u.status.starts_with("Failed") {
                                    "warn"
                                } else {
                                    "note"
                                },
                                why,
                            )
                        }
                    }
                    if new {
                        let n = &r.name;
                        let later = format!("later:{n}");
                        if queued.is_some_and(|u| u.stage.is_some()) {
                            f.button(&later, "Defer");
                            continue;
                        }
                        if self.confirm == format!("upgrade:{n}:{}", r.offered) {
                            f.text("warn", crate::updates::warning(n));
                            f.row(&[
                                (
                                    &format!("*upgrade:{n}:{}", r.offered),
                                    if n == "Prism" {
                                        "Stage update"
                                    } else {
                                        "Force update"
                                    },
                                ),
                                ("dismiss", "Cancel"),
                            ]);
                            continue;
                        }
                        let queue = format!("enqueue:{n}:{}", r.offered);
                        let update = format!("update-now:{n}:{}", r.offered);
                        let mut buttons = vec![];
                        if queued.is_none_or(|u| u.due == 0) {
                            buttons.push((queue.as_str(), "Queue"));
                        }
                        buttons.push((update.as_str(), "Update now"));
                        if queued.is_some() {
                            buttons.push((later.as_str(), "Defer"))
                        }
                        f.row(&buttons);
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
                            "Standard model"
                        },
                        db.selected_profile.as_ref() == Some(&p.name),
                    );
                }
                let route = db.selected();
                if route.fingerprint.is_some() || db.testing.is_some() {
                    f.line();
                    f.text("head", "Capability test");
                    if let Some(key) = &db.testing {
                        let name = db
                            .profiles
                            .iter()
                            .find(|p| p.route.fingerprint.as_ref() == Some(key))
                            .map_or("Local model", |p| p.name.as_str());
                        f.text("note",format!("Testing {name} in a temporary worktree. This can take up to 15 minutes."));
                        f.button("stop-test", "Stop test");
                    } else if let Some(key) = &route.fingerprint {
                        if let Some(last) = db.local_tests.get(key) {
                            f.text("note", format!("Last test · {}", stamp(last.at)));
                        }
                        if db.qualified(&route) {
                            f.text(
                                "good",
                                "Passed · Available to Kev and model rules where enabled",
                            );
                        } else {
                            f.text("warn", "Manual tasks only");
                            if let Some(reason) =
                                db.local_tests.get(key).and_then(|t| t.failure.as_ref())
                            {
                                f.text("note", reason);
                            }
                        }
                        f.text("note","Checks one file edit and an exact reply in a temporary repository. Uses local inference only. Retesting suspends automatic assignments.");
                        f.button(
                            &format!("test-model:{key}"),
                            if db.local_tests.contains_key(key) {
                                "Run again"
                            } else {
                                "Run capability test"
                            },
                        );
                    }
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
                f.text("title", "Model rules");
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
                        &format!("Local models    /    {:?}", rules.local_workers),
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
                f.button("*save-rules", "Save rules");
            }
            _ => return Err("Unknown panel".into()),
        }
        Ok(())
    }
}
