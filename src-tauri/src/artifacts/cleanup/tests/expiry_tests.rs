use super::*;
use automatic_tests::accepted;
use project::{expiry, transfer_one};

const DAY: u64 = 86400;

pub(super) fn age(c: &Host) -> String {
    c.change(|d| {
        let r = &mut d.jobs[0].observations[0];
        // Keep the deadline identical across repeated moves of the same file.
        r.at = 1_700_000_000;
        for x in &mut r.outputs {
            if let Some(receipt) = &mut x.recovery {
                receipt.moved = r.at + DAY;
            }
        }
        Ok(r.outputs[0].token.clone())
    })
    .unwrap()
}

fn expired(builds: bool) -> (Workspace, Host, String, String) {
    let (f, c, task) = accepted(true);
    c.change(|d| {
        let p = &mut d.projects[0];
        p.file_retention = retention::Policy {
            days: 7,
            automatic: Some(id()),
        };
        p.expire_builds = builds;
        Ok(())
    })
    .unwrap();
    after_accept(&c, &task).unwrap();
    let token = age(&c);
    (f, c, task, token)
}

pub(super) fn confirmation(c: &Host) -> String {
    let db = c.db.lock().unwrap();
    let j = &db.jobs[0];
    let r = &j.observations[0];
    expiry::confirmation(&db.projects[0], j, r, &r.outputs[0]).unwrap()
}

#[test]
fn deadlines_use_the_move_date_and_keep_legacy_or_invalid_entries() {
    let (f, c, task) = accepted(false);
    after_accept(&c, &task).unwrap();
    let db = Db::open(&f.home).unwrap();
    let mut p = db.projects[0].clone();
    let j = db.job(&task).unwrap();
    let r = &j.observations[0];
    let mut x = r.outputs[0].clone();
    assert_eq!(expiry::deadline(&p, r, &x), None);
    let moved = x.recovery.as_ref().unwrap().moved;
    for days in [7, 30, 90] {
        p.file_retention.days = days;
        assert_eq!(
            expiry::deadline(&p, r, &x),
            Some(moved + u64::from(days) * DAY)
        );
        assert!(expiry::confirmation(&p, j, r, &x).is_none());
    }
    for invalid in [0, r.at - 1, u64::MAX] {
        x.recovery.as_mut().unwrap().moved = invalid;
        assert_eq!(expiry::deadline(&p, r, &x), None);
    }
    c.change(|d| {
        d.projects[0].file_retention.days = 7;
        d.jobs[0].observations[0].outputs[0].recovery = None;
        Ok(())
    })
    .unwrap();
    let legacy = Db::open(&f.home).unwrap();
    let r = &legacy.jobs[0].observations[0];
    assert_eq!(
        expiry::deadline(&legacy.projects[0], r, &r.outputs[0]),
        None
    );
    transfer_one(&c, &task, &x.token, true).unwrap();
}

#[test]
fn consent_is_bound_to_the_move_and_the_selected_copy() {
    let (f, c, task, token) = expired(false);
    let key = confirmation(&c);
    c.change(|d| {
        d.projects[0].file_retention.automatic = Some(id());
        Ok(())
    })
    .unwrap();
    expiry::maintain(&c).unwrap();
    let bin = f.home.join("project-recovery");
    assert_eq!(fs::read(bin.join(&token)).unwrap(), b"test");
    let sibling = &Db::open(&f.home).unwrap().jobs[0].observations[0].outputs[1].token;
    transfer_one(&c, &task, sibling, true).unwrap();
    transfer_one(&c, &task, &token, true).unwrap();
    transfer_one(&c, &task, &token, false).unwrap();
    transfer_one(&c, &task, sibling, false).unwrap();
    age(&c);
    assert!(expiry::delete_confirmed(&c, &task, &token, &key).is_err());
    let key = confirmation(&c);
    assert!(expiry::delete_confirmed(&c, &task, sibling, &key).is_err());
    expiry::delete_confirmed(&c, &task, &token, &key).unwrap();
    assert!(absent(&bin.join(&token)));
    assert_eq!(fs::read(bin.join(sibling)).unwrap(), b"code");
    assert!(expiry::delete_confirmed(&c, &task, &token, &key).is_err());
}

pub(super) fn expire_while_busy(c: &Host, task: &str, token: &str, contents: &[u8]) {
    age(c);
    expiry::maintain(c).unwrap();
    let db = c.db.lock().unwrap();
    let x = &db.job(task).unwrap().observations[0].outputs[0];
    assert!(x.recovery.as_ref().unwrap().enrolled(&db.projects[0]));
    drop(db);
    let saved = c.dir.join("project-recovery").join(token);
    assert_eq!(fs::read(&saved).unwrap(), contents);
    expiry::delete_confirmed(c, task, token, &confirmation(c)).unwrap();
    assert!(absent(&saved));
}

