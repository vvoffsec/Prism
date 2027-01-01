//! Opt-in Windows load fixture. The Blood child owns the visible desktop and
//! dispatches fixed actions over anonymous pipes. No webview, sockets or CLI proxy.
#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(dead_code, unused_imports)] // Only a subset of the desktop actions is exposed.
mod artifacts;
mod chat;
mod checks;
mod commands;
mod completion;
mod core;
mod git;
mod integration;
mod kev;
mod profiles;
mod quota;
mod review;
mod routing;
mod runner;
mod state;
mod updates;
mod verification;

use commands::{apply, read_chat, Action};
use core::{Core, Host};
use state::{profile_lock, Db, Item};
use std::{
    fs,
    io::{Read, Write},
    process::{Child, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::Duration,
};

type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
const MODEL: &str = "gpt-6-luna";
const TWO: [&str; 2] = ["ocean", "forest"];
const FOUR: [&str; 4] = ["ember", "birch", "ridge", "delta"];

pub struct AppHandle(AtomicBool);
impl AppHandle {
    fn emit(&self, event: &str, data: impl serde::Serialize) -> Result<()> {
        if event == "fault" {
            eprintln!("{}", serde_json::to_string(&data).map_err(err)?);
        }
        self.0.store(true, Ordering::Release);
        Ok(())
    }
}

fn batch(db: &Db, values: &[&str]) -> Result<Action> {
    let parent = db.jobs.last().ok_or("Missing plan")?;
    let plan = parent.plan.as_ref().ok_or("Missing proposal")?;
    if !parent.planner
        || parent.state != "Proposed"
        || plan.tasks.len() != values.len()
        || plan.tasks.iter().any(|t| !t.after.is_empty())
    {
        return Err("Expected independent test tasks. No batch launched.".into());
    }
    let items: Vec<Item> = values.iter().map(|v| {
        let prompt = format!(
            "In this disposable Git checkout only, replace the contents of value.txt with the single word {v} \
             using the file edit tool. Then run node check.cjs {v} in this directory and report the result. \
             Do not commit, install anything, inspect other directories or use subagents."
        );
        Item { title: format!("Check {v}"), prompt, after: vec![] }
    }).collect();
    let decisions = db.preview(
        &parent.project,
        Some(&parent.id),
        &items,
        &vec![None; items.len()],
        None,
    )?;
    if decisions.iter().any(|d| {
        d.route.local || d.route.model != MODEL || d.target_cli != "codex" || d.blocked.is_some()
    }) {
        return Err("Fixture requires GPT-6 Luna on Codex.".into());
    }
    let selections = decisions
        .into_iter()
        .map(|expected| routing::Selection {
            choice: None,
            expected,
        })
        .collect();
    Ok(Action::Approve {
        attachments: vec![],
        id: parent.id.clone(),
        items,
        selections,
        confirm_risk: false,
    })
}

fn next(db: &Db, stage: u8) -> Result<Action> {
    let p = &db.projects[0];
    let workers: Vec<_> = db.jobs.iter().filter(|j| !j.planner).collect();
    match stage {
        1 | 4 => {
            let values = if stage == 1 {
                "ocean, forest"
            } else {
                "ocean, forest, ridge, delta"
            };
            let n = if stage == 1 { 2 } else { 4 };
            let prompt = format!(
                "Plan exactly {n} independent test task(s), one for each value {values}. \
                 Each tests a different isolated checkout by replacing value.txt with its assigned value and running node check.cjs VALUE. \
                 Intentional same relative path, no dependencies. Provide a one sentence reply. Do not run tools or edit anything."
            );
            Ok(Action::Plan {
                id: p.id.clone(),
                base: p.head.clone(),
                model: MODEL.into(),
                prompt,
            })
        }
        2 => batch(db, &TWO),
        3 if workers.len() == 2 && workers[0].title == "Check ocean" => {
            let text = "Write the single word \"received\" to steering.txt in this checkout. \
                        Exactly eight lowercase letters, no quotes. Do not commit or change other files.";
            Ok(Action::Reply {
                id: workers[0].id.clone(),
                text: text.into(),
            })
        }
        5 => batch(db, &FOUR),
        _ => Err("Invalid load test step".into()),
    }
}

// Fields are UTF-8 lines. The first three describe the fixture, followed by
// six possible workers, each with title, state, branch and tagged chat rows.
fn field(out: &mut String, s: &str, max: usize) {
    for c in s.chars().take(max) {
        out.push(if c.is_control() { ' ' } else { c })
    }
    out.push('\n');
}
fn frame(core: &Host, db: &Db, stage: u8, auto: bool, issue: &str) -> Result<String> {
    let mut out = format!("{stage}\n{}\n", u8::from(auto));
    let status = db
        .jobs
        .iter()
        .rev()
        .find(|j| j.live() || j.state == "Queued")
        .or_else(|| db.jobs.last());
    let summary = status
        .map(|j| {
            j.plan
                .as_ref()
                .map_or(j.detail.as_str(), |p| p.reply.as_str())
        })
        .unwrap_or("Six isolated sample projects. Live turns use your Codex allowance.");
    field(
        &mut out,
        if issue.is_empty() { summary } else { issue },
        320,
    );
    for j in db.jobs.iter().filter(|j| !j.planner) {
        field(&mut out, &j.title, 48);
        field(&mut out, &j.state, 20);
        field(&mut out, &j.branch(), 42);
        let chat = read_chat(core, &j.id)?;
        for e in &chat.entries[chat.entries.len().saturating_sub(30)..] {
            field(&mut out, &e.kind, 20);
            field(&mut out, &e.text, 768);
            field(&mut out, &e.detail, 512);
            field(&mut out, &e.status, 24);
        }
        out.push('\n');
    }
    if out.len() > 1_048_576 {
        return Err("Frame too large".into());
    }
    Ok(out)
}

fn serve(core: &Host, child: &mut Child, auto: bool) -> Result<()> {
    let mut to_ui = child.stdin.take().ok_or("No input pipe")?;
    let output = child.stdout.take().ok_or("No output pipe")?;
    let (tx, rx) = mpsc::sync_channel(8);
    thread::spawn(move || {
        for b in std::io::BufReader::new(output).bytes() {
            let Ok(code) = b else { break };
            if tx.send(code).is_err() {
                break;
            }
        }
    });
    let mut stage = 1;
    let mut issue = String::new();
    let mut last = String::new();
    let mut busy = false;
    let mut frames = 0;
    let mut streaming = 0;
    let mut presented = 0;
    let mut previous = None;
    let mut switches = 0;
    loop {
        if let Some(status) = child.try_wait().map_err(err)? {
            if !status.success() {
                return Err(format!("Blood window closed with {status}"));
            }
            break;
        }
        let dirty = core.app.0.swap(false, Ordering::AcqRel);
        let active = !core.active.lock().map_err(err)?.is_empty();
        if dirty || busy != active || last.is_empty() {
            busy = active;
            let db = core.db.lock().map_err(err)?.clone();
            if let Some(j) = db.jobs.iter().find(|j| {
                !matches!(
                    j.state.as_str(),
                    "Queued"
                        | "Starting"
                        | "Running"
                        | "Checking"
                        | "Review"
                        | "Proposed"
                        | "Dispatched"
                )
            }) {
                issue = format!("{} · {} · {}", j.title, j.state, j.detail);
            }
            let pending = busy || db.jobs.iter().any(|j| j.live() || j.state == "Queued");
            let step = if !issue.is_empty() {
                7
            } else if pending {
                0
            } else {
                stage
            };
            let packet = frame(core, &db, step, auto, &issue)?;
            if packet != last {
                to_ui
                    .write_all(&(packet.len() as u32).to_le_bytes())
                    .and_then(|_| to_ui.write_all(packet.as_bytes()))
                    .map_err(err)?;
                frames += 1;
                if pending && packet.contains("\nassistant\n") {
                    streaming += 1
                }
                if step == 6 || step == 7 {
                    eprintln!("step {step}, frames {frames}, active frames containing assistant text {streaming}, presented {presented}, switches {switches}, {issue}")
                }
                last = packet;
            }
        }
        match rx.recv_timeout(Duration::from_millis(90)) {
            Ok(view @ 16..=21) => {
                presented += 1;
                if previous.is_some_and(|p| p != view) {
                    switches += 1;
                }
                previous = Some(view);
                continue;
            }
            Ok(9) => {
                issue = "Stopped by user".into();
                for c in core.active.lock().map_err(err)?.values() {
                    c.stop.store(true, Ordering::Relaxed)
                }
            }
            Ok(code) if code == stage && stage <= 5 && issue.is_empty() && !busy => {
                let db = core.db.lock().map_err(err)?.clone();
                if db.jobs.iter().any(|j| j.live() || j.state == "Queued") {
                    continue;
                }
                match next(&db, stage).and_then(|action| apply(core.clone(), action)) {
                    Ok(_) => stage += 1,
                    Err(e) => issue = e,
                }
            }
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        }
        core.app.0.store(true, Ordering::Release);
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let review = args.is_empty() || args == ["--review"];
    if !review && args != ["--live"] && args != ["--live", "--batch"] {
        return Err("Use the dedicated fixture launcher.".into());
    }
    let local =
        std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("No local app data")?);
    let dir = local.join("dev.prism.bloodtest");
    if fs::read(dir.join("fixture.marker")).map_err(err)? != b"Prism live test" {
        return Err("Missing fixture".into());
    }
    let dir = dunce::canonicalize(dir).map_err(err)?;
    let db = Db::open(&dir)?;
    let root = local.join("PrismBloodTest/repos/Édition test");
    if db.projects.len() != 6
        || db.projects[0].root != root
        || db.projects[0].limit != 4
        || (!review && !db.jobs.is_empty())
        || dunce::canonicalize(&root).map_err(err)? != root
    {
        return Err("Use a fresh disposable fixture".into());
    }
    if review {
        if db.jobs.len() != 8
            || db.jobs.iter().any(|j| {
                j.route.local
                    || j.route.model != MODEL
                    || j.state != if j.planner { "Dispatched" } else { "Review" }
            })
        {
            return Err("Review requires the completed fixture.".into());
        }
    } else {
        fs::create_dir(dir.join("wt")).map_err(err)?;
    }
    let core = Arc::new(Core {
        db: Mutex::new(db),
        dir,
        app: AppHandle(AtomicBool::new(true)),
        active: Default::default(),
        git: Default::default(),
        queue: Default::default(),
        checking: Default::default(),
    });
    let ui = std::env::current_exe()
        .map_err(err)?
        .with_file_name("Prism-Live.exe");
    let mut child = runner::Managed(
        git::hidden(ui)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(err)?,
    );
    if review {
        // This path has no dispatcher. Drain view acknowledgements without
        // interpreting any bytes from the window as requests for new turns.
        let packet = frame(
            &core,
            &core.db.lock().map_err(err)?.clone(),
            6,
            false,
            "Saved run    /    Six worker transcripts    /    No active Codex sessions",
        )?;
        let mut input = child.0.stdin.take().ok_or("Missing UI input")?;
        input
            .write_all(&(packet.len() as u32).to_le_bytes())
            .map_err(err)?;
        input.write_all(packet.as_bytes()).map_err(err)?;
        let mut output = child.0.stdout.take().ok_or("Missing UI output")?;
        std::io::copy(&mut output, &mut std::io::sink()).map_err(err)?;
        let status = child.0.wait().map_err(err)?;
        return if status.success() {
            Ok(())
        } else {
            Err(format!("Blood review closed with {status}"))
        };
    }
    let result = serve(&core, &mut child.0, args.len() == 2);
    for c in core.active.lock().map_err(err)?.values() {
        c.stop.store(true, Ordering::Relaxed)
    }
    while !core.active.lock().map_err(err)?.is_empty() {
        thread::sleep(Duration::from_millis(40))
    }
    result
}

#[cfg(test)]
mod fixture_tests {
    use super::*;

    #[test]
    fn wire_separators_cannot_be_injected_by_tool_output() {
        let mut out = String::new();
        field(&mut out, "🙂\r\n1\0more", 5);
        assert_eq!(out, "🙂  1 \n");
    }

    #[test]
    fn only_fixed_stages_can_start_a_luna_plan() {
        let db = Db {
            projects: vec![state::Project::default()],
            ..Default::default()
        };
        for step in [1, 4] {
            let Action::Plan { model, prompt, .. } = next(&db, step).unwrap() else {
                panic!("expected plan")
            };
            assert_eq!(model, "gpt-6-luna");
            assert!(prompt.contains(if step == 1 { "exactly 2" } else { "exactly 4" }));
        }
        for step in [0, 2, 3, 5, 6, 7, 9, 16] {
            assert!(next(&db, step).is_err())
        }
    }

    #[test]
    fn rejects_the_wrong_count_and_dependent_plans() {
        let job = state::Job {
            planner: true,
            state: "Proposed".into(),
            plan: Some(state::Plan {
                tasks: vec![
                    Item::default(),
                    Item {
                        after: vec![0],
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }),
            ..Default::default()
        };
        let db = Db {
            jobs: vec![job],
            ..Default::default()
        };
        for n in [&TWO[..], &FOUR[..]] {
            assert!(matches!(batch(&db,n),Err(e) if e.contains("independent")));
        }
    }
}
