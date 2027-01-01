use super::*;

pub(super) struct Reader {
    change: Change,
    needed: Presentation,
    previous: BTreeSet<String>,
    lines: usize,
}
impl Reader {
    pub(super) fn page(&self) -> String {
        format!("verify-changes-{}-{}", self.previous.len(), self.lines)
    }
    fn new(v: &View, change: Change) -> Result<Self> {
        let needed = v.presentation(&change)?;
        Ok(Self {
            change,
            needed,
            previous: BTreeSet::new(),
            lines: 0,
        })
    }
    pub(super) fn render(&self, v: &View, db: &Db, f: &mut Frame) {
        let rev = &v.source.revision;
        f.text("mono", &rev.head);
        let mut label = "Approve changes for this revision";
        match &self.change {
            Change::Review { fix, issues } => {
                for d in issues {
                    f.text("byline", evidence::issue(&d.issue));
                    match &d.issue {
                        Issue::Gap(_) => {
                            label = "Acknowledge gap for this revision";
                            f.text(
                                "note",
                                "Acknowledging missing coverage does not dismiss a failure.",
                            );
                        }
                        Issue::Protection(n) => {
                            if let Some(g) = v.protections.get(n) {
                                for key in &g.checks {
                                    f.text("note", format!("Protected check · {}", check_name(key)))
                                }
                                for p in &g.paths {
                                    if !v.inventory.has_file(p) {
                                        f.text("warn", format!("Missing protected path · {p}"))
                                    }
                                }
                            }
                        }
                        Issue::TestChange(key) => {
                            f.text(
                                "note",
                                "Review assertions, exclusions, discovery and expected outcomes. Only this revision is affected.",
                            );
                            evidence::missing(f, v, key);
                        }
                    }
                }
                if let Some(d) = fix {
                    label = match d.action {
                        findings::Action::Confirm {
                            complementary,
                            tests,
                        } => {
                            if complementary {
                                f.text(
                                    "warn",
                                    "I checked that shared changes complement each other.",
                                )
                            }
                            if tests {
                                f.text(
                                    "warn",
                                    "I reviewed the effect of these test changes on coverage.",
                                )
                            }
                            if issues
                                .iter()
                                .any(|d| matches!(d.issue, Issue::TestChange(_)))
                            {
                                "Confirm fix and test change"
                            } else if !issues.is_empty() {
                                "Confirm fix and protection"
                            } else {
                                "Confirm remedy"
                            }
                        }
                        findings::Action::Exclude { .. } => {
                            f.text("warn","This finding shares no scope, dependency or required behavior with the selected fixes. Keep it on hold and mark the result partial.");
                            "Exclude finding"
                        }
                        findings::Action::Reopen => "Reopen finding",
                    };
                }
            }
            Change::CorrectSetup(k) => {
                f.text("byline", check_name(k));
                f.text(
                    "note",
                    "Record that you corrected setup. Required checks still need a clean rerun.",
                );
                label = "Record setup correction"
            }
            Change::Undo(_) => return,
        }
        f.presented.paths.clone_from(&self.previous);
        if let Some(path) = self.needed.paths.difference(&self.previous).next() {
            f.line();
            f.text(
                "byline",
                format!(
                    "File {} of {}",
                    self.previous.len() + 1,
                    self.needed.paths.len()
                ),
            );
            f.text("mono", path);
            if let Some(file) = v
                .source
                .snapshot
                .files
                .iter()
                .find(|file| file.path == *path)
            {
                f.text("note", &file.label);
                if let Some(from) = &file.renamed_from {
                    f.text("mono", format!("Renamed from {from}"))
                }
                if !file.omitted.is_empty() {
                    f.text("warn", &file.omitted);
                    return;
                }
                if !f.hunks(file, self.lines, "verify-lines") {
                    return;
                }
            } else {
                f.text(
                    "warn",
                    "Excluded from the checkout. The original finding remains on hold.",
                );
            }
            f.presented.paths.insert(path.clone());
            if f.presented.paths != self.needed.paths {
                f.button("*verify-next", "Inspect next file");
                return;
            }
        }
        for (worker, remedy) in &self.needed.remedies {
            let Ok(j) = db.job(worker) else {
                f.text("warn", EXPIRED);
                return;
            };
            f.text(
                "byline",
                format!("{} · {}", j.title, model_name(&j.route.model)),
            );
            f.text("mono", format!("{worker} · {remedy}"));
            f.presented
                .remedies
                .insert((worker.clone(), remedy.clone()));
        }
        if !self.needed.checks.is_empty() {
            f.text("byline", "Executed on this revision");
            for key in &self.needed.checks {
                if let Some((_, row)) = v.record.current.get(key) {
                    f.text(
                        "mono",
                        format!(
                            "{} · Generation {} · {:?}",
                            check_name(key),
                            row.proof.generation,
                            row.outcome.status
                        ),
                    );
                    if !v.current(key) {
                        f.text(
                            "warn",
                            "Previous definition or environment. This result cannot qualify.",
                        )
                    }
                    f.presented.checks.insert(key.clone());
                }
            }
        } else if matches!(self.change, Change::Review { .. }) {
            f.text("note", "No project commands recorded on this revision.")
        }
        if f.presented == self.needed && v.pending().is_empty() {
            f.button("*verify-confirm", label)
        }
    }
}
impl Desk {
    pub(in crate::native) fn review_fix(&mut self, db: &Db, fix: findings::Decision) -> Result<()> {
        let v = self.shown(db)?;
        let mut change = Change::Review {
            fix: Some(fix),
            issues: vec![],
        };
        // Pair at most one protection and one test change for this finding.
        for d in &v.inspection.required {
            let mut proposal = change.clone();
            if let Change::Review { issues, .. } = &mut proposal {
                issues.push(d.clone())
            }
            if v.presentation(&proposal).is_ok() {
                change = proposal
            }
        }
        self.dialog(Dialog::Decision(Reader::new(&v, change)?));
        Ok(())
    }
    pub(super) fn decision_action(
        &mut self,
        core: &Host,
        db: &Db,
        f: &Frame,
        op: &str,
        arg: &str,
    ) -> Result<()> {
        let v = self.shown(db)?;
        let index = || arg.parse::<usize>().map_err(err);
        let change = match op {
            "verify-undo" | "verify-review" => {
                let d = v.inspection.required.get(index()?).ok_or(EXPIRED)?.clone();
                if op == "verify-undo" {
                    Change::Undo(d)
                } else {
                    self.dialog(Dialog::Decision(Reader::new(
                        &v,
                        Change::Review {
                            fix: None,
                            issues: vec![d],
                        },
                    )?));
                    return Ok(());
                }
            }
            "verify-correct" => {
                let key = v.checks.keys().nth(index()?).ok_or(EXPIRED)?.clone();
                self.dialog(Dialog::Decision(Reader::new(
                    &v,
                    Change::CorrectSetup(key),
                )?));
                return Ok(());
            }
            _ => {
                let Dialog::Decision(r) = &mut self.verification.dialog else {
                    return Err(EXPIRED.into());
                };
                match op {
                    "verify-next" => {
                        r.previous.clone_from(&f.presented.paths);
                        r.lines = 0;
                        return Ok(());
                    }
                    "verify-lines" => {
                        r.lines = index()?;
                        return Ok(());
                    }
                    "verify-confirm" if f.presented == r.needed => r.change.clone(),
                    _ => return Err(EXPIRED.into()),
                }
            }
        };
        let presented = f.presented.clone();
        self.verify_work(
            core,
            "Rechecking the inspected changes…",
            move |core, stop| {
                let rev = targets::decide(core, &v, &change, &presented, stop)?;
                let target = &v.source.revision;
                let next = targets::inspect(core, target.kind, &target.target, stop)?;
                Ok(Update::Inspected(
                    Arc::new(next),
                    matches!(change, Change::Review { fix: Some(_), .. }).then_some(rev),
                ))
            },
        )
    }
}
