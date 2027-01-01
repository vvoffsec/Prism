use super::*;
mod verification_followup;
use crate::{
    integration::{capture::integration_capture::Fixture, merge::integration_merge::combine},
    verification::{
        discovery, queue, run,
        state::{Outcome, Protection, ResultRow, Run, Status, Target},
    },
};
static RUN: AtomicBool = AtomicBool::new(false);

fn finish(core: &Host, desk: &mut Desk) -> Frame {
    let deadline = Instant::now() + Duration::from_secs(300);
    while desk.verifying.is_some() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
        desk.receive_verification();
    }
    render(core, desk)
}
pub(super) fn perform(core: &Host, d: &mut Desk, op: &str) -> Frame {
    click(core, d, op);
    let f = finish(core, d);
    assert!(d.message.is_empty(), "{op} · {}", d.message);
    f
}
fn worker() -> Result<(Fixture, Desk)> {
    let f = Fixture::with_files(
        &[&["a.txt", "b.txt"], &["c.txt"]],
        &[
            ("package.json", "{}"),
            (
                "contract.test.js",
                "require('node:test')('contract',()=>{})",
            ),
        ],
    )?;
    f.write(0, "a.txt", "threshold 100.01\n");
    f.write(0, "b.txt", "helper replacement\n");
    git::run(&f.wt(0), &["commit", "-am", "changed"])?;
    let mut d = integration_view::desk(&f);
    d.open(&d.project.clone(), &f.workers[0]);
    f.core.change(|db| {
        db.jobs
            .iter_mut()
            .find(|j| j.id == d.thread)
            .unwrap()
            .session = Some("offline".into());
        Ok(())
    })?;
    Ok((f, d))
}

#[test]
fn offer_on_add_and_rescan_only_git_projects() {
    let (_dir, core, mut d) = fixture();
    d.open(&d.project.clone(), "");
    d.added_project = true;
    assert!(render(&core, &d).buttons.contains("verify-scan"));
    click(&core, &mut d, "panel:settings");
    assert!(render(&core, &d).buttons.contains("verify-scan"));
    core.db.lock().unwrap().projects[0].direct = true;
    assert!(!render(&core, &d).buttons.contains("verify-scan"));
    d.panel.clear();
    assert!(!render(&core, &d).buttons.contains("verify-scan"));
}

#[test]
fn coverage_distinguishes_a_folder_named_project_root() -> Result<()> {
    let f = Fixture::with_files(
        &[&["a.txt"], &["b.txt"]],
        &[("package.json", "{}"), ("project root/package.json", "{}")],
    )?;
    let mut d = integration_view::desk(&f);
    click(&f.core, &mut d, "panel:settings");
    let settings = perform(&f.core, &mut d, "verify-scan");
    assert!(settings
        .data
        .contains("project root (./) · No package-wide check"));
    assert!(settings
        .data
        .contains("project root · No package-wide check"));
    Ok(())
}

#[test]
fn settings_preview_separates_standing_trust_from_retirement_and_rechecks_save() -> Result<()> {
    let (f, mut d) = worker()?;
    let core = &f.core;
    let inv = discovery::scan(&f.repo, &f.base, &RUN)?;
    core.change(|db| {
        db.verification.entry(d.project.clone()).or_default().apply(
            &inv,
            &[".:Node"],
            [(
                "Contract".into(),
                Protection {
                    paths: ["a.txt".into()].into(),
                    checks: [".:Node".into()].into(),
                },
            )]
            .into(),
        )
    })?;
    click(core, &mut d, "panel:settings");
    let settings = perform(core, &mut d, "verify-scan");
    assert!(settings.data.contains("contract.test.js"));
    click(core, &mut d, "verify-group:0");
    let editor = render(core, &d);
    assert_eq!(editor.inputs["verify-keys"], ".:Node");
    handle(
        &mut d,
        &editor,
        core,
        &event(&editor, "verify-update", "verify-paths", "b.txt"),
    )?;
    let replacement = perform(core, &mut d, "verify-preview");
    assert!(replacement.data.contains("Confirm replacement"));
    assert!(!replacement.buttons.contains("verify-save"));
    click(core, &mut d, "verify-edit");
    click(core, &mut d, "verify-retire:0");
    let preview = perform(core, &mut d, "verify-preview");
    assert!(preview.data.contains("Windows permissions") && preview.data.contains("network"));
    assert!(preview.data.contains("node --test contract.test.js"));
    assert!(preview
        .data
        .contains("Node tests · Baseline · in project root"));
    assert!(!preview.data.contains(".:Node"));
    assert!(!preview.buttons.contains("verify-save"));
    let approved = perform(core, &mut d, "verify-consent:0");
    assert!(approved.buttons.contains("verify-save"));
    core.change(|db| {
        db.projects[0].completion_policy_revision += 1;
        Ok(())
    })?;
    click(core, &mut d, "verify-save");
    finish(core, &mut d);
    assert!(!d.message.is_empty());
    let db = core.db.lock().unwrap();
    assert!(db.verification[&d.project]
        .protections
        .contains_key("Contract"));
    assert!(db.batches.is_empty());
    Ok(())
}

