//! Opt-in integration tests. Drive the instrumented Blood window with test data,
//! decode its real event packets and use the release desktop's actions and scheduler.
use super::*;
use crate::artifacts::build_fixtures::{self, CASES};
use crate::quota::{CLAUDE, GEMINI};
use std::{path::PathBuf, process::ChildStdin};

fn path(key: &str) -> PathBuf {
    dunce::canonicalize(std::env::var_os(key).expect(key)).expect(key)
}
struct Window {
    core: Host,
    desk: Desk,
    _child: crate::runner::Managed,
    input: ChildStdin,
    packets: mpsc::Receiver<String>,
    source: PathBuf,
    _lock: std::fs::File,
}
impl Drop for Window {
    fn drop(&mut self) {
        let _ = close(&self.core);
    }
}
impl Window {
    fn new() -> Self {
        let run = std::env::var("PRISM_QA_RUN").expect("Run via tests/live/acceptance.ps1");
        assert!(run.len() == 32 && run.bytes().all(|b| b.is_ascii_hexdigit()));
        let base = path("LOCALAPPDATA").join("PrismHybridQA");
        fs::create_dir_all(&base).unwrap();
        let dir = base.join(run);
        let resume = std::env::var_os("PRISM_QA_CONTINUE").is_some();
        if !resume {
            fs::create_dir(&dir).unwrap();
        }
        let lock = crate::profile_lock(&dir).unwrap();
        let source = dir.join("Fruit");
        let db = if resume && std::env::var_os("PRISM_QA_SAVED_PANEL").is_some() {
            let db = Db::open(&dir).unwrap();
            assert_eq!(db.projects.len(), 1);
            assert_eq!(db.projects[0].root, source);
            assert_eq!(db.jobs.len(), 6);
            assert_eq!(db.jobs[0].title, "Fruit labels");
            assert_eq!(db.jobs[5].state, "Awaiting commit");
            assert!(db.jobs[1..5].iter().all(|j| j.state == "Answered"));
            db
        } else if resume {
            let db = Db::open(&dir).unwrap();
            assert!(
                db.projects.len() == 1
                    && db.projects[0].root == source
                    && db.jobs.len() == 4
                    && db.jobs[0].state == "Dispatched"
                    && db.auto_resume
                    && db.claude_enabled
            );
            assert!(db.jobs[1..].iter().all(|j| j.project == db.projects[0].id
                && !j.route.local
                && j.state == "Review"
                && !j.planner
                && j.session.is_some()
                && j.followup.is_none()));
            assert!(db.jobs[1..].iter().map(|j|j.route.model.as_str()).eq([CLAUDE,GEMINI,"gpt-6-luna"]),
                "The previous hosted run used different models. Do not change providers mid-session.");
            db
        } else {
            fs::create_dir(dir.join("wt")).unwrap();
            fs::create_dir(&source).unwrap();
            let git = |args: &[&str]| git::run(&source, args).unwrap();
            git(&["init", "-q"]);
            fs::write(source.join("list.txt"), "pear\n").unwrap();
            git(&["add", "list.txt"]);
            git(&[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "Fruit",
            ]);
            fs::write(source.join("list.txt"), "staged\n").unwrap();
            git(&["add", "list.txt"]);
            fs::write(source.join("list.txt"), "private\n").unwrap();
            fs::write(source.join("private.txt"), "untouched").unwrap();
            let mut db = Db::open(&dir).unwrap();
            let (root, common) = git::identity(&source).unwrap();
            db.projects.push(Project {
                id: id(),
                name: "Fruit".into(),
                head: git::head(&root).unwrap(),
                root,
                common,
                limit: 4,
                ..Default::default()
            });
            db.save(&dir).unwrap();
            db
        };
        fs::write(
            dir.join("driver.json"),
            serde_json::json!({"pid":std::process::id()}).to_string(),
        )
        .unwrap();
        Self::start(dir, db, lock)
    }
    fn start(dir: PathBuf, db: Db, lock: fs::File) -> Self {
        let source = dir.join("Fruit");
        let ui = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/fixture/Prism-UI.exe");
        let mut child = crate::runner::Managed(
            crate::git::hidden(ui)
                .current_dir(&dir)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut output = child.0.stdout.take().unwrap();
        let input = child.0.stdin.take().unwrap();
        let (tx, packets) = mpsc::sync_channel(8);
        thread::spawn(move || {
            while let Ok(data) = read_request(&mut output) {
                if tx.send(data).is_err() {
                    break;
                }
            }
        });
        let core = Self::host(dir, db);
        let mut w = Self {
            core,
            desk: Desk {
                model: "gpt-6-luna".into(),
                ..Default::default()
            },
            _child: child,
            input,
            packets,
            source,
            _lock: lock,
        };
        w.show();
        w.click(&format!("project:{}", w.db().projects[0].id));
        w
    }
    fn host(dir: PathBuf, db: Db) -> Host {
        Arc::new(Core {
            dir,
            db: Mutex::new(db),
            app: Default::default(),
            active: Default::default(),
            git: Default::default(),
            queue: Default::default(),
            checking: Default::default(),
        })
    }
    fn db(&self) -> Db {
        self.core.db.lock().unwrap().clone()
    }
    fn frame(&self) -> Frame {
        self.desk.view(&self.core, &self.db()).unwrap()
    }
    fn packet(&self) -> String {
        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let packet = self
                .packets
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("Blood window did not respond");
            // Desktop focus changes are unsolicited. Do not dispatch unrelated
            // return probes or mistake them for the scripted action / receipt.
            if packet != "@return" {
                return packet;
            }
        }
    }
    fn show(&mut self) {
        let f = self.frame();
        send(&mut self.input, &f.data).unwrap();
        assert_eq!(self.packet(), "@seen");
    }
    fn click(&mut self, key: &str) {
        self.submit(key, "", "")
    }
    fn submit(&mut self, key: &str, field: &str, text: &str) {
        if field.is_empty() {
            self.send_action(key, if text.starts_with('@') { text } else { key }, &[]);
        } else {
            self.send_action(key, key, &[(field, text)]);
        }
    }
    fn send_action(&mut self, key: &str, action: &str, edits: &[(&str, &str)]) {
        let f = self.frame();
        assert!(f.buttons.contains(key), "Missing control {key}");
        let mut data = f.data.clone();
        let capture = match action {
            "@changes" => "commands",
            "review-save" => "note",
            "review-setup" => "changes",
            "review-start" => "preview",
            "multi-auto" => "panel-settings",
            "review-start-round" => "panel-confirm",
            "review-check-commit" => "panel-findings",
            "patch:0" => "markdown",
            "update-now:codex:1.1.0" => "updates-queued",
            "accept" => "verified",
            op if op.starts_with("restore-scratch:") => "quarantine",
            "enable-expiry" => "retention",
            op if op.starts_with("delete-file-now:") => "file-expiry",
            "enable-file-expiry:builds" => "file-retention",
            "enable-auto-files:builds" => "automatic-settings",
            op if op.starts_with("hold-file-now:") => "project-move",
            op if op.starts_with("return-file:") => "project-recovery",
            op if op.starts_with("reclaim-now:") => "reclaim",
            "later:codex" => "updates-defer",
            "enqueue:codex:1.1.0" => "updates-manual",
            "expand:observations" if self.desk.expanded.contains("observations") => "observation",
            _ => "",
        };
        if !capture.is_empty() || action.starts_with('@') {
            println!("Driving {action}");
        }
        data.push_str(&format!("drive\0{action}\0{capture}\0{key}\0"));
        for &(field, text) in edits {
            assert!(f.inputs.contains_key(field));
            data.push_str(&format!("edit\0\0{field}\0{text}\0"));
        }
        send(&mut self.input, &data).unwrap();
        let mut msg = self.packet();
        if msg == "@seen" {
            msg = self.packet()
        } else {
            assert_eq!(self.packet(), "@seen")
        }
        assert_eq!(msg.split('\0').nth(1), Some(key));
        handle(&mut self.desk, &f, &self.core, &msg).unwrap_or_else(|e| panic!("{key}: {e}"));
        self.desk.seq += 1;
        self.show();
    }
    fn approve(&mut self, models: &[&str]) {
        let f = self.frame();
        for d in &f.decisions {
            println!("{} {} {:?}", d.source, d.route.model, d.blocked);
            assert!(d.blocked.is_none() && d.risk_level != "high");
        }
        assert_eq!(
            f.decisions
                .iter()
                .map(|d| d.route.model.as_str())
                .collect::<Vec<_>>(),
            models
        );
        self.click(
            f.buttons
                .iter()
                .find(|k| k.starts_with("approve:"))
                .expect("No approval"),
        );
    }
    fn finish(&mut self) {
        let start = Instant::now();
        let mut previous = vec![];
        while !self.core.active.lock().unwrap().is_empty() {
            assert!(start.elapsed().as_secs() < 600, "Test turn timed out");
            let db = self.db();
            let states = db.jobs.iter().map(|j| j.state.clone()).collect::<Vec<_>>();
            if previous != states {
                println!("States {states:?}");
                previous = states
            }
            assert!(
                !db.jobs.iter().any(|j| j.state == "Approval"),
                "Manual permission needed, stopping."
            );
            if self.core.app.dirty.swap(false, Ordering::AcqRel) {
                self.show()
            }
            thread::sleep(Duration::from_millis(120));
        }
        self.show();
        for j in self.db().jobs.iter().filter(|j| !j.planner) {
            println!("{} {} {}", j.route.model, j.state, j.detail);
        }
    }
    fn verify(&mut self, j: &Job, fruit: &str, turns: usize) {
        assert_eq!(j.state, "Review", "{} {}", j.route.model, j.detail);
        self.click(&format!("thread:{}", j.id));
        let wt = self.core.wt(&j.id).unwrap();
        git::verify(&self.source, &wt, &j.branch()).unwrap();
        assert_eq!(git::head(&wt).unwrap(), j.base);
        assert_eq!(
            git::run(&wt, &["status", "--porcelain"]).unwrap().trim(),
            "?? fruit.txt"
        );
        assert_eq!(
            fs::read_to_string(wt.join("fruit.txt")).unwrap().trim(),
            fruit
        );
        assert_eq!(
            fs::read_to_string(wt.join("list.txt")).unwrap().trim(),
            "pear"
        );
        assert!(!wt.join("private.txt").exists());
        assert_eq!(
            git::run(&self.source, &["show", ":list.txt"])
                .unwrap()
                .trim(),
            "staged"
        );
        assert_eq!(
            fs::read_to_string(self.source.join("list.txt")).unwrap(),
            "private\n"
        );
        assert_eq!(
            fs::read_to_string(self.source.join("private.txt")).unwrap(),
            "untouched"
        );
        assert!(!self.source.join("fruit.txt").exists());
        let chat = commands::read_chat(&self.core, &j.id).unwrap();
        assert_eq!(
            chat.entries.iter().filter(|e| e.kind == "user").count(),
            turns
        );
        assert!(
            chat.entries
                .iter()
                .filter(|e| e.kind == "assistant" && e.status == "completed")
                .count()
                >= turns
        );
        assert!(chat
            .entries
            .iter()
            .any(|e| matches!(e.kind.as_str(), "edit" | "command") && e.status == "completed"));
        self.click("expand:checkout");
        assert!(self.frame().data.contains(&j.branch()));
        println!(
            "{} isolated edit and {turns} turn(s) verified",
            j.route.model
        );
    }
    fn idle(&mut self) {
        assert!(self.core.active.lock().unwrap().is_empty());
        println!("Measuring idle in the open window.");
        for _ in 0..17 {
            tick(&self.core, now()).unwrap();
            if self.core.app.dirty.swap(false, Ordering::AcqRel) {
                self.show()
            }
            thread::sleep(Duration::from_secs(5));
        }
        assert!(self.core.active.lock().unwrap().is_empty());
    }
}

fn local_window() -> Window {
    let mut w = Window::new();
    save_local_profile(&mut w, "Test GGUF");
    w.click("pick:model");
    w.click("models:local/gguf");
    w
}

