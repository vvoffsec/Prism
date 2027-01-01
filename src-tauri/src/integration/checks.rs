//! A confirmed command is single-use. Save its scratch location before spawning,
//! then retain only bounded observations and the proof for this exact checkout.
use crate::completion::Suite;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestCommand {
    pub suite: Suite,
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    pub manifest: Option<String>,
    pub head: String,
    pub tree: String,
    pub snapshot: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    pub command: TestCommand,
    #[serde(default)]
    pub admitted_revision: u64,
    pub started: u64,
    pub scratch: PathBuf,
    pub scratch_files: usize,
    pub scratch_bytes: u64,
    pub samples: Vec<String>,
    pub skipped: usize,
    pub complete: bool,
    pub exit: Option<i32>,
    pub count: u64,
    pub summary: String,
    pub(super) verified: bool,
}

#[cfg(not(feature = "webview"))]
pub use native::*;

#[cfg(not(feature = "webview"))]
mod native {
    use super::*;
    use crate::{
        artifacts::Observation,
        completion,
        core::Core,
        git::{self, Git},
        integration::{capture, merge, operations::Operation, Candidate, Phase},
        review::diff::Snapshot,
        state::Project,
        Result,
    };
    use std::{path::Path, sync::atomic::AtomicBool};

    fn command(c: &Candidate, manifest: Option<&Path>) -> Result<TestCommand> {
        let checkout = c.checkout.as_ref().ok_or("Missing combined checkout.")?;
        let manifest = manifest
            .map(git::path)
            .transpose()?
            .map(|s| s.replace('\\', "/"));
        if let Some(path) = &manifest {
            if path.starts_with('-')
                || path.len() > 32767
                || path.contains(':')
                || path.split('/').any(|s| matches!(s, "" | "." | ".."))
                || path.rsplit('/').next() != Some("Cargo.toml")
            {
                return Err("Choose a relative Cargo.toml inside this checkout.".into());
            }
        }
        Ok(TestCommand {
            suite: c.suite,
            argv: completion::suite_argv(c.suite, manifest.as_deref())?,
            cwd: checkout.path.clone(),
            manifest,
            head: checkout.commit.clone(),
            tree: checkout.tree.clone(),
            snapshot: checkout.snapshot.clone(),
        })
    }

    // This comparison is also used under the database lock. Disk validation
    // belongs in preview and inspect, off the UI thread.
    pub(crate) fn validate_command(c: &Candidate, approved: &TestCommand) -> Result<()> {
        if &command(c, approved.manifest.as_deref().map(Path::new))? != approved {
            return Err("Test command or checkout changed. Preview again.".into());
        }
        Ok(())
    }

    pub fn preview(c: &Candidate, manifest: Option<&Path>) -> Result<TestCommand> {
        let cmd = command(c, manifest)?;
        if cmd.suite == Suite::Cargo {
            let path = cmd.manifest.as_deref().unwrap_or("Cargo.toml");
            let stop = AtomicBool::new(false);
            if !capture::tree(Git::new(&cmd.cwd, &stop), &cmd.tree)?.contains_key(path)
                || capture::regular(&cmd.cwd, path)?.is_none()
            {
                return Err("Choose a tracked Cargo.toml inside this checkout.".into());
            }
        }
        Ok(cmd)
    }

    pub fn inspect(core: &Core, c: &Candidate, stop: &AtomicBool) -> Result<Snapshot> {
        capture::recheck_with(core, c, stop)?;
        let snap = merge::inspect_with(core, c, stop)?;
        let checkout = c.checkout.as_ref().ok_or("Missing combined checkout.")?;
        let git = Git::new(&checkout.path, stop);
        completion::check_patch(git, &c.base, &snap)?;
        // Node discovers ignored tests, and ignored Cargo configuration can
        // affect a build. Keep extra files for inspection, never delete them.
        if !git
            .text(&[
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "-z",
            ])?
            .is_empty()
        {
            return Err(
                "Inspect ignored files in the combined checkout before testing again.".into(),
            );
        }
        Ok(snap)
    }

