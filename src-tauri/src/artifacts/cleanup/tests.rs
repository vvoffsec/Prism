use super::*;
#[cfg(not(feature = "webview"))]
mod automatic_tests;
#[cfg(not(feature = "webview"))]
mod expiry_tests;
#[cfg(not(feature = "webview"))]
mod ownership_tests;
#[cfg(not(feature = "webview"))]
mod source_tests;
use crate::{artifacts::Observation, git, state::id};

struct Fixture {
    _dir: tempfile::TempDir,
    home: PathBuf,
    work: PathBuf,
    source: PathBuf,
    bin: PathBuf,
    r: Report,
}
struct Workspace {
    _dir: tempfile::TempDir,
    home: PathBuf,
    work: PathBuf,
}
fn workspace() -> Workspace {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap();
    let home = root.join("profile");
    let work = root.join("project");
    fs::create_dir(&home).unwrap();
    fs::create_dir(&work).unwrap();
    Workspace {
        _dir: dir,
        home,
        work,
    }
}
fn fixture() -> Fixture {
    let Workspace {
        _dir: dir,
        home,
        work,
    } = workspace();
    let obs = Observation::start(&home, &work);
    let source = obs.report.scratch.clone().unwrap();
    let bin = home.join("quarantine").join(&obs.report.attempt);
    fs::create_dir(source.join("out")).unwrap();
    fs::write(source.join("out/result.tmp"), b"scratch").unwrap();
    fs::write(work.join("test.spec.ts"), b"keep").unwrap();
    let identity = obs.identity;
    let r = obs.finish(true);
    assert!(
        !r.cleanup.seal.is_empty(),
        "scratch identity={identity:?}, files={}, skipped={}",
        r.scratch_files,
        r.skipped
    );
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
fn scratch_open_for_read_at_completion_remains_unverified_after_close() {
    let w = workspace();
    let observation = Observation::start(&w.home, &w.work);
    assert!(observation.identity.is_some());
    let scratch = observation.report.scratch.as_ref().unwrap();
    let path = scratch.join("result.tmp");
    fs::write(&path, b"scratch").unwrap();
    let reader = File::open(&path).unwrap();
    let report = observation.finish(true);
    assert_eq!(report.skipped, 0);
    assert_eq!(report.scratch_files, 1);
    assert!(report.cleanup.seal.is_empty());
    drop(reader);
    assert!(transfer(&w.home, &report, false).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"scratch");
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
    sibling_worktree(false, false);
}

#[cfg(not(feature = "webview"))]
#[test]
fn expiry_preserves_active_sibling_worktree() {
    sibling_worktree(true, false);
}
#[cfg(not(feature = "webview"))]
#[test]
fn auto_files_ignore_tracked_files_while_a_sibling_writes() {
    sibling_worktree(false, true);
}

#[cfg(not(feature = "webview"))]
fn expire_with_sibling(c: &Host, task: &str, key: &str) {
    c.change(|db| {
        db.projects[0].retention.days = 7;
        let r = &mut db.jobs[0].observations[0];
        r.at = now() - 8 * 86400;
        r.cleanup.moved = Some(now() - 7 * 86400);
        Ok(())
    })
    .unwrap();
    let bin = c.dir.join("quarantine").join(key);
    assert!(bin.is_dir());
    retention::reclaim(c, task, key, false).unwrap();
    assert!(absent(&bin));
}

#[cfg(not(feature = "webview"))]
fn sibling_worktree(expire: bool, automatic: bool) {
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
    fs::write(f.work.join(".gitignore"), "build/\n*.tmp.test.js\n").unwrap();
    git::run(&f.work, &["add", "test.spec.ts", ".gitignore"]).unwrap();
    commit(&f.work);
    let p = Project {
        id: id(),
        root: f.work.clone(),
        common: git::identity(&f.work).unwrap().1,
        auto_files: automatic.then(|| project::automatic::Policy::new(false)),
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
    let mut obs = Observation::start(&f.home, &owner);
    if automatic {
        author.prompt = "@temporary build/out.obj\n@temporary kept.tmp.test.js".into();
        obs.declare(&author, false).unwrap();
        obs.report.auto_files = p.auto_files.clone();
    }
    let own = obs.report.scratch.clone().unwrap();
    let adjacent = Observation::start(&f.home, &other);
    adjacent.report.record(&mut sibling);
    let other_scratch = adjacent.report.scratch.clone().unwrap();
    fs::write(own.join("probe"), "owner").unwrap();
    fs::write(owner.join("result.txt"), "good\n").unwrap();
    fs::create_dir(owner.join("build")).unwrap();
    fs::write(owner.join("build/out.obj"), b"build").unwrap();
    fs::write(owner.join("kept.tmp.test.js"), b"tracked\n").unwrap();
    if automatic {
        obs.codex_edit(
            &serde_json::json!({"type":"fileChange","status":"completed","changes":[
                {"path":"build/out.obj","kind":{"type":"add"},"diff":"build"},
                {"path":"kept.tmp.test.js","kind":{"type":"add"},"diff":"tracked\n"}
            ]}),
        );
    }
    git::run(&owner, &["add", "-f", "kept.tmp.test.js"]).unwrap();
    git::run(&owner, &["add", "result.txt"]).unwrap();
    commit(&owner);
    let record = obs.finish(true);
    assert_eq!(record.outputs.len(), 2);
    let build = &record.outputs[0].token;
    let tracked = &record.outputs[1].token;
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
    assert!(project::transfer_one(&c, &task, build, false).is_err());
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
    assert!(project::transfer_one(&c, &task, tracked, false).is_err());
    assert_eq!(
        fs::read(owner.join("kept.tmp.test.js")).unwrap(),
        b"tracked\n"
    );
    if automatic {
        after_accept(&c, &task).unwrap();
        let saved = Db::open(&c.dir).unwrap();
        let items = &saved.jobs[0].observations[0].outputs;
        assert!(matches!(
            items[0].automatic,
            Some(project::automatic::Outcome::Moved)
        ));
        assert!(matches!(
            items[1].automatic,
            Some(project::automatic::Outcome::Kept(_))
        ));
        assert_eq!(
            fs::read(owner.join("kept.tmp.test.js")).unwrap(),
            b"tracked\n"
        );
    } else {
        project::transfer_one(&c, &task, build, false).unwrap();
    }
    assert!(absent(&owner.join("build/out.obj")));
    project::transfer_one(&c, &task, build, true).unwrap();
    assert_eq!(fs::read(owner.join("build/out.obj")).unwrap(), b"build");
    change(&c, &task, &key, false).unwrap();
    assert!(!own.exists());
    if expire {
        expire_with_sibling(&c, &task, &key);
    } else {
        change(&c, &task, &key, true).unwrap();
    }
    if automatic {
        c.change(|d| {
            d.projects[0].file_retention = retention::Policy {
                days: 7,
                automatic: Some(id()),
            };
            Ok(())
        })
        .unwrap();
        project::transfer_one(&c, &task, build, false).unwrap();
        expiry_tests::age(&c);
        let consent = expiry_tests::confirmation(&c);
        let tracked_result = owner.join("result.txt");
        fs::write(&tracked_result, "late edit\n").unwrap();
        assert!(project::expiry::delete_confirmed(&c, &task, build, &consent).is_err());
        project::transfer_one(&c, &task, build, true).unwrap();
        assert_eq!(fs::read(owner.join("build/out.obj")).unwrap(), b"build");
        assert_eq!(fs::read(&tracked_result).unwrap(), b"late edit\n");

        fs::write(&tracked_result, "good\n").unwrap();
        project::transfer_one(&c, &task, build, false).unwrap();
        expiry_tests::expire_while_busy(&c, &task, build, b"build");
    }
    handle.write_all(b"active").unwrap();
    result.write_all(b"active").unwrap();
    drop((handle, result));
    assert_eq!(
        fs::read(other_scratch.join("probe")).unwrap(),
        b"still active"
    );
    assert_eq!(fs::read(other.join("result.txt")).unwrap(), b"still active");
    assert_eq!(fs::read(owner.join("result.txt")).unwrap(), b"good\n");
    if expire {
        assert!(absent(&own));
        return;
    }
    fs::write(owner.join("result.txt"), "late edit\n").unwrap();
    if !automatic {
        assert_eq!(fs::read(owner.join("build/out.obj")).unwrap(), b"build");
        assert!(project::transfer_one(&c, &task, build, false).is_err());
    }
    assert!(change(&c, &task, &key, false).is_err());
    assert_eq!(fs::read(own.join("probe")).unwrap(), b"owner");
    assert_eq!(fs::read(owner.join("result.txt")).unwrap(), b"late edit\n");
}

#[cfg(not(feature = "webview"))]
#[test]
fn ordinary_folder_holds_overlapping_work_but_leaves_a_separate_writer_running() {
    sibling_folder(false);
}

#[cfg(not(feature = "webview"))]
#[test]
fn expiry_preserves_active_sibling_folder() {
    sibling_folder(true);
}

#[cfg(not(feature = "webview"))]
fn sibling_folder(expire: bool) {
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
    if expire {
        expire_with_sibling(&c, &task, &f.r.attempt);
    } else {
        change(&c, &task, &f.r.attempt, true).unwrap();
    }
    writer.write_all(b" after").unwrap();
    other_file.write_all(b" second").unwrap();
    drop((writer, other_file));
    assert_eq!(fs::read(other.join("probe")).unwrap(), b"before after");
    assert_eq!(
        fs::read(second.join("test.spec.ts")).unwrap(),
        b"first second"
    );
    assert_eq!(fs::read(f.work.join("test.spec.ts")).unwrap(), b"keep");
}

#[cfg(not(feature = "webview"))]
fn aged() -> (Fixture, Host, String) {
    let f = fixture();
    let c = host(f.home.clone());
    let task = id();
    c.change(|db| {
        db.projects.push(Project {
            id: "p".into(),
            direct: true,
            root: f.work.clone(),
            retention: retention::Policy {
                days: 7,
                automatic: Some(id()),
            },
            ..Default::default()
        });
        db.jobs.push(Job {
            project: "p".into(),
            id: task.clone(),
            state: "Review".into(),
            observations: vec![f.r.clone()],
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    let check = folder(&c, &task, None).unwrap();
    folder(&c, &task, Some(&check)).unwrap();
    change(&c, &task, &f.r.attempt, false).unwrap();
    assert!(retention::reclaim(&c, &task, &f.r.attempt, false).is_err());
    c.change(|db| {
        let r = &mut db.jobs[0].observations[0];
        r.at -= 8 * 86400;
        r.cleanup.moved = Some(now() - 7 * 86400);
        Ok(())
    })
    .unwrap();
    (f, c, task)
}
#[cfg(not(feature = "webview"))]
#[test]
fn expiry_deadlines_are_exact_and_invalid_dates_fail_closed() {
    let mut r = Report::default();
    r.at = 100;
    r.cleanup.moved = Some(123);
    r.cleanup.location = Location::Quarantined;
    let mut policy = retention::Policy::default();
    for days in [0, 1, 7, 30, 90, 365] {
        policy.days = days;
        let want = matches!(days, 7 | 30 | 90).then_some(123 + u64::from(days) * 86400);
        assert_eq!(policy.deadline(&r), want);
    }
    policy.days = 7;
    for bad in [None, Some(0), Some(99), Some(u64::MAX)] {
        r.cleanup.moved = bad;
        assert_eq!(policy.deadline(&r), None);
    }
}
#[cfg(not(feature = "webview"))]
#[test]
fn expiry_manual_removes_only_the_sealed_directory() {
    let (f, c, task) = aged();
    let unknown = f.bin.with_file_name(id());
    fs::create_dir(&unknown).unwrap();
    fs::write(unknown.join("mine"), "keep").unwrap();
    retention::reclaim(&c, &task, &f.r.attempt, false).unwrap();
    assert!(absent(&f.bin) && absent(&f.source));
    assert_eq!(fs::read(unknown.join("mine")).unwrap(), b"keep");
    assert_eq!(fs::read(f.work.join("test.spec.ts")).unwrap(), b"keep");
    assert_eq!(
        Db::open(&c.dir).unwrap().jobs[0].observations[0]
            .cleanup
            .location,
        Location::Reclaimed
    );
    assert!(retention::reclaim(&c, &task, &f.r.attempt, false).is_err());
    assert!(change(&c, &task, &f.r.attempt, true).is_err());
}
#[cfg(not(feature = "webview"))]
#[test]
fn expiry_never_adopts_old_entries_or_deletes_while_active() {
    let (f, c, _) = aged();
    let token = c.db.lock().unwrap().projects[0].retention.automatic.clone();
    c.change(|d| {
        d.projects[0].retention.automatic = Some(id());
        Ok(())
    })
    .unwrap();
    retention::maintain(&c).unwrap();
    assert!(f.bin.exists());
    c.change(|d| {
        d.projects[0].retention.automatic = token;
        d.jobs.push(Job {
            state: "Running".into(),
            id: id(),
            project: "p".into(),
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    retention::maintain(&c).unwrap();
    assert!(f.bin.exists());
    c.change(|d| {
        d.jobs.pop();
        Ok(())
    })
    .unwrap();
    retention::maintain(&c).unwrap();
    let record = c.db.lock().unwrap().jobs[0].observations[0].cleanup.clone();
    assert_eq!(record.location, Location::Reclaimed, "{}", record.problem);
    assert!(absent(&f.bin));
}
#[cfg(not(feature = "webview"))]
#[test]
fn expiry_preserves_changed_locked_redirected_or_protected_contents() {
    for i in 0..11 {
        let (f, c, task) = aged();
        let path = f.bin.join("out/result.tmp");
        let mut lock = None;
        match i {
            0 => fs::write(&path, b"changed").unwrap(),
            1 => fs::write(f.bin.join("new"), "untouched").unwrap(),
            2 => fs::hard_link(&path, f.work.with_file_name("outside")).unwrap(),
            3 => lock = Some(File::open(&path).unwrap()),
            4 => fs::create_dir(&f.source).unwrap(),
            5 => fs::write(f.work.join("test.spec.ts"), "late").unwrap(),
            6 => c
                .change(|d| {
                    d.projects[0].retention.days = 0;
                    Ok(())
                })
                .unwrap(),
            7 => c
                .change(|d| {
                    d.jobs[0].observations[0].cleanup.moved = Some(now() + 1);
                    Ok(())
                })
                .unwrap(),
            8 => fs::write(f.bin.join("out/result.tmp:notes"), "extra").unwrap(),
            9 => fs::write(f.bin.join("out:notes"), "extra").unwrap(),
            _ => c
                .change(|d| {
                    d.jobs.push(Job {
                        id: id(),
                        project: "p".into(),
                        state: "Waiting".into(),
                        after: vec![task.clone()],
                        ..Default::default()
                    });
                    Ok(())
                })
                .unwrap(),
        }
        assert!(
            retention::reclaim(&c, &task, &f.r.attempt, false).is_err(),
            "case {i}"
        );
        drop(lock);
        assert!(path.is_file());
        assert_eq!(
            c.db.lock().unwrap().jobs[0].observations[0]
                .cleanup
                .location,
            Location::Quarantined
        );
    }
}
#[cfg(not(feature = "webview"))]
#[test]
fn expiry_interrupted_never_replays() {
    let (f, c, _) = aged();
    c.change(|d| {
        d.jobs[0].observations[0].cleanup.location = Location::Reclaiming;
        Ok(())
    })
    .unwrap();
    let reopened = host(f.home.clone());
    retention::maintain(&reopened).unwrap();
    assert_eq!(
        reopened.db.lock().unwrap().jobs[0].observations[0]
            .cleanup
            .location,
        Location::Conflict
    );
    assert!(f.bin.is_dir());
}
#[cfg(not(feature = "webview"))]
mod project_files {
    use super::*;
    use project::transfer_one;

    fn project_workspace() -> Workspace {
        let f = workspace();
        fs::write(f.work.join("test.spec.ts"), b"keep").unwrap();
        f
    }

    #[test]
    fn project_out_of_order_restore_preserves_only_original_approval() {
        let (f, c, task, keys) = folder_case();
        let original = digest(&f.work, None).unwrap();
        for key in &keys {
            transfer_one(&c, &task, key, false).unwrap();
        }
        transfer_one(&c, &task, &keys[0], true).unwrap();
        assert!(transfer_one(&c, &task, &keys[0], false).is_err());
        fs::write(f.work.join("notes.txt"), "late change").unwrap();
        transfer_one(&c, &task, &keys[1], true).unwrap();
        assert_eq!(
            c.db.lock().unwrap().job(&task).unwrap().folder_check,
            Some(original)
        );
        assert!(transfer_one(&c, &task, &keys[0], false).is_err());
        assert_eq!(fs::read(f.work.join("notes.txt")).unwrap(), b"late change");
    }
    #[test]
    fn project_recovers_a_real_compiler_object_and_preserves_source() {
        let f = project_workspace();
        let c = host(f.home.clone());
        let task = id();
        fs::create_dir(f.work.join("build")).unwrap();
        let source = f.work.join("example.rs");
        fs::write(&source, "pub fn add(x: u32) -> u32 { x + 1 }").unwrap();
        let build = f.work.join("build/example.obj");
        let observation = Observation::start(&f.home, &f.work);
        let status = std::process::Command::new("rustc")
            .current_dir(&f.work)
            .args([
                "--emit=obj",
                "--crate-type=lib",
                "example.rs",
                "-o",
                "build/example.obj",
            ])
            .status()
            .unwrap();
        assert!(status.success());
        let bytes = fs::read(&build).unwrap();
        assert!(bytes.contains(&0));
        let report = observation.finish(true);
        assert_eq!(report.outputs.len(), 1);
        let key = report.outputs[0].token.clone();
        c.change(|d| {
            d.projects.push(Project {
                id: "project".into(),
                direct: true,
                root: f.work.clone(),
                ..Default::default()
            });
            d.jobs.push(Job {
                id: task.clone(),
                project: "project".into(),
                state: "Review".into(),
                observations: vec![report],
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        let stamp = folder(&c, &task, None).unwrap();
        folder(&c, &task, Some(&stamp)).unwrap();
        transfer_one(&c, &task, &key, false).unwrap();
        assert!(absent(&build));
        assert_eq!(
            fs::read(&source).unwrap(),
            b"pub fn add(x: u32) -> u32 { x + 1 }"
        );
        transfer_one(&c, &task, &key, true).unwrap();
        assert_eq!(fs::read(build).unwrap(), bytes);
    }

    #[test]
    fn project_renames_and_ordinary_tests_are_not_candidates() {
        let f = project_workspace();
        let observation = Observation::start(&f.home, &f.work);
        fs::rename(
            f.work.join("test.spec.ts"),
            f.work.join("example.tmp.test.ts"),
        )
        .unwrap();
        assert!(observation.finish(true).outputs.is_empty());
        let observation = Observation::start(&f.home, &f.work);
        for name in [
            "regular.test.js",
            "real.tmp.test.backup.js",
            "test_feature.py",
            ".hidden.tmp.spec.ts",
        ] {
            fs::write(f.work.join(name), "keep").unwrap();
        }
        assert!(observation.finish(true).outputs.is_empty());
    }

    fn folder_case() -> (Workspace, Host, String, Vec<String>) {
        let f = project_workspace();
        let c = host(f.home.clone());
        fs::create_dir(f.work.join("build")).unwrap();
        fs::write(f.work.join("build/existing.obj"), "original").unwrap();
        let ob = Observation::start(&f.home, &f.work);
        for name in [
            "build/new.obj",
            "probe.tmp.test.js",
            "permanent.test.js",
            "build/shipping.exe",
            "notes.txt",
        ] {
            fs::write(f.work.join(name), b"written").unwrap();
        }
        fs::write(f.work.join("build/existing.obj"), b"modified").unwrap();
        let r = ob.finish(true);
        assert_eq!(r.outputs.len(), 2);
        let keys = r
            .outputs
            .iter()
            .map(|x| x.token.clone())
            .collect::<Vec<_>>();
        let task = id();
        c.change(|d| {
            d.projects.push(Project {
                id: "one".into(),
                root: f.work.clone(),
                direct: true,
                ..Default::default()
            });
            d.jobs.push(Job {
                id: task.clone(),
                project: "one".into(),
                state: "Review".into(),
                observations: vec![r],
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        assert!(transfer_one(&c, &task, &keys[0], false).is_err());
        let stamp = folder(&c, &task, None).unwrap();
        folder(&c, &task, Some(&stamp)).unwrap();
        (f, c, task, keys)
    }

    #[test]
    fn project_moves_preserve_other_outputs_and_restore_after_restart() {
        use std::io::Write;
        let (f, c, task, keys) = folder_case();
        let adjacent = f.work.with_file_name("neighbor");
        fs::create_dir(&adjacent).unwrap();
        let mut writer = File::create(adjacent.join("probe.tmp.test.js")).unwrap();
        writer.write_all(b"alive").unwrap();
        c.change(|d| {
            d.projects.push(Project {
                id: "two".into(),
                direct: true,
                root: f.work.join("build"),
                ..Default::default()
            });
            d.jobs.push(Job {
                id: id(),
                project: "two".into(),
                state: "Running".into(),
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
        assert!(transfer_one(&c, &task, &keys[0], false).is_err());
        c.change(|d| {
            d.projects[1].root = adjacent.clone();
            Ok(())
        })
        .unwrap();
        let original =
            c.db.lock()
                .unwrap()
                .job(&task)
                .unwrap()
                .folder_check
                .clone();
        for key in &keys {
            transfer_one(&c, &task, key, false).unwrap();
            assert_eq!(
                c.db.lock().unwrap().job(&task).unwrap().folder_check,
                Some(digest(&f.work, None).unwrap())
            );
            assert!(transfer_one(&c, &task, key, false).is_err());
        }
        assert!(absent(&f.work.join("build/new.obj")) && absent(&f.work.join("probe.tmp.test.js")));
        assert_eq!(
            fs::read(f.work.join("build/existing.obj")).unwrap(),
            b"modified"
        );
        for name in ["permanent.test.js", "build/shipping.exe", "notes.txt"] {
            assert_eq!(fs::read(f.work.join(name)).unwrap(), b"written");
        }
        writer.write_all(b" and writing").unwrap();
        drop(writer);
        assert_eq!(
            fs::read(adjacent.join("probe.tmp.test.js")).unwrap(),
            b"alive and writing"
        );
        drop(c);
        let c = host(f.home.clone());
        for key in keys.iter().rev() {
            transfer_one(&c, &task, key, true).unwrap();
        }
        assert_eq!(fs::read(f.work.join("build/new.obj")).unwrap(), b"written");
        assert_eq!(
            fs::read(f.work.join("probe.tmp.test.js")).unwrap(),
            b"written"
        );
        assert_eq!(Some(digest(&f.work, None).unwrap()), original);
        assert_eq!(
            c.db.lock().unwrap().job(&task).unwrap().folder_check,
            original
        );
    }

    #[test]
    fn project_refuses_changed_busy_linked_overlapping_and_unverified_files() {
        for i in 0..13 {
            let (f, c, task, keys) = folder_case();
            let file = f.work.join("build/new.obj");
            let key = &keys[0];
            let mut busy = None;
            match i {
                0 => fs::write(&file, b"changed").unwrap(),
                1 => busy = Some(File::open(&file).unwrap()),
                2 => fs::hard_link(&file, f.home.join("outside")).unwrap(),
                3 => fs::write(f.work.join("build/new.obj:notes"), b"other").unwrap(),
                4 => fs::write(f.work.join("other.txt"), "edit").unwrap(),
                5 => fs::create_dir(f.work.join("build/.git")).unwrap(),
                6 => fs::create_dir(f.work.join(".git")).unwrap(),
                7 => {
                    fs::create_dir(c.dir.join("project-recovery")).unwrap();
                    fs::write(c.dir.join("project-recovery").join(key), "untouched").unwrap()
                }
                _ => c
                    .change(|d| {
                        let j = &mut d.jobs[0];
                        match i {
                            8 => j.folder_check = None,
                            9 => j.observations[0].skipped = 1,
                            10 => j.observations[0].succeeded = false,
                            11 => j.observations[0].outputs[0].relative = "../profile".into(),
                            _ => d.jobs.push(Job {
                                id: id(),
                                project: "one".into(),
                                state: "Queued".into(),
                                after: vec![task.clone()],
                                ..Default::default()
                            }),
                        }
                        Ok(())
                    })
                    .unwrap(),
            }
            assert!(transfer_one(&c, &task, key, false).is_err(), "case {i}");
            drop(busy);
            assert!(file.is_file());
            if i == 7 {
                assert_eq!(
                    fs::read(c.dir.join("project-recovery").join(key)).unwrap(),
                    b"untouched"
                );
            }
        }
    }
    #[test]
    fn project_restore_never_clobbers_or_replays() {
        let (f, c, task, keys) = folder_case();
        let key = &keys[1];
        let original = f.work.join("probe.tmp.test.js");
        let saved = c.dir.join("project-recovery").join(key);
        transfer_one(&c, &task, key, false).unwrap();
        fs::write(&original, b"replacement").unwrap();
        assert!(transfer_one(&c, &task, key, true).is_err());
        assert_eq!(fs::read(&saved).unwrap(), b"written");
        assert_eq!(fs::read(&original).unwrap(), b"replacement");
        fs::rename(&original, f.work.join("kept")).unwrap();
        fs::write(&saved, b"changed").unwrap();
        assert!(transfer_one(&c, &task, key, true).is_err());
        c.change(|d| {
            d.jobs[0].observations[0].outputs[1].location = Location::Restoring;
            Ok(())
        })
        .unwrap();
        let reopened = host(f.home.clone());
        assert_eq!(
            reopened.db.lock().unwrap().jobs[0].observations[0].outputs[1].location,
            Location::Conflict
        );
        assert!(transfer_one(&reopened, &task, key, true).is_err());
        assert!(absent(&original));
        assert_eq!(fs::read(&saved).unwrap(), b"changed");
    }
}
