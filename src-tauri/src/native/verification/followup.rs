use super::*;
use targets::Followup;

pub(super) struct Draft {
    bound: Followup,
    recipient: Option<usize>,
    message: String,
    paths: BTreeSet<usize>,
    excerpt: bool,
    preview: Option<String>,
}

// The old name of a rename is a changed path too. Only a path outside
// the entire change set may be included as an untouched contract.
fn include_location(
    files: &[crate::review::diff::File],
    own: &BTreeSet<usize>,
    path: &str,
) -> bool {
    !files.iter().enumerate().any(|(i, file)| {
        !own.contains(&i) && (file.path == path || file.renamed_from.as_deref() == Some(path))
    })
}

#[test]
fn verification_followup_rename_keeps_both_names_private_from_siblings() {
    let files = [crate::review::diff::File {
        path: "new.txt".into(),
        renamed_from: Some("old.txt".into()),
        ..Default::default()
    }];
    for path in ["old.txt", "new.txt"] {
        assert!(!include_location(&files, &BTreeSet::new(), path));
        assert!(include_location(&files, &[0].into(), path));
    }
    assert!(include_location(
        &files,
        &BTreeSet::new(),
        "contract.test.js"
    ));
}

impl Draft {
    pub(super) fn matches(&mut self, v: &View, index: usize) -> bool {
        self.preview = None;
        self.bound.matches(v, index)
    }

