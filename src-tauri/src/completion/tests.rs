use super::*;

#[test]
fn summaries_ignore_skipped_tests_and_partial_lines() {
    assert_eq!(
        passed_tests(
            Suite::Node,
            b"# tests 2\n# pass 0\n# skipped 2\n".as_slice()
        )
        .unwrap(),
        0
    );
    assert_eq!(
        passed_tests(Suite::Node, b"# pass 2\r\n".as_slice()).unwrap(),
        2
    );
    let cargo = "test result: ok. 3 passed; 0 failed\ntest result: ok. 1 passed; 0 failed\n";
    assert_eq!(passed_tests(Suite::Cargo, cargo.as_bytes()).unwrap(), 4);
}

fn author() -> Job {
    Job {
        project: "fruit".into(),
        id: crate::state::id(),
        base: "base".into(),
        route: crate::state::Route {
            model: "gpt-6-luna".into(),
            ..Default::default()
        },
        state: "Review".into(),
        ..Default::default()
    }
}
fn evidence() -> Evidence {
    Evidence {
        committed: true,
        head: "commit".into(),
        snapshot: "patch".into(),
        files: vec!["a".into(), "b".into()],
        ..Default::default()
    }
}
fn review(j: &Job, files: &[&str]) -> Job {
    Job {
        id: crate::state::id(),
        project: j.project.clone(),
        parent: j.id.clone(),
        base: j.base.clone(),
        state: "Answered".into(),
        approved: true,
        route: crate::state::Route {
            model: crate::quota::CLAUDE.into(),
            ..Default::default()
        },
        review: Some(review::Record {
            author_publisher: "OpenAI".into(),
            reviewer_publisher: "Anthropic".into(),
            disposition: "Approved".into(),
            decided: Some(42),
            snapshot: "patch".into(),
            files: files.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn review_must_cover_all_current_paths_and_resolve_requests() {
    let j = author();
    let e = evidence();
    let mut db = Db::default();
    let mut p = Project::default();
    assert!(e.gate(&db, &p, &j).unwrap().is_empty());
    p.require_review = true;
    assert!(e.gate(&db, &p, &j).is_err());
    db.jobs.push(review(&j, &["a"]));
    assert!(e.gate(&db, &p, &j).is_err());
    db.jobs.push(review(&j, &["b"]));
    assert_eq!(e.gate(&db, &p, &j).unwrap().len(), 2);
    p.require_review = false;
    db.jobs[1].review.as_mut().unwrap().snapshot = "stale".into();
    assert!(e.gate(&db, &p, &j).is_err());
    db.jobs.push(review(&j, &["a", "b"]));
    db.jobs[0].review.as_mut().unwrap().disposition = "Changes requested".into();
    assert!(e.gate(&db, &p, &j).is_err());
    db.jobs[0].review.as_mut().unwrap().snapshot = "old".into();
    assert_eq!(e.gate(&db, &p, &j).unwrap().len(), 1);
    db.jobs.push(review(&j, &["a"]));
    db.jobs[3].state = "Queued".into();
    assert!(e.gate(&db, &p, &j).is_err());
    db.jobs[3].state = "Failed".into();
    assert!(e.gate(&db, &p, &j).is_ok());
}

#[test]
fn a_reviewer_cannot_self_approve_or_substitute_another_base() {
    let j = author();
    let mut db = Db::default();
    let p = Project::default();
    for i in 0..7 {
        let mut child = review(&j, &["a", "b"]);
        match i {
            0 => child.route = j.route.clone(),
            1 => child.approved = false,
            2 => child.base = "other".into(),
            3 => child.review.as_mut().unwrap().decided = None,
            4 => child.review.as_mut().unwrap().author_publisher = "Anthropic".into(),
            5 => child.review.as_mut().unwrap().reviewer_publisher.clear(),
            _ => child.state = "Failed".into(),
        }
        db.jobs = vec![child];
        assert!(evidence().gate(&db, &p, &j).is_err(), "{i}");
    }
}

#[test]
fn only_the_required_suite_can_satisfy_a_committed_revision() {
    let j = author();
    let db = Db::default();
    let p = Project {
        suite: Suite::Node,
        ..Default::default()
    };
    let mut e = evidence();
    assert!(e.gate(&db, &p, &j).is_err());
    e.suite = Suite::Cargo;
    e.exit = Some(0);
    assert!(e.gate(&db, &p, &j).is_err());
    e.suite = Suite::Node;
    assert!(e.gate(&db, &p, &j).is_ok());
    e.exit = Some(1);
    assert!(e.gate(&db, &p, &j).is_err());
    assert!(e.gate(&db, &Project::default(), &j).is_err());
    e.exit = Some(0);
    e.committed = false;
    assert!(e.gate(&db, &p, &j).is_err());
    assert!(!e.same(&evidence()));
}

#[test]
fn restart_invalidates_inflight_tests_and_keeps_dependents_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = Db::open(dir.path()).unwrap();
    let mut j = author();
    d.projects.push(Project {
        id: j.project.clone(),
        limit: 2,
        ..Default::default()
    });
    j.evidence = Some(evidence());
    j.state = "Testing".into();
    let dependent = Job {
        id: crate::state::id(),
        project: j.project.clone(),
        state: "Queued".into(),
        after: vec![j.id.clone()],
        ..Default::default()
    };
    d.jobs.push(j.clone());
    d.jobs.push(dependent.clone());
    assert!(d.next().is_none());
    d.save(dir.path()).unwrap();
    let mut reopened = Db::open(dir.path()).unwrap();
    let a = reopened.job(&j.id).unwrap();
    assert_eq!(a.state, "Review");
    assert!(a.evidence.is_none());
    reopened.update(&dependent.id, "Queued", "Retry").unwrap();
    assert!(reopened.next().is_none());
    reopened.update(&j.id, "Accepted", "Accepted").unwrap();
    assert_eq!(reopened.next(), Some(dependent.id));
}

#[test]
fn patch_checks_use_real_worktree_and_leave_every_file_alone() {
    use std::fs;
    let tmp = tempfile::tempdir().unwrap();
    let parent = dunce::canonicalize(tmp.path()).unwrap();
    let root = parent.join("fixture");
    let wt = parent.join("worker");
    fs::create_dir(&root).unwrap();
    git::run(&root, &["init", "-q"]).unwrap();
    let commit = |repo: &Path| {
        git::run(
            repo,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "--allow-empty",
                "-qm",
                "Fixture",
            ],
        )
        .unwrap()
    };
    commit(&root);
    let common = git::identity(&root).unwrap().1;
    let p = Project {
        common,
        root,
        ..Default::default()
    };
    let mut j = author();
    j.base = git::head(&p.root).unwrap();
    git::add(&p.root, &wt, &j.branch(), &j.base).unwrap();
    assert!(inspect(&p, &j, &wt).is_err());
    let data = wt.join("fruit.json");
    fs::write(&data, "[}\n").unwrap();
    assert!(inspect(&p, &j, &wt).err().unwrap().contains("Invalid JSON"));
    fs::write(&data, "[1]\n").unwrap();
    assert!(!inspect(&p, &j, &wt).unwrap().committed);
    git::run(&wt, &["add", "fruit.json"]).unwrap();
    commit(&wt);
    let first = inspect(&p, &j, &wt).unwrap();
    assert!(first.committed);
    assert!(first.same(&inspect(&p, &j, &wt).unwrap()));
    commit(&wt);
    assert!(!first.same(&inspect(&p, &j, &wt).unwrap()));
    fs::write(&data, "[2]\n").unwrap();
    assert_ne!(first.snapshot, inspect(&p, &j, &wt).unwrap().snapshot);
    let extra = wt.join("new.txt");
    for (bytes, expected) in [
        ("bad \n", "whitespace"),
        ("<<<<<<< ours\n", "Conflict"),
        ("\0", "Incomplete"),
    ] {
        fs::write(&extra, bytes).unwrap();
        assert!(inspect(&p, &j, &wt).err().unwrap().contains(expected));
        assert_eq!(fs::read_to_string(&extra).unwrap(), bytes);
    }
    assert_eq!(fs::read_to_string(data).unwrap(), "[2]\n");
    assert!(!p.root.join("fruit.json").exists());

    fs::remove_file(&extra).unwrap();
    git::run(&wt, &["add", "fruit.json"]).unwrap();
    commit(&wt);
    j.base = git::head(&wt).unwrap();
    git::run(&wt, &["mv", "fruit.json", "reviewed.json"]).unwrap();
    commit(&wt);
    let db = Db::default();
    assert!(inspect(&p, &j, &wt).unwrap().gate(&db, &p, &j).is_ok());
    j.fix_paths = vec!["reviewed.json".into()];
    assert!(automatic(&p, &j, &wt)
        .gate(&db, &p, &j)
        .unwrap_err()
        .contains("outside the reviewed scope"));
    j.fix_paths.push("fruit.json".into());
    assert!(inspect(&p, &j, &wt).unwrap().gate(&db, &p, &j).is_ok());
}

#[test]
fn integration_checks_timeout_stops_a_running_node_suite() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("wait.test.cjs"),
        "require('node:test')('wait', () => new Promise(done => setTimeout(done, 30000)));",
    )
    .unwrap();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let result = run_suite(
        dir.path(),
        Suite::Node,
        &stop,
        None,
        None,
        Duration::from_millis(300),
    );
    assert!(result.unwrap_err().contains("timed out"));
}

