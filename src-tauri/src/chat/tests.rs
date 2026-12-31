use super::*;
use crate::state::{Db, Route};

fn panel_chat() -> (Job, Chat) {
    let job = Job {
        id: state::id(),
        parent: state::id(),
        prompt: "π".repeat(48 * 1024),
        base: "initial".into(),
        review: Some(crate::review::Record {
            round: state::id(),
            snapshot: "snapshot".into(),
            files: vec!["a.rs".into()],
            ..Default::default()
        }),
        route: Route {
            model: "gpt-6-luna".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut chat = Chat::default();
    chat.put("packet", "user", &job.prompt, "", "completed");
    chat.put("reply", "assistant", "No issues.", "", "completed");
    (job, chat)
}

#[test]
fn panel_receipt_survives_save_and_binds_the_dispatched_packet_and_actual_session() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("chat.json");
    let (mut job, mut chat) = panel_chat();
    let session = state::id();
    chat.finish(&file, &job, Some(&session), Ok(())).unwrap();
    let saved = Chat::load(&file).unwrap();
    assert!(saved.verified_review(&job).is_err());
    job.session = Some(session);
    assert_eq!(saved.verified_review(&job).unwrap(), "No issues.");

    let edits: &[fn(&mut Job)] = &[
        |j| j.id = state::id(),
        |j| j.parent = state::id(),
        |j| j.session = Some(state::id()),
        |j| j.prompt.push('!'),
        |j| j.route.model = "different".into(),
        |j| j.route.local = true,
        |j| j.base.push('!'),
        |j| j.review.as_mut().unwrap().snapshot.push('!'),
        |j| j.review.as_mut().unwrap().files.push("b.rs".into()),
        |j| j.review.as_mut().unwrap().round = state::id(),
    ];
    for edit in edits {
        let mut changed = job.clone();
        edit(&mut changed);
        assert!(saved.verified_review(&changed).is_err());
    }
}

#[test]
fn panel_receipt_rejects_unmarked_forged_or_changed_history() {
    let (mut job, mut chat) = panel_chat();
    job.session = Some(state::id());
    let legacy: Chat = serde_json::from_value(serde_json::to_value(&chat).unwrap()).unwrap();
    assert!(legacy.verified_review(&job).is_err());
    chat.completion = Some("0".repeat(64));
    assert!(chat.verified_review(&job).is_err());
    chat.mark_test_review(&job).unwrap();
    let mut altered = chat.clone();
    altered.entries[1].text.push('!');
    assert!(altered.verified_review(&job).is_err());
    chat.entries[0].at += 1;
    assert!(chat.verified_review(&job).is_err());
}

#[test]
fn panel_receipt_requires_complete_text_only_output_for_exactly_one_packet() {
    let (mut job, chat) = panel_chat();
    job.session = Some(state::id());
    let edits: &[fn(&mut Chat)] = &[
        |c| c.cut = true,
        |c| c.entries.truncate(1),
        |c| c.entries[0].text.push('!'),
        |c| c.entries[1].text = "  ".into(),
        |c| c.entries[1].text = "x".repeat(24_001),
        |c| c.put("extra", "user", "another packet", "", "completed"),
        |c| c.put("extra", "assistant", "partial", "", "running"),
        |c| c.put("extra", "assistant", "partial", "", "incomplete"),
        |c| c.put("extra", "notice", "failed", "", "failed"),
        |c| c.put("extra", "command", "cmd", "", "completed"),
        |c| c.put("extra", "tool", "read", "", "completed"),
        |c| c.put("extra", "edit", "write", "", "completed"),
    ];
    for edit in edits {
        let mut invalid = chat.clone();
        edit(&mut invalid);
        assert!(invalid.mark_test_review(&job).is_err());
        assert!(invalid.verified_review(&job).is_err());
    }
}

#[test]
fn only_successful_panel_turns_receive_a_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("chat.json");
    let (mut job, mut chat) = panel_chat();
    let session = state::id();
    let stopped = Err("Stopped.".to_string());
    assert_eq!(
        chat.finish(&file, &job, Some(&session), stopped.clone()),
        stopped
    );
    assert!(Chat::load(&file).unwrap().completion.is_none());
    let (_, mut chat) = panel_chat();
    assert!(chat.finish(&file, &job, None, Ok(())).is_err());
    assert!(Chat::load(&file).unwrap().completion.is_none());
    for review in [Some(Default::default()), None] {
        job.review = review;
        let (_, mut chat) = panel_chat();
        chat.finish(&file, &job, Some(&session), Ok(())).unwrap();
        assert!(Chat::load(&file).unwrap().completion.is_none());
    }
}

