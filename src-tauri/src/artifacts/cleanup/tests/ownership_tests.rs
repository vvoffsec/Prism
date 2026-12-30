use super::*;
use crate::artifacts::ownership::{self, Status};
use serde_json::json;
fn job(text: &str) -> Job {
    Job {
        id: id(),
        state: "Running".into(),
        prompt: text.into(),
        project: "one".into(),
        ..Default::default()
    }
}
const BUILD: &str = "@temporary build/check.obj";
const TEMP: &str = "@temporary probe.tmp.test.js";

#[test]
fn exact_paths_are_bounded_and_never_expand() {
    assert!(
        ownership::paths("Mention @temporary build/test.obj in the docs")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        ownership::paths("Run tests.\n@temporary build/one two.obj\n@temporary test_tmp_a.py")
            .unwrap()
            .len(),
        2
    );
    for x in [
        "../build/x.obj",
        "C:/build/x.obj",
        "build/*.obj",
        "build/.git/x.obj",
        "build/x.obj:data",
        "build/./x.obj",
        "build//x.obj",
        "build/NUL.obj",
        "build/COM1.obj",
        r"\\server\build\x.obj",
        "src/x.ts",
        "normal.test.js",
        "build/",
        "build/x.obj.",
        "build/x.obj\n@temporary build/x.obj/another.obj",
        "build/x.obj\n@temporary BUILD\\X.OBJ",
        "node_modules/build/new.obj",
        "probe.tmp.test.js\n@temporary probe.tmp.test.js",
    ] {
        assert!(ownership::paths(&format!("@temporary {x}")).is_err(), "{x}");
    }
    assert!(ownership::paths(
        &(0..13)
            .map(|i| format!("@temporary build/{i}.obj\n"))
            .collect::<String>()
    )
    .is_err());
}

#[test]
fn existing_and_late_paths_are_never_reserved() {
    let f = workspace();
    let task = job(TEMP);
    let file = f.work.join("probe.tmp.test.js");
    let mut ob = Observation::start(&f.home, &f.work);
    ob.declare(&task, true).unwrap();
    fs::write(&file, "existing").unwrap();
    assert!(ownership::reserve(&Db::default(), &ob.report).is_err());
    let mut old = Observation::start(&f.home, &f.work);
    assert!(old.declare(&task, true).is_err());
    fs::rename(&file, f.work.join("other")).unwrap();
    assert!(old.declare(&task, true).is_err());
    assert_eq!(fs::read(f.work.join("other")).unwrap(), b"existing");
    let mut task = job(BUILD);
    task.memory = TEMP.into();
    task.followup = Some("Continue the previous task".into());
    let mut followup = Observation::start(&f.home, &f.work);
    followup.declare(&task, true).unwrap();
    assert!(followup.report.declarations.is_empty());
}

#[test]
fn declared_files_precede_incidental_build_outputs() {
    let f = workspace();
    let mut ob = Observation::start(&f.home, &f.work);
    ob.declare(&job(TEMP), true).unwrap();
    fs::create_dir(f.work.join("build")).unwrap();
    for i in 0..24 {
        fs::write(f.work.join(format!("build/a{i}.obj")), b"x").unwrap();
    }
    fs::write(f.work.join("probe.tmp.test.js"), b"test").unwrap();
    let r = ob.finish(true);
    assert_eq!(r.outputs.len(), 12);
    assert_eq!(r.declarations[0].output.as_ref(), Some(&r.outputs[0].token));
    assert_eq!(r.declarations[0].status, Status::Declared);
}

#[test]
fn tracked_file_is_protected_even_when_absent_from_checkout() {
    let f = workspace();
    git::run(&f.work, &["init", "-q"]).unwrap();
    let file = f.work.join("probe.tmp.test.js");
    fs::write(&file, "tracked").unwrap();
    git::run(&f.work, &["add", "-f", "probe.tmp.test.js"]).unwrap();
    git::run(
        &f.work,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Fixture",
        ],
    )
    .unwrap();
    fs::rename(&file, f.home.join("kept")).unwrap();
    assert!(Observation::start(&f.home, &f.work)
        .declare(&job(TEMP), false)
        .is_err());
    git::run(&f.work, &["add", "-u"]).unwrap();
    assert!(Observation::start(&f.home, &f.work)
        .declare(&job(TEMP), false)
        .is_err());
    assert_eq!(fs::read(f.home.join("kept")).unwrap(), b"tracked");
}

