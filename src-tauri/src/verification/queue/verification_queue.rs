use super::*;
use crate::{
    git,
    integration::{capture::integration_capture::Fixture, merge::integration_merge::combine},
    state::{Job, Project},
    verification::state::verification_state::fixture,
};
use std::{
    fs,
    io::Read,
    process::{Command, Stdio},
};

fn db() -> Db {
    let mut db = Db {
        version: 2,
        ..Default::default()
    };
    for id in ["p", "q", "r"] {
        db.projects.push(Project {
            id: id.into(),
            limit: 4,
            ..Default::default()
        });
        db.jobs.push(Job {
            id: id.into(),
            project: id.into(),
            state: "Review".into(),
            base: "b".into(),
            ..Default::default()
        });
        let (mut profile, _, inv, _) = fixture();
        profile
            .apply(&inv, &["a", "b"], Default::default())
            .unwrap();
        db.verification.insert(id.into(), profile);
    }
    db
}
fn request(db: &Db, id: &str, manual: bool) -> Request {
    let mut revision = fixture().1;
    revision.project = id.into();
    revision.target = id.into();
    revision.contributors.insert(id.into());
    Request {
        revision,
        stamp: Stamp::read(db, Target::Worker, id).unwrap(),
        keys: vec!["a".into(), "b".into()],
        manual,
        original: false,
        comparisons: Default::default(),
    }
}
fn add(db: &mut Db, id: &str, manual: bool) -> String {
    insert(db, request(db, id, manual), Permissions::default()).unwrap()
}
#[test]
fn explicit_then_alternate_and_skip_busy_projects() -> Result<()> {
    let mut d = db();
    d.jobs.push(Job {
        id: "agent".into(),
        project: "p".into(),
        state: "Queued".into(),
        ..Default::default()
    });
    let a = add(&mut d, "p", false);
    assert_eq!(a, add(&mut d, "p", false));
    let b = add(&mut d, "q", true);
    let c = add(&mut d, "r", false);
    assert_eq!(choose(&d, true), Some(b.clone()));
    claim(&mut d, &b)?;
    assert!(claim(&mut d, &b).is_err());
    assert_eq!(choose(&d, true), Some(a.clone()));
    claim(&mut d, &a)?;
    assert_eq!(d.next().as_deref(), Some("agent"));
    assert_eq!(choose(&d, false), None);
    assert!(d.check_verification_slot(&d.projects[0]).is_err());
    d.batches.retain(|batch| batch.id != b);
    d.verifying.remove("q");
    assert!(d.check_verification_slot(&d.projects[0]).is_err());
    assert_eq!(choose(&d, true), None);
    d.agent_turn = false;
    assert_eq!(choose(&d, true), Some(c));
    d.projects[0].limit = 1;
    assert!(d.next().is_none());
    Ok(())
}
#[test]
fn overlaps_are_not_relaunched_or_upgraded_to_manual_retries() -> Result<()> {
    let mut d = db();
    let mut a = request(&d, "p", false);
    a.keys.pop();
    let id = insert(&mut d, a, Permissions::default())?;
    claim(&mut d, &id)?;
    let mut b = request(&d, "p", true);
    b.keys.reverse();
    let other = insert(&mut d, b.clone(), Permissions::default())?;
    assert_eq!(d.batches[1].request.keys, ["b"]);
    assert!(!d.batches[0].request.manual);
    b.keys.reverse();
    insert(&mut d, b, Permissions::default())?;
    assert_eq!(d.batches.len(), 2);
    assert_ne!(id, other);
    Ok(())
}
#[test]
fn completed_failure_can_retry_while_remaining_work_is_paused() -> Result<()> {
    let mut d = db();
    let id = add(&mut d, "p", false);
    claim(&mut d, &id)?;
    let row = ResultRow {
        proof: d.verification["p"].checks["a"].proof("node"),
        outcome: Outcome {
            status: Status::Failed,
            failed: 1,
            ..Default::default()
        },
    };
    record(&mut d, &id, row)?;
    d.batches[0].pause(State::LowSpace);
    d.verifying.remove("p");
    let retry = add(&mut d, "p", true);
    assert_ne!(retry, id);
    assert_eq!(d.batches[1].request.keys, ["a"]);
    assert_eq!(choose(&d, false), Some(retry));
    Ok(())
}

