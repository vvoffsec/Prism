use super::*;
use crate::artifacts::ownership::{Events, Status};
use serde_json::{json, Value};
use std::{process::Command, sync::Barrier};

const RUSTC: &str = "rustc --crate-type=lib --emit=obj --error-format=json --json=artifacts build/sample.rs -o build/result.obj";
const OBJ: &str = "build/result.obj";
const TEMP: &str = "probe.tmp.test.js";

fn observation(home: &Path, root: &Path, path: &str) -> Observation {
    let mut obs = Observation::start(home, root);
    obs.declare(
        &Job {
            id: id(),
            state: "Running".into(),
            prompt: format!("@temporary {path}"),
            project: "one".into(),
            ..Default::default()
        },
        !root.join(".git").exists(),
    )
    .unwrap();
    obs
}
fn command(root: &Path, text: &str) -> Value {
    json!({"type":"commandExecution","id":"build","command":text,"cwd":root,"status":"inProgress"})
}
fn complete(item: &mut Value, output: String) {
    item["status"] = json!("completed");
    item["exitCode"] = json!(0);
    item["aggregatedOutput"] = json!(output);
}
fn claude(path: &Path, text: &str) -> (Value, Value) {
    (
        json!({"type":"assistant","session_id":"s","message":{"content":[{"type":"tool_use","id":"w","name":"Write","input":{"file_path":path,"content":text}}]}}),
        json!({"type":"user","session_id":"s","message":{"content":[{"type":"tool_result","tool_use_id":"w","is_error":false}]},"tool_use_result":{"type":"create","filePath":path}}),
    )
}
fn gemini(path: &Path) -> Value {
    json!({"event":"step_update","step_update":{"conversation_id":"s","step_index":3,"step_type":"tool","state":"DONE","tool_name":"write_file","tool_info":{"name":"write_file","parameters":{"Path":path}}}})
}

#[test]
fn four_concurrent_builds_and_vendor_writes_are_bound_to_each_workspace() {
    let f = workspace();
    fs::write(f.work.join("test.spec.ts"), b"keep").unwrap();
    git::run(&f.work, &["init", "-q"]).unwrap();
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
            "--allow-empty",
            "-qm",
            "Fixture",
        ],
    )
    .unwrap();
    let base = git::head(&f.work).unwrap();
    let mut workers = vec![];
    for i in 0..4 {
        let root = f.home.with_file_name(format!("workspace{i}"));
        if i < 2 {
            git::add(&f.work, &root, &format!("prism/test{i}"), &base).unwrap();
        } else {
            fs::create_dir(&root).unwrap();
        }
        fs::create_dir(root.join("build")).unwrap();
        fs::write(root.join("build/existing.obj"), "keep").unwrap();
        fs::write(
            root.join("build/sample.rs"),
            format!("pub fn worker_{i}()->usize{{{i}}}"),
        )
        .unwrap();
        workers.push((observation(&f.home, &root, OBJ), root));
    }
    let barrier = &Barrier::new(4);
    let home = &f.home;
    std::thread::scope(|scope| {
        for (i, (mut obs, root)) in workers.into_iter().enumerate() {
            scope.spawn(move || {
                let mut e = Events::default();
                let mut item = command(&root, RUSTC);
                e.command(&mut obs, &item, true);
                barrier.wait();
                let result = Command::new("rustc")
                    .current_dir(&root)
                    .args(RUSTC.split_whitespace().skip(1))
                    .output()
                    .unwrap();
                assert!(result.status.success(), "{result:?}");
                complete(&mut item, String::from_utf8(result.stderr).unwrap());
                e.command(&mut obs, &item, false);
                assert_eq!(
                    obs.finish(true).declarations[0].status,
                    Status::CompilerOutput
                );
                let obj = fs::read(root.join(OBJ)).unwrap();
                assert!(!obj.is_empty());
                let mut obs = observation(home, &root, TEMP);
                let mut e = Events::default();
                let path = root.join(TEMP);
                let text = format!("worker {i}");
                let (start, done) = claude(&path, &text);
                e.vendor(&mut obs, "claude", "s", &start);
                fs::write(&path, &text).unwrap();
                e.vendor(&mut obs, "claude", "s", &done);
                assert_eq!(obs.finish(true).declarations[0].status, Status::ClaudeWrite);
                let mut obs = observation(home, &root, "build/new.log");
                let path = root.join("build/new.log");
                fs::write(&path, &text).unwrap();
                Events::default().vendor(&mut obs, "agy", "s", &gemini(&path));
                assert_eq!(obs.finish(true).declarations[0].status, Status::GeminiPath);
                assert_eq!(fs::read_to_string(root.join(TEMP)).unwrap(), text);
                assert_eq!(fs::read_to_string(path).unwrap(), text);
                assert_eq!(fs::read(root.join(OBJ)).unwrap(), obj);
                assert_eq!(fs::read(root.join("build/existing.obj")).unwrap(), b"keep");
            });
        }
    });
    assert!(!f.work.join("build").exists() && !f.work.join(TEMP).exists());
    assert_eq!(fs::read(f.work.join("test.spec.ts")).unwrap(), b"keep");
}