#[test]
fn automatic_expiry_waits_for_writers_and_manual_expiry_requires_separate_folders() {
    use std::io::Write;
    let (f, c, task, token) = expired(false);
    let key = confirmation(&c);
    let second = f.work.with_file_name("other");
    fs::create_dir(&second).unwrap();
    let path = second.join("probe.tmp.test.js");
    let mut writer = File::create(&path).unwrap();
    writer.write_all(b"still ").unwrap();
    c.change(|d| {
        d.projects.push(Project {
            id: "other".into(),
            direct: true,
            root: f.work.join("build"),
            ..Default::default()
        });
        d.jobs.push(Job {
            id: id(),
            project: "other".into(),
            state: "Running".into(),
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    assert!(expiry::delete_confirmed(&c, &task, &token, &key).is_err());
    c.change(|d| {
        d.projects[1].root = second;
        Ok(())
    })
    .unwrap();
    expire_while_busy(&c, &task, &token, b"test");
    writer.write_all(b"active").unwrap();
    drop(writer);
    assert_eq!(fs::read(path).unwrap(), b"still active");
}

#[test]
fn automatic_build_expiry_needs_separate_consent_even_when_both_files_moved() {
    for builds in [false, true] {
        let (f, c, _, token) = expired(builds);
        let bin = f.home.join("project-recovery");
        let saved = Db::open(&f.home).unwrap();
        let build = bin.join(&saved.jobs[0].observations[0].outputs[1].token);
        assert_eq!(fs::read(&build).unwrap(), b"code");
        expiry::maintain(&c).unwrap();
        expiry::maintain(&c).unwrap();
        assert!(absent(&bin.join(token)));
        assert_eq!(absent(&build), builds);
        assert_eq!(fs::read(f.work.join("deliverable.txt")).unwrap(), b"keep");
    }
}

#[test]
fn expiry_rejects_changed_linked_busy_occupied_and_ambiguous_copies() {
    for case in [
        "changed",
        "linked",
        "busy",
        "stream",
        "occupied",
        "approval",
        "duplicate",
    ] {
        let (f, c, task, token) = expired(false);
        let key = confirmation(&c);
        let path = f.home.join("project-recovery").join(&token);
        let mut busy = None;
        match case {
            "changed" => fs::write(&path, "edit").unwrap(),
            "linked" => fs::hard_link(&path, f.home.join("alias")).unwrap(),
            "busy" => busy = Some(File::open(&path).unwrap()),
            "stream" => fs::write(format!("{}:notes", path.display()), "extra").unwrap(),
            "occupied" => fs::write(f.work.join("probe.tmp.test.js"), "other").unwrap(),
            "approval" => c
                .change(|d| {
                    d.jobs[0].folder_check = None;
                    Ok(())
                })
                .unwrap(),
            "duplicate" => c
                .change(|d| {
                    let outputs = &mut d.jobs[0].observations[0].outputs;
                    let mut duplicate = outputs[0].clone();
                    duplicate.token.make_ascii_uppercase();
                    outputs.push(duplicate);
                    Ok(())
                })
                .unwrap(),
            _ => unreachable!(),
        }
        assert!(
            expiry::delete_confirmed(&c, &task, &token, &key).is_err(),
            "{case}"
        );
        drop(busy);
        assert!(path.is_file(), "{case}");
        assert_eq!(
            Db::open(&f.home).unwrap().jobs[0].observations[0].outputs[0].location,
            Location::Quarantined,
            "{case}"
        );
    }
}

#[test]
fn workspace_mismatch_after_intent_keeps_restore_and_stops_automatic_retries() {
    let (f, c, task, token) = expired(false);
    let extra = f.work.join("late.txt");
    fs::write(&extra, "late").unwrap();
    assert!(expiry::delete_confirmed(&c, &task, &token, &confirmation(&c)).is_err());
    // The journal immediately preceding rollback must be the persisted intent.
    let previous: Db =
        serde_json::from_slice(&fs::read(f.home.join("state.previous.json")).unwrap()).unwrap();
    assert_eq!(
        previous.jobs[0].observations[0].outputs[0].location,
        Location::Reclaiming
    );
    fs::rename(extra, f.home.join("kept")).unwrap();
    let reopened = host(f.home.clone());
    expiry::maintain(&reopened).unwrap();
    transfer_one(&reopened, &task, &token, true).unwrap();
    assert_eq!(fs::read(f.work.join("probe.tmp.test.js")).unwrap(), b"test");
}

#[test]
fn interrupted_reclamation_never_replays_on_restart() {
    let (f, c, task, token) = expired(false);
    let key = confirmation(&c);
    c.change(|d| {
        d.jobs[0].observations[0].outputs[0].location = Location::Reclaiming;
        Ok(())
    })
    .unwrap();
    let reopened = host(f.home.clone());
    expiry::maintain(&reopened).unwrap();
    assert!(expiry::delete_confirmed(&reopened, &task, &token, &key).is_err());
    assert_eq!(
        reopened.db.lock().unwrap().jobs[0].observations[0].outputs[0].location,
        Location::Conflict
    );
    assert_eq!(
        fs::read(f.home.join("project-recovery").join(token)).unwrap(),
        b"test"
    );
}

#[test]
fn expiry_can_verify_an_approved_folder_after_its_only_file_moved() {
    let f = workspace();
    let c = host(f.home.clone());
    let task = id();
    let ob = Observation::start(&f.home, &f.work);
    fs::write(f.work.join("probe.tmp.test.js"), "test").unwrap();
    let r = ob.finish(true);
    let token = r.outputs[0].token.clone();
    c.change(|d| {
        d.projects.push(Project {
            id: "folder".into(),
            root: f.work.clone(),
            direct: true,
            file_retention: retention::Policy {
                days: 7,
                automatic: None,
            },
            ..Default::default()
        });
        d.jobs.push(Job {
            id: task.clone(),
            project: "folder".into(),
            state: "Review".into(),
            observations: vec![r],
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    let stamp = folder(&c, &task, None).unwrap();
    folder(&c, &task, Some(&stamp)).unwrap();
    transfer_one(&c, &task, &token, false).unwrap();
    age(&c);
    assert!(digest(&f.work, None).is_err());
    expiry::delete_confirmed(&c, &task, &token, &confirmation(&c)).unwrap();
    assert!(absent(&f.home.join("project-recovery").join(token)));
}
