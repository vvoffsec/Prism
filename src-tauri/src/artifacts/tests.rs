use super::*;
use crate::{git, state::Db};
use std::{sync::Barrier, thread};

#[test]
fn retention_explains_why_consumers_block_the_preview() {
    let mut db = Db::default();
    let mut author = Job {
        id: state::id(),
        state: "Waiting".into(),
        ..Default::default()
    };
    let r = Report {
        complete: true,
        succeeded: true,
        scratch: Some("private".into()),
        scratch_files: 1,
        ..Default::default()
    };
    assert!(r.retention(&author, &db).contains("continuation"));
    author.state = "Review".into();
    assert!(r.retention(&author, &db).contains("acceptance"));
    author.state = "Accepted".into();
    db.jobs.push(Job {
        state: "Running".into(),
        ..Default::default()
    });
    assert!(r.retention(&author, &db).contains("unverified"));
    db.jobs[0].after.push(author.id.clone());
    db.jobs[0].state = "Queued".into();
    assert!(r.retention(&author, &db).contains("dependent"));
    db.jobs[0].state = "Accepted".into();
    db.jobs.push(Job {
        parent: author.id.clone(),
        review: Some(Default::default()),
        ..Default::default()
    });
    assert!(r.retention(&author, &db).contains("Review or fixes"));
    let review = db.jobs[1].review.as_mut().unwrap();
    review.decided = Some(1);
    review.disposition = "Changes requested".into();
    assert!(r.retention(&author, &db).contains("Review or fixes"));
    db.jobs[1].review.as_mut().unwrap().disposition = "Approved".into();
    assert!(r.retention(&author, &db).contains("unverified"));
    author.state = "Failed".into();
    assert!(r.retention(&author, &db).contains("failed"));
}

#[test]
fn links_are_never_traversed_even_when_the_scratch_root_is_redirected() {
    let d = tempfile::tempdir().unwrap();
    let home = dunce::canonicalize(d.path()).unwrap();
    let other = home.join("other");
    let work = home.join("workspace");
    fs::create_dir(&other).unwrap();
    fs::create_dir(&work).unwrap();
    fs::write(other.join("external.txt"), "keep").unwrap();
    let script = r#"
        $ErrorActionPreference='Stop'
        $target=(Get-Item -LiteralPath other).FullName
        foreach ($link in 'workspace/link','scratch') {
            New-Item -ItemType Junction -Path $link -Target $target | Out-Null
        }
    "#;
    let status = git::hidden(
        PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe"),
    )
    .current_dir(&home)
    .args(["-NoProfile", "-NonInteractive", "-Command", script])
    .status()
    .unwrap();
    assert!(status.success());
    let obs = Observation::start(&home, &work);
    assert!(obs.report.scratch.is_none() && obs.before.files.is_empty());
    assert!(obs.finish(true).skipped > 0);
    assert_eq!(fs::read_dir(&other).unwrap().count(), 1);
    assert_eq!(fs::read(other.join("external.txt")).unwrap(), b"keep");
}

#[test]
fn overlapping_folders_queue_but_a_separate_folder_can_start() {
    let mut d = Db::default();
    for (index, path) in [r"C:\workspace", r"C:\workspace\child", r"C:\other"]
        .iter()
        .enumerate()
    {
        let id = index.to_string();
        d.projects.push(state::Project {
            id: id.clone(),
            root: path.into(),
            direct: true,
            limit: 1,
            ..Default::default()
        });
        d.jobs.push(Job {
            id: id.clone(),
            project: id,
            state: if index == 0 { "Running" } else { "Queued" }.into(),
            ..Default::default()
        });
    }
    assert_eq!(d.next().as_deref(), Some("2"));
    d.jobs[0].state = "Review".into();
    assert_eq!(d.next().as_deref(), Some("1"));
    d.jobs[1].state = "Approval".into();
    d.jobs[0].state = "Queued".into();
    assert_eq!(d.next().as_deref(), Some("2"));
}