#[test]
fn real_cargo_build_report_matches_only_new_output() {
    let f = workspace();
    fs::create_dir(f.work.join("src")).unwrap();
    fs::write(f.work.join("src/lib.rs"), "pub fn fixture() {}").unwrap();
    fs::write(
        f.work.join("Cargo.toml"),
        "[package]\nname='fixture'\nversion='0.1.0'\nedition='2021'\n[workspace]\n[profile.dev]\nincremental=false\n",
    )
    .unwrap();

    let invoke = |cmd: &str| {
        let result = Command::new("cargo")
            .current_dir(&f.work)
            .env("CARGO_INCREMENTAL", "0")
            .args(cmd.split_whitespace().skip(1))
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        String::from_utf8(result.stdout).unwrap()
    };
    let build = "cargo build --offline --quiet --target-dir target --message-format=json";
    let check = "cargo check --offline --quiet --target-dir target --message-format=json";
    // Learn Cargo's hashed metadata filename in a throwaway build, then
    // move that whole tree away before the worker takes its baseline.
    let metadata = invoke(check)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find_map(|v| v["filenames"][0].as_str().map(PathBuf::from))
        .unwrap();
    assert_eq!(metadata.extension().unwrap(), "rmeta");
    fs::rename(f.work.join("target"), f.home.join("preflight")).unwrap();
    let relative = metadata.strip_prefix(&f.work).unwrap().to_str().unwrap();
    for (cmd, path) in [(check, relative), (build, "target/debug/libfixture.rlib")] {
        let mut obs = observation(&f.home, &f.work, path);
        let mut item = command(&f.work, cmd);
        let mut e = Events::default();
        e.command(&mut obs, &item, true);
        complete(&mut item, invoke(cmd));
        e.command(&mut obs, &item, false);
        let file = fs::File::open(f.work.join(path)).unwrap();
        let links = information(&file).unwrap().number_of_links();
        drop(file);
        let report = obs.finish(true);
        if cmd == check {
            assert_eq!(links, 1);
        }
        if links > 1 {
            assert_eq!(report.declarations[0].status, Status::Unverified);
            assert!(report.declarations[0].output.is_none());
        } else {
            assert_eq!(
                report.declarations[0].status,
                Status::CompilerOutput,
                "{path} {item}"
            );
        }
    }
}

