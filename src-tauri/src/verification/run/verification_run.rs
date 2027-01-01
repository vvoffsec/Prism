use super::*;
use crate::verification::state::Target;
use tempfile::TempDir;

struct Fixture {
    root: TempDir,
    repo: PathBuf,
    check: Check,
    rev: Revision,
    snapshot: Snapshot,
    stop: AtomicBool,
    receipt: Receipt,
}
impl Fixture {
    fn new(kind: Kind, files: &[(&str, &str)]) -> Self {
        let root =
            tempfile::tempdir_in(dunce::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
        let repo = root.path().join("repo");
        fs::create_dir(&repo).unwrap();
        git::run(&repo, &["init"]).unwrap();
        for (path, data) in files {
            let path = repo.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap();
        }
        git::run(&repo, &["add", "-A"]).unwrap();
        git::run(
            &repo,
            &[
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.org",
                "commit",
                "-m",
                "fixture",
            ],
        )
        .unwrap();
        let head = git::head(&repo).unwrap();
        let stop = AtomicBool::new(false);
        let check = discovery::scan(&repo, &head, &stop)
            .unwrap()
            .checks
            .into_iter()
            .find(|c| c.kind == kind)
            .unwrap();
        let snapshot = crate::review::diff::checked_git(Git::new(&repo, &stop), &head).unwrap();
        let rev = Revision {
            project: "fixture".into(),
            target: "test".into(),
            kind: Target::Worker,
            base: head.clone(),
            head,
            tree: git::run(&repo, &["rev-parse", "HEAD^{tree}"]).unwrap(),
            patch: snapshot.id.clone(),
            contributors: Default::default(),
        };
        let receipt = Receipt::reserve(root.path()).unwrap();
        Self {
            root,
            repo,
            check,
            rev,
            snapshot,
            stop,
            receipt,
        }
    }
    fn node(code: &str) -> Self {
        Self::new(
            Kind::Node,
            &[
                ("package.json", "{}"),
                (".gitignore", "ignored"),
                ("a.test.js", code),
            ],
        )
    }
    fn request(&self) -> Request<'_> {
        Request {
            repo: &self.repo,
            home: self.root.path(),
            receipt: &self.receipt,
            check: &self.check,
            revision: &self.rev,
            snapshot: &self.snapshot,
            stop: &self.stop,
            original: false,
            prepare: false,
            low_space: false,
        }
    }
    fn path(&self) -> PathBuf {
        self.receipt.path(self.root.path())
    }
    fn state(&self) -> (String, Vec<u8>, Vec<Vec<u8>>) {
        (
            git::head(&self.repo).unwrap(),
            fs::read(self.repo.join(".git/index")).unwrap(),
            git::run(&self.repo, &["ls-files", "-z", "--cached", "--others"])
                .unwrap()
                .split_terminator('\0')
                .map(|s| fs::read(self.repo.join(s)).unwrap())
                .collect(),
        )
    }
}

#[test]
fn verification_queue_stale_completion_keeps_output() {
    let f = Fixture::node("require('node:test')('ok',()=>{})");
    let launched = std::cell::Cell::new(false);
    let report = execute_checked(f.request(), &|| Some(3 << 30), &|| !launched.replace(true));
    assert_eq!(report.outcome.code, Some(0));
    assert_eq!(report.outcome.status, Status::Interrupted);
    assert!(report.retained && f.path().join("source/a.test.js").is_file());
}
#[test]
fn verification_queue_final_check_blocks_launch_after_materialization() {
    let f = Fixture::node("require('node:test')('ok',()=>{})");
    let report = execute_checked(f.request(), &|| Some(3 << 30), &|| {
        assert!(f.path().join("source/a.test.js").is_file());
        false
    });
    assert_eq!(report.outcome.status, Status::Interrupted);
    assert!(report.outcome.code.is_none());
}
#[test]
fn closure_unchanged_entry_points_block_before_launch_on_both_commits() {
    for original in [false, true] {
        for call in [
            "fetch('https://invalid.invalid')",
            "process.env.PRISM_NETWORK = '1'",
            "process.env.PRISM_PAID = 'yes'",
            "process.env.PRISM_PANEL_LIVE = '1'",
            "require('node:https').get(url)",
        ] {
            let mut f= Fixture::node(&format!("require('node:fs').writeFileSync('sentinel','ran'); require('node:test')('ok',()=>{{}}); if(false){{{call}}}"));
            f.check.blocked = None;
            let report = execute(Request {
                original,
                ..f.request()
            });
            assert_eq!(report.outcome.status, Status::Setup, "{call}");
            assert!(report.outcome.code.is_none() && !f.path().join("source/sentinel").exists());
        }
        let f = Fixture::node(
            "const test=require('node:test'); test('safe',{skip:!!process.env.PRISM_LIVE},()=>{})",
        );
        assert_eq!(
            execute(Request {
                original,
                ..f.request()
            })
            .outcome
            .status,
            Status::Passed
        );
    }
}