#[test]
fn review_all_changed_group_paths_and_reject_a_stale_confirmation() -> Result<()> {
    let (f, mut d) = worker()?;
    let core = &f.core;
    let inv = discovery::scan(&f.repo, &f.base, &RUN)?;
    core.change(|db| {
        db.verification.entry(d.project.clone()).or_default().apply(
            &inv,
            &[".:Node"],
            [(
                "Contract".into(),
                Protection {
                    paths: ["a.txt".into(), "b.txt".into()].into(),
                    checks: [".:Node".into()].into(),
                },
            )]
            .into(),
        )
    })?;
    perform(core, &mut d, "verify-inspect");
    let first = perform(core, &mut d, "verify-review:0");
    assert!(first.data.contains("100.01"));
    assert!(first.data.contains("Protected check · Node tests"));
    assert!(!first.buttons.contains("verify-confirm"));
    let last = perform(core, &mut d, "verify-next");
    assert!(last.data.contains("helper replacement"));
    assert!(last.buttons.contains("verify-confirm"));
    core.change(|db| {
        db.verification
            .get_mut(&d.project)
            .unwrap()
            .records
            .entry(d.thread.clone())
            .or_default()
            .serial += 1;
        Ok(())
    })?;
    assert!(!render(core, &d).buttons.contains("verify-confirm"));
    assert!(handle(&mut d, &last, core, &event(&last, "verify-confirm", "", "")).is_err());
    assert!(
        core.db.lock().unwrap().verification[&d.project].records[&d.thread]
            .decisions
            .is_empty()
    );
    Ok(())
}

#[test]
fn acknowledge_one_revision_gap_and_undo() -> Result<()> {
    let (f, mut d) = worker()?;
    let core = &f.core;
    core.change(|db| {
        db.verification.entry(d.project.clone()).or_default();
        Ok(())
    })?;
    perform(core, &mut d, "verify-inspect");
    let gap = perform(core, &mut d, "verify-review:0");
    assert!(gap.data.contains("coverage"));
    perform(core, &mut d, "verify-next");
    let acknowledged = perform(core, &mut d, "verify-confirm");
    assert!(acknowledged.buttons.contains("verify-undo:0"));
    let again = perform(core, &mut d, "verify-undo:0");
    assert!(again.buttons.contains("verify-review:0"));
    Ok(())
}

#[test]
fn retry_warning_only_combines_matching_failed_status() -> Result<()> {
    use crate::verification::state::Reason;
    let (f, mut d) = worker()?;
    f.core.change(|db| {
        db.verification.entry(d.project.clone()).or_default();
        Ok(())
    })?;
    perform(&f.core, &mut d, "verify-inspect");
    let v = Arc::get_mut(d.verification.shown.as_mut().unwrap()).unwrap();
    v.reasons = vec![
        Reason::Unsuccessful(".:Node".into(), Status::Failed),
        Reason::Failed(".:Node".into()),
        Reason::Unsuccessful("web:Node".into(), Status::Failed),
        Reason::Unsuccessful(".:Node".into(), Status::Setup),
    ];
    let frame = render(&f.core, &d);
    assert!(frame.data.contains("Blocked") && !frame.buttons.contains("verify-accept"));
    assert_eq!(frame.data.matches("Run the entire check again").count(), 2);
    assert!(frame.data.contains("Node tests failed. Retry"));
    assert!(frame.data.contains("web:Node · Failed"));
    assert!(frame.data.contains("Node tests · Setup"));
    Ok(())
}