#[test]
fn failed_mismatched_or_ambiguous_builds_never_match() {
    for case in [
        "missing start",
        "occupied",
        "different id",
        "overlap",
        "other root",
        "wrong output",
        "failed",
        "changed",
        "chained",
        "not compiler",
        "invalid json",
        "stale cargo",
        "unfinished cargo",
        "cargo failed",
        "different command",
        "unrelated wrapper",
        "truncated",
        "failed turn",
    ] {
        let f = workspace();
        fs::create_dir(f.work.join("build")).unwrap();
        let file = f.work.join(OBJ);
        let mut obs = observation(&f.home, &f.work, OBJ);
        let mut e = Events::default();
        let text = match case {
            "chained" => format!("Set-Content probe x; {RUSTC}"),
            "not compiler" => format!("echo {RUSTC}"),
            "unrelated wrapper" => format!("echo C:\\pwsh.exe -Command '{RUSTC}'"),
            s if s.contains("cargo") => "cargo build --quiet --message-format=json".into(),
            _ => RUSTC.into(),
        };
        let mut item = command(&f.work, &text);
        if case == "occupied" {
            fs::write(&file, b"occupied").unwrap();
        }
        if case == "other root" {
            item["cwd"] = json!(f.home);
        }
        if case != "missing start" {
            e.command(&mut obs, &item, true);
        }
        if case == "overlap" {
            e.command(&mut obs, &command(&f.work, "cargo check"), true);
        }
        fs::write(&file, b"data").unwrap();
        let mut output=json!({"$message_type":"artifact","artifact":if case=="wrong output" {"build/other.obj"}else{OBJ},"emit":"obj"}).to_string();
        if case.contains("cargo") {
            output=json!({"reason":"compiler-artifact","target":{},"package_id":"p","fresh":case=="stale cargo","filenames":[OBJ]}).to_string();
            if case != "unfinished cargo" {
                output += &format!(
                    "\n{}",
                    json!({"reason":"build-finished","success":case!="cargo failed"})
                );
            }
        }
        if case == "invalid json" {
            output += "\ninvalid";
        }
        if case == "truncated" {
            output += "\n... output truncated ...";
        }
        complete(&mut item, output);
        match case {
            "different id" => item["id"] = json!("another"),
            "different command" => item["command"] = json!("echo done"),
            "failed" => item["exitCode"] = json!(1),
            _ => {}
        }
        e.command(&mut obs, &item, false);
        if case == "changed" {
            fs::write(&file, b"edit").unwrap();
        }
        let r = obs.finish(case != "failed turn");
        let status = r.declarations[0].status;
        assert!(
            matches!(status, Status::Declared | Status::Unverified),
            "{case}: {status:?}"
        );
        if matches!(
            case,
            "failed" | "changed" | "failed turn" | "cargo failed" | "unfinished cargo"
        ) {
            assert!(r.outputs.is_empty(), "{case}");
        }
        assert!(file.exists());
    }
}
#[test]
fn claude_write_requires_matching_success_for_this_worker() {
    for case in [
        "session",
        "subagent",
        "different id",
        "no result",
        "failed",
        "update",
        "wrong path",
        "mismatch",
        "duplicate",
        "edited",
        "read after write",
    ] {
        let f = workspace();
        let mut obs = observation(&f.home, &f.work, TEMP);
        let mut e = Events::default();
        let path = f.work.join(TEMP);
        let (mut start, mut done) = claude(&path, "test");
        match case {
            "session" => start["session_id"] = json!("other"),
            "subagent" => start["parent_tool_use_id"] = json!("parent"),
            "different id" => done["message"]["content"][0]["tool_use_id"] = json!("other"),
            "failed" => done["message"]["content"][0]["is_error"] = json!(true),
            "update" => done["tool_use_result"]["type"] = json!("update"),
            "wrong path" => done["tool_use_result"]["filePath"] = json!("other"),
            _ => {}
        }
        e.vendor(&mut obs, "claude", "s", &start);
        fs::write(&path, if case == "mismatch" { "tEst" } else { "test" }).unwrap();
        if case != "no result" {
            e.vendor(&mut obs, "claude", "s", &done);
        }
        if case == "edited" {
            fs::write(&path, b"edit").unwrap();
        }
        if case == "read after write" {
            start["message"]["content"][0]["name"] = json!("Read");
        }
        if matches!(case, "duplicate" | "read after write") {
            e.vendor(&mut obs, "claude", "s", &start);
        }
        let r = obs.finish(true);
        let expected = match case {
            "read after write" => Status::ClaudeWrite,
            "session" | "subagent" | "different id" | "no result" => Status::Declared,
            _ => Status::Unverified,
        };
        assert_eq!(r.declarations[0].status, expected, "{case}");
    }
}
#[test]
fn antigravity_separates_path_reports_from_byte_matches() {
    for case in [
        "path",
        "bytes",
        "bad bytes",
        "failed",
        "running",
        "subagent",
        "other session",
        "duplicate",
        "conflicting tool",
        "changed",
    ] {
        let f = workspace();
        let mut obs = observation(&f.home, &f.work, TEMP);
        let mut e = Events::default();
        let path = f.work.join(TEMP);
        let mut update = gemini(&path);
        let s = &mut update["step_update"];
        match case {
            "bytes" => s["tool_info"]["parameters"]["Content"] = json!("test"),
            "bad bytes" => s["tool_info"]["parameters"]["CodeContent"] = json!("edit"),
            "failed" => s["tool_info"]["error"] = json!("failed"),
            "running" => s["state"] = json!("ACTIVE"),
            "subagent" => s["subagent_info"] = json!({}),
            "other session" => s["conversation_id"] = json!("other"),
            "conflicting tool" => s["tool_info"]["name"] = json!("read_file"),
            _ => {}
        }
        fs::write(&path, b"test").unwrap();
        e.vendor(&mut obs, "agy", "s", &update);
        if case == "duplicate" {
            e.vendor(&mut obs, "agy", "s", &update);
        }
        if case == "changed" {
            fs::write(&path, b"edit").unwrap();
        }
        let r = obs.finish(true);
        let expected = match case {
            "path" => Status::GeminiPath,
            "bytes" => Status::GeminiWrite,
            "other session" | "running" | "subagent" => Status::Declared,
            _ => Status::Unverified,
        };
        assert_eq!(r.declarations[0].status, expected, "{case}");
        assert_eq!(r.declarations[0].status.content_matched(), case == "bytes");
    }
}