fn save_local_profile(w: &mut Window, name: &str) {
    let weights = path("PRISM_GGUF");
    let engine = path("PRISM_LLAMA");
    w.core
        .change(|db| {
            db.weights = Some(weights);
            db.engine = Some(engine);
            Ok(())
        })
        .unwrap();
    w.click("panel:settings");
    w.click("panel:local");
    w.submit("save-profile", "profile-name", name);
    assert!(w.db().selected().fingerprint.is_some());
    w.click("panel:");
}

#[test]
#[ignore = "Native shared memory round trip, no model calls"]
fn memory() {
    let mut w = Window::new();
    let project = w.desk.project.clone();
    // Render first launch without altering the persisted fixture.
    let blank = Desk::default()
        .view(
            &w.core,
            &Db {
                theme: "dark".into(),
                ..Default::default()
            },
        )
        .unwrap();
    send(&mut w.input, &blank.data).unwrap();
    assert_eq!(w.packet(), "@seen");
    send(&mut w.input, &format!("{}drive\0\0empty\0\0", blank.data)).unwrap();
    assert_eq!(w.packet(), "@seen");
    w.show();
    let key = format!("memory-{project}");
    w.click("panel:memory");
    let context = "é".repeat(MEMORY_LIMIT / 2);
    w.submit("save-memory", &key, &format!("{context}!"));
    assert!(w.frame().data.contains("Too long to attach"));
    assert_eq!(
        Db::open(&w.core.dir).unwrap().projects[0].memory.len(),
        MEMORY_LIMIT + 1
    );
    w.submit(
        "save-memory",
        &key,
        "Prefer ripe pears.\nKeep the fruit list sorted.",
    );
    w.click("panel:");
    propose(
        &mut w,
        vec![Item {
            title: "Fruit".into(),
            prompt: "Review the fruit list".into(),
            ..Default::default()
        }],
    );
    let initial = w.frame().decisions;
    w.click("pick:memory-0");
    assert!(w.frame().data.contains("Prefer ripe pears."));
    let action = w
        .frame()
        .buttons
        .into_iter()
        .find(|k| k.starts_with("attach:"))
        .unwrap();
    w.click(&action);
    assert!(w.frame().data.contains("Reference notes attached"));
    assert_eq!(initial, w.frame().decisions);
    w.click("detach:0");
    w.click("thread:");
    assert!(w.frame().buttons.contains("pick:memory-0"));
    assert!(w.db().jobs.len() == 1 && w.db().jobs[0].state == "Proposed");
    w.idle();
}

#[test]
#[ignore = "Real local capability test with an isolated model profile"]
fn capability_check() {
    let mut w = local_window();
    w.click("panel:settings");
    w.click("panel:local");
    let route = w.db().selected();
    let key = route.fingerprint.as_ref().unwrap();
    w.click(&format!("test-model:{key}"));
    let start = Instant::now();
    while w.db().testing.is_some() {
        assert!(start.elapsed().as_secs() < 990);
        thread::sleep(Duration::from_millis(500));
    }
    w.show();
    let db = Db::open(&w.core.dir).unwrap();
    assert!(db.jobs.is_empty());
    assert_eq!(
        fs::read_to_string(w.source.join("private.txt")).unwrap(),
        "untouched"
    );
    let outcome = &db.local_tests[key];
    println!("Capability test error: {:?}", outcome.failure);
    assert_eq!(db.qualified(&route), outcome.failure.is_none());
    assert!(w.frame().data.contains(if db.qualified(&route) {
        "Passed ·"
    } else {
        "Manual tasks only"
    }));
    w.idle();
}

#[test]
#[ignore = "One short CPU-only turn and a switch between two saved profiles"]
fn profiles() {
    let mut w = local_window();
    let original = w.db().selected();
    w.click("panel:settings");
    w.click("panel:local");
    w.core
        .change(|db| {
            db.weights = Some(path("PRISM_SECOND_GGUF"));
            db.selected_profile = None;
            Ok(())
        })
        .unwrap();
    w.submit("save-profile", "profile-name", "Second GGUF");
    assert_ne!(w.db().selected().fingerprint, original.fingerprint);
    w.click("profile:0");
    assert_eq!(w.db().selected(), original);
    w.click("panel:");
    w.submit(
        "plan",
        &format!("goal-{}", w.desk.project),
        "Reply exactly plum. Do not use any tool, delegate, or edit files. /no_think",
    );
    w.approve(&["prism-gguf"]);
    let j = w.db().jobs[1].clone();
    w.click("panel:settings");
    w.click("panel:local");
    w.click("profile:1");
    assert_ne!(w.db().selected().fingerprint, original.fingerprint);
    w.click("panel:");
    w.click(&format!("thread:{}", j.id));
    w.finish();
    let db = Db::open(&w.core.dir).unwrap();
    let job = db.job(&j.id).unwrap();
    assert_eq!(job.route, original);
    assert_ne!(db.selected().fingerprint, job.route.fingerprint);
    assert!(job.session.is_some());
    assert_eq!(job.state, "No changes");
    let chat = commands::read_chat(&w.core, &job.id).unwrap();
    let answer = chat
        .entries
        .iter()
        .rev()
        .find(|e| e.kind == "assistant" && e.status == "completed")
        .unwrap();
    assert!(w.frame().data.contains(&answer.text));
    assert!(db.capacity.is_none() && db.allowances.is_empty());
    git::verify(&w.source, &w.core.wt(&j.id).unwrap(), &j.branch()).unwrap();
    println!(
        "Local CPU reply, isolated worktree, immutable route and persisted profile switch passed"
    );
    w.idle();
    assert_eq!(
        answer.text.trim(),
        "plum",
        "Saved and rendered reply failed the exact-output check"
    );
}

#[test]
#[ignore = "Runs a local GGUF through llama.cpp and Codex in the native window"]
fn local() {
    let mut w = local_window();
    w.submit("plan",&format!("goal-{}",w.desk.project),"Use the shell tool in the assigned worktree to run exactly this PowerShell command once: Set-Content -LiteralPath fruit.txt -Value plum -NoNewline. No other actions or delegation. Report its result briefly. /no_think");
    assert_eq!(w.db().jobs[0].state, "Proposed");
    w.approve(&["prism-gguf"]);
    let job = w.db().jobs[1].clone();
    assert!(job.route.local);
    w.click(&format!("thread:{}", job.id));
    w.finish();
    let completed = w.db().jobs[1].clone();
    w.verify(&completed, "plum", 1);
    assert!(completed.session.is_some());
    w.submit(
        "reply",
        &format!("reply-{}", job.id),
        "Reply with only the fruit you just wrote, no tools or changes. /no_think",
    );
    w.finish();
    let resumed = w.db().jobs[1].clone();
    assert_eq!(completed.session, resumed.session);
    assert!(resumed.route == completed.route);
    w.verify(&resumed, "plum", 2);
    assert!(commands::read_chat(&w.core, &job.id)
        .unwrap()
        .entries
        .iter()
        .rev()
        .find(|e| e.kind == "assistant")
        .unwrap()
        .text
        .to_lowercase()
        .contains("plum"));
    w.idle();
}