    // One atomic comparison both claims the run and prevents a stale result
    // from replacing a newer intent, even if the caller kept an old clone.
    fn record(core: &Core, c: &Candidate, check: &CheckResult) -> Result<()> {
        core.change(|db| {
            let intent = c.intent.as_ref().ok_or("No active test command.")?;
            if db.closing
                || db.candidates.get(&c.id) != Some(c)
                || db.integrating.get(&c.id) != Some(&intent.id)
                || intent.revision != c.revision
            {
                return Err("Test reservation changed.".into());
            }
            c.validate_sources(db)?;
            if !check.complete
                && db.project(&c.project)?.completion_policy_revision >= intent.revision
            {
                return Err("Test policy changed before launch. Confirm again.".into());
            }
            db.candidates.get_mut(&c.id).unwrap().check = Some(check.clone());
            Ok(())
        })
    }

    pub fn run(
        core: &Core,
        c: &Candidate,
        manifest: Option<&Path>,
        stop: &AtomicBool,
    ) -> Result<CheckResult> {
        let Some(Operation::Test(approved)) = c.intent.as_ref().map(|i| &i.op) else {
            return Err("Confirm a test command first.".into());
        };
        if c.check.is_some() || &command(c, manifest)? != approved {
            return Err("This test command changed or already ran.".into());
        }
        inspect(core, c, stop)?;
        // The full checkout inspection verifies every tracked file and
        // rejects both reparse traversal and hidden index flags.
        if &preview(c, manifest)? != approved {
            return Err("Test command changed. Preview again.".into());
        }
        let mut observation = Observation::start(&core.dir, &approved.cwd);
        observation.report.cleanup.tests = true;
        let mut check = CheckResult {
            command: approved.clone(),
            admitted_revision: c.revision,
            scratch: observation
                .report
                .scratch
                .clone()
                .ok_or("Private test storage is unavailable.")?,
            started: observation.report.at,
            scratch_files: 0,
            scratch_bytes: 0,
            samples: Vec::new(),
            skipped: 0,
            complete: false,
            exit: None,
            count: 0,
            verified: false,
            summary: "Tests started. No verified result yet.".into(),
        };
        record(core, c, &check)?;
        let mut running = c.clone();
        running.check = Some(check.clone());
        let outcome = completion::run_suite(
            &approved.cwd,
            approved.suite,
            stop,
            Some(&check.scratch),
            approved.manifest.as_deref(),
            completion::SUITE_TIMEOUT,
        );
        let after = inspect(core, &running, stop);
        let summary = match outcome {
            Ok((code, count)) => {
                check.exit = Some(code);
                check.count = count;
                check.verified = code == 0 && count > 0 && after.is_ok();
                match after {
                    Err(reason) => format!("Exit {code}. Checkout verification failed. {reason}"),
                    Ok(_) if code == 0 => format!("{count} passed · Exit 0"),
                    Ok(_) => format!("Exit {code}"),
                }
            }
            Err(reason) => reason,
        };
        check.summary = summary.chars().take(600).collect();
        let report = observation.finish(check.verified);
        check.complete = report.complete;
        check.scratch_files = report.scratch_files;
        check.scratch_bytes = report.scratch_bytes;
        check.samples = report.samples;
        check.skipped = report.skipped;
        record(core, &running, &check)?;
        Ok(check)
    }

    // State-only gate. Pair with fresh inspection at each publication boundary.
    pub fn passed(c: &Candidate, p: &Project) -> Result<()> {
        let check = c.check.as_ref().ok_or("Run the combined tests first.")?;
        if c.phase != Phase::Inspectable
            || c.intent
                .as_ref()
                .is_some_and(|i| matches!(i.op, Operation::Test(_)))
            || p.direct
            || c.project != p.id
            || c.root != p.root
            || c.common != p.common
            || c.routing_revision != p.routing.revision
            || c.require_review != p.require_review
            || c.suite != p.suite
            || check.admitted_revision <= p.completion_policy_revision
            || p.suite == Suite::Off
            || !check.complete
            || !check.verified
            || check.exit != Some(0)
            || check.count == 0
        {
            return Err(
                "Passing tests on this exact combined checkout and policy are required.".into(),
            );
        }
        validate_command(c, &check.command)
    }
}