#[test]
fn node_runs_commit_without_ignored_or_dirty_files() {
    let f=Fixture::node("require('node:test')('private',()=>{if(require('fs').existsSync('ignored')||process.env['PRISM_'+'LIVE']||process.env.npm_config_offline!=='true')throw Error()})");
    fs::write(f.repo.join("ignored"), "secret").unwrap();
    fs::write(f.repo.join("a.test.js"), "throw Error()").unwrap();
    let before = f.state();
    let report = execute(f.request());
    assert_eq!(before, f.state());
    assert_eq!(report.outcome.status, Status::Passed, "{report:?}");
    assert_eq!(report.outcome.passed, 1);
    assert_eq!(
        report.runtime,
        runtime(&f.check, &f.repo, &f.rev.head, &f.stop).unwrap()
    );
    assert!(!report.retained && !f.path().exists());
}

#[test]
fn nested_cargo_uses_private_offline_target() {
    let f = Fixture::new(
        Kind::CargoTest,
        &[
            (
                "nested/Cargo.toml",
                "[package]\nname='fixture'\nversion='0.1.0'\nedition='2021'",
            ),
            (
                "nested/Cargo.lock",
                "version = 3\n[[package]]\nname = \"fixture\"\nversion = \"0.1.0\"\n",
            ),
            (
                "nested/src/lib.rs",
                r#"#[test] fn ok(){assert_eq!(std::env::var("CARGO_NET_OFFLINE").unwrap(),"true");assert_eq!(std::env::var("CARGO_BUILD_JOBS").unwrap(),"2")}"#,
            ),
        ],
    );
    let before = f.state();
    let report = execute(f.request());
    assert_eq!(before, f.state());
    assert_eq!(report.outcome.status, Status::Passed, "{report:?}");
    assert_eq!(report.outcome.passed, 1);
    assert!(!report.retained);
}

#[test]
fn changed_definition_revision_or_source_cannot_pass() {
    let mut f = Fixture::node(
        "require('node:test')('edit',()=>require('fs').writeFileSync('package.json','changed'))",
    );
    f.check.argv.push("--test-only".into());
    assert_eq!(execute(f.request()).outcome.status, Status::Setup);
    f.check.argv.pop();
    f.rev.tree.push('a');
    assert_eq!(execute(f.request()).outcome.status, Status::Setup);
    f.rev.tree.pop();
    f.snapshot.id.clear();
    assert_eq!(execute(f.request()).outcome.status, Status::Setup);
    f.snapshot.id = f.rev.patch.clone();
    assert_eq!(execute(f.request()).outcome.status, Status::Incomplete);
    assert_eq!(
        fs::read_to_string(f.path().join("source/package.json")).unwrap(),
        "changed"
    );
    assert_eq!(
        fs::read_to_string(f.repo.join("package.json")).unwrap(),
        "{}"
    );
}

#[test]
fn timeout_and_stop_keep_private_work() {
    let f = Fixture::node("require('node:test');setInterval(()=>{},1000)");
    f.stop.store(true, Ordering::Release);
    assert_eq!(execute(f.request()).outcome.status, Status::Interrupted);
    f.stop.store(false, Ordering::Release);
    let mut cmd = Command::new(git::binary("node").unwrap());
    cmd.args(["-e", "setInterval(()=>{},1000)"]);
    assert!(matches!(
        launch(cmd, &f.stop, Duration::from_millis(250)),
        Err(Status::Interrupted)
    ));
    assert!(f.path().exists());
}