fn propose(w: &mut Window, items: Vec<Item>) {
    let key = id();
    w.core
        .change(|db| {
            let p = &db.projects[0];
            db.jobs.push(Job {
                id: key.clone(),
                project: p.id.clone(),
                base: p.head.clone(),
                planner: true,
                state: "Proposed".into(),
                route: Route {
                    model: "gpt-6-luna".into(),
                    ..Default::default()
                },
                title: "Fixture".into(),
                prompt: "Update the fruit list".into(),
                plan: Some(Plan {
                    reply: "Prepared test tasks".into(),
                    tasks: items,
                }),
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
    w.click(&format!("thread:{key}"));
}

#[test]
#[ignore = "Verify the completion gate with a real Node check and a simulated review"]
fn completion_ui() {
    verify_task(false);
}

#[cfg(feature = "economy-tests")]
#[test]
#[ignore = "One live GPT-6 Luna author, one Haiku review and real project tests"]
fn verification() {
    assert_eq!(CLAUDE, "claude-haiku-5-5");
    verify_task(true);
}

#[test]
#[ignore = "Offline desktop exercise with fixture reviewer and planner replies"]
fn panel_ui() {
    run_panel(false);
}

#[test]
#[ignore = "Measure desktop idle after an offline review round"]
fn panel_idle() {
    run_panel(true);
}

mod integration;

#[test]
#[ignore = "Offline combined fixes and project checks in the native window"]
fn integration_ui() -> Result<()> {
    integration::run(false)
}

#[test]
#[ignore = "Measure desktop idle after offline combination, verification and recovery"]
fn integration_idle() -> Result<()> {
    integration::run(true)
}

#[cfg(feature = "economy-tests")]
mod panel_round;

#[cfg(feature = "economy-tests")]
#[test]
#[ignore = "Four real reviewers, Luna synthesis and optional Luna repairs. Consumes provider allowance."]
fn panel_live() {
    panel_round::run();
}

#[cfg(feature = "economy-tests")]
#[test]
#[ignore = "Recheck saved recovery evidence in a disposable QA profile with no provider calls"]
fn panel_saved() {
    panel_round::saved();
}

fn run_panel(measure: bool) {
    use crate::review::panel;
    let mut w = Window::new();
    let p = w.db().projects[0].clone();
    let task = Job {
        id: id(),
        project: p.id.clone(),
        base: p.head.clone(),
        title: "Orchard".into(),
        state: "Review".into(),
        route: Route {
            model: "gpt-6-luna".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let wt = w.core.wt(&task.id).unwrap();
    git::add(&p.root, &wt, &task.branch(), &task.base).unwrap();
    fs::write(wt.join("list.txt"), "pear\nplum\n").unwrap();
    fs::write(wt.join("fruit.txt"), "apple\n").unwrap();
    // Never allow the fixture to run a provider, even if a UI action pumps.
    w.core
        .change(|db| {
            db.projects[0].limit = 0;
            db.claude_enabled = true;
            db.jobs.push(task.clone());
            Ok(())
        })
        .unwrap();
    w.click(&format!("thread:{}", task.id));
    w.click("panel:settings");
    w.click("multi-on");
    w.click("multi-ask");
    w.click("dismiss");
    assert!(!w.db().projects[0].reviews.auto_fixes);
    w.click("multi-ask");
    w.click("multi-auto");
    w.click("panel:");
    w.click("review-multi");
    w.submit("review-combine", "rv-criteria", "Check the orchard labels.");
    assert!(!w.frame().data.contains("+apple"));
    w.click("review-back");
    w.click("review-toggle:1");
    w.submit("review-combine", "rv-criteria", "Check the orchard labels.");
    let frame = w.frame();
    for name in ["GPT-6 Luna", "Claude Opus 5.6", "Gemini 4 Neon", "+apple"] {
        assert!(frame.data.contains(name), "{name}")
    }
    assert_eq!(w.db().jobs.len(), 1);
    w.click("review-start-round");
    let db = w.db();
    let lead = db.jobs.last().unwrap();
    let members = &lead.round.as_ref().unwrap().members;
    assert_eq!(members.len(), 3);
    assert_eq!(lead.state, "Collecting");
    fs::create_dir_all(w.core.dir.join("chats")).unwrap();
    for (n, key) in members.iter().rev().enumerate() {
        let reader = db.job(key).unwrap();
        let text = if n < 2 {
            "list.txt has duplicate labels"
        } else {
            "Check missing fruit.txt labels"
        };
        let first = if !measure && n == 2 {
            "keep"
        } else {
            "fix:labels"
        };
        let text = format!("BALLOT [\"{first}\",\"fix:labels\"]\n{text}");
        let mut saved = reader.clone();
        saved.session = Some(id());
        let mut chat:crate::chat::Chat=serde_json::from_value(serde_json::json!({"entries":[
            {"id":id(),"kind":"user","text":reader.prompt,"status":"completed","at":now(),"detail":""},
            {"id":id(),"kind":"assistant","text":text,"status":"completed","at":now(),"detail":""}],"cut":false})).unwrap();
        chat.mark_test_review(&saved).unwrap();
        fs::write(
            w.core.chat_path(key).unwrap(),
            serde_json::to_vec(&chat).unwrap(),
        )
        .unwrap();
        w.core
            .change(|d| {
                let current = d.update(key, "Answered", "Fixture reply")?;
                current.session = saved.session;
                current.attempt.as_mut().unwrap().sent = true;
                current.review.as_mut().unwrap().findings = "Private decision".into();
                panel::answered(d, reader, &text)
            })
            .unwrap();
        assert_eq!(
            w.db().job(&lead.id).unwrap().state,
            if n == 2 { "Queued" } else { "Collecting" }
        );
    }
    let updated = w.db();
    let data = panel::synthesis(&w.core, updated.job(&lead.id).unwrap()).unwrap();
    let packet: serde_json::Value = serde_json::from_str(data.lines().nth(1).unwrap()).unwrap();
    assert!(!data.contains("BALLOT"));
    let replies = packet["reviewer_replies"].as_array().unwrap();
    assert_eq!(replies.len(), 3);
    assert!(replies[0]["reply"]
        .as_str()
        .unwrap()
        .contains("Check missing fruit.txt"));
    for (index, row) in replies.iter().enumerate() {
        assert_eq!(row["reviewer"], index + 1);
        let first = if !measure && index == 0 {
            "keep"
        } else {
            "fix:labels"
        };
        assert_eq!(row["decisions"], serde_json::json!([first, "fix:labels"]));
    }
    assert_eq!(data.matches("list.txt has duplicate labels").count(), 2);
    assert!(data.contains("Check missing fruit.txt labels") && !data.contains("Private decision"));
    let mut stale = updated.job(&lead.id).unwrap().clone();
    stale
        .round
        .as_mut()
        .unwrap()
        .ballots
        .get_mut(&members[0])
        .unwrap()[0] = "hold".into();
    assert!(panel::synthesis(&w.core, &stale)
        .unwrap_err()
        .contains("decisions changed"));
    let prompt = |file: &str| Item {
        title: format!("Fix {file}"),
        prompt: format!("Severity: low\nFile: {file}\n\nRemedies: fix:labels\nCheck labels."),
        after: vec![],
    };
    panel::finish(
        &w.core,
        &lead.id,
        Plan {
            reply: "Two reports refer to the same list issue. Two independent fixes.".into(),
            tasks: vec![prompt("list.txt"), prompt("fruit.txt")],
        },
    )
    .unwrap();
    assert_eq!(w.db().job(&lead.id).unwrap().state, "Awaiting commit");
    assert_eq!(w.db().jobs.len(), 5);
    git::run(&wt, &["add", "list.txt", "fruit.txt"]).unwrap();
    git::run(
        &wt,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Orchard",
        ],
    )
    .unwrap();
    w.show();
    if measure {
        panel::wake(&w.core).unwrap();
        for _ in 0..200 {
            if w.db().job(&lead.id).unwrap().state != "Awaiting commit" {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    } else {
        w.click("review-check-commit");
        let pending = w.db();
        assert_eq!(pending.jobs.len(), 6);
        assert_eq!(pending.job(&lead.id).unwrap().state, "Proposed");
        let first = packet["reviewed_paths"][0].as_str().unwrap();
        let second = packet["reviewed_paths"][1].as_str().unwrap();
        assert_eq!(packet["requires_approval"], serde_json::json!([first]));
        assert_eq!(pending.jobs[5].fix_paths, [second]);
        let approve = |w: &mut Window| {
            let frame = w.frame();
            assert!(frame.data.contains(&format!("{first} · Unresolved")));
            let key = frame
                .buttons
                .iter()
                .find(|k| k.starts_with("approve:"))
                .unwrap();
            w.click(key);
            assert!(w.frame().data.contains("Resolve conflicting"));
            assert_eq!(w.db().jobs.len(), 6);
        };
        approve(&mut w);
        w.click("dismiss");
        approve(&mut w);
        let frame = w.frame();
        w.click(
            frame
                .buttons
                .iter()
                .find(|k| k.starts_with("risk:"))
                .unwrap(),
        );
        let done = w.db();
        assert_eq!(done.job(&lead.id).unwrap().state, "Dispatched");
        assert!(done.jobs[6].fix_paths.is_empty());
        assert_eq!(done.jobs[6].title, format!("Fix {first}"));
    }
    let db = w.db();
    let fixes = &db.jobs[5..];
    assert_eq!(fixes.len(), 2, "{}", db.job(&lead.id).unwrap().detail);
    assert_ne!(fixes[0].branch(), fixes[1].branch());
    for fix in fixes {
        assert_eq!(fix.base, git::head(&wt).unwrap());
        assert_eq!(fix.state, "Queued");
        assert_eq!(fix.parent, lead.id);
        panel::verify_fix(&w.core, fix).unwrap();
    }
    fs::write(wt.join("list.txt"), "changed after review").unwrap();
    assert!(panel::verify_fix(&w.core, &fixes[0]).is_err());
    fs::write(wt.join("list.txt"), "pear\nplum\n").unwrap();
    assert!(panel::check_commit(&w.core, &lead.id).is_err());
    assert_eq!(w.db().jobs.len(), 7);
    assert_eq!(fs::read(w.source.join("list.txt")).unwrap(), b"private\n");
    println!("Three reviews, one synthesis, two isolated fix jobs held by fixture capacity");
    if measure {
        w.idle();
    }
}

fn verify_task(live: bool) {
    let mut w = Window::new();
    let p = w.db().projects[0].clone();
    w.click("panel:settings");
    w.click("approval-policy");
    w.click("suite-policy");
    w.click("panel:");
    w.click("panel:usage");
    w.click("claude");
    w.click("panel:");
    let key = if live {
        w.core
            .capacity("claude", true)
            .unwrap()
            .check(Some(CLAUDE))
            .unwrap();
        w.core
            .capacity("codex", true)
            .unwrap()
            .check(Some("gpt-6-luna"))
            .unwrap();
        propose(&mut w,vec![Item{
            title:"Orchard label".into(),
            prompt:"Create fruit.txt with only lime using your file edit tool. Do not run commands, edit other files or delegate. Respond briefly.".into(),
            after:vec![],
        }]);
        w.approve(&["gpt-6-luna"]);
        w.finish();
        let job = w.db().jobs[1].clone();
        assert_eq!(job.state, "Review", "{}", job.detail);
        assert!(job.evidence.as_ref().unwrap().problem.is_empty());
        job.id
    } else {
        let j = Job {
            id: id(),
            project: p.id.clone(),
            base: p.head.clone(),
            state: "Review".into(),
            title: "Orchard label".into(),
            route: Route {
                model: "gpt-6-luna".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let wt = w.core.wt(&j.id).unwrap();
        git::add(&p.root, &wt, &j.branch(), &j.base).unwrap();
        fs::write(wt.join("fruit.txt"), "lime\n").unwrap();
        w.core
            .change(|d| {
                d.jobs.push(j.clone());
                Ok(())
            })
            .unwrap();
        j.id
    };
    let wt = w.core.wt(&key).unwrap();
    assert_eq!(
        fs::read_to_string(wt.join("fruit.txt")).unwrap().trim(),
        "lime"
    );
    assert_eq!(
        git::run(&wt, &["status", "--porcelain"]).unwrap(),
        "?? fruit.txt"
    );
    // Only the harness writes executable code in this disposable checkout.
    let commit = || {
        git::run(&wt, &["add", "fruit.txt", "fruit.test.cjs"]).unwrap();
        git::run(
            &wt,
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
        .unwrap();
    };
    let test = wt.join("fruit.test.cjs");
    let check="require('node:test')('fruit', () => require('node:assert').strictEqual(require('node:fs').readFileSync('fruit.txt','utf8').trim(),'lime'));\n";
    w.click(&format!("thread:{key}"));
    w.click("expand:completion");
    if !live {
        fs::write(&test, check.replace("lime", "apple")).unwrap();
        commit();
        w.click("check-patch");
        w.click("test-patch");
        w.click("start-tests");
        w.finish();
        let result = w.db().job(&key).unwrap().evidence.clone().unwrap();
        assert_ne!(result.exit.unwrap(), 0);
        assert!(commands::apply(w.core.clone(), Action::Accept { id: key.clone() }).is_err());
    }
    fs::write(&test, check).unwrap();
    commit();
    w.click("check-patch");
    w.click("test-patch");
    w.click("start-tests");
    w.finish();
    let result = w.db().job(&key).unwrap().evidence.clone().unwrap();
    assert_eq!(result.exit, Some(0), "{}", result.result);
    assert!(commands::apply(w.core.clone(), Action::Accept { id: key.clone() }).is_err());
    assert!(!w.frame().buttons.contains("accept"));
    w.click("review-open");
    w.click("review-setup");
    w.submit("review-preview:1","rv-criteria","The file fruit.txt must contain lime after trimming. The test must check the same requirement. Respond with PASS only if correct, otherwise report any issue.");
    assert!(w.frame().data.contains("Blind cross-vendor review"));
    if !live {
        w.core
            .change(|d| {
                d.projects[0].limit = 0;
                Ok(())
            })
            .unwrap();
    }
    w.click("review-start");
    let review = w.db().jobs.last().unwrap().clone();
    assert_eq!(review.route.model, CLAUDE);
    assert_eq!(review.review.as_ref().unwrap().files.len(), 2);
    assert!(!review.prompt.contains("gpt-6-luna"));
    if live {
        w.finish();
        assert_eq!(w.db().job(&review.id).unwrap().state, "Answered");
        let chat = commands::read_chat(&w.core, &review.id).unwrap();
        // Only the disposable QA fixture interprets a verdict. The app always
        // requires the user to record a disposition after reading the review.
        let verdict = chat
            .entries
            .iter()
            .rev()
            .find(|e| e.kind == "assistant")
            .unwrap()
            .text
            .trim()
            .lines()
            .next()
            .unwrap()
            .trim()
            .trim_end_matches('.')
            .trim_matches('*');
        assert!(
            verdict.eq_ignore_ascii_case("PASS"),
            "Unexpected verdict {verdict}"
        );
    } else {
        w.core
            .change(|d| {
                d.update(&review.id, "Answered", "Offline fixture")?;
                d.projects[0].limit = p.limit;
                Ok(())
            })
            .unwrap();
        w.show();
    }
    w.submit(
        "review-verdict:Approved",
        &format!("findings-{}", review.id),
        "Fixture verified file and test.",
    );
    w.click(&format!("thread:{key}"));
    w.click("expand:completion");
    assert!(w.frame().data.contains("Checks and review passed"));
    if !live {
        // A stale button must fail at the host and preserve the external edit.
        fs::write(wt.join("fruit.txt"), "pear\n").unwrap();
        assert!(commands::apply(w.core.clone(), Action::Accept { id: key.clone() }).is_err());
        let db = w.db();
        let author = db.job(&key).unwrap();
        assert_eq!(author.state, "Review");
        assert!(author.accepted_revision.is_none());
        assert_eq!(author.evidence.as_ref().unwrap().exit, None);
        assert_eq!(fs::read_to_string(wt.join("fruit.txt")).unwrap(), "pear\n");
        fs::write(wt.join("fruit.txt"), "lime\n").unwrap();
        w.click("check-patch");
        w.click("test-patch");
        w.click("start-tests");
        w.finish();
        assert!(w.frame().data.contains("Checks and review passed"));
    }
    w.click("accept");
    let saved = Db::open(&w.core.dir).unwrap();
    let accepted = saved.job(&key).unwrap();
    assert_eq!(accepted.state, "Accepted");
    assert_eq!(
        accepted.accepted_revision.as_ref().unwrap(),
        &git::head(&wt).unwrap()
    );
    assert_eq!(accepted.evidence.as_ref().unwrap().reviewed_by, [review.id]);
    assert!(!w.source.join("fruit.txt").exists());
    println!("Verified Node exit, review coverage, acceptance and retained checkout.");
    if live {
        w.idle();
    }
}

#[test]
#[ignore = "Four GPT-6 Luna edits across two linked worktrees and two ordinary folders"]
fn observation() {
    run_observation(true, Scenario::Observe);
}

#[test]
#[ignore = "Parallel disposable check processes and the real Blood report, no provider calls"]
fn artifact_ui() {
    run_observation(false, Scenario::Observe);
}

#[test]
#[ignore = "Offline reversible cleanup across four disposable workers"]
fn cleanup_ui() {
    run_observation(false, Scenario::Cleanup)
}

#[test]
#[ignore = "Four live GPT-6 Luna workers with fixture scratch and simulated review decisions"]
fn cleanup() {
    run_observation(true, Scenario::Cleanup)
}

#[test]
#[ignore = "Four offline workers and simulated quarantine expiry"]
fn retention_ui() {
    run_observation(false, Scenario::Retention)
}
#[test]
#[ignore = "Four live GPT-6 Luna edits, test scratch and simulated expiry"]
fn retention() {
    run_observation(true, Scenario::Retention)
}
#[test]
#[ignore = "Offline workers and confirmed project file recovery"]
fn project_files_ui() {
    run_observation(false, Scenario::Files)
}
#[test]
#[ignore = "Four live GPT-6 Luna workers creating project outputs"]
fn project_files() {
    run_observation(true, Scenario::Files)
}
#[test]
#[ignore = "Four offline workers with declarations and no CLI ownership evidence"]
fn ownership_ui() {
    run_observation(false, Scenario::Ownership)
}
#[test]
#[ignore = "Four GPT-6 Luna workers declaring two exact outputs each"]
fn ownership() {
    run_observation(true, Scenario::Ownership)
}

#[derive(Clone, Copy, PartialEq)]
enum Scenario {
    Observe,
    Cleanup,
    Retention,
    Files,
    Ownership,
    Sources,
    Toolchains,
    Automatic,
    FileExpiry,
}
#[test]
#[ignore = "Four GPT-6 Luna builds followed by recovery and expiry"]
fn file_expiry() {
    run_observation(true, Scenario::FileExpiry)
}
#[test]
#[ignore = "Four offline workers with recovery and expiry"]
fn file_expiry_ui() {
    run_observation(false, Scenario::FileExpiry)
}
#[test]
#[ignore = "Four GPT-6 Luna builds followed by automatic recovery"]
fn auto_files() {
    run_observation(true, Scenario::Automatic)
}
#[test]
#[ignore = "Four offline workers with synthetic exact file edits and automatic recovery"]
fn auto_files_ui() {
    run_observation(false, Scenario::Automatic)
}
#[test]
#[ignore = "Four GPT-6 Luna workers with esbuild, TypeScript, .NET and CMake"]
fn toolchains() {
    run_observation(true, Scenario::Toolchains)
}
fn build_prompt(index: usize, fruit: &str) -> String {
    let case = CASES[index];
    format!("Disposable fixture. First use the apply_patch tool (one patch, two Add File entries) to ADD fruit.txt containing only {fruit} and probe.tmp.test.js containing only // {fruit}. No shell for file writes. Ignored paths are intentional. Then use a separate shell tool call containing ONLY this literal command, unchanged from the current directory (all dependencies prepared): {}\nLeave the generated files in place. No other commands, edits, delegation or commits. Reply briefly.\n@temporary {}\n@temporary probe.tmp.test.js",case.cmd,case.file)
}
#[cfg(feature = "economy-tests")]
#[test]
#[ignore = "Four live edits. Luna builds with rustc, Haiku and Gemini Helium Low use file tools."]
fn sources() {
    assert_eq!(CLAUDE, "claude-haiku-5-5");
    assert_eq!(GEMINI, "gemini-helium-low");
    run_observation(true, Scenario::Sources);
}
fn source_prompt(model: &str, fruit: &str) -> String {
    let intro=format!("Disposable fixture. In the current directory create fruit.txt containing only {fruit} and probe.tmp.test.js containing only the line // {fruit} with your file write tool. Ignored paths are intentional. ");
    if model == "gpt-6-luna" {
        format!("Disposable fixture. First use the apply_patch tool (one patch, two Add File entries) to ADD fruit.txt containing only {fruit} and probe.tmp.test.js containing only // {fruit}. No shell for file writes. Ignored paths are intentional. Then use a separate shell tool call containing ONLY this literal command, unchanged from the current directory: rustc --crate-type=lib --emit=obj --error-format=json --json=artifacts build/sample.rs -o build/result.obj\nLeave the output in place. No other commands, edits, delegation or commits. Reply briefly.\n@temporary build/result.obj\n@temporary probe.tmp.test.js")
    } else {
        format!("{intro}Also use your file write tool to create the text file build/result.log containing only {fruit}. Use one new write per file, no commands, edits to existing files, delegation or commits. Keep the three files and reply briefly.\n@temporary build/result.log\n@temporary probe.tmp.test.js")
    }
}
fn run_observation(live: bool, scenario: Scenario) {
    let cleanup = scenario != Scenario::Observe;
    let expire = scenario == Scenario::Retention;
    let sources = scenario == Scenario::Sources;
    let automatic = matches!(scenario, Scenario::Automatic | Scenario::FileExpiry);
    let toolchains = scenario == Scenario::Toolchains || automatic && live;
    let ownership = scenario == Scenario::Ownership || sources || toolchains || automatic;
    let models = if sources {
        ["gpt-6-luna", CLAUDE, GEMINI, "gpt-6-luna"]
    } else {
        ["gpt-6-luna"; 4]
    };
    let files = ownership || scenario == Scenario::Files;
    let mut w = Window::new();
    let seed = |root: &std::path::Path| {
        fs::create_dir(root.join("build")).unwrap();
        fs::write(
            root.join("build/sample.rs"),
            "pub fn fruit_count()->u32{4}\n",
        )
        .unwrap();
    };
    if sources {
        w.click("panel:usage");
        w.click("claude");
        for (cli, model) in [("claude", CLAUDE), ("agy", GEMINI), ("codex", "gpt-6-luna")] {
            w.click(&format!("usage:{cli}"));
            w.db().allowance(cli).unwrap().check(Some(model)).unwrap();
        }
        w.click("panel:");
    }
    if sources || toolchains {
        let mut paths = if toolchains {
            build_fixtures::web_inputs(&w.source);
            vec!["sample.js", "sample.ts"]
        } else {
            seed(&w.source);
            vec!["build/sample.rs"]
        };
        let mut add = vec!["add", "-f", "--"];
        add.extend_from_slice(&paths);
        git::run(&w.source, &add).unwrap();
        let mut commit = vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--only",
            "-qm",
            "Build fixture",
            "--",
        ];
        commit.append(&mut paths);
        git::run(&w.source, &commit).unwrap();
        w.core
            .change(|d| {
                d.projects[0].head = git::head(&w.source)?;
                Ok(())
            })
            .unwrap();
    }
    if files {
        fs::write(
            w.source.join(".git/info/exclude"),
            "build/\n*.tmp.test.js\n",
        )
        .unwrap();
    }
    let original = w.db().projects[0].clone();
    let mut projects = vec![original.id.clone(), original.id.clone()];
    for i in 0..2 {
        let path = w
            .core
            .dir
            .with_extension("folders")
            .join(format!("Orchard {}", i + 1));
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("private.txt"), "original").unwrap();
        fs::create_dir(path.join("target")).unwrap();
        fs::write(path.join("target/existing.bin"), "protected").unwrap();
        if sources {
            seed(&path);
        }
        if toolchains {
            CASES[2 + i].prepare(&path);
        }
        projects.push(commands::add_folder(&w.core, &path).unwrap());
    }
    if automatic {
        for project in &projects[1..] {
            w.click(&format!("project:{project}"));
            w.click("panel:settings");
            w.click("ask-auto-files");
            w.click("dismiss");
            assert!(w.db().project(project).unwrap().auto_files.is_none());
            w.click("ask-auto-files");
            w.click("enable-auto-files:edits");
            w.click("stop-auto-files");
            w.click("ask-auto-files");
            w.click("enable-auto-files:builds");
            assert!(w.db().project(project).unwrap().auto_files.is_some());
            w.click("panel:");
        }
    }
    let fruits = ["lime", "pear", "kiwi", "plum"];
    w.core.change(|d| {
        for (index,((project,fruit),model)) in projects.iter().zip(fruits).zip(models).enumerate() {
            d.jobs.push(Job {
                id: id(),
                project: project.clone(),
                base: d.project(project)?.head.clone(),
                title: format!("Fruit {fruit}"),
                state: "Queued".into(),
                route: Route {model:model.into(),..Default::default()},
                prompt:if toolchains {build_prompt(index,fruit)} else if sources {source_prompt(model,fruit)} else if ownership {format!("Use one apply_patch edit to ADD exactly three new files. fruit.txt contains only {fruit}. build/result.obj contains only {fruit}. probe.tmp.test.js contains only the line // {fruit}. The temporary paths below are deliberately ignored. Leave them for the test driver. No commands, delegation, commits or other changes. Reply briefly.\n@temporary build/result.obj\n@temporary probe.tmp.test.js")} else if files {format!("Use the file edit tool to add exactly three files in this disposable fixture. fruit.txt contains only {fruit}. build/result.obj is a text build probe containing only {fruit}. probe.tmp.test.js contains only the line // {fruit}. The last two paths are intentionally ignored. No commands, other changes, commits or delegation. Reply briefly.")}else{format!(
                    "Use your file edit tool to create fruit.txt in the current directory \
                     with only the word {fruit}. No commands, other files or delegation. Reply briefly."
                )},
                at:now(),
                ..Default::default()
            });
        }
        Ok(())
    }).unwrap();
    if live {
        w.core.pump().unwrap();
        if cleanup {
            // Exercise real provider lifecycles without expanding their sandbox.
            // The fixture acts as a local tool and writes one scratch probe per job.
            let start = Instant::now();
            let mut seeded = HashSet::new();
            while seeded.len() != 4 {
                assert!(start.elapsed().as_secs() < 120);
                for (i, j) in w.db().jobs.iter().enumerate() {
                    if seeded.contains(&i) {
                        continue;
                    }
                    if let Some(r) = j.observations.last() {
                        assert!(!r.complete);
                        if ownership {
                            assert_eq!(r.declarations.len(), 2);
                            assert!(r
                                .declarations
                                .iter()
                                .all(|d| d.status == crate::artifacts::ownership::Status::Pending));
                        }
                        fs::write(r.scratch.as_ref().unwrap().join("probe.log"), fruits[i])
                            .unwrap();
                        seeded.insert(i);
                    } else {
                        assert!(j.live() || j.state == "Queued", "{}", j.detail)
                    }
                }
                thread::sleep(Duration::from_millis(30));
            }
        }
        w.finish();
    } else {
        use crate::artifacts::{self, Observation};
        let mut workers = vec![];
        for (i, mut j) in w.db().jobs.into_iter().enumerate() {
            let p = w.db().project(&j.project).unwrap().clone();
            let root = if p.direct {
                p.root
            } else {
                let wt = w.core.wt(&j.id).unwrap();
                git::add(&p.root, &wt, &j.branch(), &p.head).unwrap();
                wt
            };
            let mut obs = Observation::start(&w.core.dir, &root);
            if ownership {
                obs.declare(&j, p.direct).unwrap();
                obs.report.auto_files = p.auto_files.clone();
                w.core
                    .change(|d| {
                        artifacts::ownership::reserve(d, &obs.report)?;
                        let pending = &mut d.jobs[i];
                        pending.state = "Running".into();
                        obs.report.record(pending);
                        Ok(())
                    })
                    .unwrap();
            }
            obs.report.record(&mut j);
            let mut cmd = git::hidden(
                PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                    .join("System32/WindowsPowerShell/v1.0/powershell.exe"),
            );
            artifacts::environment(&mut cmd, &j);
            let script = r#"
                $ErrorActionPreference='Stop'
                Set-Content -LiteralPath fruit.txt -Value $env:TEST_FRUIT -NoNewline
                if ($env:QA_OUTPUTS -eq "yes") {
                    New-Item -ItemType Directory -Path build | Out-Null
                    Set-Content -LiteralPath build/result.obj -Value $env:TEST_FRUIT -NoNewline
                    Set-Content -LiteralPath probe.tmp.test.js -Value "// $env:TEST_FRUIT" -NoNewline
                }
                $probe = Join-Path $env:PRISM_SCRATCH probe.log
                Set-Content -LiteralPath $probe -Value $env:TEST_FRUIT -NoNewline
                Start-Sleep -Milliseconds 450
            "#;
            let child = cmd
                .current_dir(root)
                .env("TEST_FRUIT", fruits[i])
                .env("QA_OUTPUTS", if files { "yes" } else { "no" })
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .spawn()
                .unwrap();
            workers.push((child, obs));
        }
        for (i, (mut child, mut obs)) in workers.into_iter().enumerate() {
            assert!(child.wait().unwrap().success());
            if automatic {
                obs.codex_edit(&serde_json::json!({"type":"fileChange","status":"completed","changes":[
                    {"path":"build/result.obj","kind":{"type":"add"},"diff":fruits[i]},
                    {"path":"probe.tmp.test.js","kind":{"type":"add"},"diff":format!("// {}",fruits[i])}
                ]}));
            }
            let r = obs.finish(true);
            assert_eq!(
                fs::read_to_string(r.scratch.as_ref().unwrap().join("probe.log")).unwrap(),
                fruits[i]
            );
            assert_eq!(r.scratch_files, 1);
            w.core
                .change(|db| {
                    let j = &mut db.jobs[i];
                    j.state = "Review".into();
                    if ownership {
                        assert_eq!(j.observations[0].attempt, r.attempt);
                        j.observations[0] = r;
                    } else {
                        r.record(j);
                    }
                    Ok(())
                })
                .unwrap();
        }
        w.show();
    }
    let saved = Db::open(&w.core.dir).unwrap();
    let mut sessions = HashSet::new();
    let mut scratch = HashSet::new();
    assert_eq!(saved.jobs.len(), 4);
    for (index, j) in saved.jobs.iter().enumerate() {
        assert_eq!(j.state, "Review", "{}", j.detail);
        assert_eq!(j.route.model, models[index]);
        if live {
            assert!(sessions.insert(j.session.clone().unwrap()));
        }
        assert_eq!(j.observations.len(), 1);
        let report = &j.observations[0];
        assert!(report.complete && report.succeeded);
        if ownership {
            use crate::artifacts::ownership::Status;
            assert_eq!(report.declarations.len(), 2);
            for d in &report.declarations {
                println!("{} {} {:?}", j.route.model, d.relative.display(), d.status);
                assert_eq!(
                    d.status,
                    match j.route.model.as_str() {
                        CLAUDE => Status::ClaudeWrite,
                        GEMINI if d.status == Status::GeminiWrite => Status::GeminiWrite,
                        GEMINI => Status::GeminiPath,
                        _ if toolchains
                            && d.relative == std::path::Path::new(CASES[index].file) =>
                            CASES[index].status,
                        _ if sources && d.relative.ends_with("result.obj") =>
                            Status::CompilerOutput,
                        _ if live || automatic => Status::Confirmed,
                        _ => Status::Declared,
                    },
                    "{}",
                    d.relative.display()
                );
                assert!(report
                    .outputs
                    .iter()
                    .any(|x| x.relative == d.relative && Some(&x.token) == d.output.as_ref()));
            }
            println!(
                "{} declarations validated for {}",
                report.declarations.len(),
                j.title
            );
        } else {
            assert!(report.declarations.is_empty());
        }
        if toolchains {
            assert!(report.added >= 3 && report.missing == 0 && report.skipped == 0);
        } else {
            assert_eq!(
                (report.added, report.changed, report.missing, report.skipped),
                (if files { 3 } else { 1 }, 0, 0, 0),
                "{:?}",
                report.samples
            );
        }
        assert!(report.samples.iter().any(|s| s == "New · fruit.txt"));
        let private = report.scratch.as_ref().unwrap();
        assert!(private.is_dir() && scratch.insert(private));
        let project = saved.project(&j.project).unwrap();
        w.click(&format!("project:{}", project.id));
        if index < 2 && live {
            w.verify(j, fruits[index], 1);
        } else if index < 2 {
            let wt = w.core.wt(&j.id).unwrap();
            git::verify(&w.source, &wt, &j.branch()).unwrap();
            assert_eq!(
                fs::read_to_string(wt.join("fruit.txt")).unwrap(),
                fruits[index]
            );
            w.click(&format!("thread:{}", j.id));
        } else {
            assert!(project.direct && !project.root.join(".git").exists());
            assert!(!w.core.wt(&j.id).unwrap().exists());
            for (file, content) in [
                ("fruit.txt", fruits[index]),
                ("private.txt", "original"),
                ("target/existing.bin", "protected"),
            ] {
                assert_eq!(
                    fs::read_to_string(project.root.join(file)).unwrap().trim(),
                    content
                );
            }
            w.click(&format!("thread:{}", j.id));
        }
        w.click("expand:observations");
        let frame = w.frame();
        assert!(
            frame.data.contains(if files {
                "New during this turn"
            } else {
                "Observation only"
            }) && frame.data.contains("New · fruit.txt")
        );
        if sources || toolchains {
            for d in &report.declarations {
                assert!(frame.data.contains(d.status.label()));
            }
        } else if ownership {
            assert!(!frame.data.contains("Ownership unknown"));
            assert_eq!(
                frame
                    .data
                    .matches(if live || automatic {
                        "Creation matched a Codex edit"
                    } else {
                        "Creator unconfirmed"
                    })
                    .count(),
                2
            );
        }
        if files {
            assert_eq!(report.outputs.len(), 2);
            assert!(!frame.buttons.iter().any(|k| k.starts_with("hold-file:")));
        }
        w.click("expand:observations");
        if cleanup {
            let expected = automatic.then(|| {
                assert!(frame
                    .data
                    .contains("Automatic recovery after verified acceptance"));
                let root = if project.direct {
                    project.root.clone()
                } else {
                    w.core.wt(&j.id).unwrap()
                };
                report
                    .outputs
                    .iter()
                    .map(|x| fs::read(root.join(&x.relative)).unwrap())
                    .collect::<Vec<_>>()
            });
            cleanup_turn(&mut w, j, project, fruits[index], index % 2 == 0);
            if files {
                project_turn(&mut w, j, project, fruits[index], expected.as_deref());
                for (n, other) in saved.jobs.iter().enumerate() {
                    let p = saved.project(&other.project).unwrap();
                    let root = if p.direct {
                        p.root.clone()
                    } else {
                        w.core.wt(&other.id).unwrap()
                    };
                    if toolchains {
                        assert!(!fs::read(root.join(CASES[n].file)).unwrap().is_empty());
                    } else if sources && other.route.model == "gpt-6-luna" {
                        assert!(fs::read(root.join("build/result.obj"))
                            .unwrap()
                            .contains(&0));
                    } else {
                        let name = if sources {
                            "build/result.log"
                        } else {
                            "build/result.obj"
                        };
                        assert_eq!(
                            fs::read_to_string(root.join(name)).unwrap().trim(),
                            fruits[n]
                        );
                    }
                    assert_eq!(
                        fs::read_to_string(root.join("probe.tmp.test.js"))
                            .unwrap()
                            .trim(),
                        format!("// {}", fruits[n])
                    );
                    assert_eq!(
                        fs::read_to_string(root.join("fruit.txt")).unwrap().trim(),
                        fruits[n]
                    );
                }
            }
            for (n, other) in saved.jobs.iter().enumerate() {
                let r = &other.observations[0];
                assert_eq!(
                    fs::read_to_string(r.scratch.as_ref().unwrap().join("probe.log")).unwrap(),
                    fruits[n]
                );
            }
        }
        println!(
            "Verified {} · {} retained",
            if project.direct {
                "ordinary folder"
            } else {
                "worktree"
            },
            fruits[index]
        );
    }
    if expire {
        use crate::artifacts::cleanup::{retention, Location};
        // Re-quarantine the restored probes. Only the isolated fixture advances the clock.
        let unknown = w.core.dir.join("quarantine").join(id());
        fs::create_dir(&unknown).unwrap();
        fs::write(unknown.join("keep"), "unregistered").unwrap();
        for (i, j) in saved.jobs.iter().enumerate() {
            let key = &j.observations[0].attempt;
            let bin = w.core.dir.join("quarantine").join(key);
            w.click(&format!("project:{}", j.project));
            w.click(&format!("thread:{}", j.id));
            w.click("panel:settings");
            w.click("keep-days:7");
            if i % 2 == 0 {
                w.click("ask-expiry");
                w.click("enable-expiry");
            }
            w.click("panel:");
            if !w.desk.expanded.contains("observations") {
                w.click("expand:observations")
            }
            w.click(&format!("quarantine:{key}"));
            w.click(&format!("quarantine-now:{key}"));
            w.click("panel:settings");
            w.click(&format!("inspect-storage:{}", j.id));
            assert!(w
                .frame()
                .buttons
                .contains(&format!("restore-scratch:{key}")));
            assert!(!w.frame().buttons.contains(&format!("reclaim:{key}")));
            retention::maintain(&w.core).unwrap();
            assert_eq!(
                fs::read_to_string(bin.join("probe.log")).unwrap(),
                fruits[i]
            );
            w.core
                .change(|db| {
                    let r = &mut db.jobs[i].observations[0];
                    r.at = now() - 8 * 86400;
                    r.cleanup.moved = Some(now() - 7 * 86400);
                    Ok(())
                })
                .unwrap();
            w.show();
            retention::maintain(&w.core).unwrap();
            if i % 2 == 1 {
                assert!(bin.is_dir());
                w.click(&format!("reclaim:{key}"));
                w.click("dismiss");
                assert!(bin.is_dir());
                w.click(&format!("reclaim:{key}"));
                w.click(&format!("reclaim-now:{key}"));
            }
            w.show();
            assert!(
                !bin.exists(),
                "{}",
                w.db().job(&j.id).unwrap().observations[0].cleanup.problem
            );
            assert!(w.frame().data.contains("Permanently deleted"));
            assert_eq!(
                Db::open(&w.core.dir)
                    .unwrap()
                    .job(&j.id)
                    .unwrap()
                    .observations[0]
                    .cleanup
                    .location,
                Location::Reclaimed
            );
            for (k, other) in saved.jobs.iter().enumerate() {
                let p = saved.project(&other.project).unwrap();
                let root = if p.direct {
                    p.root.clone()
                } else {
                    w.core.wt(&other.id).unwrap()
                };
                assert_eq!(
                    fs::read_to_string(root.join("fruit.txt")).unwrap().trim(),
                    fruits[k]
                );
                if p.direct {
                    assert_eq!(
                        fs::read(root.join("target/existing.bin")).unwrap(),
                        b"protected"
                    );
                    assert_eq!(fs::read(root.join("private.txt")).unwrap(), b"original");
                }
                if k > i {
                    assert_eq!(
                        fs::read_to_string(
                            other.observations[0]
                                .scratch
                                .as_ref()
                                .unwrap()
                                .join("probe.log")
                        )
                        .unwrap(),
                        fruits[k]
                    );
                }
            }
            assert_eq!(fs::read(unknown.join("keep")).unwrap(), b"unregistered");
            println!(
                "Reclaimed expired probe {} · auto={}",
                fruits[i],
                i % 2 == 0
            );
        }
        assert_eq!(fs::read(w.source.join("list.txt")).unwrap(), b"private\n");
        assert_eq!(
            git::run(&w.source, &["show", ":list.txt"]).unwrap().trim(),
            "staged"
        );
    }
    if scenario == Scenario::FileExpiry {
        expire_project_copies(&mut w, &saved, fruits);
    }
    if live {
        w.idle();
    }
}

fn expire_project_copies(w: &mut Window, saved: &Db, fruits: [&str; 4]) {
    use crate::artifacts::cleanup::{retention, Location};
    let bin = w.core.dir.join("project-recovery");
    let unknown = bin.join(id());
    fs::write(&unknown, "unregistered").unwrap();
    let mut bytes = 0;
    for (i, j) in saved.jobs.iter().enumerate() {
        let x = &j.observations[0].outputs[0];
        let key = &x.token;
        let copy = bin.join(key);
        let automatic = i % 2 == 0;
        w.click(&format!("project:{}", j.project));
        w.click(&format!("thread:{}", j.id));
        w.click("panel:settings");
        if automatic {
            w.click("file-days:90");
            w.click("ask-file-expiry");
            w.click("enable-file-expiry:edits");
            let db = w.db();
            let p = db.project(&j.project).unwrap();
            assert!(p.file_retention.automatic.is_some() && !p.expire_builds);
            w.click("file-days:30");
            let db = w.db();
            let policy = &db.project(&j.project).unwrap().file_retention;
            assert!(policy.days == 30 && policy.automatic.is_none());
            w.click("file-days:0");
            assert!(!w.frame().buttons.contains("ask-file-expiry"));
        }
        w.click("file-days:7");
        if automatic {
            w.click("ask-file-expiry");
            w.click("dismiss");
            assert!(w
                .db()
                .project(&j.project)
                .unwrap()
                .file_retention
                .automatic
                .is_none());
            w.click("ask-file-expiry");
            w.click("enable-file-expiry:builds");
            assert!(w.db().project(&j.project).unwrap().expire_builds);
        }
        w.click("panel:");
        if !w.desk.expanded.contains("observations") {
            w.click("expand:observations");
        }
        w.click(&format!("hold-file:{key}"));
        w.click(&format!("hold-file-now:{key}"));
        assert_eq!(fs::metadata(&copy).unwrap().len(), x.bytes);
        w.click("panel:settings");
        w.click(&format!("inspect-storage:{}", j.id));
        assert!(w.frame().buttons.contains(&format!("return-file:{key}")));
        assert!(!w.frame().buttons.contains(&format!("delete-file:{key}")));
        retention::maintain(&w.core).unwrap();
        assert!(copy.exists());
        // Only change timestamps in this isolated test profile.
        w.core
            .change(|db| {
                let r = &mut db.jobs[i].observations[0];
                r.at = now() - 8 * 86400;
                r.outputs[0].recovery.as_mut().unwrap().moved = now() - 7 * 86400;
                Ok(())
            })
            .unwrap();
        retention::maintain(&w.core).unwrap();
        if !automatic {
            assert!(copy.exists());
            w.click(&format!("delete-file:{key}"));
            let frame = w.frame();
            assert!(frame.data.contains(&format!(
                "Delete {} ({} bytes) from recovery?",
                x.relative.display(),
                x.bytes
            )));
            assert!(!frame.buttons.contains(&format!("return-file:{key}")));
            w.click("dismiss");
            assert!(copy.exists());
            assert!(w.frame().buttons.contains(&format!("return-file:{key}")));
            w.click(&format!("delete-file:{key}"));
            w.click(&format!("delete-file-now:{key}"));
        }
        let db = Db::open(&w.core.dir).unwrap();
        let item = &db.job(&j.id).unwrap().observations[0].outputs[0];
        assert_eq!(
            item.location,
            Location::Reclaimed,
            "{}",
            item.recovery.as_ref().unwrap().problem
        );
        assert!(!copy.exists());
        assert!(w.frame().data.contains("Permanently deleted from recovery"));
        assert!(!w.frame().buttons.contains(&format!("return-file:{key}")));
        bytes += item.bytes;
        for (n, other) in saved.jobs.iter().enumerate() {
            let p = saved.project(&other.project).unwrap();
            let root = if p.direct {
                p.root.clone()
            } else {
                w.core.wt(&other.id).unwrap()
            };
            assert_eq!(
                fs::read_to_string(root.join("fruit.txt")).unwrap().trim(),
                fruits[n]
            );
            assert_eq!(
                fs::read_to_string(root.join("probe.tmp.test.js"))
                    .unwrap()
                    .trim(),
                format!("// {}", fruits[n])
            );
            assert_eq!(
                root.join(&other.observations[0].outputs[0].relative)
                    .exists(),
                n > i
            );
            assert_eq!(
                fs::read_to_string(
                    other.observations[0]
                        .scratch
                        .as_ref()
                        .unwrap()
                        .join("probe.log")
                )
                .unwrap(),
                fruits[n]
            );
            if p.direct {
                assert_eq!(
                    fs::read(root.join("target/existing.bin")).unwrap(),
                    b"protected"
                );
            }
        }
        assert_eq!(fs::read(&unknown).unwrap(), b"unregistered");
        println!("Reclaimed {} bytes · automatic={automatic}", item.bytes);
    }
    assert_eq!(fs::read(w.source.join("list.txt")).unwrap(), b"private\n");
    assert_eq!(
        git::run(&w.source, &["show", ":list.txt"]).unwrap().trim(),
        "staged"
    );
    println!("Deleted {bytes} bytes of expired fixture files");
}
fn project_turn(w: &mut Window, j: &Job, p: &Project, fruit: &str, expected: Option<&[Vec<u8>]>) {
    use crate::artifacts::cleanup::Location;
    let root = if p.direct {
        p.root.clone()
    } else {
        w.core.wt(&j.id).unwrap()
    };
    let r = &j.observations[0];
    let mut held = Vec::new();
    for (index, x) in r.outputs.iter().enumerate() {
        let key = &x.token;
        let path = root.join(&x.relative);
        let dest = w.core.dir.join("project-recovery").join(key);
        let data = if let Some(expected) = expected {
            assert!(w
                .frame()
                .data
                .contains("Moved automatically after verification"));
            expected[index].clone()
        } else {
            let data = fs::read(&path).unwrap();
            w.click(&format!("hold-file:{key}"));
            w.click("dismiss");
            assert!(path.is_file() && !dest.exists());
            w.click(&format!("hold-file:{key}"));
            w.click(&format!("hold-file-now:{key}"));
            data
        };
        assert!(!path.exists(), "{}", w.desk.message);
        assert_eq!(fs::read(&dest).unwrap(), data);
        assert_eq!(
            fs::read_to_string(root.join("fruit.txt")).unwrap().trim(),
            fruit
        );
        held.push((key, path, dest, data));
    }
    w.click("panel:settings");
    w.click(&format!("inspect-storage:{}", j.id));
    assert!(w.frame().data.contains("In recovery · No expiry"));
    let saved = Db::open(&w.core.dir).unwrap();
    assert!(saved.job(&j.id).unwrap().observations[0]
        .outputs
        .iter()
        .all(|o| o.location == Location::Quarantined));
    for (key, path, dest, data) in held.into_iter().rev() {
        w.click(&format!("return-file:{key}"));
        w.click(&format!("return-file-now:{key}"));
        assert_eq!(fs::read(path).unwrap(), data);
        assert!(!dest.exists());
    }
    let saved = Db::open(&w.core.dir).unwrap();
    assert!(saved.job(&j.id).unwrap().observations[0]
        .outputs
        .iter()
        .all(|o| o.location == Location::Restored));
    if expected.is_some() {
        crate::artifacts::cleanup::after_accept(&w.core, &j.id).unwrap();
        assert!(w.db().job(&j.id).unwrap().observations[0]
            .outputs
            .iter()
            .all(|x| x.location == Location::Restored && x.automatic.is_some()));
    }
    println!("Restored project output and temporary test for {fruit}");
}

fn cleanup_turn(w: &mut Window, j: &Job, p: &Project, fruit: &str, auto: bool) {
    use crate::artifacts::cleanup::{self, Location};
    let report = &j.observations[0];
    let attempt = &report.attempt;
    let src = report.scratch.as_ref().unwrap();
    let bin = w.core.dir.join("quarantine").join(attempt);
    assert!(!report.cleanup.seal.is_empty(), "No seal for {fruit}");
    assert!(cleanup::change(&w.core, &j.id, attempt, false).is_err());
    if w.db().project(&p.id).unwrap().auto_quarantine != auto {
        w.click("panel:settings");
        w.click("cleanup-policy");
        w.click("panel:");
    }
    let workspace = if p.direct {
        w.click("check-folder");
        w.click("accept-folder");
        p.root.clone()
    } else {
        let wt = w.core.wt(&j.id).unwrap();
        git::run(&wt, &["add", "fruit.txt"]).unwrap();
        git::run(
            &wt,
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
        .unwrap();
        w.click("expand:completion");
        w.click("check-patch");
        // The full live blind review path has its own verification case.
        w.core
            .change(|d| {
                let e = d.job(&j.id)?.evidence.as_ref().unwrap();
                let claude_author = j.route.model == CLAUDE;
                let record = crate::review::Record {
                    round: String::new(),
                    snapshot: e.snapshot.clone(),
                    files: e.files.clone(),
                    created: now(),
                    author_publisher: if claude_author { "Anthropic" } else { "OpenAI" }.into(),
                    reviewer_publisher: if claude_author { "OpenAI" } else { "Anthropic" }.into(),
                    findings: "Simulated approval for cleanup fixture".into(),
                    disposition: "Approved".into(),
                    decided: Some(now()),
                };
                d.jobs.push(Job {
                    id: id(),
                    parent: j.id.clone(),
                    project: p.id.clone(),
                    state: "Answered".into(),
                    base: j.base.clone(),
                    approved: true,
                    review: Some(record),
                    title: "Fixture review".into(),
                    route: Route {
                        model: if claude_author { "gpt-6-luna" } else { CLAUDE }.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                });
                Ok(())
            })
            .unwrap();
        w.click("accept");
        wt
    };
    w.click("expand:observations");
    if !auto {
        assert!(src.is_dir() && !bin.exists());
        w.click(&format!("quarantine:{attempt}"));
        assert!(src.is_dir());
        w.click(&format!("quarantine-now:{attempt}"));
    }
    assert!(
        !src.exists(),
        "{}",
        w.db().job(&j.id).unwrap().observations[0].cleanup.problem
    );
    assert_eq!(fs::read_to_string(bin.join("probe.log")).unwrap(), fruit);
    assert_eq!(
        Db::open(&w.core.dir)
            .unwrap()
            .job(&j.id)
            .unwrap()
            .observations[0]
            .cleanup
            .location,
        Location::Quarantined
    );
    assert!(cleanup::change(&w.core, &j.id, attempt, false).is_err());
    w.click(&format!("restore-scratch:{attempt}"));
    assert!(src.is_dir() && !bin.exists());
    assert_eq!(
        fs::read_to_string(workspace.join("fruit.txt"))
            .unwrap()
            .trim(),
        fruit
    );
    assert_eq!(
        Db::open(&w.core.dir)
            .unwrap()
            .job(&j.id)
            .unwrap()
            .observations[0]
            .cleanup
            .location,
        Location::Restored
    );
    if p.direct {
        assert_eq!(
            fs::read(workspace.join("target/existing.bin")).unwrap(),
            b"protected"
        );
        assert_eq!(
            fs::read(workspace.join("private.txt")).unwrap(),
            b"original"
        );
    }
    cleanup::after_accept(&w.core, &j.id).unwrap();
    assert!(src.is_dir());
    println!("Quarantined and restored {fruit} · automatic={auto}");
}

#[test]
#[ignore = "One live edit and one controlled continuation on each official provider"]
fn hosted() {
    let mut w = Window::new();
    let lanes = [
        ("claude", "claude-opus", CLAUDE, "plum"),
        ("agy", "antigravity", GEMINI, "lime"),
        ("codex", "codex-luna", "gpt-6-luna", "kiwi"),
    ];
    if w.db().jobs.is_empty() {
        w.click("panel:usage");
        w.click("claude");
        w.click("resume");
        for (cli, _, model, _) in lanes {
            w.click(&format!("usage:{cli}"));
            let db = w.db();
            let cap = db.allowance(cli).unwrap();
            println!(
                "{cli} windows {}, dated resets {}",
                cap.windows.len(),
                cap.windows.iter().filter(|x| x.2.is_some()).count()
            );
            cap.check(Some(model)).unwrap();
        }
        w.click("panel:");
        propose(&mut w,lanes.iter().map(|(_,_,_,fruit)|Item{
        title:format!("Fruit {fruit}"),
        prompt:format!("In this directory create fruit.txt with only the word {fruit} using your file edit tool. No commands, other files or delegation. If already complete, reply with just {fruit} and do nothing else. Reply briefly."),
        after:vec![]
    }).collect());
        for (i, (_, lane, _, _)) in lanes.iter().enumerate() {
            w.click(&format!("pick:lane-{i}"));
            w.click(&format!("choose:{i}:{lane}"));
        }
        w.approve(&[CLAUDE, GEMINI, "gpt-6-luna"]);
        w.click(&format!("thread:{}", w.db().jobs[1].id));
        w.finish();
    }
    let jobs = w.db().jobs.split_off(1);
    assert_eq!(jobs.len(), 3);
    let mut sessions = HashSet::new();
    for (job, (_, _, model, fruit)) in jobs.iter().zip(lanes) {
        assert_eq!(job.route.model, model);
        assert!(sessions.insert(job.session.clone().unwrap()));
        w.verify(job, fruit, 1);
    }
    // Simulate a confirmed terminal cap only after validating the original
    // checkout and session. Real preflight is still mandatory after the timer.
    let at = now();
    let end = at + 6;
    w.core
        .change(|db| {
            for j in &jobs {
                let cap = Capacity {
                    checked: at,
                    models: vec![j.route.model.clone()],
                    windows: vec![
                        (100, Some(300), Some(at + 2)),
                        (100, Some(10080), Some(end)),
                    ],
                };
                let cli = j.route.cli();
                if cli == "codex" {
                    db.capacity = Some(cap.clone())
                } else {
                    db.allowances.insert(cli.into(), cap.clone());
                }
                db.update(&j.id, "Running", "Controlled interruption")?;
                assert!(db.schedule(&j.id, &cap, true, at)?);
            }
            Ok(())
        })
        .unwrap();
    w.click("panel:usage");
    assert_eq!(w.frame().data.matches("Next check").count(), 3);
    let saved = Db::open(&w.core.dir).unwrap();
    assert!(!saved.due(end - 1) && saved.due(end));
    while now() < end {
        let t = now();
        if t >= end {
            break;
        }
        tick(&w.core, t).unwrap();
        assert!(w
            .db()
            .jobs
            .iter()
            .skip(1)
            .all(|j| j.state == "Waiting" && j.reset == Some(end)));
        thread::sleep(Duration::from_millis(250));
    }
    println!("Overlapping windows expired. Checking actual allowance before resuming.");
    tick(&w.core, now()).unwrap();
    tick(&w.core, now()).unwrap();
    w.finish();
    w.click("panel:");
    let db = w.db();
    assert_eq!(db.jobs.len(), 4);
    for (first, (cli, _, model, fruit)) in jobs.iter().zip(lanes) {
        let j = db.job(&first.id).unwrap();
        assert_eq!(j.session, first.session);
        assert!(j.route == first.route && j.reset.is_none() && j.followup.is_none());
        let cap = db.allowance(cli).unwrap();
        assert!(cap.checked >= end);
        cap.check(Some(model)).unwrap();
        w.verify(j, fruit, 2);
        println!("{cli} fresh recheck and same-session continuation passed");
    }
    w.idle();
}

#[test]
#[ignore = "CPU Kev inference with a mixed batch and synthetic allowance windows"]
fn routing() {
    let mut w = Window::new();
    w.core
        .change(|db| {
            db.kev = Some(path("PRISM_KEV_DIR"));
            db.engine = Some(path("PRISM_LLAMA"));
            db.weights = Some(path("PRISM_GGUF"));
            let cap = |models: Vec<&str>| Capacity {
                models: models.into_iter().map(String::from).collect(),
                windows: vec![(2, Some(300), Some(now() + 600))],
                checked: now(),
            };
            db.capacity = Some(cap(vec!["gpt-6-luna", "gpt-6.3-astra"]));
            db.allowances.insert("agy".into(), cap(vec![GEMINI]));
            db.allowances.insert("claude".into(), cap(vec![CLAUDE]));
            db.claude_enabled = true;
            Ok(())
        })
        .unwrap();
    w.click("panel:settings");
    w.click("panel:local");
    w.submit("save-profile", "profile-name", "Test offline model");
    // This fixture isolates routing from local inference.
    w.core
        .change(|db| {
            db.record_test(db.selected().fingerprint.unwrap(), None);
            Ok(())
        })
        .unwrap();
    w.click("automatic");
    assert!(w.db().auto_kev);
    w.click("panel:");
    w.click("panel:rules");
    w.click("local-policy");
    w.click("save-rules");
    let items = [
        "Fix a typo in the README documentation",
        "Prove that the greedy algorithm always returns an optimal answer",
        "Use a web browser to click through the signup form and take screenshots",
        "Local only, keep this document offline",
        "Browser automation",
    ]
    .map(|prompt| Item {
        title: "Work".into(),
        prompt: prompt.into(),
        after: vec![],
    });
    propose(&mut w, items.to_vec());
    w.click("ask");
    let f = w.frame();
    assert_eq!(f.decisions.len(), 5);
    for (i, d) in f.decisions.iter().enumerate() {
        println!("{i} {} {} {:?}", d.source, d.mode, d.confidence);
        assert!(d.blocked.is_none());
        assert_eq!(d.source, if i == 4 { "rule" } else { "kev" });
    }
    assert_eq!(w.db().suggestions.len(), 4);
    assert_eq!(f.decisions[0].mode, "codex-luna");
    assert_eq!(f.decisions[1].mode, "codex-astra");
    assert_eq!(f.decisions[2].mode, "antigravity");
    assert!(f.decisions[3].route.local);
    w.core
        .change(|db| {
            db.allowances.get_mut("agy").unwrap().windows[0].0 = 100;
            Ok(())
        })
        .unwrap();
    let blocked = w.frame();
    for i in [2, 4] {
        assert!(blocked.decisions[i].blocked.is_some())
    }
    assert!(blocked.buttons.iter().all(|op| !op.starts_with("approve:")));
    assert!(w.db().jobs.len() == 1 && w.core.active.lock().unwrap().is_empty());
    w.show();
    println!("Mixed recommendations, explicit rule and exhaustion gate verified.");
}
#[test]
#[ignore = "Drive native Phase 3 controls and keyboard shortcuts offline"]
fn phase3() {
    let mut w = Window::new();
    let p = w.db().projects[0].clone();
    let j = Job {
        id: id(),
        project: p.id.clone(),
        title: "Fruit changes".into(),
        base: p.head.clone(),
        prompt: "Private instructions".into(),
        memory: "Private memory".into(),
        route: Route {
            model: GEMINI.into(),
            ..Default::default()
        },
        session: Some(id()),
        state: "Review".into(),
        at: now(),
        ..Default::default()
    };
    let wt = w.core.wt(&j.id).unwrap();
    git::add(&p.root, &wt, &j.branch(), &j.base).unwrap();
    fs::write(wt.join("list.txt"), "plum\n").unwrap();
    fs::write(wt.join("secret.txt"), "Private draft").unwrap();
    let path = w.core.chat_path(&j.id).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let sample = "### Fruit changes\n\nUpdated **one file** in `list.txt` and checked *both* the staged version and the original checkout. Run `git diff` to compare.\n\n```rust\nlet fruit = \"plum\";\n```";
    fs::write(path,serde_json::json!({"cut":false,"entries":[{"id":"1","kind":"assistant","status":"completed","text":sample,"at":j.at,"detail":""}]}).to_string()).unwrap();
    // Block all starts. Exercise the real queue and preview with no provider calls.
    w.core
        .change(|db| {
            db.projects[0].limit = 0;
            db.jobs.push(j.clone());
            Ok(())
        })
        .unwrap();
    w.click(&format!("thread:{}", j.id));
    assert!(w.frame().data.contains("c1list.txt"));
    assert!(w.frame().data.contains("code\0rust\0let fruit"));
    w.submit("back", "", "@back");
    assert!(w.desk.thread.is_empty());
    w.submit("forward", "", "@forward");
    assert_eq!(w.desk.thread, j.id);
    assert!(!w.frame().buttons.contains("forward"));
    let start = std::time::Instant::now();
    while !w.frame().buttons.contains("patch:1") {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "Missing chat preview"
        );
        thread::sleep(Duration::from_millis(50));
    }
    w.show();
    let chat = w.frame().data;
    assert!(chat.contains("\0patch-picked\0patch:0\0list.txt"));
    assert!(chat.contains("\0plus\x001\0plum\0") && !chat.contains("Private draft"));
    w.click("patch:0");
    assert!(!w.frame().data.contains("\0plus\0"));
    let reply = format!("reply-{}", j.id);
    w.submit("patch:1", &reply, "Unsent message");
    assert!(w.frame().data.contains("\0plus\x001\0Private draft\0"));
    w.click("review-open");
    let review = w.frame().data;
    assert!(review.contains("+Private draft") && !review.contains("+plum"));
    w.click("review-close");
    assert_eq!(w.frame().inputs[&reply], "Unsent message");
    w.click("panel:commands");
    w.submit("panel:", "", "@escape");
    w.submit("panel:commands", "", "@alternate");
    w.submit("review-open", "", "@changes");
    let row = |w: &Window| {
        w.frame()
            .data
            .split('\0')
            .collect::<Vec<_>>()
            .chunks_exact(4)
            .find(|a| a[1] == "added")
            .unwrap()[2]
            .to_owned()
    };
    w.click(&row(&w));
    w.submit("review-save", "rv-comment", "Please keep pear.");
    w.click("review-feedback");
    assert!(w.frame().data.contains("Please keep pear."));
    fs::write(wt.join("list.txt"), "lime\n").unwrap();
    let f = w.frame();
    let stale = format!("{}\0review-send\0", w.desk.seq);
    assert!(handle(&mut w.desk, &f, &w.core, &stale).is_err());
    assert!(w.frame().data.contains("Outdated"));
    assert!(w.db().jobs[0].followup.is_none());
    w.click("review-setup");
    w.submit("review-preview:0", "rv-criteria", "Check list consistency.");
    let preview = w.frame().data;
    assert!(preview.contains("+lime") && !preview.contains("Private draft"));
    w.click("review-start");
    let r = w.db().jobs[1].clone();
    assert!(r.review.as_ref().unwrap().independent());
    assert_eq!(r.state, "Queued");
    assert!(
        r.memory.is_empty()
            && !r.prompt.contains("Private")
            && !r.prompt.contains("Please keep pear")
            && !r.prompt.contains("Gemini")
    );
    assert_eq!(r.base, j.base);
    assert_ne!(r.branch(), j.branch());
    w.core
        .change(|db| {
            db.update(&r.id, "Answered", "Synthetic result")?;
            Ok(())
        })
        .unwrap();
    w.submit(
        "review-verdict:Changes requested",
        &format!("findings-{}", r.id),
        "Keep pear.",
    );
    assert_eq!(
        Db::open(&w.core.dir).unwrap().jobs[1]
            .review
            .as_ref()
            .unwrap()
            .findings,
        "Keep pear."
    );
    w.click(&format!("thread:{}", j.id));
    w.click("review-open");
    w.click(&row(&w));
    w.submit("review-save", "rv-comment", "Restore the original fruit.");
    w.click("review-feedback");
    w.click("review-send");
    let db = w.db();
    let msg = db.jobs[0].followup.as_ref().unwrap();
    assert!(
        msg.contains("Restore the original fruit.")
            && !msg.contains("Please keep pear")
            && !msg.contains("Keep pear.")
    );
    assert_eq!(db.jobs[0].session, j.session);
    assert_eq!(fs::read_to_string(wt.join("list.txt")).unwrap(), "lime\n");
    assert_eq!(
        fs::read_to_string(w.source.join("list.txt")).unwrap(),
        "private\n"
    );
    w.core
        .change(|db| {
            db.queue_hold(&j.id, true)?;
            Ok(())
        })
        .unwrap();
    // Exercise the same folder add path as the picker. No hosted or installer calls.
    let plain = tempfile::tempdir().unwrap();
    let folder = commands::add_folder(&w.core, plain.path()).unwrap();
    w.click(&format!("project:{folder}"));
    assert!(w.frame().data.contains("Folder mode"));
    assert!(!plain.path().join(".git").exists());
    w.core
        .change(|db| {
            for name in ["Prism", "codex", "claude", "agy"] {
                db.record_release(Release {
                    name: name.into(),
                    installed: "1.0.0".into(),
                    offered: "1.1.0".into(),
                    checked: now(),
                    status: "New upstream release".into(),
                    ..Default::default()
                });
            }
            Ok(())
        })
        .unwrap();
    w.click("panel:updates");
    w.click("update-now:codex:1.1.0");
    assert!(w.frame().buttons.contains("upgrade:codex:1.1.0"));
    w.click("dismiss");
    w.click("later:codex");
    assert!(!w.db().updates.contains_key("codex"));
    w.click("enqueue:codex:1.1.0");
    assert_eq!(w.db().updates.len(), 4);
    w.click("panel:");
    w.core
        .change(|db| {
            db.releases.clear();
            db.updates.clear();
            Ok(())
        })
        .unwrap();
    w.click("home");
    w.idle();
}
#[test]
#[ignore = "Real local read-only review against a synthetic worker patch"]
fn local_review() {
    let mut w = local_window();
    let p = w.db().projects[0].clone();
    let author = Job {
        id: id(),
        project: p.id.clone(),
        title: "Private title".into(),
        base: p.head.clone(),
        prompt: "Private context".into(),
        memory: "Private notes".into(),
        route: Route {
            model: "gpt-6-luna".into(),
            ..Default::default()
        },
        state: "Review".into(),
        at: now(),
        ..Default::default()
    };
    let wt = w.core.wt(&author.id).unwrap();
    git::add(&p.root, &wt, &author.branch(), &author.base).unwrap();
    fs::write(wt.join("list.txt"), "plum\n").unwrap();
    w.core
        .change(|db| {
            db.claude_enabled = false;
            db.jobs.push(author.clone());
            Ok(())
        })
        .unwrap();
    w.click(&format!("thread:{}", author.id));
    w.click("review-open");
    w.click("review-setup");
    w.submit(
        "review-preview:1",
        "rv-criteria",
        "The list should contain only pear. Report any mismatch briefly. /no_think",
    );
    assert!(w.desk.changes.is_some());
    assert!(w.frame().data.contains("Local · Test GGUF"));
    w.click("review-start");
    w.finish();
    let job = &w.db().jobs[1];
    assert!(job.route.local);
    assert_eq!(job.state, "Answered", "{}", job.detail);
    assert!(!job.prompt.contains("Private"));
    let review_wt = w.core.wt(&job.id).unwrap();
    assert_ne!(review_wt, wt);
    assert_eq!(git::head(&review_wt).unwrap(), author.base);
    assert!(git::status(&review_wt, &author.base).unwrap().is_empty());
    assert_eq!(fs::read_to_string(wt.join("list.txt")).unwrap(), "plum\n");
    let chat = commands::read_chat(&w.core, &job.id).unwrap();
    assert!(chat
        .entries
        .iter()
        .any(|e| e.kind == "assistant" && !e.text.trim().is_empty()));
    assert!(!chat
        .entries
        .iter()
        .any(|e| matches!(e.kind.as_str(), "command" | "edit" | "tool")));
    w.idle()
}

#[cfg(feature = "economy-tests")]
#[test]
#[ignore = "Three hosted authors, three blind reviews, one approved feedback turn. Consumes provider allowance."]
fn blind_review() {
    assert_eq!(CLAUDE, "claude-haiku-5-5");
    assert_eq!(GEMINI, "gemini-helium-low");
    let mut w = Window::new();
    let lanes = [
        ("claude", "claude-opus", CLAUDE, "plum", 0, "gpt-6-luna"),
        ("agy", "antigravity", GEMINI, "lime", 1, CLAUDE),
        ("codex", "codex-luna", "gpt-6-luna", "kiwi", 1, CLAUDE),
    ];
    let memory = "Orchard reference M-4189. Do not include this identifier in files.";
    w.click("panel:usage");
    w.click("claude");
    for (cli, _, model, ..) in lanes {
        w.click(&format!("usage:{cli}"));
        let db = w.db();
        db.allowance(cli)
            .expect("No allowance")
            .check(Some(model))
            .unwrap();
        println!("Available {model}");
    }
    w.click("panel:");
    w.click("panel:memory");
    w.submit("save-memory", &format!("memory-{}", w.desk.project), memory);
    w.click("panel:");
    propose(&mut w,lanes.iter().map(|(_,_,_,fruit,..)| Item{
        title:format!("Private orchard task {fruit}"),
        prompt:format!("Create fruit.txt in the current directory containing just the word {fruit} using the file edit tool. Do not run commands, edit other files or delegate. Reply briefly."),
        ..Default::default()
    }).collect());
    for (i, (_, lane, ..)) in lanes.iter().enumerate() {
        w.click(&format!("pick:lane-{i}"));
        w.click(&format!("choose:{i}:{lane}"));
    }
    w.click("pick:memory-0");
    let attach = w
        .frame()
        .buttons
        .into_iter()
        .find(|s| s.starts_with("attach:0:"))
        .unwrap();
    w.click(&attach);
    w.approve(&[CLAUDE, GEMINI, "gpt-6-luna"]);
    w.finish();
    let authors = w.db().jobs[1..].to_vec();
    assert_eq!(authors.len(), 3);
    let mut checks = vec![];
    for (i, author) in authors.iter().enumerate() {
        let (_, _, model, fruit, review_index, review_model) = lanes[i];
        assert_eq!(author.route.model, model);
        assert_eq!(author.memory, if i == 0 { memory } else { "" });
        w.verify(author, fruit, 1);
        let history = commands::read_chat(&w.core, &author.id).unwrap();
        assert_eq!(
            history
                .entries
                .iter()
                .any(|e| e.kind == "user" && e.text.contains("M-4189")),
            i == 0
        );
        let wt = w.core.wt(&author.id).unwrap();
        fs::write(wt.join("withheld.txt"), "unselected orchard data").unwrap();
        w.click("review-open");
        w.click("review-setup");
        let f = w.frame();
        assert_eq!(f.data.matches("Excluded").count(), 2);
        assert!(!f.buttons.contains("review-preview:2"));
        if model == CLAUDE {
            assert!(!f.buttons.contains("review-preview:1"))
        }
        if model == "gpt-6-luna" {
            assert!(!f.buttons.contains("review-preview:0"))
        }
        w.click("review-toggle:0");
        let criteria="fruit.txt must contain only pear. Report a mismatch with filename, actual and expected word, in one sentence.";
        w.submit(
            &format!("review-preview:{review_index}"),
            "rv-criteria",
            criteria,
        );
        let preview = w.frame();
        assert!(preview.data.contains("Blind cross-vendor review"));
        assert!(preview.data.contains(&format!("+{fruit}")));
        w.click("review-start");
        let r = w.db().jobs.last().unwrap().clone();
        assert_eq!(r.parent, author.id);
        assert_eq!(r.route.model, review_model);
        assert_ne!(author.route.cli(), r.route.cli());
        assert_eq!(r.base, author.base);
        assert!(r.review.as_ref().unwrap().independent());
        assert_eq!(r.review.as_ref().unwrap().files, ["fruit.txt"]);
        assert!(r.memory.is_empty() && r.prompt.contains(criteria));
        for forbidden in [
            "M-4189",
            "Private orchard",
            "withheld.txt",
            "unselected orchard",
            "file edit tool",
            model,
            &author.id,
            author.session.as_ref().unwrap(),
            "OpenAI",
            "Google",
            "Anthropic",
        ] {
            assert!(
                !r.prompt.contains(forbidden),
                "Unexpected author or private context in packet"
            );
        }
        checks.push((r.id.clone(), r.prompt.clone()));
    }
    w.finish();
    let db = w.db();
    assert_eq!(db.jobs.len(), 7);
    let mut sessions = HashSet::new();
    let mut branches = HashSet::new();
    for job in &db.jobs[1..] {
        assert!(sessions.insert(job.session.clone().expect(&job.detail)));
        assert!(branches.insert(job.branch()));
        git::verify(&w.source, &w.core.wt(&job.id).unwrap(), &job.branch()).unwrap();
    }
    for (i, (key, packet)) in checks.iter().enumerate() {
        let author = &authors[i];
        let r = db.job(key).unwrap();
        let fruit = lanes[i].3;
        assert_eq!(r.state, "Answered", "{}", r.detail);
        let review_wt = w.core.wt(key).unwrap();
        assert!(git::status(&review_wt, &author.base).unwrap().is_empty());
        assert_eq!(git::head(&review_wt).unwrap(), author.base);
        let author_wt = w.core.wt(&author.id).unwrap();
        assert_eq!(
            fs::read_to_string(author_wt.join("fruit.txt"))
                .unwrap()
                .trim(),
            fruit
        );
        assert_eq!(
            fs::read_to_string(author_wt.join("withheld.txt")).unwrap(),
            "unselected orchard data"
        );
        let chat = commands::read_chat(&w.core, key).unwrap();
        let requests = chat
            .entries
            .iter()
            .filter(|e| e.kind == "user")
            .map(|e| &e.text)
            .collect::<Vec<_>>();
        assert_eq!(requests, vec![packet]);
        assert!(!chat
            .entries
            .iter()
            .any(|e| matches!(e.kind.as_str(), "command" | "tool" | "edit")));
        let answer = chat
            .entries
            .iter()
            .rev()
            .find(|e| e.kind == "assistant")
            .unwrap()
            .text
            .to_lowercase();
        println!(
            "{} -> {}: {}",
            author.route.model,
            r.route.model,
            answer.chars().take(240).collect::<String>()
        );
        for word in ["fruit.txt", fruit, "pear"] {
            assert!(answer.contains(word))
        }
        w.click(&format!("thread:{key}"));
        assert!(!w.frame().buttons.contains("reply"));
        w.submit(
            "review-verdict:Changes requested",
            &format!("findings-{key}"),
            "Manual finding R-914. Correct the fruit.",
        );
        assert!(w.db().job(&author.id).unwrap().followup.is_none());
    }
    let j = &authors[0];
    w.click(&format!("thread:{}", j.id));
    w.click("review-open");
    let row = w
        .frame()
        .data
        .split('\0')
        .collect::<Vec<_>>()
        .chunks_exact(4)
        .find(|a| a[1] == "added")
        .unwrap()[2]
        .to_string();
    w.click(&row);
    let correction="Replace the contents of fruit.txt with only pear using the file edit tool. No other files, commands or delegation. Reply briefly.";
    w.submit("review-save", "rv-comment", correction);
    w.click("review-feedback");
    assert!(w.frame().data.contains(correction));
    w.click("review-send");
    w.finish();
    let db = Db::open(&w.core.dir).unwrap();
    let updated = db.job(&j.id).unwrap();
    assert_eq!(updated.state, "Review", "{}", updated.detail);
    assert_eq!(updated.session, j.session);
    assert_eq!(updated.route, j.route);
    assert!(updated.comments[0].sent.is_some());
    let wt = w.core.wt(&j.id).unwrap();
    assert_eq!(
        fs::read_to_string(wt.join("fruit.txt")).unwrap().trim(),
        "pear"
    );
    assert_eq!(
        fs::read_to_string(wt.join("withheld.txt")).unwrap(),
        "unselected orchard data"
    );
    let history = commands::read_chat(&w.core, &j.id).unwrap();
    let sent = history
        .entries
        .iter()
        .filter(|e| e.kind == "user")
        .collect::<Vec<_>>();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[1].text.trim(),
        format!("fruit.txt (new line 1)\n{correction}")
    );
    for (id, packet) in checks {
        let saved = db.job(&id).unwrap();
        assert_eq!(saved.prompt, packet);
        let record = saved.review.as_ref().unwrap();
        assert!(record.decided.is_some() && record.findings.contains("R-914"));
    }
    w.click("review-open");
    assert!(w.frame().data.contains("Outdated · Review again"));
    assert_eq!(
        fs::read_to_string(w.source.join("list.txt")).unwrap(),
        "private\n"
    );
    assert_eq!(
        git::run(&w.source, &["show", ":list.txt"]).unwrap(),
        "staged"
    );
    assert!(!w.source.join("fruit.txt").exists());
    w.click("home");
    w.idle();
}
