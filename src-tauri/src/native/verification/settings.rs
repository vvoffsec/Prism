use super::*;

pub(super) struct Editor {
    scan: Arc<Settings>,
    selected: BTreeSet<String>,
    groups: BTreeMap<String, Protection>,
    confirmed: BTreeSet<String>,
    preview: bool,
    editing: Option<String>,
}
fn suggestions(s: &Settings) -> Vec<(&'static str, Protection)> {
    let mut groups = Vec::new();
    for (name, paths, kinds) in [
        (
            "Memory reporting",
            &[
                "tests/live/report.mjs",
                "tests/live/report.test.mjs",
                "tests/live/sample.ps1",
                "tests/live/sample.test.ps1",
            ][..],
            &[Kind::Node, Kind::Sampler][..],
        ),
        (
            "Immutable routing",
            &["src-tauri/src/routing.rs", "src-tauri/src/routing/tests.rs"][..],
            &[Kind::CargoTest][..],
        ),
    ] {
        if paths.iter().all(|p| s.inventory.has_file(p)) {
            let checks = s
                .inventory
                .checks
                .iter()
                .filter(|c| kinds.contains(&c.kind) && paths.iter().any(|p| c.applies(p)))
                .map(|c| c.key.clone())
                .collect();
            groups.push((
                name,
                Protection {
                    paths: paths.iter().map(|p| p.to_string()).collect(),
                    checks,
                },
            ));
        }
    }
    groups
}

