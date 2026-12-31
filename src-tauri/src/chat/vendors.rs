//! Headless adapters. One process, one result and one immutable conversation per turn.
use super::*;
use crate::{
    checks,
    quota::{CAPPED, CLAUDE, GEMINI},
};
#[derive(Default)]
struct Stream {
    session: Option<String>,
    answer: Option<String>,
    capped: bool,
    denied: bool,
}
impl Stream {
    fn feed(&mut self, job: &Job, v: &Value, chat: &mut Chat) -> Result<()> {
        let claude = job.route.model == CLAUDE;
        let id = if claude {
            v.get("session_id")
        } else {
            v.get("conversation_id")
                .or(v.pointer("/result/conversation_id"))
                .or(v.pointer("/step_update/conversation_id"))
        };
        if let Some(s) = id.and_then(Value::as_str).filter(|s| !s.is_empty()) {
            if uuid::Uuid::parse_str(s).is_err()
                || job
                    .session
                    .as_ref()
                    .or(self.session.as_ref())
                    .is_some_and(|old| old != s)
            {
                return Err("CLI conversation mismatch. Check the original session.".into());
            }
            self.session = Some(s.into());
        }
        if self.answer.is_some() {
            return Err("Unexpected data after final result.".into());
        }
        if claude {
            match v["type"].as_str() {
                Some("system") if v["subtype"] == "init" && v["model"] != CLAUDE => {
                    return Err("Claude did not confirm the approved model.".into())
                }
                Some("assistant") => {
                    for b in v["message"]["content"].as_array().into_iter().flatten() {
                        if b["type"] == "tool_use" {
                            let name = b["name"].as_str().unwrap_or("Tool");
                            chat.put(
                                &state::id(),
                                if matches!(name, "Edit" | "Write") {
                                    "edit"
                                } else {
                                    "tool"
                                },
                                name,
                                &b["input"].to_string(),
                                "completed",
                            )
                        }
                    }
                }
                Some("user") => {
                    for b in v["message"]["content"].as_array().into_iter().flatten() {
                        if b["type"] == "tool_result" {
                            self.denied |= b["is_error"] == true;
                            chat.put(
                                &state::id(),
                                "tool",
                                "Output",
                                &b["content"].to_string(),
                                if b["is_error"] == true {
                                    "failed"
                                } else {
                                    "completed"
                                },
                            )
                        }
                    }
                }
                Some("rate_limit_event") => {
                    self.capped = v["rate_limit_info"]["status"] == "rejected"
                }
                Some("result") => {
                    self.denied |= v["permission_denials"]
                        .as_array()
                        .is_some_and(|d| !d.is_empty());
                    if v["is_error"] != false || v["subtype"] != "success" {
                        if self.capped && !self.denied && v["is_error"] == true {
                            return Err(CAPPED.into());
                        }
                        return Err("Claude stopped. Check permissions, model access and sign-in in Claude Code.".into());
                    }
                    self.answer = if job.planner && v["structured_output"].is_object() {
                        Some(v["structured_output"].to_string())
                    } else {
                        v["result"].as_str().map(String::from)
                    };
                }
                _ => {}
            }
        } else {
            let step = &v["step_update"];
            if (job.review.is_some() || job.round.is_some()) && step["step_type"] == "tool" {
                return Err("Review attempted a tool. Discard this result.".into());
            }
            if step["step_type"] == "tool" && step["state"] == "DONE" {
                let name = step["tool_name"].as_str().unwrap_or("Tool");
                self.denied |= name == "ask_permission" || step["is_error"] == true;
                let kind = match name {
                    "run_command" => "command",
                    "write_file"
                    | "write_to_file"
                    | "replace_file_content"
                    | "multi_replace_file_content" => "edit",
                    _ => "tool",
                };
                chat.put(
                    &state::id(),
                    kind,
                    name,
                    &step["tool_info"].to_string(),
                    if step["is_error"] == true {
                        "failed"
                    } else {
                        "completed"
                    },
                )
            }
            if v["event"] == "result" {
                let r = &v["result"];
                if r["status"] != "SUCCESS" {
                    let error = r["error"].as_str().unwrap_or_default().to_ascii_lowercase();
                    if !self.denied
                        && r["status"] == "ERROR"
                        && (r["error_code"] == "QUOTA_EXHAUSTED"
                            || error.contains("model quota limit")
                            || error.contains("quota exhausted"))
                    {
                        return Err(CAPPED.into());
                    }
                    return Err(
                        "Antigravity stopped. Check model access, permissions and agy login."
                            .into(),
                    );
                }
                self.answer = r["response"].as_str().map(String::from);
            }
        }
        Ok(())
    }
}
fn input(job: &Job, text: &str) -> Result<String> {
    let prompt = if job.candidate.is_some() {
        if !crate::review::panel::recovery::matches_packet(job, text) {
            return Err("Combined review input changed.".into());
        }
        text.to_owned()
    } else {
        format!("Work only in the assigned folder. Do not delegate, use other models or start other agents.\n{text}")
    };
    match job.route.model.as_str() {
        // Claude consumes plain text to EOF. Gemini uses newline-delimited JSON.
        CLAUDE if job.candidate.is_some() => Ok(prompt),
        CLAUDE => Ok(format!("{prompt}\n")),
        GEMINI => Ok(format!(
            "{}\n",
            json!({"event":"user","message":{"content":prompt}})
        )),
        _ => Err("Unsupported model.".into()),
    }
}