#[test]
fn storage_fails_closed_for_unknown_space_and_replaced_folders() {
    assert!(!storage::allowed(None, true));
    assert!(!storage::allowed(Some(1), false));
    assert!(storage::allowed(Some(1), true));
    assert!(storage::allowed(Some(2 << 30), false));
    for child in [true, false] {
        let f = Fixture::node("require('node:test');throw Error()");
        let outside = f.root.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("sentinel"), "keep").unwrap();
        let path = if child {
            f.path().join("child")
        } else {
            fs::rename(f.path(), f.root.path().join("old")).unwrap();
            f.path()
        };
        assert!(Command::new(git::binary("pwsh").unwrap())
            .env("LINK", &path)
            .env("DEST", &outside)
            .args([
                "-NoProfile",
                "-Command",
                "New-Item -ItemType Junction -Path $env:LINK -Target $env:DEST -ErrorAction Stop"
            ])
            .output()
            .unwrap()
            .status
            .success());
        let saved: Receipt =
            serde_json::from_str(&serde_json::to_string(&f.receipt).unwrap()).unwrap();
        assert!(saved.reclaim(f.root.path()).is_err());
        assert_eq!(
            fs::read_to_string(outside.join("sentinel")).unwrap(),
            "keep"
        );
    }
}

#[test]
fn missing_framework_and_untrusted_lock_never_fetch() {
    for lock in [
        r#"{"packages":{"node_modules/jest":{"resolved":"git+https://invalid.invalid/x"}}}"#,
        r#"{"packages":{"node_modules/jest":{"resolved":"file:../outside"}}}"#,
    ] {
        let f = Fixture::new(
            Kind::Jest,
            &[
                ("package.json", r#"{"devDependencies":{"jest":"1"}}"#),
                ("package-lock.json", lock),
            ],
        );
        assert_eq!(execute(f.request()).outcome.status, Status::Setup);
        assert!(validate_lock(lock.as_bytes()).is_err());
        assert!(!f.path().join("source/node_modules").exists());
    }
}

#[test]
fn framework_json_requires_owned_report_paths_and_complete_pipes() {
    let report=br#"{"success":true,"numPassedTests":1,"numFailedTests":0,"numPendingTests":0,"numTotalTests":1,"testResults":[{"name":"a.test.js","status":"passed","assertionResults":[{"fullName":"safe","status":"passed"}]}]}"#;
    let root = Path::new(r"C:\private");
    for kind in [Kind::Jest, Kind::Vitest] {
        for (path, truncated, status) in [
            ("a.test.js", false, Status::Passed),
            ("other.js", false, Status::Incomplete),
            ("a.test.js", true, Status::Incomplete),
        ] {
            let result = evaluate(
                kind,
                root,
                ".",
                &[path.to_string()].into(),
                audit::Output {
                    stdout: report,
                    success: true,
                    truncated,
                    ..Default::default()
                },
            );
            assert_eq!(result.0.status, status);
        }
    }
}

#[test]
fn offline_build_rejects_fetch_and_run() {
    let dir = tempfile::tempdir().unwrap();
    let desktop = dir.path().join("desktop");
    fs::create_dir(&desktop).unwrap();
    fs::write(
        desktop.join("build.ps1"),
        include_str!("../../../../desktop/build.ps1"),
    )
    .unwrap();
    fs::write(desktop.join("blood.cmd"), "@echo hit > sentinel").unwrap();
    let result = Command::new(git::binary("pwsh").unwrap())
        .current_dir(&desktop)
        .env("PATH", &desktop)
        .env("BLOOD_CACHE_DIR", dir.path())
        .args(["-NoProfile", "-File", "build.ps1", "-UIOnly", "-Offline"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("offline cache"));
    assert!(!desktop.join("sentinel").exists());
    let result = Command::new(git::binary("pwsh").unwrap())
        .current_dir(desktop)
        .args([
            "-NoProfile",
            "-File",
            "build.ps1",
            "-UIOnly",
            "-Offline",
            "-Run",
        ])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("UI-only"));
}

// Opt in with a disposable directory of pinned package.json and package-lock.json pairs.
#[test]
#[ignore = "requires prepared offline npm cache and PRISM_OFFLINE_FIXTURES"]
fn cached_frameworks_run_all_files_without_lifecycle_hooks() {
    let fixtures = PathBuf::from(std::env::var_os("PRISM_OFFLINE_FIXTURES").unwrap());
    for (name, kind, code) in [
        (
            "vitest",
            Kind::Vitest,
            "import { test } from 'vitest';test('ok',()=>{})",
        ),
        (
            "playwright",
            Kind::Playwright,
            "const {test}=require('@playwright/test');test('ok',async()=>{})",
        ),
        ("jest", Kind::Jest, "test('ok',()=>{})"),
    ] {
        let dir = fixtures.join(format!("offline-{name}"));
        if name == "jest" && !dir.exists() {
            continue;
        }
        let mut package: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join("package.json")).unwrap()).unwrap();
        package["scripts"] = serde_json::json!({"postinstall":"node -e \"require('fs').writeFileSync('sentinel','bad')\""});
        let lock = fs::read_to_string(dir.join("package-lock.json")).unwrap();
        let code = format!("{code};if(require('fs').existsSync('sentinel'))throw Error()");
        let f = Fixture::new(
            kind,
            &[
                ("package.json", &package.to_string()),
                ("package-lock.json", &lock),
                ("a.test.js", &code),
                ("b.test.js", &code),
            ],
        );
        let before = f.state();
        let report = execute(Request {
            prepare: true,
            ..f.request()
        });
        assert_eq!(report.outcome.status, Status::Passed, "{name} {report:?}");
        assert_eq!(report.outcome.passed, 2);
        assert_eq!(before, f.state());
        assert!(!report.retained);
        if kind == Kind::Playwright {
            let browsers = PathBuf::from(std::env::var_os("PLAYWRIGHT_BROWSERS_PATH").unwrap());
            assert!(browsers.is_absolute() && !browsers.exists());
            let f=Fixture::new(kind,&[("package.json",&package.to_string()),("package-lock.json",&lock),("browser.spec.js","const {test}=require('@playwright/test');test('browser',async({page})=>{})")]);
            let report = execute(Request {
                prepare: true,
                ..f.request()
            });
            assert_eq!(report.outcome.status, Status::Setup, "{report:?}");
            assert!(report.diagnostic.unwrap().contains("browser"));
        }
    }
}