    pub(super) fn page(&self) -> &'static str {
        if self.preview.is_some() {
            "verify-send"
        } else if self.recipient.is_some() {
            "verify-message"
        } else {
            "verify-recipient"
        }
    }
    pub(super) fn keep(&mut self, text: Option<String>) {
        if let Some(text) = text {
            self.message = text;
        }
        self.preview = None;
    }
    fn validate(&self, v: &View, db: &Db) -> Result<()> {
        if self.bound != Followup::bind(v, db, &self.bound.key)? {
            return Err(EXPIRED.into());
        }
        Ok(())
    }
    fn choose(&mut self, v: &View, index: usize) -> Result<()> {
        let worker = self.bound.workers.get(index).ok_or(EXPIRED)?;
        let key = &self.bound.key;
        let result = v.failure(key).ok_or(EXPIRED)?;
        let mut message = format!("Please investigate why {} failed", check_name(key));
        if let Some(code) = &result.diagnostic_code {
            message.push_str(&format!(" ({code})"));
        }
        if let Some(code) = result.code {
            message.push_str(&format!(" · Exit {code}"));
        }
        if let Some((path, line)) = result
            .location
            .as_ref()
            .filter(|(path, _)| include_location(&v.source.snapshot.files, &worker.files, path))
        {
            message.push_str(&format!(" at {path}:{line}"));
        }
        message.push_str(". Your changed files");
        for i in &worker.files {
            let path = &v.source.snapshot.files[*i].path;
            if message.len() + path.len() > 6000 {
                message.push_str(" …");
                break;
            }
            message.push_str(&format!(" · {path}"));
        }
        self.message = message;
        self.recipient = Some(index);
        Ok(())
    }
    fn excerpt<'a>(&self, v: &'a View) -> Option<&'a String> {
        let key = &self.bound.key;
        v.record.diagnostics.get(key).filter(|_| v.current(key))
    }
    fn related_path(&self, v: &View, i: usize) -> String {
        let file = &v.source.snapshot.files[i];
        if let Some((path, line)) = &v.record.current[&self.bound.key].1.outcome.location {
            if file.path == *path || file.renamed_from.as_ref() == Some(path) {
                return format!("{path}:{line}");
            }
        }
        file.path.clone()
    }
    fn prepare(&self, v: &View, db: &Db, index: usize) -> Result<String> {
        let mut text = self.message.clone();
        for i in &self.paths {
            let path = self.related_path(v, *i);
            text.push_str(&format!("\nRelated path · {path}"));
        }
        if self.excerpt {
            text.push_str(&format!(
                "\nDiagnostic · {}",
                self.excerpt(v).ok_or(EXPIRED)?
            ));
        }
        if self.message.trim().is_empty() || text.len() > 8000 {
            return Err("Enter a reply up to 8,000 bytes including paths and excerpt.".into());
        }
        self.bound.allowed(db, index, &text)?;
        Ok(text)
    }
    pub(super) fn render(&self, d: &Desk, db: &Db, f: &mut Frame) {
        let v = d.shown(db).and_then(|v| {
            self.validate(&v, db)?;
            Ok(v)
        });
        let v = match v {
            Ok(v) => v,
            Err(reason) => {
                f.text("warn", reason);
                if self.recipient.is_some() {
                    f.input(d, "verify-message", "Unsent reply", &self.message, true);
                }
                return;
            }
        };
        let files = &v.source.snapshot.files;
        let destination = |i: usize| {
            let worker = &self.bound.workers[i];
            let job = db.job(&worker.id).unwrap();
            format!(
                "{} · {} · {}",
                view::label(job),
                if worker.route.local {
                    "Local"
                } else {
                    worker.route.cli()
                },
                worker.route.model
            )
        };
        f.text("byline", check_name(&self.bound.key));
        let result = &v.record.current[&self.bound.key].1.outcome;
        if self.preview.is_none() {
            evidence::outcome(f, result);
        }
        let Some(index) = self.recipient else {
            f.text(
                "note",
                "Choose a worker. The location alone does not identify one contributor.",
            );
            for (i, worker) in self.bound.workers.iter().enumerate() {
                f.line();
                f.text("byline", destination(i));
                for n in &worker.files {
                    let path = &files[*n].path;
                    if result.location.as_ref().is_some_and(|(p, _)| p == path) {
                        f.text("note", "Mentioned in failure");
                    }
                    f.text("mono", path);
                }
                f.button(&format!("verify-worker:{i}"), "Draft reply");
            }
            return;
        };
        f.text("byline", format!("Reply to {}", destination(index)));
        if let Some(text) = &self.preview {
            f.text("mono", text);
            f.text("warn","Send saves this text in chat history and queues a reply to the original worker. It can use model allowance.");
            if v.source.revision.kind == Target::Candidate {
                f.text("warn","This invalidates the combination. Combine and verify the fixes again before sharing.");
            } else {
                f.text("warn","Any combination using this worker will need to be rebuilt and verified before sharing.");
            }
            if let Err(reason) = self.bound.allowed(db, index, text) {
                f.text("warn", reason);
                f.button("verify-edit-send", "Edit reply");
            } else {
                f.row(&[("verify-edit-send", "Edit reply"), ("*verify-send", "Send")]);
            }
            return;
        }
        f.input(d, "verify-message", "Follow-up draft", &self.message, true);
        let worker = &self.bound.workers[index];
        if let Err(reason) = self.bound.allowed(db, index, "") {
            f.text("warn", reason);
        } else {
            if let Some(text) = self.excerpt(&v) {
                f.text("note", text);
                f.button(
                    "verify-excerpt",
                    if self.excerpt {
                        "Remove excerpt"
                    } else {
                        "Include excerpt"
                    },
                );
            } else {
                f.text("note", "The session excerpt expired.");
            }
            if worker.files.len() < files.len() {
                f.line();
                f.text("byline", "Other changed paths");
                f.text("note", "Only the paths you choose will be appended.");
                for (i, _) in files
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !worker.files.contains(i))
                {
                    f.text("mono", self.related_path(&v, i));
                    f.button(
                        &format!("verify-path:{i}"),
                        if self.paths.contains(&i) {
                            "Remove path"
                        } else {
                            "Include path"
                        },
                    );
                }
            }
            f.button("*verify-preview-send", "Preview send");
        }
        f.row(&[("panel:", "Keep draft"), ("verify-discard", "Discard")]);
    }
}