#[test]
fn failures_retry_history_storage_resume_and_stop_do_not_send_or_reset_drafts() -> Result<()> {
    let (f, mut d) = worker()?;
    let core = &f.core;
    let inv = discovery::scan(&f.repo, &f.base, &RUN)?;
    core.change(|db| {
        db.verification.entry(d.project.clone()).or_default().apply(
            &inv,
            &[".:Node"],
            Default::default(),
        )
    })?;
    let s = queue::Source::inspect(core, Target::Worker, &d.thread, &RUN)?;
    let key = ".:Node";
    let runtime = run::runtime(&inv.checks[0], &s.repo, &s.revision.head, &RUN)?;
    let record = |status| {
        core.change(|db| {
            let p = db.verification.get_mut(&s.revision.project).unwrap();
            let proof = p.checks[key].proof(&runtime);
            let rec = p.records.entry(s.revision.target.clone()).or_default();
            rec.receipts.insert("verify-held".into());
            rec.record(Run {
                revision: s.revision.clone(),
                original: false,
                manual: true,
                at: now(),
                results: vec![ResultRow {
                    proof,
                    outcome: Outcome {
                        status,
                        passed: u32::from(status == Status::Passed),
                        code: Some(if status == Status::Failed { 101 } else { 0 }),
                        location: Some(("contract.test.js".into(), 7)),
                        ..Default::default()
                    },
                }],
            });
            Ok(())
        })
    };
    record(Status::Failed)?;
    let before = core.db.lock().unwrap().job(&d.thread)?.event;
    let failed = perform(core, &mut d, "verify-inspect");
    assert!(failed.data.contains("Exit 101") && failed.data.contains("contract.test.js:7"));
    assert!(failed.data.contains("expired"));
    assert!(failed.data.contains("2 paths · Original"));
    assert!(!failed.data.contains(".:Node"));
    let field = format!("reply-{}", d.thread);
    assert!(failed.inputs.contains_key(&field));
    handle(
        &mut d,
        &failed,
        core,
        &event(&failed, "verify-run:0", &field, "Unsent draft"),
    )?;
    let preview = render(core, &d);
    assert!(preview.data.contains("node --test contract.test.js"));
    let page = preview.data.split('\0').nth(3).unwrap();
    record(Status::Passed)?;
    let expired = render(core, &d);
    assert_eq!(expired.data.split('\0').nth(3).unwrap(), page);
    assert!(!expired.buttons.contains("verify-run-now"));
    click(core, &mut d, "panel:");
    let retry = perform(core, &mut d, "verify-inspect");
    assert!(retry.data.contains("Passed on retry"));
    assert_eq!(retry.inputs[&field], "Unsent draft");
    click(core, &mut d, "verify-recent");
    let history = perform(core, &mut d, "verify-history:1");
    assert!(history.data.contains("Exit 101"));
    assert!(history.data.contains("1 check · Passed"));
    assert!(history.data.contains("Node tests · Generation"));
    assert!(!history.buttons.contains("verify-accept"));
    click(core, &mut d, "panel:");
    let storage = perform(core, &mut d, "panel:settings");
    assert!(storage.data.contains("verify-held"));
    click(core, &mut d, "panel:");
    core.db.lock().unwrap().installing = Some("Prism".into());
    let batch = queue::enqueue(
        core,
        s.request(vec![key.into()], true, false),
        Default::default(),
    )?;
    core.change(|db| {
        db.batches[0].state = queue::State::LowSpace;
        Ok(())
    })?;
    let paused = perform(core, &mut d, &format!("verify-resume:{batch}"));
    assert!(paused.buttons.contains("verify-low-space"));
    click(core, &mut d, "verify-low-space");
    perform(core, &mut d, "verify-run-now");
    assert_eq!(
        core.db.lock().unwrap().batches[0].state,
        queue::State::Queued
    );
    perform(core, &mut d, &format!("verify-stop:{batch}"));
    let db = core.db.lock().unwrap();
    assert!(db.batches.is_empty());
    assert_eq!(db.job(&d.thread)?.event, before);
    drop(db);
    core.change(|db| {
        db.update(&d.thread, "Accepted", "accepted")?
            .accepted_revision = Some(s.revision.head.clone());
        Ok(())
    })?;
    let accepted = render(core, &d);
    assert!(accepted.buttons.contains("verify-recent"));
    let history = perform(core, &mut d, "verify-recent");
    assert!(history.buttons.contains("verify-history:0"));
    assert!(
        !history.buttons.contains("verify-again") && !history.buttons.contains("verify-accept")
    );
    Ok(())
}