#[test]
fn concurrent_reservations_are_atomic_and_scope_to_the_workspace() {
    use std::sync::{Arc, Barrier};
    let f = workspace();
    let c = host(f.home.clone());
    let adjacent = f.work.with_file_name("other");
    fs::create_dir(&adjacent).unwrap();
    let barrier = Arc::new(Barrier::new(4));
    let mut threads = Vec::new();
    for (dir, tag) in [
        (&f.work, BUILD),
        (&f.work, "@temporary BUILD\\CHECK.OBJ"),
        (&adjacent, BUILD),
        (&adjacent, "@temporary BUILD/check.obj"),
    ] {
        let c = c.clone();
        let barrier = barrier.clone();
        let mut ob = Observation::start(&f.home, dir);
        let mut task = job(tag);
        ob.declare(&task, true).unwrap();
        ob.report.record(&mut task);
        threads.push(std::thread::spawn(move || {
            barrier.wait();
            c.change(|d| {
                ownership::reserve(d, &ob.report)?;
                d.jobs.push(task);
                Ok(())
            })
        }));
    }
    let result = threads
        .into_iter()
        .map(|t| t.join().unwrap().is_ok())
        .collect::<Vec<_>>();
    assert_ne!(result[0], result[1]);
    assert_ne!(result[2], result[3]);
    let reopened = Db::open(&c.dir).unwrap();
    assert!(reopened
        .jobs
        .iter()
        .all(|j| j.observations[0].declarations[0].status == Status::Interrupted));
    assert!(!f.work.join("build").exists() && !adjacent.join("build").exists());
}

#[test]
fn live_event_must_match_the_final_file_and_a_successful_turn() {
    for i in 0..11 {
        let f = workspace();
        let mut ob = Observation::start(&f.home, &f.work);
        let task = job(TEMP);
        ob.declare(&task, true).unwrap();
        let file = f.work.join("probe.tmp.test.js");
        if i != 1 {
            fs::write(&file, b"first").unwrap();
        }
        let mut event = json!({"type":"fileChange","status":"completed","changes":[{"path":file,"kind":{"type":"add"},"diff":"first"}]});
        match i {
            0 => event["type"] = json!("agentMessage"),
            2 => event["changes"][0]["diff"] = json!("other"),
            3 => event["status"] = json!("failed"),
            4 => event["changes"][0]["kind"]["type"] = json!("update"),
            5 => ob.codex_edit(&event),
            6 => event["changes"][0]["path"] = json!(f.home.join("probe.tmp.test.js")),
            _ => {}
        }
        if i != 1 {
            ob.codex_edit(&event);
        }
        if i == 7 {
            fs::write(&file, "other").unwrap();
        }
        if i == 8 {
            fs::rename(&file, f.home.join("previous")).unwrap();
            fs::write(&file, b"first").unwrap();
        }
        let r = ob.finish(i != 9);
        let expected = match i {
            0 | 6 => Status::Declared,
            1 => Status::Missing,
            10 => Status::Confirmed,
            _ => Status::Unverified,
        };
        assert_eq!(r.declarations[0].status, expected, "case {i}");
        assert_eq!(
            r.outputs.len(),
            usize::from(matches!(expected, Status::Declared | Status::Confirmed))
        );
        if let Some(x) = r.outputs.first() {
            ownership::verify_binding(&r, &task, x, &f.work).unwrap();
            assert!(ownership::verify_binding(&r, &job(TEMP), x, &f.work).is_err());
            let mut copy = r.clone();
            copy.attempt = id();
            assert!(ownership::verify_binding(&copy, &task, x, &f.work).is_err());
        }
    }
}

#[test]
fn recovery_path_remains_reserved_after_restart_and_claims_never_grant_acceptance() {
    let f = workspace();
    let c = host(f.home.clone());
    let mut task = job(TEMP);
    let mut ob = Observation::start(&f.home, &f.work);
    ob.declare(&task, true).unwrap();
    let file = f.work.join("probe.tmp.test.js");
    fs::write(&file, "test").unwrap();
    ob.codex_edit(&json!({"type":"fileChange","status":"completed","changes":[{"path":file,"kind":{"type":"add"},"diff":"test"}]}));
    let r = ob.finish(true);
    let token = r.outputs[0].token.clone();
    r.record(&mut task);
    let key = task.id.clone();
    task.state = "Review".into();
    c.change(|d| {
        d.projects.push(Project {
            id: "one".into(),
            root: f.work.clone(),
            direct: true,
            ..Default::default()
        });
        d.jobs.push(task);
        Ok(())
    })
    .unwrap();
    assert!(project::transfer_one(&c, &key, &token, false).is_err());
    let expected = folder(&c, &key, None).unwrap();
    folder(&c, &key, Some(&expected)).unwrap();
    project::transfer_one(&c, &key, &token, false).unwrap();
    let saved = Db::open(&c.dir).unwrap();
    assert_eq!(
        saved.jobs[0].observations[0].declarations[0].status,
        Status::Confirmed
    );
    let mut other = Observation::start(&f.home, &f.work);
    other.declare(&job(TEMP), true).unwrap();
    assert!(ownership::reserve(&saved, &other.report).is_err());
    project::transfer_one(&c, &key, &token, true).unwrap();
    assert_eq!(fs::read(file).unwrap(), b"test");
}