impl Desk {
    pub(in crate::native) fn mentioned(&self, db: &Db, snapshot: &str) -> BTreeSet<String> {
        let Ok(v) = self.shown(db) else {
            return BTreeSet::new();
        };
        if v.source.snapshot.id != snapshot {
            return BTreeSet::new();
        }
        v.checks
            .keys()
            .filter_map(|k| {
                v.failure(k)?
                    .location
                    .as_ref()
                    .map(|(path, _)| path.clone())
            })
            .collect()
    }
    pub(super) fn open_followup(&mut self, db: &Db, i: usize) -> Result<()> {
        let v = self.shown(db)?;
        let key = v.checks.keys().nth(i).ok_or(EXPIRED)?;
        let bound = Followup::bind(&v, db, key)?;
        if self
            .verification
            .drafts
            .get_mut(&i)
            .is_some_and(|d| !d.bound.refresh_draft(&bound))
        {
            self.verification.drafts.remove(&i);
        }
        if let std::collections::btree_map::Entry::Vacant(entry) = self.verification.drafts.entry(i)
        {
            let mut draft = Draft {
                bound,
                recipient: None,
                message: String::new(),
                paths: BTreeSet::new(),
                excerpt: false,
                preview: None,
            };
            if let Some((path, _)) = &v.failure(key).ok_or(EXPIRED)?.location {
                if let Some(n) = v.source.snapshot.files.iter().position(|f| &f.path == path) {
                    let mut matches = draft
                        .bound
                        .workers
                        .iter()
                        .enumerate()
                        .filter(|(_, w)| w.files.contains(&n));
                    if let (Some((index, _)), None) = (matches.next(), matches.next()) {
                        draft.choose(&v, index)?;
                    }
                }
            }
            entry.insert(draft);
        }
        self.dialog(Dialog::Followup(i));
        Ok(())
    }
    pub(super) fn followup_action(
        &mut self,
        core: &Host,
        db: &Db,
        op: &str,
        arg: &str,
    ) -> Result<()> {
        let v = self.shown(db)?;
        let Dialog::Followup(i) = self.verification.dialog else {
            return Err(EXPIRED.into());
        };
        let draft = self.verification.drafts.get_mut(&i).ok_or(EXPIRED)?;
        draft.validate(&v, db)?;
        if let Some(text) = &draft.preview {
            if op == "verify-edit-send" {
                draft.preview = None;
                return Ok(());
            }
            let index = draft.recipient.ok_or(EXPIRED)?;
            if op != "verify-send" || draft.prepare(&v, db, index)? != *text {
                return Err(EXPIRED.into());
            }
            let text = text.clone();
            let bound = draft.bound.clone();
            return self.verify_work(
                core,
                "Rechecking the revision and worker…",
                move |core, stop| {
                    bound.send(core, &v, index, text, stop)?;
                    Ok(Update::Done)
                },
            );
        }
        let n = || arg.parse::<usize>().map_err(err);
        let Some(index) = draft.recipient else {
            if op != "verify-worker" {
                return Err(EXPIRED.into());
            }
            return draft.choose(&v, n()?);
        };
        match op {
            "verify-preview-send" => {
                draft.keep(self.fields.remove("verify-message"));
                draft.preview = Some(draft.prepare(&v, db, index)?);
            }
            "verify-excerpt" if draft.excerpt(&v).is_some() => draft.excerpt = !draft.excerpt,
            "verify-path" => {
                let n = n()?;
                if n >= v.source.snapshot.files.len()
                    || draft.bound.workers[index].files.contains(&n)
                {
                    return Err(EXPIRED.into());
                }
                if !draft.paths.remove(&n) {
                    draft.paths.insert(n);
                }
            }
            "verify-discard" => {
                self.verification.drafts.remove(&i);
                self.panel.clear();
                self.close_verification_panel();
            }
            _ => return Err(EXPIRED.into()),
        }
        Ok(())
    }
}