#[test]
fn closure_original_preview_and_comparison_bind_edited_node_test() -> Result<()> {
    const PATH: &str = "tests/live/report.test.mjs";
    let f=Fixture::with_files(&[&[PATH],&["b.txt"]], &[("package.json","{}"),(PATH,"import test from 'node:test';\ntest('retained',()=>{});\ntest('private original title',()=>{});\n")])?;
    let core = &f.core;
    f.write(
        0,
        PATH,
        "import test from 'node:test';\ntest('retained',()=>{});\n",
    );
    git::run(&f.wt(0), &["commit", "-am", "edit"])?;
    let mut d = integration_view::desk(&f);
    d.open(&d.project.clone(), &f.workers[0]);
    let original = discovery::scan(&f.repo, &f.base, &RUN)?;
    let current = discovery::scan(&f.wt(0), "HEAD", &RUN)?;
    let key = ".:Node";
    core.change(|db| {
        db.verification.entry(d.project.clone()).or_default().apply(
            &current,
            &[key],
            Default::default(),
        )
    })?;
    let inspect =
        || crate::verification::targets::inspect(core, Target::Worker, &f.workers[0], &RUN);
    let settle = || {
        let deadline = Instant::now() + Duration::from_secs(120);
        while !core.db.lock().unwrap().batches.is_empty() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(50));
        }
    };
    crate::verification::targets::check_again(core, Target::Worker, &f.workers[0], &RUN)?;
    settle();
    let frame = perform(core, &mut d, "verify-inspect");
    assert!(frame.buttons.contains("verify-review:0"));
    assert!(frame.data.contains("1 path · Original"));
    click(core, &mut d, "expand:check-0");
    let preview = perform(core, &mut d, "verify-original:0");
    assert!(preview.data.contains(&original.checks[0].setup));
    assert!(preview.data.contains(PATH) && preview.data.contains(&current.checks[0].setup));
    perform(core, &mut d, "verify-run-now");
    settle();
    let v = inspect()?;
    assert_eq!(v.record.current[key].1.outcome.passed, 1);
    assert_eq!(v.record.originals[key].1.outcome.passed, 2);
    assert_ne!(
        v.record.current[key].1.proof.definition,
        v.record.originals[key].1.proof.definition
    );
    assert_eq!(v.checks[key].check, current.checks[0]);
    assert_eq!(v.inspection.required.len(), 1);
    assert_eq!(
        v.inspection.comparison[key],
        crate::verification::audit::Comparison::Missing(1)
    );
    perform(core, &mut d, "verify-inspect");
    let review = perform(core, &mut d, "verify-review:0");
    assert!(review.data.contains("tests/live/report.test.mjs:3"));
    assert!(review.data.contains("Test coverage changed · Node tests"));
    perform(core, &mut d, "verify-confirm");
    assert_eq!(
        inspect()?.inspection.comparison[key],
        crate::verification::audit::Comparison::Reviewed
    );
    assert!(
        !serde_json::to_string(&core.db.lock().unwrap().verification)
            .unwrap()
            .contains("private original title")
    );
    Ok(())
}