#[test]
fn samples_are_bounded_and_external_edits_are_never_claimed() {
    let d = tempfile::tempdir().unwrap();
    let home = dunce::canonicalize(d.path()).unwrap();
    let root = home.join("folder");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("old.txt"), "old").unwrap();
    let obs = Observation::start(&home, &root);
    fs::rename(root.join("old.txt"), root.join("renamed.txt")).unwrap();
    fs::hard_link(root.join("renamed.txt"), root.join("linked.txt")).unwrap();
    for n in 0..20 {
        fs::write(root.join(format!("edit-{n}.txt")), "outside change").unwrap();
    }
    let r = obs.finish(true);
    assert_eq!((r.added, r.missing, r.scratch_files), (22, 1, 0));
    assert_eq!(r.samples.len(), MAX_SAMPLES);
    assert_eq!(fs::read(root.join("linked.txt")).unwrap(), b"old");
    assert_eq!(fs::read_dir(root).unwrap().count(), 22);
}

fn four_workers(git_mode: bool) {
    let d = tempfile::tempdir().unwrap();
    let home = dunce::canonicalize(d.path()).unwrap();
    let repo = home.join("original");
    let profile = home.join("profile");
    fs::create_dir(&repo).unwrap();
    fs::create_dir(&profile).unwrap();
    fs::write(repo.join("source.txt"), "base").unwrap();
    if git_mode {
        git::run(&repo, &["init", "-b", "main"]).unwrap();
        fs::write(repo.join(".gitignore"), "build/\n.env\n").unwrap();
        git::run(&repo, &["add", "."]).unwrap();
        git::run(
            &repo,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-m",
                "base",
            ],
        )
        .unwrap();
        fs::write(repo.join("source.txt"), "staged").unwrap();
        git::run(&repo, &["add", "source.txt"]).unwrap();
    }
    fs::write(repo.join("source.txt"), "private").unwrap();
    let roots: Vec<_> = (0..4)
        .map(|i| {
            let path = home.join(format!("work {i} é"));
            if git_mode {
                git::add(
                    &repo,
                    &path,
                    &format!("prism/worker-{i}"),
                    &git::head(&repo).unwrap(),
                )
                .unwrap();
            } else {
                fs::create_dir(&path).unwrap();
                fs::write(path.join("source.txt"), "base").unwrap();
            }
            fs::write(path.join(".env"), "keep").unwrap();
            fs::create_dir(path.join("build")).unwrap();
            fs::write(path.join("build/existing.bin"), "original").unwrap();
            path
        })
        .collect();
    let ready = Barrier::new(4);
    let reports = thread::scope(|scope| {
        let handles: Vec<_> = roots
            .iter()
            .enumerate()
            .map(|(i, root)| {
                let profile = &profile;
                let ready = &ready;
                scope.spawn(move || {
                    ready.wait();
                    let mut job = Job::default();
                    let turn = Observation::start(profile, root);
                    turn.report.record(&mut job);
                    let scratch = turn.report.scratch.as_ref().unwrap();
                    let mut child = Command::new("unused");
                    environment(&mut child, &job);
                    assert!(child
                        .get_envs()
                        .any(|(k, v)| k == "PRISM_SCRATCH" && v == Some(scratch.as_os_str())));
                    fs::write(scratch.join("probe.log"), format!("run-{i}")).unwrap();
                    fs::write(root.join("source.txt"), format!("changed-{i}")).unwrap();
                    fs::write(root.join("build/test.tmp"), format!("temp-{i}")).unwrap();
                    fs::write(root.join("regression.spec.ts"), "durable").unwrap();
                    turn.finish(i != 2)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    let mut attempts = std::collections::HashSet::new();
    for (i, (root, r)) in roots.iter().zip(reports).enumerate() {
        assert!(r.complete && r.succeeded == (i != 2));
        assert!(attempts.insert(r.attempt));
        assert_eq!((r.scratch_files, r.scratch_bytes), (1, 5));
        assert_eq!(r.output_hints, 1);
        assert_eq!(
            (r.added, r.changed, r.missing, r.skipped),
            (2, 1, 0, 0),
            "{:?}",
            r.samples
        );
        assert!(r
            .samples
            .iter()
            .all(|s| !s.contains(".env") && !s.contains("existing.bin")));
        assert_eq!(
            fs::read_to_string(r.scratch.unwrap().join("probe.log")).unwrap(),
            format!("run-{i}")
        );
        assert_eq!(
            fs::read_to_string(root.join("source.txt")).unwrap(),
            format!("changed-{i}")
        );
        assert_eq!(
            fs::read_to_string(root.join("build/test.tmp")).unwrap(),
            format!("temp-{i}")
        );
        assert_eq!(
            fs::read(root.join("build/existing.bin")).unwrap(),
            b"original"
        );
        assert_eq!(
            fs::read(root.join("regression.spec.ts")).unwrap(),
            b"durable"
        );
        assert_eq!(fs::read(root.join(".env")).unwrap(), b"keep");
        if git_mode {
            git::verify(&repo, root, &format!("prism/worker-{i}")).unwrap();
        } else {
            assert!(!root.join(".git").exists());
        }
    }
    assert_eq!(fs::read(repo.join("source.txt")).unwrap(), b"private");
    if git_mode {
        assert_eq!(git::run(&repo, &["show", ":source.txt"]).unwrap(), "staged");
    }
}
#[test]
fn worktree_workers_keep_ignored_files_and_private_builds() {
    four_workers(true)
}
#[test]
fn folder_workers_keep_identical_names_separate() {
    four_workers(false)
}

#[test]
fn interrupted_turn_stays_incomplete_and_replies_get_fresh_storage() {
    let profile = tempfile::tempdir().unwrap();
    let home = dunce::canonicalize(profile.path()).unwrap();
    let work = home.join("plain");
    fs::create_dir(&work).unwrap();
    let mut d = Db::open(&home).unwrap();
    let mut job = Job {
        id: state::id(),
        state: "Running".into(),
        ..Default::default()
    };
    let turn = Observation::start(&home, &work);
    let original = turn.report.scratch.as_ref().unwrap().join("trace.log");
    fs::write(&original, "evidence").unwrap();
    turn.report.record(&mut job);
    d.jobs.push(job);
    d.save(&home).unwrap();
    let mut d = Db::open(&home).unwrap();
    let job = &mut d.jobs[0];
    assert_eq!(job.state, "Interrupted");
    assert!(!job.observations[0].complete);
    for _ in 0..MAX_REPORTS + 2 {
        let next = Observation::start(&home, &work);
        assert_ne!(next.report.scratch, turn.report.scratch);
        next.finish(true).record(job);
    }
    assert_eq!(job.observations.len(), MAX_REPORTS);
    assert_eq!(fs::read(original).unwrap(), b"evidence");
    let saved = job.observations[0].attempt.clone();
    job.observations[0].cleanup.location = cleanup::Location::Quarantined;
    for _ in 0..MAX_REPORTS + 2 {
        Observation::start(&home, &work).finish(true).record(job);
    }
    assert_eq!(job.observations.len(), MAX_REPORTS + 1);
    assert_eq!(job.observations[0].attempt, saved);
}
#[test]
fn partial_inventory_and_unavailable_scratch_do_not_invent_ownership() {
    let d = tempfile::tempdir().unwrap();
    let home = dunce::canonicalize(d.path()).unwrap();
    fs::write(home.join("scratch"), "occupied").unwrap();
    let work = home.join("workspace");
    fs::create_dir(&work).unwrap();
    fs::create_dir(work.join("node_modules")).unwrap();
    let mut turn = Observation::start(&home, &work);
    assert!(turn.report.scratch.is_none());
    turn.before.truncated = true;
    fs::write(work.join("new.txt"), "unknown").unwrap();
    let r = turn.finish(false);
    assert!(r.skipped > 0 && !r.succeeded && r.added == 0);
    assert_eq!(fs::read(home.join("scratch")).unwrap(), b"occupied");
    assert_eq!(fs::read(work.join("new.txt")).unwrap(), b"unknown");
}