#[test]
fn legacy_testing_and_agents_share_limits() -> Result<()> {
    let mut d = db();
    let a = add(&mut d, "p", false);
    claim(&mut d, &a)?;
    add(&mut d, "q", true);
    for state in ["Testing", "Running", "Running", "Queued"] {
        d.jobs.push(Job {
            id: "other".into(),
            project: "r".into(),
            state: state.into(),
            ..Default::default()
        });
    }
    assert_eq!(choose(&d, false), None);
    assert!(d.next().is_none());
    assert!(d.check_slot(&d.projects[1]).is_err());
    d.jobs.remove(4);
    assert_eq!(choose(&d, false), None);
    d.jobs.remove(3);
    assert!(choose(&d, false).is_some());
    Ok(())
}
#[test]
fn low_space_needs_explicit_one_time_approval_and_restart_pauses() -> Result<()> {
    let dir = tempfile::tempdir().map_err(err)?;
    let mut d = db();
    let id = add(&mut d, "p", true);
    assert!(!d.batches[0].space(Some(12)));
    d.batches[0].permissions.low_space = true;
    assert!(d.batches[0].space(Some(12)));
    assert!(!d.batches[0].space(None));
    d.save(dir.path())?;
    let mut d = Db::open(dir.path())?;
    assert_eq!(d.batches[0].state, State::Paused);
    assert!(!d.batches[0].space(Some(12)));
    assert!(choose(&d, false).is_none());
    requeue(&mut d, &id, Permissions::default())?;
    d.verification.get_mut("p").unwrap().policy += 1;
    assert!(claim(&mut d, &id).is_err());
    Ok(())
}
#[test]
fn closure_recover_original_attempt_keeps_complete_identity() -> Result<()> {
    let dir = tempfile::tempdir().map_err(err)?;
    let home = dunce::canonicalize(dir.path()).map_err(err)?;
    let mut d = db();
    let mut r = request(&d, "p", true);
    r.original = true;
    let rev = r.revision.clone();
    let id = insert(&mut d, r, Permissions::default())?;
    claim(&mut d, &id)?;
    let proof = d.verification["p"].checks["a"].proof("node");
    d.verification
        .get_mut("p")
        .unwrap()
        .records
        .entry("p".into())
        .or_default()
        .record(Run {
            revision: rev,
            original: true,
            manual: true,
            at: 1,
            results: vec![ResultRow {
                proof: proof.clone(),
                outcome: Outcome {
                    status: Status::Passed,
                    passed: 1,
                    identities: vec![123],
                    ..Default::default()
                },
            }],
        });
    begin(&mut d, &id, Receipt::reserve(&home)?, proof)?;
    d.save(&home)?;
    let restored = Db::open(&home)?;
    let rec = &restored.verification["p"].records["p"];
    assert_eq!(
        rec.history[0].results[0].outcome.status,
        Status::Interrupted
    );
    assert_eq!(rec.originals["a"].1.outcome.identities, [123]);
    Ok(())
}
#[test]
fn restart_retains_partial_batch_and_child_owned_files() -> Result<()> {
    let dir = tempfile::tempdir().map_err(err)?;
    let home = dunce::canonicalize(dir.path()).map_err(err)?;
    let mut d = db();
    let id = add(&mut d, "p", true);
    claim(&mut d, &id)?;
    let row = ResultRow {
        proof: d.verification["p"].checks["a"].proof("node"),
        outcome: Outcome {
            status: Status::Passed,
            passed: 1,
            ..Default::default()
        },
    };
    record(&mut d, &id, row)?;
    let receipt = Receipt::reserve(&home)?;
    let path = receipt.path(&home).join("lock");
    let proof = d.verification["p"].checks["b"].proof("");
    begin(&mut d, &id, receipt.clone(), proof)?;
    d.save(&home)?;
    let mut child=Command::new(git::binary("node")?).arg("-e").arg("const f=require('fs');const fd=f.openSync(process.argv[1],'w');f.writeSync(fd,'owned');process.stdout.write('1');process.stdin.resume()").arg(&path).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(err)?;
    child
        .stdout
        .take()
        .unwrap()
        .read_exact(&mut [0])
        .map_err(err)?;
    let mut d = Db::open(&home)?;
    let rec = &d.verification["p"].records["p"];
    assert_eq!(rec.history.len(), 1);
    assert_eq!(rec.current["a"].1.outcome.status, Status::Passed);
    assert_eq!(rec.current["b"].1.outcome.status, Status::Interrupted);
    assert!(rec.receipts.contains(&receipt.id()));
    assert!(choose(&d, false).is_none());
    requeue(&mut d, &id, Permissions::default())?;
    assert_eq!(d.batches[0].next, 1);
    assert!(d.batches[0].attempt.is_none());
    assert_ne!(Receipt::reserve(&home)?.id(), receipt.id());
    assert_eq!(fs::read(&path).unwrap(), b"owned");
    drop(child.stdin.take());
    child.wait().map_err(err)?;
    Ok(())
}
fn fixture_project() -> Result<Fixture> {
    fixture_script("require('node:test')('ok',()=>{})")
}
fn fixture_script(script: &str) -> Result<Fixture> {
    let f = Fixture::with_files(
        &[&["a.txt"], &["b.txt"]],
        &[("package.json", "{}"), ("a.test.js", script)],
    )?;
    f.write(0, "a.txt", "change\n");
    f.write(1, "b.txt", "other\n");
    let inventory = super::super::discovery::scan(&f.repo, &f.base, &AtomicBool::new(false))?;
    let key = &inventory
        .checks
        .iter()
        .find(|c| c.kind == super::super::Kind::Node)
        .unwrap()
        .key;
    f.core.change(|db| {
        db.verification
            .entry(db.projects[0].id.clone())
            .or_default()
            .apply(&inventory, &[key], Default::default())
    })?;
    Ok(f)
}
fn queued_worker(f: &Fixture) -> Result<(String, Revision)> {
    git::run(&f.wt(0), &["commit", "-am", "fixture"])?;
    let s = Source::inspect(
        &f.core,
        Target::Worker,
        &f.workers[0],
        &AtomicBool::new(false),
    )?;
    let id = f.core.change(|db| {
        let keys = db.verification[&s.revision.project]
            .checks
            .keys()
            .cloned()
            .collect();
        insert(db, s.request(keys, true, false), Permissions::default())
    })?;
    Ok((id, s.revision))
}
#[test]
fn second_space_reading_pauses_without_advancing() -> Result<()> {
    let f = fixture_project()?;
    let (id, rev) = queued_worker(&f)?;
    for second in [Some(10), None] {
        f.core.change(|db| claim(db, &id))?;
        let first = std::cell::Cell::new(true);
        execute_with_space(&f.core, &id, &AtomicBool::new(false), &|| {
            if first.replace(false) {
                Some(3 << 30)
            } else {
                second
            }
        })?;
        let saved = Db::open(&f.core.dir)?;
        let b = &saved.batches[0];
        assert_eq!(b.state, State::LowSpace);
        assert_eq!(b.next, 0);
        assert!(b.attempt.is_none());
        assert!(saved.verification[&rev.project].records[&rev.target]
            .history
            .is_empty());
        f.core.change(|db| {
            assert!(db.verifying.is_empty());
            requeue(
                db,
                &id,
                Permissions {
                    low_space: true,
                    ..Default::default()
                },
            )
        })?;
    }
    Ok(())
}
#[test]
fn failed_completion_save_keeps_failure_through_recovery() -> Result<()> {
    // The disposable fixture denies state replacement only after the actual
    // runner starts. A second launch would append another line.
    let f = fixture_script(
        r#"
        require('node:test')('fails',()=>{
            const fs=require('fs')
            fs.appendFileSync('../../launches','1')
            fs.renameSync('../../state.json','../../old')
            fs.mkdirSync('../../state.json')
            throw Error('fixture')
        })
    "#,
    )?;
    let (id, rev) = queued_worker(&f)?;
    f.core.pump()?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while f.core.active.lock().unwrap().contains_key(&id) {
        assert!(std::time::Instant::now() < until);
        thread::sleep(std::time::Duration::from_millis(20));
    }
    let path = f.core.dir.join("state.json");
    assert!(path.is_dir());
    fs::remove_dir(&path).map_err(err)?;
    f.core.change(|db| {
        let p = db.verification.get_mut(&rev.project).unwrap();
        assert_eq!(p.records[&rev.target].failures.len(), 1);
        p.apply(&Default::default(), &[], Default::default())
    })?;
    let saved = Db::open(&f.core.dir)?;
    let rec = &saved.verification[&rev.project].records[&rev.target];
    assert_eq!(rec.history.len(), 1);
    assert_eq!(rec.failures[0].first.outcome.status, Status::Failed);
    assert!(rec.failures[0].retry.is_none());
    assert!(saved.batches.is_empty() && saved.verifying.is_empty());
    assert_eq!(fs::read(f.core.dir.join("launches")).map_err(err)?, b"1");
    Ok(())
}
fn dispatch(f: &Fixture, source: &Source, original: bool) -> Result<()> {
    let keys = f.core.db.lock().unwrap().verification[&source.revision.project]
        .checks
        .keys()
        .cloned()
        .collect();
    let request = source.request(keys, true, original);
    let id = f
        .core
        .change(|d| insert(d, request, Permissions::default()))?;
    f.core.change(|d| claim(d, &id))?;
    execute(&f.core, &id, &AtomicBool::new(false))?;
    let db = f.core.db.lock().unwrap();
    let rec = &db.verification[&source.revision.project].records[&source.revision.target];
    assert_eq!(
        rec.history.front().unwrap().results[0].outcome.status,
        Status::Passed
    );
    assert_eq!(rec.history.front().unwrap().original, original);
    assert!(rec.receipts.is_empty());
    Ok(())
}
#[test]
fn worker_and_original_preserve_events_and_reject_hidden_edits() -> Result<()> {
    let f = fixture_project()?;
    git::run(&f.wt(0), &["commit", "-am", "fixture"])?;
    let inspect = || {
        Source::inspect(
            &f.core,
            Target::Worker,
            &f.workers[0],
            &AtomicBool::new(false),
        )
    };
    let source = inspect()?;
    dispatch(&f, &source, false)?;
    dispatch(&f, &source, true)?;
    assert!(source.validate(&f.core.db.lock().unwrap()).is_ok());
    git::run(&f.wt(0), &["update-index", "--assume-unchanged", "a.txt"])?;
    f.write(0, "a.txt", "hidden\n");
    assert!(inspect().is_err());
    Ok(())
}
#[test]
fn combined_run_preserves_uncommitted_contributors() -> Result<()> {
    let f = fixture_project()?;
    // Exercise queue execution in isolation from completion dispatch.
    let profiles = f.core.change(|d| Ok(std::mem::take(&mut d.verification)))?;
    let c = combine(&f, &f.capture(&f.preview()?)?)?;
    f.core.change(|d| {
        d.verification = profiles;
        Ok(())
    })?;
    assert!(f.core.db.lock().unwrap().batches.is_empty());
    let inspect = || Source::inspect(&f.core, Target::Candidate, &c.id, &AtomicBool::new(false));
    dispatch(&f, &inspect()?, false)?;
    c.validate_sources(&f.core.db.lock().unwrap())?;
    f.write(1, "b.txt", "later\n");
    assert!(inspect().is_err());
    Ok(())
}
#[test]
fn stop_and_failed_reservation_do_not_leak_slots() -> Result<()> {
    let f = fixture_project()?;
    git::run(&f.wt(0), &["commit", "-am", "fixture"])?;
    let s = Source::inspect(
        &f.core,
        Target::Worker,
        &f.workers[0],
        &AtomicBool::new(false),
    )?;
    let keys: Vec<_> = f.core.db.lock().unwrap().verification[&s.revision.project]
        .checks
        .keys()
        .cloned()
        .collect();
    let id = f.core.change(|d| {
        insert(
            d,
            s.request(keys.clone(), true, false),
            Permissions::default(),
        )
    })?;
    let path = f.core.dir.join("state.json");
    fs::rename(&path, f.core.dir.join("backup")).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(f.core.pump().is_err());
    assert!(f.core.active.lock().unwrap().is_empty());
    assert_eq!(f.core.db.lock().unwrap().batches[0].state, State::Queued);
    fs::remove_dir(&path).unwrap();
    cancel(&f.core, &id)?;
    assert!(f.core.db.lock().unwrap().batches.is_empty());
    let active = enqueue(
        &f.core,
        s.request(keys, true, false),
        Permissions::default(),
    )?;
    assert!(f.core.active.lock().unwrap().contains_key(&active));
    cancel(&f.core, &active)?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !f.core.active.lock().unwrap().is_empty() {
        assert!(std::time::Instant::now() < until);
        thread::sleep(std::time::Duration::from_millis(20));
    }
    let db = f.core.db.lock().unwrap();
    assert!(db.batches.is_empty() && db.verifying.is_empty());
    Ok(())
}