#[cfg(all(test, not(feature = "webview")))]
pub(crate) mod integration_checks {
    use super::*;
    use crate::{
        completion::{self, Suite},
        err, git,
        integration::{
            capture::integration_capture::Fixture,
            merge::integration_merge::{combine, pair, start},
            operations::{self, Operation},
            Candidate, Phase,
        },
        state::Db,
        Result,
    };
    use std::{
        fs,
        path::Path,
        sync::atomic::{AtomicBool, Ordering},
    };

    fn current(f: &Fixture, c: &Candidate) -> Candidate {
        f.core.db.lock().unwrap().candidates[&c.id].clone()
    }

    fn configured(f: &Fixture, suite: Suite) -> Result<Candidate> {
        f.core.db.lock().unwrap().projects[0].suite = suite;
        combine(f, &f.capture(&f.preview()?)?)
    }

    fn test(f: &Fixture, c: &Candidate, manifest: Option<&Path>) -> Result<Candidate> {
        let c = start(&f.core, c, Operation::Test(preview(c, manifest)?))?;
        let stop = f.core.active.lock().unwrap()[&c.id].stop.clone();
        let result = run(&f.core, &c, manifest, &stop);
        operations::finish(&f.core, &c.id, c.intent.as_ref().unwrap(), result.map(drop))?;
        Ok(current(f, &c))
    }

    fn node_fixture(contract: &str) -> Result<(Fixture, Candidate)> {
        let f = Fixture::with_files(
            &[&["left.cjs"], &["right.cjs"]],
            &[
                ("left.cjs", "module.exports=false\n"),
                ("right.cjs", "module.exports=false\n"),
                ("contract.test.cjs", contract),
                ("package.json", "{}"),
            ],
        )?;
        f.write(0, "left.cjs", "module.exports=true\n");
        f.write(1, "right.cjs", "module.exports=true\n");
        let c = configured(&f, Suite::Node)?;
        Ok((f, c))
    }

    pub fn passing() -> Result<(Fixture, Candidate)> {
        let (f, c) = node_fixture(
            r#"
            const fs=require('node:fs'),path=require('node:path');
            require('node:test')('both fixes',()=>{
                require('node:assert')(require('./left.cjs') && require('./right.cjs'));
                const state=JSON.parse(fs.readFileSync(path.resolve(process.env.PRISM_SCRATCH,'../../state.json')));
                const candidate=state.candidates[path.basename(process.cwd())];
                require('node:assert')(candidate.intent && !candidate.check.complete);
                require('node:assert').equal(candidate.check.scratch,process.env.PRISM_SCRATCH);
                fs.writeFileSync(path.join(process.env.PRISM_SCRATCH,'proof'),'retained');
                console.log('private output marker');
            });
        "#,
        )?;
        let c = test(&f, &c, None)?;
        Ok((f, c))
    }

    #[test]
    fn disjoint_contract_fails_only_together_preserving_workers() -> Result<()> {
        let (f, c) = node_fixture(
            r#"
            require('node:test')('contract',()=>{
                require('node:assert')(!(require('./left.cjs') && require('./right.cjs')));
            });
        "#,
        )?;
        let run_node = |wt: &Path| -> Result<bool> {
            let result = completion::run_suite(
                wt,
                Suite::Node,
                &AtomicBool::new(false),
                None,
                None,
                completion::SUITE_TIMEOUT,
            )?;
            Ok(result.0 == 0 && result.1 > 0)
        };
        let base_ok = run_node(&f.original)?;
        let left_ok = run_node(&f.wt(0))?;
        let right_ok = run_node(&f.wt(1))?;
        let jobs = || serde_json::to_value(&f.core.db.lock().unwrap().jobs).unwrap();
        let before = jobs();
        let indexes = || {
            [&f.repo, &f.original, &f.wt(0), &f.wt(1)].map(|wt| {
                let dir = git::run(wt, &["rev-parse", "--absolute-git-dir"]).unwrap();
                fs::read(Path::new(&dir).join("index")).unwrap()
            })
        };
        let before_indexes = indexes();
        let c = test(&f, &c, None)?;
        let combined_ok = passed(&c, &f.core.db.lock().unwrap().projects[0]).is_ok();
        assert_eq!(
            [base_ok, left_ok, right_ok, combined_ok],
            [true, true, true, false]
        );
        assert_eq!(c.check.as_ref().unwrap().exit, Some(1));
        assert_eq!(before, jobs());
        assert_eq!(indexes(), before_indexes);
        assert_eq!(
            fs::read_to_string(f.repo.join("a.txt")).unwrap(),
            "dirty user checkout\n"
        );
        assert_eq!(
            fs::read_to_string(f.wt(0).join("left.cjs")).unwrap(),
            "module.exports=true\n"
        );
        Ok(())
    }

