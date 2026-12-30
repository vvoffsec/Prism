use super::*;
use crate::{artifacts::Observation, git, state::id};

struct Fixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    work: PathBuf,
    source: PathBuf,
    bin: PathBuf,
    r: Report,
}
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let home = root.join("profile");
    let work = root.join("project");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&work).unwrap();
    let obs = Observation::start(&home, &work);
    let source = obs.report.scratch.clone().unwrap();
    let bin = home.join("quarantine").join(&obs.report.attempt);
    fs::create_dir(source.join("out")).unwrap();
    fs::write(source.join("out/result.tmp"), b"scratch").unwrap();
    fs::write(work.join("test.spec.ts"), b"keep").unwrap();
    let r = obs.finish(true);
    assert!(!r.cleanup.seal.is_empty());
    Fixture {
        _dir: dir,
        home,
        work,
        source,
        bin,
        r,
    }
}

#[test]
fn quarantine_cannot_overwrite_a_recreated_destination() {
    let f = fixture();
    transfer(&f.home, &f.r, false).unwrap();
    fs::create_dir(&f.source).unwrap();
    fs::write(f.source.join("other"), b"mine").unwrap();
    assert!(transfer(&f.home, &f.r, true).is_err());
    assert_eq!(fs::read(f.source.join("other")).unwrap(), b"mine");
    assert_eq!(fs::read(f.bin.join("out/result.tmp")).unwrap(), b"scratch");
    assert_eq!(fs::read(f.work.join("test.spec.ts")).unwrap(), b"keep");
}
#[test]
fn never_overwrite_existing_quarantine_or_restore_modified_scratch() {
    let f = fixture();
    fs::create_dir_all(&f.bin).unwrap();
    assert!(transfer(&f.home, &f.r, false).is_err());
    assert!(f.source.is_dir());
    let f = fixture();
    transfer(&f.home, &f.r, false).unwrap();
    fs::write(f.bin.join("out/result.tmp"), "changed").unwrap();
    assert!(transfer(&f.home, &f.r, true).is_err());
    assert!(f.bin.is_dir() && !f.source.exists());
}
#[test]
fn reject_even_same_length_and_timestamp_edits_and_locked_files() {
    let f = fixture();
    let path = f.source.join("out/result.tmp");
    let lock = File::options()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    assert!(transfer(&f.home, &f.r, false).is_err());
    drop(lock);
    let time = fs::metadata(&path).unwrap().modified().unwrap();
    fs::write(&path, "changed").unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(time)
        .unwrap();
    assert!(transfer(&f.home, &f.r, false).is_err());
    assert_eq!(fs::read(path).unwrap(), b"changed");
}
#[test]
fn links_added_after_sealing_are_held() {
    let f = fixture();
    fs::hard_link(f.source.join("out/result.tmp"), f.work.join("alias")).unwrap();
    assert!(transfer(&f.home, &f.r, false).is_err());
    assert_eq!(fs::read(f.work.join("alias")).unwrap(), b"scratch");
    let f = fixture();
    let status=git::hidden(PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32/WindowsPowerShell/v1.0/powershell.exe"))
        .current_dir(&f.source).env("FIXTURE_TARGET",&f.work)
        .args(["-NoProfile","-NonInteractive","-Command","New-Item -ItemType Junction -Path redirected -Target $env:FIXTURE_TARGET -ErrorAction Stop | Out-Null"]).status().unwrap();
    assert!(status.success());
    assert!(transfer(&f.home, &f.r, false).is_err());
    assert!(f.source.is_dir());
    assert_eq!(fs::read(f.work.join("test.spec.ts")).unwrap(), b"keep");
}

#[test]
fn reject_forged_owner_replaced_root_and_incomplete_reports() {
    let mut f = fixture();
    let mut forged = f.r.clone();
    forged.attempt = "../project".into();
    assert!(transfer(&f.home, &forged, false).is_err());
    forged = f.r.clone();
    forged.scratch = Some(f.work.clone());
    assert!(transfer(&f.home, &forged, false).is_err());
    let old = f.home.join("parked");
    fs::rename(&f.source, &old).unwrap();
    fs::create_dir(&f.source).unwrap();
    fs::rename(old.join("out"), f.source.join("out")).unwrap();
    assert!(transfer(&f.home, &f.r, false).is_err());
    f.r.cleanup.seal.clear();
    assert!(transfer(&f.home, &f.r, false).is_err());
    assert!(f.source.is_dir());
    let obs = Observation::start(&f.home, &f.work);
    let dir = obs.report.scratch.as_ref().unwrap();
    File::create(dir.join("large"))
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();
    assert!(obs.finish(true).cleanup.seal.is_empty());
}
#[test]
fn recover_both_interruptions_and_conflicts_without_replaying() {
    let mut f = fixture();
    fs::create_dir(f.home.join("quarantine")).unwrap();
    let mut db = Db::open(&f.home).unwrap();
    let mut save = |state| {
        f.r.cleanup.location = state;
        db.jobs = vec![Job {
            observations: vec![f.r.clone()],
            ..Default::default()
        }];
        db.save(&f.home).unwrap();
    };
    let read = || {
        Db::open(&f.home).unwrap().jobs[0].observations[0]
            .cleanup
            .location
    };
    save(Location::Moving);
    assert_eq!(read(), Location::Original);
    fs::rename(&f.source, &f.bin).unwrap();
    assert_eq!(read(), Location::Quarantined);
    save(Location::Restoring);
    assert_eq!(read(), Location::Quarantined);
    fs::rename(&f.bin, &f.source).unwrap();
    assert_eq!(read(), Location::Restored);
    fs::create_dir(&f.bin).unwrap();
    assert_eq!(read(), Location::Conflict);
    assert_eq!(
        fs::read(f.source.join("out/result.tmp")).unwrap(),
        b"scratch"
    );
}

#[cfg(not(feature = "webview"))]
fn host(dir: PathBuf) -> Host {
    std::sync::Arc::new(crate::core::Core {
        db: std::sync::Mutex::new(Db::open(&dir).unwrap()),
        dir,
        app: Default::default(),
        active: Default::default(),
        queue: Default::default(),
        git: Default::default(),
        checking: Default::default(),
    })
}
#[cfg(not(feature = "webview"))]
#[test]
fn manual_acceptance_pending_work_and_unknown_ownership_block_cleanup() {
    let f = fixture();
    let c = host(f.home.clone());
    let task = id();
    let attempt = &f.r.attempt;
    c.change(|db| {
        db.projects.push(Project {
            id: "p".into(),
            direct: true,
            root: f.work.clone(),
            ..Default::default()
        });
        db.jobs.push(Job {
            project: "p".into(),
            id: task.clone(),
            state: "Accepted".into(),
            observations: vec![f.r.clone()],
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    assert!(change(&c, &task, attempt, false).is_err());
    c.change(|db| {
        db.jobs[0].state = "Review".into();
        Ok(())
    })
    .unwrap();
    let check = folder(&c, &task, None).unwrap();
    fs::write(f.work.join("test.spec.ts"), "late").unwrap();
    assert!(folder(&c, &task, Some(&check)).is_err());
    let latest = folder(&c, &task, None).unwrap();
    folder(&c, &task, Some(&latest)).unwrap();
    after_accept(&c, &task).unwrap();
    assert!(f.source.is_dir());
    for n in 0..9 {
        let mut db = c.db.lock().unwrap().clone();
        let mut other = Job {
            id: id(),
            project: "p".into(),
            state: "Answered".into(),
            ..Default::default()
        };
        match n {
            0 => other.state = "Running".into(),
            1 => other.after = vec![task.clone()],
            2 => {
                other.parent = task.clone();
                other.review = Some(Default::default())
            }
            3 => db.jobs[0].observations[0].skipped = 1,
            4 => db.jobs[0].observations[0].succeeded = false,
            5 => db.jobs[0].reset = Some(now()),
            6 => db.jobs[0].state = "Testing".into(),
            7 => db.jobs[0].observations[0].complete = false,
            _ => other.observations = vec![f.r.clone()],
        };
        db.jobs.push(other);
        assert!(
            eligible(&db, &db.jobs[0], &db.jobs[0].observations[0]).is_err()
                || !unique(&db, attempt),
            "case {n}"
        );
    }
    fs::write(f.work.join("late"), "user").unwrap();
    assert!(change(&c, &task, attempt, false).is_err());
    assert!(f.source.is_dir());
}

#[test]
fn parallel_renames_never_touch_live_siblings_or_project_outputs() {
    let f = fixture();
    fs::create_dir(f.home.join("quarantine")).unwrap();
    let mut turns = vec![];
    for i in 0..4 {
        let o = Observation::start(&f.home, &f.work);
        fs::write(
            o.report.scratch.as_ref().unwrap().join("same.log"),
            format!("{i}"),
        )
        .unwrap();
        turns.push(o.finish(true));
    }
    let barrier = std::sync::Barrier::new(4);
    std::thread::scope(|s| {
        for (i, r) in turns.iter().enumerate() {
            let barrier = &barrier;
            let home = &f.home;
            s.spawn(move || {
                barrier.wait();
                transfer(home, r, false).unwrap();
                assert_eq!(
                    fs::read_to_string(home.join("quarantine").join(&r.attempt).join("same.log"))
                        .unwrap(),
                    format!("{i}")
                );
                transfer(home, r, true).unwrap();
                assert_eq!(
                    fs::read_to_string(r.scratch.as_ref().unwrap().join("same.log")).unwrap(),
                    format!("{i}")
                );
            });
        }
    });
    assert_eq!(
        fs::read(f.source.join("out/result.tmp")).unwrap(),
        b"scratch"
    );
    assert_eq!(fs::read(f.work.join("test.spec.ts")).unwrap(), b"keep");
}

#[cfg(not(feature = "webview"))]
#[test]
fn active_sibling_worktree_does_not_block_verified_owner_and_dirty_owner_is_held() {
    use crate::{review::Record as Review, state::Route};
    let f = fixture();
    let c = host(f.home.clone());
    git::run(&f.work, &["init", "-q"]).unwrap();
    let commit = |dir: &Path| {
        git::run(
            dir,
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
        .unwrap()
    };
    git::run(&f.work, &["add", "test.spec.ts"]).unwrap();
    commit(&f.work);
    let p = Project {
        id: id(),
        root: f.work.clone(),
        common: git::identity(&f.work).unwrap().1,
        head: git::head(&f.work).unwrap(),
        ..Default::default()
    };
    let mut author = Job {
        id: id(),
        project: p.id.clone(),
        state: "Accepted".into(),
        base: p.head.clone(),
        route: Route {
            model: "gpt-6-luna".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut sibling = Job {
        id: id(),
        project: p.id.clone(),
        state: "Running".into(),
        base: p.head.clone(),
        ..Default::default()
    };
    let owner = c.wt(&author.id).unwrap();
    let other = c.wt(&sibling.id).unwrap();
    git::add(&p.root, &owner, &author.branch(), &p.head).unwrap();
    git::add(&p.root, &other, &sibling.branch(), &p.head).unwrap();
    let obs = Observation::start(&f.home, &owner);
    let own = obs.report.scratch.clone().unwrap();
    let adjacent = Observation::start(&f.home, &other);
    adjacent.report.record(&mut sibling);
    let other_scratch = adjacent.report.scratch.clone().unwrap();
    fs::write(own.join("probe"), "owner").unwrap();
    fs::write(owner.join("result.txt"), "good\n").unwrap();
    git::run(&owner, &["add", "result.txt"]).unwrap();
    commit(&owner);
    let record = obs.finish(true);
    record.record(&mut author);
    let mut e = crate::completion::inspect(&p, &author, &owner).unwrap();
    let reviewer = Job {
        id: id(),
        project: p.id.clone(),
        state: "Answered".into(),
        parent: author.id.clone(),
        base: p.head.clone(),
        approved: true,
        route: Route {
            model: crate::quota::CLAUDE.into(),
            ..Default::default()
        },
        review: Some(Review {
            snapshot: e.snapshot.clone(),
            files: e.files.clone(),
            author_publisher: "OpenAI".into(),
            reviewer_publisher: "Anthropic".into(),
            decided: Some(now()),
            disposition: "Approved".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    author.accepted_revision = Some(e.head.clone());
    author.evidence = Some(e.clone());
    let task = author.id.clone();
    let key = record.attempt;
    c.change(|db| {
        db.projects.push(p);
        db.jobs = vec![author, sibling, reviewer.clone()];
        Ok(())
    })
    .unwrap();
    assert!(change(&c, &task, &key, false).is_err());
    e.reviewed_by.push(reviewer.id);
    c.change(|db| {
        db.jobs[0].evidence = Some(e);
        Ok(())
    })
    .unwrap();
    // Keep a real writer and its output handles active across both moves.
    use std::io::Write;
    let mut handle = File::create(other_scratch.join("probe")).unwrap();
    let mut result = File::create(other.join("result.txt")).unwrap();
    handle.write_all(b"still ").unwrap();
    result.write_all(b"still ").unwrap();
    change(&c, &task, &key, false).unwrap();
    assert!(!own.exists());
    change(&c, &task, &key, true).unwrap();
    handle.write_all(b"active").unwrap();
    result.write_all(b"active").unwrap();
    drop((handle, result));
    assert_eq!(
        fs::read(other_scratch.join("probe")).unwrap(),
        b"still active"
    );
    assert_eq!(fs::read(other.join("result.txt")).unwrap(), b"still active");
    fs::write(owner.join("result.txt"), "late edit\n").unwrap();
    assert!(change(&c, &task, &key, false).is_err());
    assert_eq!(fs::read(own.join("probe")).unwrap(), b"owner");
    assert_eq!(fs::read(owner.join("result.txt")).unwrap(), b"late edit\n");
}

#[cfg(not(feature = "webview"))]
#[test]
fn ordinary_folder_holds_overlapping_work_but_leaves_a_separate_writer_running() {
    use std::io::Write;
    let f = fixture();
    let c = host(f.home.clone());
    let second = f.work.with_file_name("separate");
    fs::create_dir(&second).unwrap();
    let active = Observation::start(&f.home, &second);
    let other = active.report.scratch.clone().unwrap();
    let mut writer = File::create(other.join("probe")).unwrap();
    writer.write_all(b"before").unwrap();
    let mut other_file = File::create(second.join("test.spec.ts")).unwrap();
    other_file.write_all(b"first").unwrap();
    let task = id();
    c.change(|db| {
        for (name, path) in [("one", f.work.clone()), ("two", second.clone())] {
            db.projects.push(Project {
                id: name.into(),
                root: path,
                direct: true,
                auto_quarantine: true,
                ..Default::default()
            });
        }
        db.jobs.push(Job {
            id: task.clone(),
            project: "one".into(),
            state: "Review".into(),
            observations: vec![f.r.clone()],
            ..Default::default()
        });
        db.jobs.push(Job {
            id: id(),
            project: "two".into(),
            state: "Running".into(),
            observations: vec![active.report.clone()],
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    let stamp = folder(&c, &task, None).unwrap();
    folder(&c, &task, Some(&stamp)).unwrap();
    c.change(|db| {
        db.projects[1].root = f.work.join("child");
        Ok(())
    })
    .unwrap();
    after_accept(&c, &task).unwrap();
    assert!(f.source.is_dir() && !f.bin.exists());
    c.change(|db| {
        db.projects[1].root = second.clone();
        Ok(())
    })
    .unwrap();
    after_accept(&c, &task).unwrap();
    assert!(f.bin.is_dir() && !f.source.exists());
    writer.write_all(b" after").unwrap();
    other_file.write_all(b" second").unwrap();
    drop((writer, other_file));
    change(&c, &task, &f.r.attempt, true).unwrap();
    assert_eq!(fs::read(other.join("probe")).unwrap(), b"before after");
    assert_eq!(
        fs::read(second.join("test.spec.ts")).unwrap(),
        b"first second"
    );
    assert_eq!(fs::read(f.work.join("test.spec.ts")).unwrap(), b"keep");
}