#[test]
fn codex_worker_temp_is_private_and_preserves_scratch() {
    let home = tempfile::tempdir().unwrap();
    let scratch = home.path().join("scratch");
    let mut job = Job {
        observations: vec![crate::artifacts::Report {
            scratch: Some(scratch.clone()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let mut cmd = std::process::Command::new("unused");
    let a = app_server_environment(&mut cmd, &job, home.path())
        .unwrap()
        .unwrap();
    let b = app_server_environment(&mut cmd, &job, home.path())
        .unwrap()
        .unwrap();
    assert_ne!(a.path(), b.path());
    assert_eq!(b.path().parent(), Some(home.path()));
    let vars: std::collections::HashMap<_, _> = cmd.get_envs().collect();
    for key in ["TEMP", "TMP", "TMPDIR"] {
        assert_eq!(vars[std::ffi::OsStr::new(key)], Some(b.path().as_os_str()));
    }
    assert_eq!(
        vars[std::ffi::OsStr::new("PRISM_SCRATCH")],
        Some(scratch.as_os_str())
    );
    let path = b.path().to_owned();
    drop(b);
    assert!(!path.exists() && a.path().is_dir());
    job.review = Some(Default::default());
    let mut reviewer = std::process::Command::new("unused");
    assert!(app_server_environment(&mut reviewer, &job, home.path())
        .unwrap()
        .is_none());
    assert!(reviewer.get_envs().all(|(k, _)| k == "PRISM_SCRATCH"));
}

#[test]
fn codex_setup_precedes_writable_threads_and_excludes_reviewers() {
    let dir = Path::new(r"C:\Test project");
    let deadline = Instant::now() + Duration::from_secs(5);
    let stop = AtomicBool::new(false);
    let gate = Mutex::new(());
    let wait = || startup_wait(&stop, deadline);
    let cmd =
        std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe");
    assert!(cmd.is_absolute());
    let mut job = Job::default();
    for local in [false, true] {
        job.route.local = local;
        for session in [None, Some(state::id())] {
            job.session = session;
            job.followup = job.session.as_ref().map(|_| "continue".into());
            let (tx, rx) = mpsc::sync_channel(2);
            tx.send(Ok(json!({"method":"account/updated"}))).unwrap();
            tx.send(Ok(json!({"id":6,"result":{"exitCode":0}})))
                .unwrap();
            let mut sent = vec![];
            open_thread(
                &job,
                dir,
                &gate,
                wait,
                &rx,
                |msg| {
                    assert_eq!(gate.try_lock().is_err(), msg["method"] == "command/exec");
                    sent.push(msg);
                    Ok(())
                },
                || panic!("aborted successful setup"),
            )
            .unwrap();
            assert_eq!(
                sent,
                [
                    json!({"id":6,"method":"command/exec","params":{
                        "command":[cmd,"/d","/c","exit 0"],"cwd":dir,
                        "sandboxPolicy":{"type":"workspaceWrite"},"timeoutMs":10000
                    }}),
                    thread_request(&job, dir)
                ]
            );
        }
    }
    job.review = Some(Default::default());
    let _busy = gate.lock().unwrap();
    let mut sent = vec![];
    open_thread(
        &job,
        dir,
        &gate,
        wait,
        &mpsc::channel().1,
        |msg| {
            sent.push(msg);
            Ok(())
        },
        || panic!("aborted a reviewer"),
    )
    .unwrap();
    assert_eq!(sent, [thread_request(&job, dir)]);
}

#[test]
fn codex_setup_stops_before_thread_on_any_unconfirmed_exit() {
    for response in [
        json!({"id":6,"result":{"exitCode":1}}),
        json!({"id":6,"result":{"exitCode":"0"}}),
        json!({"id":6,"result":{}}),
        json!({"id":6,"error":{"message":"failed"},"result":{"exitCode":0}}),
        json!({"id":6,"method":"item/commandExecution/requestApproval"}),
        json!({"id":2,"result":{"exitCode":0}}),
    ] {
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(Ok(response)).unwrap();
        drop(tx);
        let mut sent = vec![];
        let gate = Mutex::new(());
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut reaped = false;
        let result = open_thread(
            &Job::default(),
            Path::new(r"C:\work"),
            &gate,
            || startup_wait(&AtomicBool::new(false), deadline),
            &rx,
            |msg| {
                sent.push(msg["method"].clone());
                Ok(())
            },
            || {
                assert!(gate.try_lock().is_err());
                reaped = true;
            },
        );
        assert!(result.is_err() && reaped);
        assert_eq!(sent, ["command/exec"]);
    }
}

#[test]
fn codex_setup_cancellation_reaps_the_server_before_unlocking() {
    let stop = AtomicBool::new(false);
    let gate = Mutex::new(());
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut reaped = false;
    let (_tx, rx) = mpsc::channel();
    let result = open_thread(
        &Job::default(),
        Path::new(r"C:\work"),
        &gate,
        || startup_wait(&stop, deadline),
        &rx,
        |msg| {
            assert_eq!(msg["method"], "command/exec");
            assert!(gate.try_lock().is_err());
            stop.store(true, Ordering::Relaxed);
            Ok(())
        },
        || {
            assert!(gate.try_lock().is_err());
            reaped = true;
        },
    );
    assert!(result.unwrap_err().contains("Stopped"));
    assert!(reaped && gate.try_lock().is_ok());
}

#[test]
fn codex_setup_waiters_honor_stop_and_existing_deadline() {
    let gate = Mutex::new(());
    let _busy = gate.lock().unwrap();
    for (cancel, delay) in [(true, 5000), (false, 10)] {
        let deadline = Instant::now() + Duration::from_millis(delay);
        let result = open_thread(
            &Job::default(),
            Path::new(r"C:\work"),
            &gate,
            || startup_wait(&AtomicBool::new(cancel), deadline),
            &mpsc::channel().1,
            |_| panic!("setup overlapped another workspace"),
            || panic!("waiter has no command to abort"),
        );
        assert!(result
            .unwrap_err()
            .contains(if cancel { "Stopped" } else { "in time" }));
    }
}

#[test]
fn worker_prompt_scopes_implementation_and_preserves_blind_reviews() {
    let mut job = Job {
        prompt: "Fix the totals".into(),
        ..Default::default()
    };
    let text = worker_prompt(&job);
    assert!(text.contains("one task") && text.contains("Never delegate"));
    assert!(text.contains("verify") && text.contains("self-review"));
    assert!(text.contains("results") && text.contains("remaining risks"));
    assert!(text.ends_with("Fix the totals"));
    job.followup = Some("Reply only OK".into());
    let text = worker_prompt(&job);
    assert!(text.contains("response format") && text.ends_with("Reply only OK"));
    assert!(!text.contains("Fix the totals"));
    job.followup = None;
    job.review = Some(Default::default());
    job.prompt = "Blind packet".into();
    assert_eq!(worker_prompt(&job), "Blind packet");
}

#[test]
fn four_chats_keep_isolated_bounded_unicode_logs() {
    let workers: Vec<_> = (0..4)
        .map(|n| {
            thread::spawn(move || {
                let mut c = Chat::default();
                let command = format!("worker {n}");
                let item = json!({
                    "type":"commandExecution",
                    "command":command,
                    "aggregatedOutput":"☀".repeat(20000)
                });
                for i in 0..200 {
                    c.item(&i.to_string(), &item, true);
                }
                assert!(c.cut);
                assert!(c.entries.iter().all(|e| e.text == command));
                assert!(
                    c.entries
                        .iter()
                        .map(|e| e.detail.len() + e.text.len())
                        .sum::<usize>()
                        <= MAX_CHAT
                );
                c.delta("turn/id", "stream");
                c.delta("turn/id", "ing");
                assert_eq!(c.entries.last().unwrap().text, "streaming");
                let final_item = json!({"type":"agentMessage","text":"final text"});
                c.item("turn/id", &final_item, true);
                c.delta("turn/id", "late");
                assert_eq!(c.entries.last().unwrap().text, "final text");
                assert_eq!(c.entries.iter().filter(|e| e.id == "turn/id").count(), 1);
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap()
    }
}
#[test]
fn decisions_are_scoped_single_use_and_never_restored() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chat.json");
    let mut c = Chat::default();
    let method = "item/commandExecution/requestApproval";
    c.ask(
        json!(51),
        method,
        &json!({"command":"cargo test","cwd":"example"}),
        "a",
    )
    .unwrap();
    let token = c.requests[0].token.clone();
    assert!(c.answer("stale", true).is_none());
    assert_eq!(
        c.answer(&token, false).unwrap(),
        json!({"id":51,"result":{"decision":"decline"}})
    );
    assert!(c.answer(&token, true).is_none());
    c.item(
        "file",
        &json!({"type":"fileChange","changes":[{"path":"readme.md","diff":"+hello"}]}),
        false,
    );
    let request = "item/fileChange/requestApproval";
    assert!(c.ask(json!("foo"), request, &json!({}), "unknown").is_err());
    c.ask(json!("foo"), request, &json!({}), "file").unwrap();
    let grant = c.requests[0].token.clone();
    assert!(c.requests[0].action.contains("+hello"));
    assert_eq!(
        c.answer(&grant, true).unwrap(),
        json!({"id":"foo","result":{"decision":"accept"}})
    );
    c.ask(json!(59), method, &json!({"command":"cargo build"}), "b")
        .unwrap();
    c.save(&path).unwrap();
    let loaded = Chat::load(&path).unwrap();
    assert!(loaded.requests.is_empty());
    assert_eq!(loaded.entries[1].status, "incomplete");
}
#[test]
fn resume_checks_every_binding_before_sending_input() {
    let dir = tempfile::tempdir().unwrap();
    let session = uuid::Uuid::new_v4().to_string();
    let mut j = Job {
        route: Route {
            model: "gpt-6-luna".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    assert_eq!(thread_request(&j, dir.path())["method"], "thread/start");
    j.session = Some(session.clone());
    let request = thread_request(&j, dir.path());
    assert_eq!(request["method"], "thread/resume");
    assert_eq!(request["params"]["threadId"], session);
    let r = json!({"thread":{"id":session},"cwd":dir.path(),"model":"gpt-6-luna","modelProvider":"openai","sandbox":{"type":"workspaceWrite"},"approvalPolicy":"on-request"});
    assert_eq!(validate(&j, dir.path(), &r).unwrap(), session);
    for key in [
        "thread",
        "model",
        "modelProvider",
        "sandbox",
        "approvalPolicy",
        "cwd",
    ] {
        let mut wrong = r.clone();
        wrong[key] = json!("other");
        assert!(validate(&j, dir.path(), &wrong).is_err())
    }
}
#[test]
fn replies_keep_the_job_and_refuse_double_send_or_archived_work() {
    let mut db = Db::default();
    db.projects.push(state::Project::default());
    let mut j = Job {
        id: "abc".into(),
        base: "abc123".into(),
        state: "Review".into(),
        route: Route {
            model: "gpt-6-luna".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    db.jobs.push(j.clone());
    assert!(db.reply("abc", "orphan".into()).is_err());
    j.session = Some(state::id());
    db.jobs[0] = j;
    db.reply("abc", "next".into()).unwrap();
    assert_eq!(db.jobs.len(), 1);
    assert_eq!(db.jobs[0].base, "abc123");
    assert_eq!(db.jobs[0].state, "Queued");
    assert!(db.reply("abc", "again".into()).is_err());
    db.jobs[0].state = "Review".into();
    db.jobs[0].archived = true;
    assert!(db.reply("abc", "archived".into()).is_err());
}
#[test]
fn packet_reader_rejects_broken_or_oversized_lines() {
    for data in [b"{\"x\":".to_vec(), vec![b' '; MAX_LINE as usize + 1]] {
        let (tx, rx) = mpsc::sync_channel(2);
        read_packets(data.as_slice(), tx);
        assert!(rx.recv().unwrap().is_err())
    }
}
#[test]
fn windows_reader_does_not_lose_a_follow_up() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("test.json");
    let mut c = Chat::default();
    c.put("a", "user", "first", "", "completed");
    c.save(&path).unwrap();
    let handle = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .unwrap();
    let reader = thread::spawn(move || {
        thread::sleep(Duration::from_millis(55));
        drop(handle)
    });
    c.put("b", "user", "next", "", "completed");
    c.save(&path).unwrap();
    reader.join().unwrap();
    assert_eq!(Chat::load(&path).unwrap().entries[1].text, "next");
}

#[test]
fn stop_and_approval_controls_cannot_cross_workers() {
    let (first, a) = controls();
    let (second, b) = controls();
    let token = {
        let mut chat = first.chat.lock().unwrap();
        chat.ask(
            json!(9),
            "item/commandExecution/requestApproval",
            &json!({"command":"git status"}),
            "cmd",
        )
        .unwrap();
        chat.requests[0].token.clone()
    };
    assert!(second.decide(token.clone(), true).is_err());
    first.decide(token.clone(), false).unwrap();
    assert_eq!(a.rx.try_recv().unwrap(), (token, false));
    assert!(b.rx.try_recv().is_err());
    first.stop.store(true, Ordering::Relaxed);
    assert!(a.stop.load(Ordering::Relaxed));
    assert!(!b.stop.load(Ordering::Relaxed));
}

#[test]
fn incomplete_actions_are_never_offered_for_approval() {
    let mut chat = Chat::default();
    let action = "x".repeat(MAX_TEXT + 1);
    let method = "item/commandExecution/requestApproval";
    assert!(chat
        .ask(json!(1), method, &json!({"command":action}), "cmd")
        .is_err());
    chat.item(
        "file",
        &json!({"type":"fileChange","changes":[{"path":"a","diff":action}]}),
        false,
    );
    assert!(chat
        .ask(
            json!(2),
            "item/fileChange/requestApproval",
            &json!({}),
            "file"
        )
        .is_err());
    assert!(chat.requests.is_empty());
}

#[test]
fn only_confirmed_usage_stops_without_pending_decisions_are_resumable() {
    let mut chat = Chat::default();
    let mut turn = json!({"status":"failed","error":{"codexErrorInfo":"usageLimitExceeded"}});
    assert!(is_usage_stop(&turn, &chat));
    for status in ["running", "interrupted", "completed"] {
        turn["status"] = json!(status);
        assert!(!is_usage_stop(&turn, &chat));
    }
    turn["status"] = json!("failed");
    for reason in ["rateLimit", "httpConnectionFailed", "other"] {
        turn["error"] = json!({"codexErrorInfo":reason,"message":"429 usage limit exceeded"});
        assert!(!is_usage_stop(&turn, &chat));
    }
    turn["error"] = json!({"codexErrorInfo":"usageLimitExceeded"});
    chat.ask(
        json!(1),
        "item/commandExecution/requestApproval",
        &json!({"command":"cargo test","cwd":"fixture"}),
        "a",
    )
    .unwrap();
    assert!(!is_usage_stop(&turn, &chat));
}
#[test]
fn local_checkout_guidance_preserves_the_provider_and_sandbox_on_resume() {
    let dir = Path::new(r"C:\Fruit test\wt\abc");
    let mut j = Job::default();
    assert!(thread_request(&j, dir)["params"]
        .get("developerInstructions")
        .is_none());
    j.route.local = true;
    j.route.model = "prism-gguf".into();
    for session in [None, Some(crate::state::id())] {
        j.session = session;
        let request = thread_request(&j, dir);
        let p = &request["params"];
        assert_eq!(p["modelProvider"], "prism_local");
        assert_eq!(p["approvalPolicy"], "on-request");
        assert_eq!(p["sandbox"], "workspace-write");
        assert_eq!(p["cwd"], dir.to_str().unwrap());
        assert!(p["developerInstructions"]
            .as_str()
            .unwrap()
            .contains("C:/Fruit test/wt/abc"));
    }
}
#[test]
fn review_is_ephemeral_and_rejects_workspace_write() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut j = Job {
        review: Some(Default::default()),
        ..Default::default()
    };
    j.route.model = "gpt-6-luna".into();
    let mut p = thread_request(&j, dir)["params"].clone();
    assert_eq!(p["sandbox"], "read-only");
    assert_eq!(p["ephemeral"], true);
    assert_eq!(p["approvalPolicy"], "never");
    p["thread"] = json!({"id":crate::state::id()});
    p["sandbox"] = json!({"type":"workspaceWrite"});
    assert!(validate(&j, dir, &p).is_err());
    p["sandbox"] = json!({"type":"readOnly"});
    assert!(validate(&j, dir, &p).is_ok());
}