    #[test]
    fn success_is_bound_to_preview_policy_and_one_run_only() -> Result<()> {
        let (f, c) = passing()?;
        let mut project = f.core.db.lock().unwrap().projects[0].clone();
        passed(&c, &project)?;
        let check = c.check.as_ref().unwrap();
        assert_eq!(
            check.command.argv,
            ["node", "--test", "--test-reporter=tap"]
        );
        assert_eq!(check.count, 1);
        assert!(check.scratch.join("proof").is_file());
        assert!(!fs::read_to_string(f.core.dir.join("state.json"))
            .unwrap()
            .contains("private output marker"));
        passed(&Db::open(&f.core.dir)?.candidates[&c.id], &project)?;
        project.suite = Suite::Off;
        assert!(passed(&c, &project).is_err());
        project.suite = Suite::Node;
        let mut edited = c.clone();
        edited.check.as_mut().unwrap().command.argv.pop();
        assert!(passed(&edited, &project).is_err());
        edited = c.clone();
        edited.checkout.as_mut().unwrap().tree = "f".repeat(40);
        assert!(passed(&edited, &project).is_err());
        let mut changed = preview(&c, None)?;
        changed.argv.push("--watch".into());
        assert!(start(&f.core, &c, Operation::Test(changed)).is_err());
        let c = start(&f.core, &c, Operation::Test(preview(&c, None)?))?;
        assert!(c.check.is_none());
        let recovered = Db::open(&f.core.dir)?;
        assert_eq!(recovered.candidates[&c.id].phase, Phase::Interrupted);
        assert!(passed(&recovered.candidates[&c.id], &project).is_err());
        let stop = f.core.active.lock().unwrap()[&c.id].stop.clone();
        stop.store(true, Ordering::Release);
        let result = run(&f.core, &c, None, &stop);
        assert!(result.is_err());
        assert!(
            operations::finish(&f.core, &c.id, c.intent.as_ref().unwrap(), result.map(drop))
                .is_err()
        );
        let stopped = current(&f, &c);
        assert_eq!(stopped.phase, Phase::Stopped);
        assert!(passed(&stopped, &project).is_err());
        Ok(())
    }

    #[test]
    fn restored_policy_cannot_revive_a_completed_check() -> Result<()> {
        let (f, c) = passing()?;
        let scratch = &c.check.as_ref().unwrap().scratch;
        {
            let db = f.core.db.lock().unwrap();
            passed(&c, db.project(&c.project)?)?;
        }
        for _ in 0..2 {
            f.core
                .change(|db| db.cycle_completion_policy(&c.project, true))?;
        }
        let restored = Db::open(&f.core.dir)?;
        let saved = &restored.candidates[&c.id];
        let p = restored.project(&c.project)?;
        assert_eq!(p.require_review, c.require_review);
        assert!(passed(saved, p).is_err());
        assert_eq!(&saved.check.as_ref().unwrap().scratch, scratch);
        assert!(scratch.join("proof").is_file());
        inspect(&f.core, saved, &AtomicBool::new(false))?;
        Ok(())
    }