#[test]
fn combined_publication_preview_keeps_github_separate() -> Result<()> {
    let f = Fixture::with_files(
        &[&["a.txt"], &["b.txt"]],
        &[
            ("desktop/package.blood", "Package {}"),
            ("desktop/build.ps1", ""),
            ("package.json", "{}"),
            (
                "contract.test.js",
                "require('node:test')('contract',()=>{})",
            ),
        ],
    )?;
    f.write(0, "a.txt", "first\n");
    f.write(1, "b.txt", "second\n");
    let _candidate = combine(&f, &f.capture(&f.preview()?)?)?;
    let mut d = integration_view::desk(&f);
    let core = &f.core;
    let inv = discovery::scan(&f.repo, &f.base, &RUN)?;
    core.change(|db| {
        db.verification.entry(d.project.clone()).or_default().apply(
            &inv,
            &[".:Node", "desktop:NativeBuild"],
            Default::default(),
        )
    })?;
    click(core, &mut d, "combine-open");

    integration_view::wait(core, &mut d);
    let frame = perform(core, &mut d, "verify-inspect");
    assert!(!frame.buttons.contains("combine-tests"));
    let preview = perform(core, &mut d, "verify-run:1");
    assert!(preview.data.contains("desktop/build.ps1 -UIOnly -Offline"));
    assert!(!preview
        .buttons
        .iter()
        .any(|b| b.starts_with("combine-") || b == "reply"));
    assert!(core.db.lock().unwrap().batches.is_empty());
    Ok(())
}

#[test]
fn drawer_keeps_the_feed_scroll_and_focus_route_on_a_narrow_layout() {
    let (_dir, core, mut d) = fixture();
    let before = render(&core, &d);
    let feed = before.data.split('\0').nth(3).unwrap();
    d.panel = "verification".into();
    let dialog = render(&core, &d);
    assert_eq!(dialog.data.split('\0').nth(3), Some(feed));
    assert!(dialog.data.contains("dialog\0modal\0verify-"));
    for row in dialog
        .data
        .split_terminator('\0')
        .collect::<Vec<_>>()
        .chunks_exact(4)
    {
        if row[0] == "dialog" && row[1] == "buttons" {
            assert!(row[3].chars().count() < 48, "{}", row[3]);
        }
    }
    assert!(dialog.buttons.contains("panel:"));
    click(&core, &mut d, "panel:");
    assert_eq!(render(&core, &d).data.split('\0').nth(3), Some(feed));
}

#[test]
fn fixes_setup_deltas_survive_a_restart_and_name_deleted_paths() -> Result<()> {
    let f = Fixture::with_files(
        &[&["a.txt"], &["b.txt"]],
        &[
            ("package.json", "{}"),
            ("a.test.js", "require('node:test')('original',()=>{})"),
            (".nvmrc", "22"),
            ("b.test.js", "require('node:test')('same',()=>{})"),
        ],
    )?;
    let core = &f.core;
    let mut d = integration_view::desk(&f);
    let inv = discovery::scan(&f.repo, &f.base, &RUN)?;
    core.change(|db| {
        let p = db.verification.entry(d.project.clone()).or_default();
        p.apply(&inv, &[".:Node"], Default::default())?;
        *p = serde_json::from_slice(&serde_json::to_vec(p).map_err(err)?).map_err(err)?;
        Ok(())
    })?;
    fs::write(
        f.repo.join("a.test.js"),
        "require('node:test')('modified',()=>{})",
    )
    .map_err(err)?;
    fs::write(f.repo.join("package-lock.json"), "{}").map_err(err)?;
    fs::remove_file(f.repo.join(".nvmrc")).map_err(err)?;
    git::run(
        &f.repo,
        &["add", "a.test.js", "package-lock.json", ".nvmrc"],
    )?;
    git::run(&f.repo, &["commit", "-m", "setup"])?;
    click(core, &mut d, "panel:settings");
    perform(core, &mut d, "verify-scan");
    let preview = perform(core, &mut d, "verify-preview");
    assert!(preview.data.contains("Changed · a.test.js"));
    assert!(preview.data.contains("Added · package-lock.json"));
    assert!(preview.data.contains("Removed · .nvmrc"));
    assert!(!preview.data.contains("Changed · b.test.js"));
    Ok(())
}