#[test]
fn offline_preparation_rejects_indirect_package_sources() {
    for bad in [
        r#"{"lockfileVersion":3,"packages":{"node_modules/x":{"resolved":"git+https://invalid.invalid/pkg"}}}"#,
        r#"{"lockfileVersion":3,"packages":{"node_modules/x":{"resolved":"file:../outside"}}}"#,
        r#"{"lockfileVersion":3,"packages":{"node_modules/x":{"resolved":"https://registry.npmjs.org/x.tgz","integrity":"sha512-test","dependencies":{"y":"git+https://invalid.invalid/pkg"}}}}"#,
        r#"{"lockfileVersion":3,"packages":{"":{"workspaces":["../outside"]}}}"#,
    ] {
        assert!(validate_lock(bad.as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn browser_binary_replacement_invalidates_runtime() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("chromium").join("bin");
    fs::create_dir_all(&dir).unwrap();
    let browser = dir.join("browser.exe");
    fs::write(&browser, "first").unwrap();
    let stamp = runtime::browser_stamp(root.path()).unwrap();
    fs::write(browser, "other").unwrap();
    assert_ne!(runtime::browser_stamp(root.path()).unwrap(), stamp);
}

#[test]
fn unowned_nested_reports_and_overflow_cannot_pass() {
    let report=br#"{"success":true,"numPassedTests":1,"numFailedTests":0,"numPendingTests":0,"numTotalTests":1,"testResults":[{"name":"sibling/a.test.js","status":"passed","assertionResults":[{"fullName":"safe","status":"passed"}]}]}"#;
    assert_eq!(
        evaluate(
            Kind::Jest,
            Path::new(r"C:\private"),
            "nested",
            &["sibling/a.test.js".into()].into(),
            audit::Output {
                stdout: report,
                success: true,
                ..Default::default()
            }
        )
        .0
        .status,
        Status::Incomplete
    );
    let mut cmd = Command::new(git::binary("node").unwrap());
    cmd.args([
        "-e",
        "process.stderr.write('x'.repeat(3000000));process.stdout.write('x'.repeat(3000000))",
    ]);
    let out = launch(cmd, &AtomicBool::new(false), Duration::from_secs(10)).unwrap();
    assert_eq!(out.stderr.len(), audit::STREAM_LIMIT + 1);
    assert_eq!(out.stdout.len(), audit::STREAM_LIMIT + 1);
}

#[test]
fn missing_offline_cargo_package_is_setup() {
    let f=Fixture::new(Kind::CargoTest,&[
        ("Cargo.toml","[package]\nname='fixture'\nversion='0.1.0'\nedition='2021'\n[dependencies]\nprism_private_missing_fixture='=0.0.1'"),
        ("Cargo.lock","version = 3\n[[package]]\nname = \"fixture\"\nversion = \"0.1.0\"\n"),
        ("src/lib.rs","#[test] fn ok(){}")
    ]);
    let report = execute(f.request());
    assert_eq!(report.outcome.status, Status::Setup, "{report:?}");
    assert!(report.retained);
}

#[test]
fn absolute_framework_files_cannot_rebind_to_a_nested_collision() {
    let root = Path::new(r"C:\private");
    let tracked = ["nested/sibling/a.test.js".into()].into();
    for (name, want) in [
        (r"C:\private\sibling\a.test.js", Status::Incomplete),
        ("C:/private/sibling/a.test.js", Status::Incomplete),
        (r"C:\private\nested\sibling\a.test.js", Status::Passed),
        ("sibling/a.test.js", Status::Passed),
    ] {
        let report = serde_json::json!({"success":true,"numPassedTests":1,"numFailedTests":0,"numPendingTests":0,"numTotalTests":1,"testResults":[{"name":name,"status":"passed","assertionResults":[{"fullName":"safe","status":"passed"}]}]});
        for kind in [Kind::Jest, Kind::Vitest] {
            assert_eq!(
                evaluate(
                    kind,
                    root,
                    "nested",
                    &tracked,
                    audit::Output {
                        stdout: report.to_string().as_bytes(),
                        success: true,
                        ..Default::default()
                    }
                )
                .0
                .status,
                want,
                "{name}"
            );
        }
    }
}

#[test]
fn every_playwright_suite_and_spec_must_belong_to_the_check() {
    for (child, spec, want) in [
        ("other.js", "a.js", Status::Incomplete),
        ("a.js", "other.js", Status::Incomplete),
        ("a.js", "a.js", Status::Passed),
    ] {
        let report = serde_json::json!({
            "stats":{"flaky":0,"expected":1,"unexpected":0,"skipped":0},"errors":[],
            "suites":[{"file":"a.js","suites":[{"file":child,"specs":[{"file":spec,"tests":[{"status":"expected","expectedStatus":"passed","results":[{"status":"passed"}]}]}]}]}]
        });
        assert_eq!(
            evaluate(
                Kind::Playwright,
                Path::new(r"C:\private"),
                "nested",
                &["nested/a.js".into()].into(),
                audit::Output {
                    stdout: report.to_string().as_bytes(),
                    success: true,
                    ..Default::default()
                }
            )
            .0
            .status,
            want
        );
    }
}

#[test]
fn closure_only_full_cargo_receives_longer_deadline() {
    for (kind, minutes) in [
        (Kind::CargoTest, 45),
        (Kind::CargoCheck, 5),
        (Kind::Playwright, 20),
        (Kind::NativeBuild, 20),
    ] {
        assert_eq!(deadline(kind), Duration::from_secs(minutes * 60));
    }
}

#[test]
fn missing_blood_cache_pauses_before_native_script() {
    let f = Fixture::new(
        Kind::NativeBuild,
        &[
            ("desktop/package.blood", "Package { name: \"fixture\" }"),
            (
                "desktop/package.lock",
                r#"Lock { deps: [LockedDep { hash: "blake3:9b63e2e72b735391924212712d9264400f9f985aee7670727241412f19fac1b1" }, LockedDep { hash: "blake3:0000000000000000000000000000000000000000000000000000000000000000" }] }"#,
            ),
            (
                "desktop/build.ps1",
                "Set-Content -LiteralPath sentinel -Value launched",
            ),
        ],
    );
    let report = execute(f.request());
    assert_eq!(report.outcome.status, Status::Setup);
    assert!(report.outcome.code.is_none());
    assert!(report.diagnostic.unwrap().contains("Blood"));
    assert!(!f.path().join("source/sentinel").exists());
}

#[test]
fn pinned_blood_package_contents_invalidate_at_the_same_path() {
    let root = tempfile::tempdir_in(dunce::canonicalize(std::env::temp_dir()).unwrap()).unwrap();
    let pin = "a".repeat(64);
    let lock = format!(r#"Lock {{ deps: [LockedDep {{ hash: "blake3:{pin}" }}] }}"#);
    let dir = root.path().join("v1/pkgs").join(pin);
    let stamp = || runtime::blood_stamp(root.path(), &lock, false);
    assert!(stamp().is_err());
    fs::create_dir_all(dir.join("win")).unwrap();
    fs::write(dir.join("package.blood"), "Package {}").unwrap();
    let file = dir.join("win/ui_win.h");
    fs::write(&file, "first").unwrap();
    let first = stamp().unwrap();
    fs::write(&file, "other").unwrap();
    assert_ne!(stamp().unwrap(), first);
    fs::write(&file, "first").unwrap();
    fs::write(root.path().join("v1/pkgs/elsewhere"), "unrelated").unwrap();
    assert_eq!(stamp().unwrap(), first);
    assert!(runtime::blood_stamp(root.path(), &lock, true).is_err());
}