    fn during_node_test(
        on_ready: impl FnOnce(&Fixture, &Candidate, &Path) -> Result<()>,
    ) -> Result<(Fixture, Candidate, CheckResult)> {
        let (f, c) = node_fixture(
            r#"
            const fs=require('node:fs'), path=require('node:path');
            require('node:test')('wait for the host',async()=>{
                const file=name=>path.join(process.env.PRISM_SCRATCH,name);
                fs.writeFileSync(file('ready'),'ready');
                for(let i=0;i<600 && !fs.existsSync(file('continue'));i++)
                    await new Promise(done=>setTimeout(done,50));
                require('node:assert')(fs.existsSync(file('continue')));
            });
        "#,
        )?;
        let c = start(&f.core, &c, Operation::Test(preview(&c, None)?))?;
        let stop = f.core.active.lock().unwrap()[&c.id].stop.clone();
        let result = std::thread::scope(|threads| -> Result<CheckResult> {
            let worker = threads.spawn(|| run(&f.core, &c, None, &stop));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
            while !worker.is_finished() {
                if std::time::Instant::now() >= deadline {
                    f.core.stop(&c.id)?;
                    return Err("Node did not signal readiness in time.".into());
                }
                if let Some(check) = current(&f, &c).check {
                    if check.scratch.join("ready").exists() {
                        on_ready(&f, &c, &check.scratch)?;
                        return worker.join().unwrap();
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            worker.join().unwrap()?;
            Err("Node exited before signaling readiness.".into())
        })?;
        Ok((f, c, result))
    }

    #[test]
    fn stop_during_node_test_releases_slot_and_stays_stopped_on_restart() -> Result<()> {
        let (f, c, result) = during_node_test(|f, c, _| f.core.stop(&c.id))?;
        assert_eq!(result.summary, "Test run cancelled.");
        assert!(!result.verified);
        assert!(operations::finish(&f.core, &c.id, c.intent.as_ref().unwrap(), Ok(())).is_err());
        assert!(!f.core.active.lock().unwrap().contains_key(&c.id));
        assert!(!f.core.db.lock().unwrap().integrating.contains_key(&c.id));
        let db = Db::open(&f.core.dir)?;
        let saved = &db.candidates[&c.id];
        assert_eq!(saved.phase, Phase::Stopped);
        assert!(saved.intent.is_none());
        assert_eq!(saved.check.as_ref(), Some(&result));
        assert!(passed(saved, db.project(&c.project)?).is_err());
        Ok(())
    }

    #[test]
    fn restored_policy_during_tests_invalidates_the_run_and_releases_its_slot() -> Result<()> {
        let (f, c, result) = during_node_test(|f, c, scratch| {
            for _ in 0..3 {
                f.core
                    .change(|db| db.cycle_completion_policy(&c.project, false))?;
            }
            fs::write(scratch.join("continue"), "continue").map_err(err)
        })?;
        assert_eq!((result.exit, result.count), (Some(0), 1));
        let finished = operations::finish(&f.core, &c.id, c.intent.as_ref().unwrap(), Ok(()));
        assert!(finished.is_err());
        assert!(!f.core.active.lock().unwrap().contains_key(&c.id));
        assert!(!f.core.db.lock().unwrap().integrating.contains_key(&c.id));
        let db = Db::open(&f.core.dir)?;
        let saved = &db.candidates[&c.id];
        assert_eq!(db.project(&c.project)?.suite, Suite::Node);
        assert_eq!(saved.check.as_ref().unwrap().scratch, result.scratch);
        assert!(saved.intent.is_none());
        assert!(passed(saved, db.project(&c.project)?).is_err());
        let inspecting = start(&f.core, saved, Operation::Inspect)?;
        let result = inspect(&f.core, &inspecting, &AtomicBool::new(false));
        operations::finish(
            &f.core,
            &c.id,
            inspecting.intent.as_ref().unwrap(),
            result.map(drop),
        )?;
        assert!(passed(&current(&f, &c), db.project(&c.project)?).is_err());
        Ok(())
    }

    #[test]
    fn hidden_edits_prevent_launch_for_both_index_flags() -> Result<()> {
        let (f, c) = node_fixture("require('node:fs').writeFileSync('ran','bad')\n")?;
        let wt = &c.checkout.as_ref().unwrap().path;
        let c = start(&f.core, &c, Operation::Test(preview(&c, None)?))?;
        let stop = f.core.active.lock().unwrap()[&c.id].stop.clone();
        for flag in ["assume-unchanged", "skip-worktree"] {
            git::run(wt, &["update-index", &format!("--{flag}"), "left.cjs"])?;
            fs::write(wt.join("left.cjs"), "module.exports=false\n").unwrap();
            assert!(git::run(wt, &["status", "--porcelain"])?.is_empty());
            let problem = run(&f.core, &c, None, &stop).unwrap_err();
            assert!(problem.contains("hidden"), "{problem}");
            assert!(!wt.join("ran").exists());
            assert_eq!(
                fs::read_to_string(wt.join("left.cjs")).unwrap(),
                "module.exports=false\n"
            );
            git::run(wt, &["update-index", &format!("--no-{flag}"), "left.cjs"])?;
        }
        operations::finish(
            &f.core,
            &c.id,
            c.intent.as_ref().unwrap(),
            Err("Hidden edit".into()),
        )
        .unwrap_err();
        Ok(())
    }

    #[test]
    fn cargo_requires_the_approved_tracked_relative_manifest() -> Result<()> {
        let f = Fixture::with_files(
            &[&["a.txt"], &["b.txt"]],
            &[
                (
                    "nested crate/Cargo.toml",
                    "[package]\nname=\"fruit\"\nversion=\"0.1.0\"\nedition=\"2021\"\n[workspace]\n",
                ),
                (
                    "nested crate/Cargo.lock",
                    "version = 4\n[[package]]\nname = \"fruit\"\nversion = \"0.1.0\"\n",
                ),
                (
                    "nested crate/src/lib.rs",
                    "#[test] fn fruit(){assert_eq!(2+2,4);}\n",
                ),
            ],
        )?;
        f.write(0, "a.txt", "one\n");
        f.write(1, "b.txt", "two\n");
        let c = configured(&f, Suite::Cargo)?;
        let wt = &c.checkout.as_ref().unwrap().path;
        for invalid in ["../Cargo.toml", "nested crate/../Cargo.toml", "a.txt"] {
            assert!(preview(&c, Some(Path::new(invalid))).is_err());
        }
        let manifest = Path::new("nested crate/Cargo.toml");
        assert!(preview(&c, Some(&wt.join(manifest))).is_err());
        fs::create_dir(wt.join("ignored")).unwrap();
        fs::write(wt.join("ignored/Cargo.toml"), "[workspace]").unwrap();
        assert!(preview(&c, Some(Path::new("ignored/Cargo.toml"))).is_err());
        fs::remove_file(wt.join("ignored/Cargo.toml")).unwrap();
        let command = preview(&c, Some(manifest))?;
        assert_eq!(command.cwd, *wt);
        assert_eq!(
            command.argv,
            [
                "cargo",
                "test",
                "--locked",
                "--offline",
                "--manifest-path",
                "nested crate/Cargo.toml"
            ]
        );
        let running = start(&f.core, &c, Operation::Test(command))?;
        let stop = f.core.active.lock().unwrap()[&c.id].stop.clone();
        assert!(run(&f.core, &running, None, &stop).is_err());
        let proof = run(&f.core, &running, Some(manifest), &stop)?;
        assert_eq!((proof.exit, proof.count), (Some(0), 1), "{}", proof.summary);
        assert!(proof.scratch.join("target").is_dir());
        assert!(!wt.join("nested crate/target").exists());
        assert!(run(&f.core, &running, Some(manifest), &stop).is_err());
        assert!(passed(
            &Db::open(&f.core.dir)?.candidates[&c.id],
            &f.core.db.lock().unwrap().projects[0]
        )
        .is_err());
        operations::finish(&f.core, &c.id, running.intent.as_ref().unwrap(), Ok(()))?;
        passed(&current(&f, &c), &f.core.db.lock().unwrap().projects[0])?;
        Ok(())
    }

    #[test]
    fn no_suite_allows_only_built_in_inspection() -> Result<()> {
        let (f, c) = pair()?;
        inspect(&f.core, &c, &AtomicBool::new(false))?;
        assert!(preview(&c, None).is_err());
        assert!(passed(&c, &f.core.db.lock().unwrap().projects[0]).is_err());
        Ok(())
    }

    #[test]
    fn built_in_checks_reject_a_clean_commit_with_bad_patch_whitespace() -> Result<()> {
        let f = Fixture::pair()?;
        f.write(0, "a.txt", "bad whitespace \n");
        let c = configured(&f, Suite::Off)?;
        let result = inspect(&f.core, &c, &AtomicBool::new(false));
        assert!(result
            .err()
            .is_some_and(|problem| problem.contains("patch check")));
        Ok(())
    }

    #[test]
    fn zero_passes_cannot_verify_a_combination() -> Result<()> {
        let f = Fixture::pair()?;
        let c = configured(&f, Suite::Node)?;
        let c = test(&f, &c, None)?;
        assert!(passed(&c, &f.core.db.lock().unwrap().projects[0]).is_err());
        assert!(c
            .check
            .as_ref()
            .unwrap()
            .summary
            .contains("no passing tests"));
        let wt = &c.checkout.as_ref().unwrap().path;
        fs::create_dir(wt.join("ignored")).unwrap();
        fs::write(
            wt.join("ignored/fake.test.cjs"),
            "require('node:test')('fake',()=>{})\n",
        )
        .unwrap();
        assert!(test(&f, &c, None)
            .err()
            .is_some_and(|reason| reason.contains("ignored")));
        assert!(wt.join("ignored/fake.test.cjs").is_file());
        Ok(())
    }

    #[test]
    fn ignored_artifacts_from_tests_remain_unverified() -> Result<()> {
        let (f, c) = node_fixture(
            "require('node:test')('write',()=>require('node:fs').writeFileSync('ignored','unexpected'))\n"
        )?;
        let c = test(&f, &c, None)?;
        assert!(passed(&c, &f.core.db.lock().unwrap().projects[0]).is_err());
        assert!(c.check.as_ref().unwrap().summary.contains("ignored"));
        assert_eq!(
            fs::read_to_string(c.checkout.unwrap().path.join("ignored")).unwrap(),
            "unexpected"
        );
        Ok(())
    }

    #[test]
    fn test_mutation_is_preserved_and_blocks_success() -> Result<()> {
        let (f, c) = node_fixture(
            "require('node:test')('change',()=>require('node:fs').writeFileSync('a.txt','unexpected'))\n"
        )?;
        let c = test(&f, &c, None)?;
        assert!(passed(&c, &f.core.db.lock().unwrap().projects[0]).is_err());
        let wt = &c.checkout.as_ref().unwrap().path;
        assert_eq!(fs::read_to_string(wt.join("a.txt")).unwrap(), "unexpected");
        assert!(!c.check.unwrap().summary.is_empty());
        Ok(())
    }

    #[test]
    fn synthetic_panel_can_check_both_repairs_and_the_held_priority() -> Result<()> {
        let dir = tempfile::tempdir().map_err(err)?;
        let roots = ["base", "pack", "schedule", "both"].map(|n| dir.path().join(n));
        for (n, wt) in roots.iter().enumerate() {
            fs::create_dir(wt).unwrap();
            for (name, source) in [
                ("carton", "(n,s)=>({full:Math.floor(n/s),loose:n%s})"),
                (
                    "manifest",
                    "(n,s)=>({full:Math.floor(n/s),loose:n%s,boxes:Math.ceil(n/s)})",
                ),
                ("clock", "t=>((t%1440)+1440)%1440"),
                ("window", "(t,s,e)=>((t-s)%1440+1440)%1440<(e-s+1440)%1440"),
                ("priority", "()=>0"),
            ] {
                let source = match name {
                    "carton" | "manifest" if n & 1 == 0 => "()=>({})",
                    "clock" | "window" if n & 2 == 0 => "()=>false",
                    _ => source,
                };
                fs::write(
                    wt.join(format!("{name}.cjs")),
                    format!("module.exports={source}\n"),
                )
                .unwrap();
            }
        }
        let run_panel = |roots: &[std::path::PathBuf]| -> Result<bool> {
            Ok(git::hidden(git::binary("node")?)
                .arg(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../tests/live/panel-check.cjs"
                ))
                .args(roots)
                .output()
                .map_err(err)?
                .status
                .success())
        };
        assert!(run_panel(&roots[..3])?);
        assert!(run_panel(&roots)?);
        fs::write(roots[3].join("priority.cjs"), "changed").unwrap();
        assert!(!run_panel(&roots)?);
        fs::write(roots[3].join("priority.cjs"), "module.exports=()=>0\n").unwrap();
        fs::write(roots[3].join("clock.cjs"), "module.exports=()=>false\n").unwrap();
        assert!(!run_panel(&roots)?);
        Ok(())
    }
}