pub(super) fn run(
    job: &Job,
    dir: &Path,
    text: &str,
    pipes: &Pipes,
    mut observation: Option<&mut crate::artifacts::Observation>,
    before_send: impl FnOnce() -> Result<()>,
    mut update: impl FnMut(&str) -> Result<()>,
) -> Result<(String, Option<String>)> {
    let cli = job.route.cli();
    let mut cmd = git::hidden(git::binary(cli)?);
    crate::artifacts::environment(&mut cmd, job);
    let schema = include_str!("../plan.schema.json");
    let input = input(job, text)?;
    match job.route.model.as_str() {
        CLAUDE => {
            cmd.args([
                "-p",
                "--restricted",
                "--strict-mcp-config",
                "--permission-mode",
                if job.planner || job.review.is_some() {
                    "dontAsk"
                } else {
                    "acceptEdits"
                },
                "--tools",
                if job.review.is_some() || job.round.is_some() {
                    ""
                } else if job.planner {
                    "Read,Glob,Grep"
                } else {
                    "Read,Glob,Grep,Edit,Write"
                },
                "--output-format",
                "stream-json",
                "--verbose",
                "--prompt-suggestions",
                "false",
                "--disable-slash-commands",
            ]);
            if job.planner {
                cmd.args(["--json-schema", schema]);
            }
        }
        GEMINI => {
            cmd.args([
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--no-server",
                "--sandbox",
                "--mode",
                if job.planner || job.review.is_some() {
                    "plan"
                } else {
                    "accept-edits"
                },
            ]);
            if job.review.is_some() || job.round.is_some() {
                cmd.args(["--disable-slash-commands","--settings",r#"{"toolPermission":"strict","permissions":{"deny":["read_file(*)","write_file(*)","command(*)","read_url(*)","execute_url(*)","mcp(*)"]}}"#]);
            }
            if job.planner {
                cmd.args(["--json-schema", schema]);
            }
        }
        _ => return Err("Unsupported model.".into()),
    };
    cmd.args(["--model", &job.route.model]);
    if let Some(s) = &job.session {
        uuid::Uuid::parse_str(s).map_err(err)?;
        cmd.args([
            if cli == "agy" {
                "--conversation"
            } else {
                "--resume"
            },
            s,
        ]);
    }
    if pipes.stop.load(Ordering::Relaxed) {
        return Err("Stopped before launch.".into());
    }
    let mut child = Managed(
        cmd.current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(err)?,
    );
    let stdout = child.0.stdout.take().unwrap();
    let stderr = child.0.stderr.take().unwrap();
    let (tx, rx) = mpsc::sync_channel(32);
    thread::spawn(move || read_packets(stdout, tx));
    let errors = thread::spawn(move || {
        BufReader::new(stderr.take(MAX_LINE))
            .lines()
            .map_while(std::result::Result::ok)
            .any(|s| s.to_ascii_lowercase().contains("denied"))
    });
    before_send()?;
    child
        .0
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .map_err(err)?;
    let mut events = crate::artifacts::ownership::Events::default();
    let mut stream = Stream::default();
    let start = Instant::now();
    let mut capped = false;
    loop {
        if pipes.stop.load(Ordering::Relaxed) || start.elapsed().as_secs() > 900 {
            return Err("Stopped or timed out.".into());
        }
        let v = match rx.recv_timeout(Duration::from_millis(120)) {
            Ok(m) => m?,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        };
        if capped {
            return Err("Unexpected data after quota error.".into());
        }
        let mut chat = pipes.chat.lock().map_err(err)?;
        let result = stream.feed(job, &v, &mut chat);
        drop(chat);
        if let Some(id) = &stream.session {
            if result.is_ok() {
                if let Some(obs) = observation.as_deref_mut() {
                    events.vendor(obs, cli, id, &v);
                }
            }
            update(id)?
        }
        if result.as_ref().err().is_some_and(|e| e == CAPPED) {
            capped = true
        } else {
            result?
        }
    }
    let status = checks::wait(&mut child.0, &pipes.stop, 10);
    if stream.denied || errors.join().unwrap_or(true) {
        return Err("A tool was denied or failed. Inspect the worktree before continuing.".into());
    }
    if stream.session.is_none() {
        return Err(format!(
            "No valid session. Check {cli} model access and login."
        ));
    }
    if capped {
        return Err(CAPPED.into());
    }
    status.map_err(|_| format!("{cli} failed. Check model availability and permissions."))?;
    Ok((
        stream
            .answer
            .filter(|a| !a.trim().is_empty())
            .ok_or("CLI ended without an answer.")?,
        stream.session,
    ))
}
pub(super) fn worker(
    core: &Core,
    job: &Job,
    dir: &Path,
    pipes: &Pipes,
    observation: Option<&mut crate::artifacts::Observation>,
) -> Result<()> {
    if let Some(text) = &job.followup {
        pipes
            .chat
            .lock()
            .map_err(err)?
            .put(&state::id(), "user", text, "", "completed")
    }
    let mut recorded = false;
    let (answer, _) = run(
        job,
        dir,
        &worker_prompt(job),
        pipes,
        observation,
        || core.before_send(job, &pipes.stop),
        |s| {
            if !recorded {
                core.change(|db| {
                    let j = db.update(&job.id, "Running", "Working")?;
                    j.session = Some(s.into());
                    j.followup = None;
                    Ok(())
                })?;
                recorded = true;
            }
            let _ = core.app.emit("chat", &job.id);
            Ok(())
        },
    )?;
    pipes
        .chat
        .lock()
        .map_err(err)?
        .put(&state::id(), "assistant", &answer, "", "completed");
    Ok(())
}
#[test]
fn integration_reader_adapters_send_exact_approved_packet_at_limit() -> Result<()> {
    use sha2::{Digest, Sha256};
    let limit = 96 * 1024;
    let mut prompt = String::from("Review\n\"crème\"\\\n");
    prompt.push_str(&"a".repeat(limit - prompt.len()));
    let request = serde_json::from_value(serde_json::json!({
        "id":"candidate","criteria":"Review","digest":format!("{:x}",Sha256::digest(&prompt)),
        "authors":{},"publishers":{},"revision":1,"source":"source"
    }))
    .unwrap();
    let mut job = Job {
        candidate: Some(request),
        review: Some(Default::default()),
        prompt: prompt.clone(),
        ..Default::default()
    };
    for model in [CLAUDE, GEMINI, "gpt-6-luna", "local-gguf"] {
        job.route.model = model.into();
        job.route.local = model == "local-gguf";
        let actual = match job.route.cli() {
            "codex" => worker_prompt(&job).into_owned(),
            "agy" => serde_json::from_str::<Value>(&input(&job, &worker_prompt(&job))?).unwrap()
                ["message"]["content"]
                .as_str()
                .unwrap()
                .into(),
            _ => input(&job, &worker_prompt(&job))?,
        };
        assert_eq!(actual.len(), limit);
        assert_eq!(actual, prompt);
    }
    Ok(())
}

#[test]
#[ignore = "Two short live turns per vendor in disposable empty repositories"]
fn fruit_sessions() {
    for model in [GEMINI, CLAUDE] {
        let (_tmp, _other, wt, mut j) = fruit_fixture(model);
        for prompt in [
            "Reply with just the word plum. No tools.",
            "Repeat your previous one-word answer. No tools.",
        ] {
            let (_, pipes) = controls();
            let (a, id) = run(&j, &wt, prompt, &pipes, None, || Ok(()), |_| Ok(())).unwrap();
            assert_eq!(a.trim().to_lowercase(), "plum");
            println!("{model} verified, resumed {}", j.session.is_some());
            j.session = id;
        }
    }
}
#[test]
#[ignore = "Live structured plans for unrelated fruit sorting, one turn per provider"]
fn fruit_planners() {
    for model in [CLAUDE, GEMINI] {
        let (_tmp, _other, wt, mut j) = fruit_fixture(model);

        j.planner = true;
        let (_, pipes) = controls();
        let (a,_)=run(&j,&wt,"Reply in JSON with reply set to plum and tasks an empty array. Do not access any files or delegate.",&pipes,None,||Ok(()),|_|Ok(())).unwrap();
        let p: state::Plan = serde_json::from_str(&a).unwrap();
        p.check().unwrap();
        assert_eq!(p.reply.trim(), "plum");
        assert!(p.tasks.is_empty());
        println!("{model} valid structured plan");
    }
}
#[test]
fn reject_different_ids_denials_and_transient_errors() {
    for model in [CLAUDE, GEMINI] {
        let mut job = Job::default();
        job.route.model = model.into();
        job.session = Some(state::id());
        let mut chat = Chat::default();
        let wrong = state::id();
        assert!(Stream::default()
            .feed(
                &job,
                &json!({"session_id":wrong,"conversation_id":wrong}),
                &mut chat
            )
            .is_err());
        let mut stream = Stream::default();
        let error = if model == CLAUDE {
            json!({"type":"result","is_error":true,"session_id":job.session})
        } else {
            json!({"event":"result","result":{"status":"ERROR","error":"429 busy","conversation_id":job.session}})
        };
        assert_ne!(stream.feed(&job, &error, &mut chat).unwrap_err(), CAPPED);
        let mut quota = error.clone();
        if model == CLAUDE {
            stream
                .feed(
                    &job,
                    &json!({"type":"rate_limit_event","rate_limit_info":{"status":"rejected"}}),
                    &mut chat,
                )
                .unwrap()
        } else {
            quota["result"]["error_code"] = json!("QUOTA_EXHAUSTED")
        }
        assert_eq!(stream.feed(&job, &quota, &mut chat).unwrap_err(), CAPPED);
        stream.denied = true;
        assert_ne!(stream.feed(&job, &quota, &mut chat).unwrap_err(), CAPPED);
    }
}
#[test]
#[ignore = "One small live edit per provider in a disposable worktree"]
fn fruit_edits() {
    for model in [CLAUDE, GEMINI] {
        let (tmp, _other, wt, j) = fruit_fixture(model);

        let (_, pipes) = controls();
        let result=run(&j,&wt,"Create fruit.txt with just plum in this directory using the file edit tool, no commands. Do not change any other files.",&pipes,None,||Ok(()),|_|Ok(()));
        assert!(result.is_ok(), "{model} {:?}", result.err());
        git::verify(tmp.path(), &wt, "prism/fruit").unwrap();
        assert_eq!(
            fs::read_to_string(wt.join("fruit.txt")).unwrap().trim(),
            "plum"
        );
        assert!(!tmp.path().join("fruit.txt").exists());
        println!("{model} verified isolated edit");
    }
}
#[cfg(test)]
fn fruit_fixture(
    model: &str,
) -> (
    tempfile::TempDir,
    tempfile::TempDir,
    std::path::PathBuf,
    Job,
) {
    let tmp = tempfile::tempdir().unwrap();
    git::run(tmp.path(), &["init", "-q"]).unwrap();
    git::run(
        tmp.path(),
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "fruit",
        ],
    )
    .unwrap();
    let other = tempfile::tempdir().unwrap();
    let wt = other.path().join("fruit");
    git::add(
        tmp.path(),
        &wt,
        "prism/fruit",
        &git::head(tmp.path()).unwrap(),
    )
    .unwrap();
    let mut j = Job::default();
    j.route.model = model.into();

    (tmp, other, wt, j)
}
#[test]
fn gemini_write_file_is_an_edit_in_new_and_saved_chats() {
    let mut j = Job::default();
    j.route.model = GEMINI.into();
    let mut chat = Chat::default();
    for failed in [false, true] {
        let mut s = Stream::default();
        s.feed(&j,&json!({"step_update":{"step_type":"tool","state":"DONE","tool_name":"write_file","is_error":failed}}),&mut chat).unwrap();
        let e = chat.entries.last().unwrap();
        assert_eq!(e.kind, "edit");
        assert_eq!(e.status, if failed { "failed" } else { "completed" });
        assert_eq!(s.denied, failed);
    }
    chat.entries[0].kind = "tool".into();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("saved.json");
    chat.save(&file).unwrap();
    assert_eq!(Chat::load(&file).unwrap().entries[0].kind, "edit");
}
