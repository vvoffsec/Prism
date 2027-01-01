use super::*;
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
fn perform(core: &Host, d: &mut Desk, op: &str) -> Frame {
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