#[test]
fn real_node_rejects_zero_tests_and_honors_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let stop = std::sync::atomic::AtomicBool::new(false);
    assert!(
        run_suite(dir.path(), Suite::Node, &stop, None, None, SUITE_TIMEOUT)
            .unwrap_err()
            .contains("no passing tests")
    );
    stop.store(true, Ordering::Relaxed);
    assert!(
        run_suite(dir.path(), Suite::Node, &stop, None, None, SUITE_TIMEOUT)
            .unwrap_err()
            .contains("cancelled")
    );
}

#[test]
fn real_offline_cargo_runs_only_from_the_fixture_checkout() {
    use std::fs;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::create_dir(path.join("src")).unwrap();
    fs::write(
        path.join("Cargo.toml"),
        "[package]\nname=\"fruit\"\nversion=\"0.1.0\"\nedition=\"2021\"\n[workspace]\n",
    )
    .unwrap();
    fs::write(
        path.join("Cargo.lock"),
        "version = 4\n[[package]]\nname = \"fruit\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        path.join("src/lib.rs"),
        "#[test] fn fruit(){ assert_eq!(2 + 2, 4); }",
    )
    .unwrap();
    let stop = std::sync::atomic::AtomicBool::new(false);
    let private = tempfile::tempdir().unwrap();
    assert_eq!(
        run_suite(
            path,
            Suite::Cargo,
            &stop,
            Some(private.path()),
            None,
            SUITE_TIMEOUT
        )
        .unwrap(),
        (0, 1)
    );
    assert!(private.path().join("target").is_dir());
    assert!(!path.join("target").exists());
}

#[test]
fn high_risk_and_audit_flags_require_an_independent_review_even_when_optional() {
    let mut j = author();
    let p = Project::default();
    let mut db = Db::default();
    for (risk, flag) in [("high", false), ("low", true)] {
        j.decision = Some(crate::routing::Decision {
            target_cli: "codex".into(),
            mode: String::new(),
            source: String::new(),
            reason: String::new(),
            revision: 0,
            risk_level: risk.into(),
            needs_security_audit: flag,
            confidence: None,
            route: j.route.clone(),
            blocked: None,
        });
        db.jobs.clear();
        assert!(evidence().gate(&db, &p, &j).is_err());
        db.jobs.push(review(&j, &["a", "b"]));
        assert!(evidence().gate(&db, &p, &j).is_ok());
        db.jobs[0].review.as_mut().unwrap().disposition = "Dismissed".into();
        assert!(evidence().gate(&db, &p, &j).is_err());
    }
}