#[test]
#[ignore = "Requires the four build tools on PATH. See tests/live/README.md."]
fn parallel_toolchains() {
    use crate::artifacts::build_fixtures::{invoke, CASES};
    let f = workspace();
    git::run(&f.work, &["init", "-q"]).unwrap();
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
            "--allow-empty",
            "-qm",
            "Fixture",
        ],
    )
    .unwrap();
    let base = git::head(&f.work).unwrap();
    for round in 0..2 {
        let mut workers = vec![];
        for (i, case) in CASES.iter().copied().enumerate() {
            let root = f.home.with_file_name(format!("worker {round}-{i}"));
            if i / 2 == round {
                git::add(&f.work, &root, &format!("prism/t{round}-{i}"), &base).unwrap();
            } else {
                fs::create_dir(&root).unwrap();
            }
            case.prepare(&root);
            fs::create_dir_all(root.join("build")).unwrap();
            fs::write(root.join("build/keep.js"), format!("existing {i}")).unwrap();
            let obs = observation(&f.home, &root, case.file);
            workers.push((case, root, obs));
        }
        let barrier = &Barrier::new(4);
        std::thread::scope(|scope| {
            for (case, root, mut obs) in workers {
                scope.spawn(move || {
                    let mut e = Events::default();
                    let mut item = command(&root, case.cmd);
                    e.command(&mut obs, &item, true);
                    barrier.wait();
                    complete(&mut item, invoke(&root, case.cmd));
                    e.command(&mut obs, &item, false);
                    let r = obs.finish(true);
                    assert_eq!(
                        r.declarations[0].status, case.status,
                        "{item} {:?}",
                        r.samples
                    );
                    assert!(r.outputs.iter().any(|x| x.relative == Path::new(case.file)
                        && Some(&x.token) == r.declarations[0].output.as_ref()));
                    println!(
                        "{} {:?} matched",
                        if root.join(".git").exists() {
                            "worktree"
                        } else {
                            "folder"
                        },
                        case.status
                    );
                });
            }
        });
        for (i, case) in CASES.iter().enumerate() {
            let root = f.home.with_file_name(format!("worker {round}-{i}"));
            assert_eq!(
                fs::read_to_string(root.join("build/keep.js")).unwrap(),
                format!("existing {i}")
            );
            assert!(!fs::read(root.join(case.file)).unwrap().is_empty());
            assert!(!f.work.join(case.file).exists());
        }
    }
    assert_eq!(git::head(&f.work).unwrap(), base);
    assert!(git::run(&f.work, &["status", "--porcelain"])
        .unwrap()
        .is_empty());
}

