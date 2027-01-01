use super::*;

impl Desk {
    pub(in crate::native) fn verification_storage(&self, f: &mut Frame, db: &Db, core: &Host) {
        let Some(profile) = db.verification.get(&self.project) else {
            return;
        };
        for (target, record) in &profile.records {
            if !record.receipts.is_empty() {
                f.text("warn", format!("Private check folders retained · {target}"));
                f.text("note","Inspect only. Output may still be in use. Retention does not change check results.");
                for receipt in &record.receipts {
                    f.text("copy", core.dir.join(receipt).to_string_lossy())
                }
            }
        }
        for b in db
            .batches
            .iter()
            .filter(|b| b.request.revision.project == self.project)
        {
            batch(f, b);
        }
    }
    pub(in crate::native) fn publication_ready(&self, db: &Db, id: &str) -> bool {
        self.shown(db).is_ok_and(|v| {
            v.source.revision.target == id
                && v.pending().is_empty()
                && v.publication.is_empty()
                && v.requirements.is_ok()
        })
    }
    pub(in crate::native) fn verification_summary(&self, f: &mut Frame, db: &Db, id: &str) {
        let combined = self.integration.is_some();
        let profile = &db.verification[&self.project];
        f.line();
        f.text(
            "head",
            if combined {
                "Combined checks"
            } else {
                "Completion"
            },
        );
        if let Some(work) = &self.verifying {
            f.text("note", work.label);
            return;
        }
        for b in db
            .batches
            .iter()
            .filter(|b| b.request.revision.target == id)
        {
            batch(f, b)
        }
        let rec = profile.records.get(id);
        if rec.is_some_and(|r| !r.history.is_empty()) {
            f.button("verify-recent", "Recent runs");
        }
        let Ok(v) = self.shown(db) else {
            if self.verification.shown.is_some() {
                f.text("warn", EXPIRED)
            }
            if let Some(run) = rec.and_then(|r| r.history.front()) {
                let rev = if run.original {
                    &run.revision.base
                } else {
                    &run.revision.head
                };
                f.text(
                    "note",
                    format!(
                        "Last saved · {} · {} · {}",
                        clip(rev, 10),
                        stamp(run.at),
                        if run.original {
                            "Comparison only"
                        } else {
                            "Inspect to check eligibility"
                        }
                    ),
                );
                for row in run
                    .results
                    .iter()
                    .filter(|r| r.outcome.status != Status::Passed)
                {
                    f.text("warn", check_name(&row.proof.key));
                    outcome(f, &row.outcome)
                }
            } else if let Ok(j) = db.job(id) {
                if let Some(e) = &j.evidence {
                    if !e.problem.is_empty() {
                        f.text("warn", &e.problem)
                    }
                    if !e.committed {
                        f.text(
                            "note",
                            "Commit the worker changes before running project checks.",
                        )
                    }
                }
            }
            f.row(&[
                ("*verify-inspect", "Inspect checks"),
                ("verify-again", "Check again"),
            ]);
            return;
        };
        let rev = &v.source.revision;
        let reasons = if combined { &v.publication } else { &v.reasons };
        let status = if !v.pending().is_empty() {
            "Checks pending"
        } else if reasons.iter().any(|r| !matches!(r, Reason::Review(_))) {
            "Blocked"
        } else if !reasons.is_empty() || v.requirements.is_err() {
            "Decision required"
        } else {
            "Requirements satisfied"
        };
        f.text(
            if status == "Requirements satisfied" {
                "good"
            } else {
                "warn"
            },
            format!("{status} · {}", clip(&rev.head, 10)),
        );
        f.text(
            "note",
            format!(
                "Git patch checks passed · {} · Original {}",
                count(v.source.snapshot.files.len(), "path"),
                clip(&rev.base, 10)
            ),
        );
        if let Err(reason) = &v.requirements {
            f.text("warn", reason)
        }
        if v.pending().is_empty() && reasons.is_empty() && v.requirements.is_ok() && !combined {
            f.button("*verify-accept", "Accept revision")
        }
        let failures: BTreeSet<_> = reasons
            .iter()
            .filter_map(|reason| match reason {
                Reason::Failed(key) => Some(key),
                _ => None,
            })
            .collect();
        for reason in reasons {
            let reason = match reason {
                Reason::InvalidRevision => "Revision could not be verified.".into(),
                Reason::MissingProtection(name, path) => format!("{name} · Missing {path}. Review setup on this revision to replace the path or retire the protection."),
                Reason::NoSuite => "Select a runnable test suite before publication.".into(),
                Reason::Failed(key) => {
                    format!("{} failed. Retry the entire failed suite or change the revision.", check_name(key))
                }
                Reason::Changed(key) => format!("{} · Setup or runtime unavailable.", check_name(key)),
                Reason::Missing(key) => format!("{} · Current evidence needed.", check_name(key)),
                Reason::Unsuccessful(key, Status::Failed) if failures.contains(key) => continue,
                Reason::Unsuccessful(key, status) => {
                    format!("{} · {status:?}. Run the entire check again.", check_name(key))
                }
                Reason::Review(_) => continue,
            };
            f.text("warn", reason)
        }
        for (i, d) in v.inspection.required.iter().enumerate() {
            f.text("byline", issue(&d.issue));
            if v.record.decisions.contains(d) {
                f.text("good", "Matches your review");
                f.button(&format!("verify-undo:{i}"), "Undo");
            } else if v.pending().is_empty() {
                f.button(&format!("verify-review:{i}"), "Inspect changes…");
            }
        }
        for path in &v.inspection.advisory {
            f.text("note", format!("Advisory · Check test changes in {path}"))
        }
        for stage in [Stage::Baseline, Stage::Publication] {
            if !combined && stage == Stage::Publication {
                continue;
            }
            f.line();
            f.text(
                "byline",
                if stage == Stage::Baseline {
                    "Baseline"
                } else {
                    "Publication checks"
                },
            );
            let mut rows = v
                .checks
                .iter()
                .enumerate()
                .filter(|(_, (_, s))| s.check.stage == stage)
                .collect::<Vec<_>>();
            rows.sort_by_key(|(_, (k, _))| !failure(&v, k));
            if rows.is_empty() {
                f.text("note", "No additional commands configured.")
            }
            for (i, (key, s)) in rows {
                let current = v.current(key);
                let manual = v.manual_result(key);
                let recorded = current || manual;
                let failed = failure(&v, key);
                let retry = v.record.failures.iter().find(|r| {
                    r.revision == *rev
                        && r.first.proof.key == *key
                        && r.retry.is_some()
                        && recorded
                        && r.first.proof.definition == v.record.current[key].1.proof.definition
                });
                let status = if v.conditional.contains(key) && !manual {
                    "Manual only".into()
                } else if !recorded {
                    "Unchecked".into()
                } else if retry.is_some() && !failed {
                    "Passed on retry".into()
                } else {
                    let o = &v.record.current[key].1.outcome;
                    format!("{:?} · {} ms", o.status, o.elapsed_ms)
                };
                let prefix = if manual { "Manual · " } else { "" };
                let toggle = format!("check-{i}");
                let open = failed != self.expanded.contains(&toggle);
                f.button(
                    &format!("expand:{toggle}"),
                    &format!("{} · {prefix}{status}", clip(check_name(key), 34)),
                );
                if let Some(reason) = v.unavailable.get(key) {
                    f.text("warn", reason)
                }
                if open {
                    command(f, &s.check);
                    if manual {
                        f.text(
                            "note",
                            "Optional on this revision. Tool environment not rechecked.",
                        );
                    }
                    if recorded {
                        outcome(f, &v.record.current[key].1.outcome);
                        if current && failed {
                            f.text(
                                "note",
                                v.record
                                    .diagnostics
                                    .get(key)
                                    .map_or("The session excerpt expired.", String::as_str),
                            );
                        }
                        if let Some(outcome) = v.failure(key) {
                            if let Some((path, _)) = &outcome.location {
                                match v.source.snapshot.files.iter().find(|file| &file.path == path) {
                                    None => f.text("note", "This location is outside the changed files. Only changes can be added to review."),
                                    Some(file) if !file.omitted.is_empty() => f.text("note", format!("Mentioned in failure · Excluded from review · {}", file.omitted)),
                                    Some(_) => f.text("note", "Mentioned in failure · Check the file selection before review."),
                                }
                            }
                            f.button(
                                &format!("verify-follow:{i}"),
                                if self.verification.drafts.contains_key(&i) {
                                    "Resume draft"
                                } else {
                                    "Draft follow-up"
                                },
                            );
                        }
                    }
                    if let Some(first) = retry {
                        f.text("note", "First failure");
                        outcome(f, &first.first.outcome)
                    }
                    if v.record.corrections.get(key) == Some(rev) {
                        f.text(
                            "note",
                            "Setup correction recorded. Run again for valid evidence.",
                        )
                    }
                    if let Some((_, row)) = v.record.originals.get(key).filter(|(r, _)| r == rev) {
                        f.text("note", "Original commit · Comparison only. See Recent runs for later attempts.");
                        outcome(f, &row.outcome)
                    }
                    if let Some(c) = v.inspection.comparison.get(key) {
                        f.text(
                            "note",
                            match c {
                                Comparison::Unavailable => "No comparison yet".to_string(),
                                Comparison::Matched => "Executed test identities match".into(),
                                Comparison::Reviewed => "Matches your review".into(),
                                Comparison::Missing(n) => format!("{n} original tests missing"),
                            },
                        );
                        missing(f, &v, key);
                    }
                    if recorded
                        && v.record.current[key].1.outcome.status == Status::Setup
                        && v.record.current[key].1.outcome.failed == 0
                    {
                        f.button(&format!("verify-correct:{i}"), "Record setup correction…");
                    }
                }
                if v.pending().is_empty()
                    && (open || v.conditional.contains(key) || stage == Stage::Publication)
                {
                    f.row(&[
                        (
                            &format!("verify-run:{i}"),
                            if recorded {
                                "Rerun full check…"
                            } else {
                                "Run check…"
                            },
                        ),
                        (&format!("verify-original:{i}"), "Run original…"),
                    ]);
                }
            }
            if v.pending().is_empty() && !remaining(&v, stage).is_empty() {
                if stage == Stage::Baseline {
                    f.button("verify-baseline", "Review remaining baseline…")
                } else {
                    f.button("verify-publication", "Review publication checks…")
                }
            }
        }
        f.row(&[
            ("verify-inspect", "Refresh evidence"),
            ("verify-again", "Check again"),
        ]);
        f.button("verify-setup", "Review setup on this revision");
    }
}
fn batch(f: &mut Frame, b: &queue::Batch) {
    let r = &b.request.revision;
    f.text(
        "byline",
        format!(
            "{:?} · {} · {} of {}",
            b.state,
            clip(if b.request.original { &r.base } else { &r.head }, 10),
            b.next,
            b.request.keys.len()
        ),
    );
    if matches!(b.state, queue::State::Paused | queue::State::LowSpace) {
        f.button(&format!("verify-resume:{}", b.id), "Review and resume…");
    }
    f.button(
        &format!("verify-stop:{}", b.id),
        if b.state == queue::State::Stale {
            "Discard stale request"
        } else {
            "Stop checks"
        },
    );
}
fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}
fn failure(v: &View, key: &str) -> bool {
    (v.current(key) || v.manual_result(key))
        && v.record.current[key].1.outcome.status != Status::Passed
}
pub(super) fn issue(i: &Issue) -> String {
    match i {
        Issue::Gap(s) => format!("Missing coverage · {s}"),
        Issue::Protection(s) => format!("Protected changes · {s}"),
        Issue::TestChange(s) => format!("Test coverage changed · {}", check_name(s)),
    }
}
pub(super) fn missing(f: &mut Frame, v: &View, key: &str) {
    if let Some(paths) = v.inspection.missing.get(key) {
        for path in paths {
            f.text("mono", path);
        }
    }
}
pub(super) fn outcome(f: &mut Frame, o: &Outcome) {
    f.text(
        if o.status == Status::Passed {
            "good"
        } else {
            "warn"
        },
        format!(
            "{:?} · {} ms{}",
            o.status,
            o.elapsed_ms,
            o.code.map_or_else(String::new, |n| format!(" · Exit {n}"))
        ),
    );
    if o.passed > 0 || o.failed > 0 || o.skipped > 0 {
        f.text(
            "note",
            format!(
                "{} passed · {} failed · {} skipped",
                o.passed, o.failed, o.skipped
            ),
        );
    }
    if let Some(code) = &o.diagnostic_code {
        f.text("mono", code)
    }
    if let Some((path, n)) = &o.location {
        f.text("mono", format!("{path}:{n}"))
    }
}
pub(super) fn history(
    f: &mut Frame,
    runs: &[crate::verification::state::Run],
    selected: Option<usize>,
) {
    f.text(
        "note",
        "Latest 10 runs. Viewing a past result never changes eligibility.",
    );
    for (i, run) in runs.iter().enumerate() {
        let rev = if run.original {
            &run.revision.base
        } else {
            &run.revision.head
        };
        let title = if run.original {
            "Original"
        } else if run.manual {
            "Manual"
        } else {
            "Baseline"
        };
        f.line();
        f.button(
            &format!("verify-history:{i}"),
            &format!("{} · {title} · {}", stamp(run.at), clip(rev, 9)),
        );
        if selected == Some(i) {
            f.text("mono", rev);
            for row in &run.results {
                f.text(
                    "byline",
                    format!(
                        "{} · Generation {}",
                        check_name(&row.proof.key),
                        row.proof.generation
                    ),
                );
                outcome(f, &row.outcome)
            }
        } else {
            let status = run
                .results
                .iter()
                .find(|r| r.outcome.status != Status::Passed)
                .or(run.results.first());
            if let Some(row) = status {
                f.text(
                    "note",
                    format!(
                        "{} · {:?} · {} ms",
                        count(run.results.len(), "check"),
                        row.outcome.status,
                        run.results
                            .iter()
                            .map(|r| r.outcome.elapsed_ms)
                            .sum::<u64>()
                    ),
                )
            }
        }
    }
}
