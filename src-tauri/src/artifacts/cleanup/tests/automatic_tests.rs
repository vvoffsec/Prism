use super::*;
use project::automatic::{Outcome, Policy};
use serde_json::json;
use std::io::Write;

const EDIT: &str = "probe.tmp.test.js";
const BUILD: &str = "build/bundle.js";

pub(super) fn accepted(builds: bool) -> (Workspace, Host, String) {
    let f = workspace();
    let c = host(f.home.clone());
    let mut j = Job {
        id: id(),
        project: "folder".into(),
        state: "Review".into(),
        prompt: format!("@temporary {EDIT}\n@temporary {BUILD}\n@temporary build/unknown.log"),
        ..Default::default()
    };
    let task = j.id.clone();
    let p = Project {
        id: j.project.clone(),
        direct: true,
        root: f.work.clone(),
        auto_files: Some(Policy::new(builds)),
        ..Default::default()
    };
    let mut ob = Observation::start(&f.home, &f.work);
    ob.declare(&j, true).unwrap();
    ob.report.auto_files = p.auto_files.clone();
    fs::create_dir(f.work.join("build")).unwrap();
    fs::write(f.work.join(EDIT), "test").unwrap();
    ob.codex_edit(&json!({"type":"fileChange","status":"completed","changes":[{"path":EDIT,"kind":{"type":"add"},"diff":"test"}]}));
    let mut e = crate::artifacts::ownership::Events::default();
    let mut item = json!({"type":"commandExecution","id":"ts","cwd":f.work,"command":"tsc --listEmittedFiles"});
    e.command(&mut ob, &item, true);
    fs::write(f.work.join(BUILD), "code").unwrap();
    item["status"] = json!("completed");
    item["exitCode"] = json!(0);
    item["aggregatedOutput"] = json!(format!("TSFILE: {}", f.work.join(BUILD).display()));
    e.command(&mut ob, &item, false);
    fs::write(f.work.join("build/unknown.log"), "unconfirmed").unwrap();
    fs::write(f.work.join("build/other.obj"), "incidental").unwrap();
    fs::write(f.work.join("deliverable.txt"), "keep").unwrap();
    let r = ob.finish(true);
    assert_eq!(r.outputs.len(), 4);
    r.record(&mut j);
    c.change(|db| {
        db.projects.push(p);
        db.jobs.push(j);
        Ok(())
    })
    .unwrap();
    after_accept(&c, &task).unwrap();
    assert!(f.work.join(EDIT).exists());
    let stamp = folder(&c, &task, None).unwrap();
    folder(&c, &task, Some(&stamp)).unwrap();
    (f, c, task)
}

#[test]
fn automatic_modes_are_one_shot_and_restore_survives_restart() {
    for builds in [true, false] {
        let (f, c, task) = accepted(builds);
        // Two simultaneous completion notifications must not repeat any move.
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| after_accept(&c, &task).unwrap());
            }
        });
        let reopened = host(f.home.clone());
        let saved = Db::open(&f.home).unwrap();
        let report = &saved.job(&task).unwrap().observations[0];
        assert!(report.auto_files.is_none());
        let mut count = 0;
        for x in &report.outputs {
            let moved = x.relative == Path::new(EDIT) || builds && x.relative == Path::new(BUILD);
            assert_eq!(x.location == Location::Quarantined, moved);
            assert_eq!(f.work.join(&x.relative).exists(), !moved);
            if moved {
                count += 1;
                assert!(matches!(x.automatic, Some(Outcome::Moved)));
                project::transfer_one(&reopened, &task, &x.token, true).unwrap();
            }
        }
        assert_eq!(count, if builds { 2 } else { 1 });
        after_accept(&reopened, &task).unwrap();
        for (path, text) in [
            (EDIT, "test"),
            (BUILD, "code"),
            ("build/other.obj", "incidental"),
            ("build/unknown.log", "unconfirmed"),
            ("deliverable.txt", "keep"),
        ] {
            assert_eq!(fs::read_to_string(f.work.join(path)).unwrap(), text);
        }
    }
}