impl Editor {
    pub(super) fn page(&self) -> &'static str {
        if self.preview {
            "verify-preview"
        } else if self.editing.is_some() {
            "verify-group"
        } else {
            "verify-settings"
        }
    }
    pub(super) fn new(scan: Settings) -> Self {
        let selected = match &scan.profile {
            Some(p) => p
                .checks
                .keys()
                .filter(|key| scan.inventory.runnable(key).is_some())
                .cloned()
                .collect(),
            None => scan
                .inventory
                .suggested
                .iter()
                .filter(|k| scan.inventory.runnable(k).is_some())
                .cloned()
                .collect(),
        };
        let groups = scan
            .profile
            .as_ref()
            .map(|p| p.protections.clone())
            .unwrap_or_default();
        Self {
            scan: Arc::new(scan),
            selected,
            groups,
            confirmed: Default::default(),
            preview: false,
            editing: None,
        }
    }
    fn replaced(&self) -> impl Iterator<Item = (&String, &Protection)> {
        self.scan
            .profile
            .iter()
            .flat_map(|p| &p.protections)
            .filter(|(name, old)| self.groups.get(*name) != Some(*old))
    }
    pub(super) fn render(&self, d: &Desk, db: &Db, f: &mut Frame) {
        if let Some(name) = &self.editing {
            let current = self.groups.get(name);
            if current.is_none() {
                f.input(d, "verify-name", "Protection name", "", false)
            } else {
                f.text("byline", name)
            }
            f.text(
                "note",
                "Enter exact tracked paths and selected check keys, one per line.",
            );
            f.input(
                d,
                "verify-paths",
                "Protected paths",
                &current.map(|g| lines(&g.paths)).unwrap_or_default(),
                true,
            );
            f.input(
                d,
                "verify-keys",
                "Required checks",
                &current.map(|g| lines(&g.checks)).unwrap_or_default(),
                true,
            );
            for k in &self.selected {
                f.text("mono", k)
            }
            f.row(&[
                ("*verify-update", "Apply to preview"),
                ("verify-edit", "Back"),
            ]);
            return;
        }
        let inv = &self.scan.inventory;
        let project = db.project(&d.project).ok();
        f.text("byline", project.map_or("", |p| p.name.as_str()));
        if let Some(p) = project {
            f.text("mono", p.root.to_string_lossy())
        }
        f.text("mono", &inv.head);
        if self.preview {
            f.text("warn", PERMISSIONS);
            f.text("note","Standing trust · Approved baseline checks run on matching worker and combined commits. Setup changes pause runs. Preparation and publication checks require separate approval.");
            if self.scan.profile.is_none() {
                f.text(
                    "note",
                    format!(
                        "Replaces the previous suite · {}",
                        self.scan.suite().label()
                    ),
                );
            }
            f.button("verify-edit", "Change selection");
        } else {
            f.text("note","Git patch checks stay required. Choose checks for worker and combined revisions. Publication checks run only by request.");
        }
        for stage in [Stage::Baseline, Stage::Publication] {
            f.line();
            f.text(
                "head",
                if stage == Stage::Baseline {
                    "Baseline"
                } else {
                    "Before publication"
                },
            );
            for (i, c) in inv
                .checks
                .iter()
                .enumerate()
                .filter(|(_, c)| c.stage == stage)
            {
                let selected = self.selected.contains(&c.key);
                if self.preview && !selected {
                    continue;
                }
                command(f, c);
                if let Some(reason) = &c.blocked {
                    f.text("warn", reason);
                    continue;
                }
                let prior = self
                    .scan
                    .profile
                    .as_ref()
                    .and_then(|p| p.checks.get(&c.key));
                let changed = prior.is_some_and(|s| s.check != *c);
                if let Some(old) = prior.filter(|_| changed) {
                    f.text("warn","Setup or command changed. Review the new definition before granting standing trust.");
                    if old.inputs.is_empty() {
                        f.text(
                            "note",
                            "Only a setup stamp was saved. Review every current input.",
                        );
                    } else if let Some(inputs) = inv.inputs.get(&c.key) {
                        for (path, id) in inputs {
                            match old.inputs.get(path) {
                                None => f.text("mono", format!("Added · {path}")),
                                Some(previous) if previous != id => {
                                    f.text("mono", format!("Changed · {path}"))
                                }
                                _ => {}
                            }
                        }
                        for path in old.inputs.keys().filter(|p| !inputs.contains_key(*p)) {
                            f.text("mono", format!("Removed · {path}"));
                        }
                    }
                }
                if self.preview || changed {
                    let generation = prior.filter(|s| s.check == *c).map_or_else(
                        || {
                            self.scan
                                .profile
                                .as_ref()
                                .map_or(1, |p| p.policy.saturating_add(1))
                        },
                        |s| s.generation,
                    );
                    f.text(
                        "note",
                        format!(
                            "Version {} · Generation {generation} · Preparation {:?}",
                            c.version, c.preparation
                        ),
                    );
                    f.text("mono", format!("Setup · {}", c.setup));
                    if c.preparation == Preparation::NpmOffline {
                        f.text("mono", PREPARE)
                    }
                    if let Some(inputs) = inv.inputs.get(&c.key) {
                        f.text(
                            "note",
                            format!(
                                "Setup inputs · {}",
                                inputs.keys().cloned().collect::<Vec<_>>().join(", ")
                            ),
                        );
                    }
                }
                if !self.preview && inv.runnable(&c.key).is_some() {
                    f.button(
                        &format!("verify-select:{i}"),
                        if selected {
                            "Included · Remove"
                        } else if inv.suggested.contains(&c.key) {
                            "Add suggested check"
                        } else {
                            "Add optional check"
                        },
                    );
                }
            }
        }
        for key in self
            .scan
            .profile
            .iter()
            .flat_map(|p| p.checks.keys())
            .filter(|k| !self.selected.contains(*k))
        {
            f.text(
                "warn",
                format!(
                    "Removing {} · Previous failures still block this revision.",
                    check_name(key)
                ),
            );
        }
        f.line();
        f.text("head", "Coverage");
        for (root, scope) in &inv.roots {
            let covered = !scope.malformed
                && inv
                    .checks
                    .iter()
                    .any(|c| self.selected.contains(&c.key) && c.scope.contains(root));
            f.text(
                if covered { "byline" } else { "warn" },
                format!(
                    "{} · {}",
                    directory(root),
                    if covered {
                        "In scope"
                    } else {
                        "No package-wide check"
                    }
                ),
            );
            for note in &scope.notes {
                f.text("note", note)
            }
        }
        f.line();
        f.text("head", "Protected paths");
        for (i, (name, group)) in self.groups.iter().enumerate() {
            f.text("byline", name);
            group_details(f, group);
            for path in group.paths.iter().filter(|p| !inv.has_file(p)) {
                f.text("warn", format!("Missing · {path}"));
            }
            if !self.preview {
                f.row(&[
                    (&format!("verify-group:{i}"), "Replace paths or checks"),
                    (&format!("verify-retire:{i}"), "Retire…"),
                ]);
            }
        }
        if !self.preview {
            for (i, (name, group)) in suggestions(&self.scan).into_iter().enumerate() {
                if !self.groups.contains_key(name) {
                    f.text("byline", name);
                    group_details(f, &group);
                    f.button(&format!("verify-suggest:{i}"), "Add protection");
                }
            }
            f.button("verify-group:new", "Protect other paths");
            f.button("*verify-preview", "Review commands");
            return;
        }
        for (i, (name, old)) in self.replaced().enumerate() {
            f.text("warn", format!("Previous protection · {name}"));
            group_details(f, old);
            if self.confirmed.contains(name) {
                f.text("good", "Change confirmed")
            } else {
                f.button(
                    &format!("verify-consent:{i}"),
                    if self.groups.contains_key(name) {
                        "Confirm replacement"
                    } else {
                        "Confirm retirement"
                    },
                )
            }
        }
        f.line();
        f.text("byline", "Open work affected");
        for id in self.scan.affected() {
            f.text(
                "note",
                format!(
                    "{} · {id}",
                    db.job(id)
                        .map(view::label)
                        .unwrap_or_else(|_| "Combination".into())
                ),
            );
        }
        f.text(
            "note",
            "Saving starts no checks. Accepted revisions and released tasks stay unchanged.",
        );
        if self.replaced().all(|(n, _)| self.confirmed.contains(n)) {
            f.button("*verify-save", "Trust and save requirements");
        }
    }
}
fn lines(set: &BTreeSet<String>) -> String {
    set.iter().cloned().collect::<Vec<_>>().join("\n")
}
fn group_details(f: &mut Frame, g: &Protection) {
    f.text("mono", lines(&g.paths));
    let checks = g.checks.iter().map(|k| check_name(k)).collect::<Vec<_>>();
    f.text("note", format!("Checks · {}", checks.join("\n")));
}
impl Desk {
    pub(super) fn settings_action(&mut self, core: &Host, op: &str, arg: &str) -> Result<()> {
        let Dialog::Settings(s) = &mut self.verification.dialog else {
            return Err(EXPIRED.into());
        };
        let index = || arg.parse::<usize>().map_err(err);
        match op {
            "verify-edit" => {
                s.preview = false;
                s.editing = None;
                s.confirmed.clear();
            }
            "verify-preview" => {
                if s.groups.values().any(|g| !g.checks.is_subset(&s.selected)) {
                    return Err(
                        "Include every protected check or replace its protection first.".into(),
                    );
                }
                s.preview = true;
            }
            "verify-select" => {
                let k = &s.scan.inventory.checks.get(index()?).ok_or(EXPIRED)?.key;
                if !s.selected.remove(k) {
                    s.selected.insert(k.clone());
                }
            }
            "verify-group" => {
                s.editing = Some(if arg == "new" {
                    String::new()
                } else {
                    s.groups.keys().nth(index()?).ok_or(EXPIRED)?.clone()
                });
            }
            "verify-update" => {
                let mut name = s.editing.clone().ok_or(EXPIRED)?;
                if name.is_empty() {
                    name = self.fields["verify-name"].trim().into();
                    if name.is_empty() || name.len() > 96 || s.groups.contains_key(&name) {
                        return Err("Choose a new protection name up to 96 bytes.".into());
                    }
                }
                let values = |k: &str| {
                    self.fields[k]
                        .lines()
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .collect::<BTreeSet<_>>()
                };
                let paths = values("verify-paths");
                let checks = values("verify-keys");
                if paths.is_empty()
                    || checks.is_empty()
                    || !checks.is_subset(&s.selected)
                    || paths.iter().any(|p| !s.scan.inventory.has_file(p))
                {
                    return Err("Use exact tracked files and included checks.".into());
                }
                s.groups.insert(name, Protection { paths, checks });
                s.editing = None;
            }
            "verify-suggest" => {
                let (name, group) = suggestions(&s.scan)
                    .into_iter()
                    .nth(index()?)
                    .ok_or(EXPIRED)?;
                if group.checks.is_empty() || !group.checks.is_subset(&s.selected) {
                    return Err("Include the listed checks first.".into());
                }
                s.groups.insert(name.into(), group);
            }
            "verify-retire" => {
                let key = s.groups.keys().nth(index()?).ok_or(EXPIRED)?.clone();
                s.groups.remove(&key);
            }
            "verify-consent" => {
                let name = s.replaced().nth(index()?).ok_or(EXPIRED)?.0.clone();
                s.confirmed.insert(name);
            }
            "verify-save" if s.preview => {
                let scan = s.scan.clone();
                let keys = s.selected.clone();
                let groups = s.groups.clone();
                let confirmed = s.confirmed.clone();
                return self.verify_work(
                    core,
                    "Rechecking the project and saving…",
                    move |core, stop| {
                        scan.save(
                            core,
                            &keys.iter().map(String::as_str).collect::<Vec<_>>(),
                            groups,
                            &confirmed,
                            stop,
                        )?;
                        Ok(Update::Done)
                    },
                );
            }
            _ => return Err(EXPIRED.into()),
        }
        self.fields.retain(|k, _| !k.starts_with("verify-"));
        Ok(())
    }
}