#[test]
fn deliverable_extensions_require_a_declared_build_report() {
    for path in [
        "dist/app.js",
        "build/code.mjs",
        "build/module.cjs",
        "bin/Debug/app.dll",
        "build/module.lib",
        "build/libmodule.a",
    ] {
        for declared in [true, false] {
            let f = workspace();
            let file = f.work.join(path);
            let mut obs = if declared {
                observation(&f.home, &f.work, path)
            } else {
                Observation::start(&f.home, &f.work)
            };
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, b"keep").unwrap();
            obs.codex_edit(&json!({"type":"fileChange","status":"completed","changes":[{"path":file,"kind":{"type":"add"},"diff":"keep"}]}));
            let report = obs.finish(true);
            assert!(report.outputs.is_empty(), "{path}");
            if declared {
                assert_eq!(report.declarations[0].status, Status::Unverified);
            }
            assert_eq!(fs::read(file).unwrap(), b"keep");
        }
    }
}

#[test]
fn build_reports_must_be_fresh_and_match_the_exact_declared_file() {
    use crate::artifacts::build_fixtures::CASES;
    for (i, special) in [
        (
            0,
            &[
                "old manifest",
                "linked",
                "bad size",
                "bad json",
                "oversized",
                "outside",
                "duplicate flags",
            ][..],
        ),
        (1, &["relative", "extra text", "missing flag"][..]),
        (2, &["failed target", "wrong identity", "partial"][..]),
        (
            3,
            &[
                "stale",
                "replaced",
                "edited prefix",
                "wrong directory",
                "invalid log",
                "no generator",
                "unknown version",
            ][..],
        ),
    ] {
        for &reason in [
            "valid",
            "no profile",
            "extra wrapper flag",
            "other workspace",
            "failed",
            "changed",
            "chained",
            "occupied",
            "unmatched",
        ]
        .iter()
        .chain(special)
        {
            let f = workspace();
            let case = CASES[i];
            let rel = if i == 3 {
                "build/result.lib"
            } else {
                case.file
            };
            let out = f.work.join(rel);
            let dir = f.work.join("build");
            fs::create_dir(&dir).unwrap();
            let meta = dir.join("meta.json");
            let log = dir.join(".ninja_log");
            let old = "# ninja log v7\n1\t2\t300\told.obj\tabc1\n";
            if i == 3 {
                fs::write(&log, old).unwrap();
                if reason != "no generator" {
                    fs::write(
                        dir.join("build.ninja"),
                        "# CMAKE generated file: DO NOT EDIT!\n",
                    )
                    .unwrap();
                }
            }
            if reason == "old manifest" {
                fs::write(&meta, "{}").unwrap();
            }
            let mut obs = observation(&f.home, &f.work, rel);
            let mut events = Events::default();
            let cmd = match reason {
                "valid" if i == 1 => case.cmd.replace("tsc.cmd", r".\node_modules\.bin\tsc.cmd"),
                "chained" => format!("echo hi; {}", case.cmd),
                "outside" => case.cmd.replace("build/meta.json", "../meta.json"),
                "duplicate flags" => format!("{} --metafile=another.json", case.cmd),
                "missing flag" => case.cmd.replace("--listEmittedFiles", ""),
                _ => case.cmd.into(),
            };
            let flag = match reason {
                "no profile" => " -NoProfile",
                "extra wrapper flag" => " -NoProfile -Unknown",
                _ => "",
            };
            let mut item = command(
                &f.work,
                &format!(r#""C:\Program Files\PowerShell\7\pwsh.exe"{flag} -Command '{cmd}'"#),
            );
            if reason == "occupied" {
                fs::write(&out, "keep").unwrap();
            }
            events.command(&mut obs, &item, true);
            fs::write(&out, b"test").unwrap();
            let name = match reason {
                "other workspace" => f.home.join(rel),
                "unmatched" => dir.join("other.js"),
                _ => out.clone(),
            };
            let mut output = String::new();
            match i {
                0 => {
                    let bytes = if reason == "bad size" { 5 } else { 4 };
                    let path = if reason == "other workspace" || reason == "unmatched" {
                        name.to_str().unwrap()
                    } else {
                        rel
                    };
                    let data=json!({"inputs":{"in.js":{}},"outputs":{(path):{"inputs":{},"bytes":bytes}}}).to_string();
                    match reason {
                        "bad json" => fs::write(meta, "{").unwrap(),
                        "oversized" => fs::write(meta, data + &" ".repeat(1024 * 1024)).unwrap(),
                        "linked" => {
                            fs::write(&meta, data).unwrap();
                            fs::hard_link(&meta, f.home.join("other.json")).unwrap();
                        }
                        "outside" => fs::write(f.home.with_file_name("meta.json"), data).unwrap(),
                        _ => fs::write(meta, data).unwrap(),
                    }
                }
                1 => {
                    output = format!("TSFILE: {}\n", name.display());
                    if reason == "relative" {
                        output = format!("TSFILE: {rel}");
                    }
                    if reason == "extra text" {
                        output += "unrecognized line";
                    }
                }
                2 => {
                    let identity = if reason == "wrong identity" {
                        f.home.join("other.dll")
                    } else {
                        name.clone()
                    };
                    output=json!({"TargetResults":{"Build":{"Result":if reason=="failed target"{"Failure"}else{"Success"},"Items":[{"Identity":identity,"FullPath":name}]}}}).to_string();
                    if reason == "partial" {
                        output.pop();
                    }
                }
                _ => {
                    let path = match reason {
                        "wrong directory" => String::from("../build/result.lib"),
                        "other workspace" | "unmatched" => name.to_string_lossy().into_owned(),
                        _ => "result.lib".into(),
                    };
                    let mut data = format!("{old}3\t4\t500\t{path}\tabc2\n");
                    match reason {
                        "stale" => data = old.to_string(),
                        "replaced" => fs::rename(&log, f.home.join("old")).unwrap(),
                        "edited prefix" => data = data.replace("old.obj", "mod.obj"),
                        "invalid log" => data += "broken\n",
                        "unknown version" => data = data.replace("v7", "v9"),
                        _ => {}
                    }
                    fs::write(log, data).unwrap();
                }
            }
            complete(&mut item, output);
            if reason == "failed" {
                item["exitCode"] = json!(1);
            }
            events.command(&mut obs, &item, false);
            if reason == "changed" {
                fs::write(&out, "edit").unwrap();
            }
            let r = obs.finish(true);
            let valid = matches!(reason, "valid" | "no profile");
            let expected = if valid {
                case.status
            } else {
                Status::Unverified
            };
            assert_eq!(r.declarations[0].status, expected, "{} {reason}", case.cmd);
            assert_eq!(
                r.outputs.iter().any(|x| x.relative == Path::new(rel)),
                valid,
                "{} {reason}",
                case.cmd
            );
            assert!(out.exists());
        }
    }
}