#[test]
fn auto_files_reject_stale_approval_and_ambiguous_ownership() {
    for case in [
        "disabled",
        "re-enrolled",
        "legacy",
        "folder not checked",
        "dependency",
        "overlap",
        "queued",
        "later turn",
        "missing",
        "failed",
        "archive",
        "waiting",
        "review",
        "extra claim",
        "path only",
        "unbound",
        "tampered",
    ] {
        let (f, c, task) = accepted(false);
        c.change(|db| {
            let j = &mut db.jobs[0];
            let r = &mut j.observations[0];
            match case {
                "disabled" => db.projects[0].auto_files = None,
                "re-enrolled" => db.projects[0].auto_files = Some(Policy::new(false)),
                "legacy" => r.auto_files = None,
                "folder not checked" => j.folder_check = None,
                "missing" => r.missing = 1,
                "failed" => r.succeeded = false,
                "archive" => j.archived = true,
                "waiting" => j.state = "Waiting".into(),
                "later turn" => j.observations.push(Report {
                    attempt: id(),
                    ..Default::default()
                }),
                "extra claim" => r.declarations.push(r.declarations[0].clone()),
                "path only" => {
                    r.declarations[0].status = crate::artifacts::ownership::Status::GeminiPath
                }
                "unbound" => r.declarations[0].output = None,
                "review" => db.jobs.push(Job {
                    id: id(),
                    project: "folder".into(),
                    state: "Answered".into(),
                    parent: task.clone(),
                    review: Some(Default::default()),
                    ..Default::default()
                }),
                "dependency" => db.jobs.push(Job {
                    id: id(),
                    project: "folder".into(),
                    state: "Review".into(),
                    after: vec![task.clone()],
                    ..Default::default()
                }),
                "queued" | "overlap" => {
                    db.projects.push(Project {
                        id: "nested".into(),
                        direct: true,
                        root: f.work.join("build"),
                        ..Default::default()
                    });
                    db.jobs.push(Job {
                        id: id(),
                        project: "nested".into(),
                        state: if case == "queued" {
                            "Queued"
                        } else {
                            "Running"
                        }
                        .into(),
                        ..Default::default()
                    });
                }
                _ => {}
            }
            Ok(())
        })
        .unwrap();
        if case == "tampered" {
            fs::write(f.work.join(EDIT), "edit").unwrap();
        }
        after_accept(&c, &task).unwrap();
        assert!(f.work.join(EDIT).exists(), "{case}");
        assert!(
            !f.home.join("project-recovery").exists()
                || fs::read_dir(f.home.join("project-recovery"))
                    .unwrap()
                    .count()
                    == 0,
            "{case}"
        );
        if matches!(
            case,
            "overlap" | "queued" | "dependency" | "review" | "tampered" | "folder not checked"
        ) {
            let db = Db::open(&f.home).unwrap();
            assert!(
                matches!(
                    db.jobs[0].observations[0].outputs[0].automatic,
                    Some(Outcome::Kept(_))
                ),
                "{case}"
            );
            c.change(|d| {
                d.jobs.truncate(1);
                Ok(())
            })
            .unwrap();
            after_accept(&c, &task).unwrap();
            assert!(f.work.join(EDIT).exists());
        }
    }
}

#[test]
fn auto_files_preserve_an_active_writer_and_refuse_restore_collision() {
    let (f, c, task) = accepted(true);
    let path = f.work.with_file_name("second");
    fs::create_dir(&path).unwrap();
    let mut writer = File::create(path.join(EDIT)).unwrap();
    writer.write_all(b"before").unwrap();
    c.change(|db| {
        db.projects.push(Project {
            id: "other".into(),
            direct: true,
            root: path.clone(),
            ..Default::default()
        });
        db.jobs.push(Job {
            id: id(),
            project: "other".into(),
            state: "Running".into(),
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    after_accept(&c, &task).unwrap();
    let saved = Db::open(&f.home).unwrap();
    let x = &saved.jobs[0].observations[0].outputs[0];
    assert_eq!(x.location, Location::Quarantined);
    let recovered = f.home.join("project-recovery").join(&x.token);
    fs::write(f.work.join(EDIT), "replacement").unwrap();
    assert!(project::transfer_one(&c, &task, &x.token, true).is_err());
    assert_eq!(fs::read(&recovered).unwrap(), b"test");
    assert_eq!(fs::read(f.work.join(EDIT)).unwrap(), b"replacement");
    fs::rename(f.work.join(EDIT), f.home.join("kept")).unwrap();
    project::transfer_one(&c, &task, &x.token, true).unwrap();
    writer.write_all(b" after").unwrap();
    drop(writer);
    assert_eq!(fs::read(path.join(EDIT)).unwrap(), b"before after");
    assert_eq!(fs::read(f.work.join(EDIT)).unwrap(), b"test");
}

#[test]
fn auto_files_handle_failed_first_move_without_replaying_it() {
    let (f, c, task) = accepted(true);
    let saved = Db::open(&f.home).unwrap();
    let outputs = &saved.jobs[0].observations[0].outputs;
    let recovery = f.home.join("project-recovery");
    fs::create_dir(&recovery).unwrap();
    let collision = recovery.join(&outputs[0].token);
    fs::write(&collision, b"occupied").unwrap();
    after_accept(&c, &task).unwrap();
    let saved = Db::open(&f.home).unwrap();
    let results = &saved.jobs[0].observations[0].outputs;
    assert!(matches!(results[0].automatic, Some(Outcome::Kept(_))));
    assert!(matches!(results[1].automatic, Some(Outcome::Moved)));
    assert_eq!(fs::read(&collision).unwrap(), b"occupied");
    fs::rename(collision, f.home.join("occupied")).unwrap();
    let reopened = host(f.home.clone());
    after_accept(&reopened, &task).unwrap();
    assert_eq!(fs::read(f.work.join(EDIT)).unwrap(), b"test");
    project::transfer_one(&reopened, &task, &outputs[1].token, true).unwrap();
    assert_eq!(fs::read(f.work.join(BUILD)).unwrap(), b"code");
}