#[test]
fn fixes_manual_blood_results_visible_without_requiring_the_tool() -> Result<()> {
    let f = Fixture::with_files(
        &[&["a.txt"], &["b.txt"]],
        &[("desktop/package.blood", "Package {}")],
    )?;
    let mut d = integration_view::desk(&f);
    d.open(&d.project.clone(), &f.workers[0]);
    let core = &f.core;
    f.write(0, "a.txt", "host change\n");
    git::run(&f.wt(0), &["commit", "-am", "change"])?;
    let inv = discovery::scan(&f.repo, &f.base, &RUN)?;
    let key = "desktop:Blood";
    core.change(|db| {
        db.verification.entry(d.project.clone()).or_default().apply(
            &inv,
            &[key],
            Default::default(),
        )
    })?;
    let source = queue::Source::inspect(core, Target::Worker, &d.thread, &RUN)?;
    for status in [Status::Failed, Status::Passed] {
        core.change(|db| {
            let p = db.verification.get_mut(&d.project).unwrap();
            let proof = p.checks[key].proof("earlier blood runtime");
            let rec = p.records.entry(d.thread.clone()).or_default();
            rec.record(Run {
                revision: source.revision.clone(),
                original: false,
                manual: true,
                at: now(),
                results: vec![ResultRow {
                    proof,
                    outcome: Outcome {
                        status,
                        elapsed_ms: 234,
                        code: Some(if status == Status::Failed { 17 } else { 0 }),
                        ..Default::default()
                    },
                }],
            });
            rec.diagnostics
                .insert(key.into(), "stale session message".into());
            Ok(())
        })?;
        let frame = perform(core, &mut d, "verify-inspect");
        let v = d.verification.shown.as_ref().unwrap();
        assert!(!v.unavailable.contains_key(key));
        assert!(!frame.data.contains("stale session message"));
        if status == Status::Failed {
            assert!(frame.data.contains("Manual · Failed") && frame.data.contains("Exit 17"));
        } else {
            assert!(frame.data.contains("Manual · Passed on retry"));
            assert!(v.reasons.is_empty());
        }
    }
    Ok(())
}

#[test]
fn fixes_verified_acceptance_quarantines_eligible_sealed_scratch() -> Result<()> {
    let f = Fixture::pair()?;
    let core = &f.core;
    let mut d = integration_view::desk(&f);
    d.open(&d.project.clone(), &f.workers[0]);
    git::run(&f.wt(0), &["commit", "-am", "accepted"])?;
    let obs = crate::artifacts::Observation::start(&core.dir, &f.wt(0));
    let scratch = obs.report.scratch.clone().unwrap();
    fs::write(scratch.join("test.tmp"), "scratch").map_err(err)?;
    let report = obs.finish(true);
    assert!(!report.cleanup.seal.is_empty());
    let snapshot = crate::review::diff::checked(&f.wt(0), &f.base)?;
    core.change(|db| {
        db.projects[0].auto_quarantine = true;
        db.verification.entry(d.project.clone()).or_default();
        let j = db.jobs.iter_mut().find(|j| j.id == d.thread).unwrap();
        j.route.model = "gpt-6-luna".into();
        j.route.local = false;
        j.observations.push(report);
        db.jobs.push(Job {
            id: id(),
            project: d.project.clone(),
            parent: d.thread.clone(),
            state: "Answered".into(),
            route: Route {
                model: crate::quota::CLAUDE.into(),
                ..Default::default()
            },
            base: f.base.clone(),
            approved: true,
            review: Some(crate::review::Record {
                snapshot: snapshot.id,
                files: vec!["a.txt".into()],
                author_publisher: "OpenAI".into(),
                reviewer_publisher: "Anthropic".into(),
                disposition: "Approved".into(),
                decided: Some(now()),
                ..Default::default()
            }),
            ..Default::default()
        });
        Ok(())
    })?;
    perform(core, &mut d, "verify-inspect");
    perform(core, &mut d, "verify-accept");
    let db = core.db.lock().unwrap();
    let j = db.job(&d.thread)?;
    assert_eq!(j.state, "Accepted");
    let r = j.observations.last().unwrap();
    crate::artifacts::cleanup::eligible(&db, j, r)?;
    assert_eq!(
        r.cleanup.location,
        crate::artifacts::cleanup::Location::Quarantined,
        "{}",
        r.cleanup.problem
    );
    assert!(!scratch.exists());
    Ok(())
}

#[test]
fn fixes_returns_during_an_inspection_coalesce_one_more_probe() {
    let (started, rx) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let returns = super::super::verification::Returns::new(move |_| {
        started.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
    });
    returns.dispatch();
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    for _ in 0..4 {
        returns.dispatch()
    }
    release.send(()).unwrap();
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    release.send(()).unwrap();
    drop(returns);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}