#[test]
fn stale_launch_or_duplicate_does_not_reassign_controls() -> Result<()> {
    let dir = tempfile::tempdir().map_err(err)?;
    let mut db = db();
    let id = add(&mut db, "p", false);
    db.verification.get_mut("p").unwrap().policy += 1;
    let core = std::sync::Arc::new(crate::core::Core {
        db: db.into(),
        dir: dir.path().into(),
        app: Default::default(),
        active: Default::default(),
        git: Default::default(),
        queue: Default::default(),
        checking: Default::default(),
    });
    core.pump()?;
    assert_eq!(core.db.lock().unwrap().batches[0].state, State::Stale);
    assert!(core.active.lock().unwrap().is_empty());
    assert!(launch(&core, &id).is_err());
    let control = chat::controls().0;
    core.active
        .lock()
        .unwrap()
        .insert("unrelated".into(), control.clone());
    assert!(cancel(&core, "unrelated").is_err());
    assert!(!control.stop.load(Ordering::Acquire));
    Ok(())
}

#[test]
fn verification_ui_resume_checks_only_remaining_permissions() -> Result<()> {
    let mut d = db();
    let check = &mut d
        .verification
        .get_mut("p")
        .unwrap()
        .checks
        .get_mut("a")
        .unwrap()
        .check;
    check.preparation = Preparation::NpmOffline;
    check.stage = Stage::Publication;
    let req = request(&d, "p", true);
    let id = insert(
        &mut d,
        req,
        Permissions {
            prepare: true,
            publication: true,
            low_space: false,
        },
    )?;
    pause_queued(&mut d);
    assert!(requeue(&mut d, &id, Permissions::default()).is_err());
    requeue(
        &mut d,
        &id,
        Permissions {
            prepare: true,
            publication: true,
            low_space: false,
        },
    )?;
    claim(&mut d, &id)?;
    let pass = ResultRow {
        proof: d.verification["p"].checks["a"].proof("jest"),
        outcome: Outcome {
            status: Status::Passed,
            passed: 1,
            ..Default::default()
        },
    };
    record(&mut d, &id, pass.clone())?;
    d.batches[0].pause(State::LowSpace);
    d.verifying.remove("p");
    requeue(&mut d, &id, Permissions::default())?;
    claim(&mut d, &id)?;
    let b = &d.batches[0];
    assert_eq!(b.request.keys[b.next], "b");
    assert!(!b.permissions.prepare && !b.permissions.publication);
    assert_eq!(d.verification["p"].records["p"].current["a"].1, pass);
    Ok(())
}
