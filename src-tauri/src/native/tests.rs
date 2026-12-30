use super::*;
fn fixture() -> (tempfile::TempDir, Host, Desk) {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Db::open(dir.path()).unwrap();
    let mut d = Desk {
        project: id(),
        model: "gpt-6-luna".into(),
        ..Desk::default()
    };
    db.projects.push(Project {
        id: d.project.clone(),
        name: "Edition".into(),
        limit: 4,
        ..Project::default()
    });
    d.thread = id();
    db.jobs.push(Job {
        id: d.thread.clone(),
        project: d.project.clone(),
        planner: true,
        state: "Proposed".into(),
        prompt: "Write a note".into(),
        route: Route {
            model: d.model.clone(),
            ..Default::default()
        },
        plan: Some(Plan {
            reply: "One task".into(),
            tasks: vec![Item {
                title: "Note".into(),
                prompt: "Copy the note".into(),
                after: vec![],
            }],
        }),
        ..Job::default()
    });
    let core = Arc::new(Core {
        dir: dir.path().into(),
        db: Mutex::new(db),
        app: Default::default(),
        active: Default::default(),
        git: Default::default(),
        queue: Default::default(),
        checking: Default::default(),
    });
    (dir, core, d)
}
fn render(c: &Host, d: &Desk) -> Frame {
    let db = c.db.lock().unwrap().clone();
    d.view(c, &db).unwrap()
}
fn event(f: &Frame, op: &str, edit: &str, value: &str) -> String {
    let mut s = format!("0\0{op}\0");
    for (k, v) in &f.inputs {
        s.push_str(&format!("{k}\0{}\0", if k == edit { value } else { v }))
    }
    s
}
#[test]
fn reject_invalid_and_stale_window_events() {
    let (_dir, c, mut d) = fixture();
    let f = render(&c, &d);
    for request in [
        "9\0home",
        "0\0remove-now",
        "0\0preview",
        "0\0home\0bogus\0foo",
        "0\0preview\0dangling",
    ] {
        assert!(handle(&mut d, &f, &c, request).is_err())
    }
    assert!(d.fields.is_empty());
    let mut b = vec![];
    send(&mut b, "α\0β").unwrap();
    assert_eq!(read_request(&mut b.as_slice()).unwrap(), "α\0β");
    for bytes in [
        vec![1, 0, 0, 0, 255],
        vec![255; 4],
        vec![3, 0, 0, 0, 1],
        vec![0; 4],
    ] {
        assert!(read_request(&mut bytes.as_slice()).is_err());
    }
}
#[test]
fn edits_require_a_new_preview_and_destinations_bind_approval() {
    let (_dir, c, mut d) = fixture();
    d.choices
        .insert(format!("{}-0", d.thread), "coordinator".into());
    let f = render(&c, &d);
    let key = f
        .buttons
        .iter()
        .find(|k| k.starts_with("approve:"))
        .unwrap();
    let task = format!("task-{}-0", d.thread);
    let msg = event(&f, key, &task, "Updated\ninstructions");
    assert!(handle(&mut d, &f, &c, &msg)
        .unwrap_err()
        .contains("approve again"));
    assert_eq!(render(&c, &d).inputs[&task], "Updated\ninstructions");
    d.choices
        .insert(format!("{}-0", d.thread), "antigravity".into());
    let changed = render(&c, &d);
    assert!(!changed.buttons.contains(key));
    assert!(handle(&mut d, &changed, &c, &msg).is_err());
    assert_eq!(c.db.lock().unwrap().jobs.len(), 1);
}
#[test]
fn settings_survive_reopen_and_profile_is_exclusive() {
    let (dir, c, mut d) = fixture();
    let guard = crate::profile_lock(dir.path()).unwrap();
    assert!(crate::profile_lock(dir.path()).is_err());
    d.panel = "settings".into();
    let f = render(&c, &d);
    let msg = event(&f, "settings", &format!("notes-{}", d.project), "α\nβ");
    handle(&mut d, &f, &c, &msg).unwrap();
    drop(guard);
    let _second = crate::profile_lock(dir.path()).unwrap();
    assert_eq!(Db::open(dir.path()).unwrap().projects[0].notes, "α\nβ");
}
#[test]
fn native_rules_preview_is_separate_from_saved_settings() {
    let (_dir, c, mut d) = fixture();
    let f = render(&c, &d);
    handle(&mut d, &f, &c, &event(&f, "panel:rules", "", "")).unwrap();
    let rules = render(&c, &d);
    let previous = d.rules().unwrap().ai_project;
    handle(
        &mut d,
        &rules,
        &c,
        &event(&rules, "ai", "test", "Run browser automation"),
    )
    .unwrap();
    assert_ne!(d.rules().unwrap().ai_project, previous);
    assert_eq!(
        c.db.lock().unwrap().projects[0].routing.current.ai_project,
        previous
    );
    assert!(render(&c, &d).data.contains("risk"));
}
#[test]
fn native_queue_preserves_reset_and_reports_unknown_capacity() {
    let (_dir, c, mut d) = fixture();
    d.panel = "usage".into();
    let mut db = c.db.lock().unwrap();
    db.jobs[0].state = "Waiting".into();
    db.jobs[0].reset = Some(now() + 600);
    db.capacity = Some(Capacity {
        windows: vec![(100, Some(10080), db.jobs[0].reset)],
        models: vec![d.model.clone()],
        checked: now(),
    });
    drop(db);
    let f = render(&c, &d);
    assert!(f.data.contains("Next check"));
    assert!(f.data.contains("Weekly"));
    assert!(f.data.contains("No confirmed usage data"));
    let pause = format!("pause:{}", d.thread);
    handle(&mut d, &f, &c, &event(&f, &pause, "", "")).unwrap();
    assert!(render(&c, &d)
        .buttons
        .contains(&format!("retry:{}", d.thread)));
    assert_eq!(c.db.lock().unwrap().jobs[0].reset, None);
}
#[test]
fn transcript_preview_keeps_original_text_and_restores_unsent_draft() {
    let (_dir, c, mut d) = fixture();
    let mut db = c.db.lock().unwrap();
    let job = &mut db.jobs[0];
    job.planner = false;
    job.session = Some(id());
    job.state = "Interrupted".into();
    job.followup = Some("draft".into());
    drop(db);
    let path = c.chat_path(&d.thread).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let message = "Check\n\x60\x60\x60rust\nfn main() {}\n\x60\x60\x60";
    fs::write(&path,serde_json::json!({"cut":false,"entries":[{"id":"1","kind":"assistant","status":"incomplete","text":message,"at":1,"detail":""}]}).to_string()).unwrap();
    let f = render(&c, &d);
    assert!(f.data.contains(message));
    assert!(f.data.contains("copy\0\0fn main() {}"));
    assert!(f.data.contains("Interrupted"));
    handle(&mut d, &f, &c, &event(&f, "restore-message", "", "")).unwrap();
    assert_eq!(
        render(&c, &d).inputs[&format!("reply-{}", d.thread)],
        "draft"
    );
    fs::write(path, "{").unwrap();
    assert!(render(&c, &d).data.contains("Cannot read this transcript"));
}

#[test]
fn turning_off_resume_cancels_all_waits_even_after_a_restart() {
    let (dir, core, mut d) = fixture();
    d.panel = "usage".into();
    let at = now();
    {
        let mut db = core.db.lock().unwrap();
        let template = db.jobs.remove(0);
        db.auto_resume = true;
        for model in ["gpt-6-luna", crate::quota::CLAUDE, crate::quota::GEMINI] {
            db.jobs.push(Job {
                id: id(),
                state: "Waiting".into(),
                reset: Some(at + 2),
                route: Route {
                    model: model.into(),
                    ..Default::default()
                },
                ..template.clone()
            });
        }
    }
    let f = render(&core, &d);
    handle(&mut d, &f, &core, &event(&f, "resume", "", "")).unwrap();
    let f = render(&core, &d);
    assert_eq!(f.data.matches("Check and retry").count(), 3);
    handle(&mut d, &f, &core, &event(&f, "resume", "", "")).unwrap();
    tick(&core, at + 10).unwrap();
    let after = Db::open(dir.path()).unwrap();
    assert!(
        after.auto_resume
            && after
                .jobs
                .iter()
                .all(|j| j.state == "Held" && j.reset.is_none())
    );
    assert!(after.next().is_none() && core.active.lock().unwrap().is_empty());
}

#[test]
fn disabled_claude_at_wake_stops_before_the_cli_or_worktree() {
    let (_dir, core, d) = fixture();
    let at = now();
    {
        let mut db = core.db.lock().unwrap();
        db.auto_resume = true;
        db.claude_enabled = false;
        let j = &mut db.jobs[0];
        j.route.model = crate::quota::CLAUDE.into();
        j.state = "Waiting".into();
        j.reset = Some(at);
    }
    tick(&core, at).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !core.active.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
    let db = core.db.lock().unwrap();
    let job = db.job(&d.thread).unwrap();
    assert_eq!(job.state, "Held");
    assert!(job.detail.contains("Enable Claude Code") && job.session.is_none());
    assert!(!core.wt(&job.id).unwrap().exists());
}

#[test]
fn replacing_local_weights_after_approval_prevents_launch() {
    let (dir, core, d) = fixture();
    let exe = dir.path().join("llama-server.exe");
    let file = dir.path().join("dummy.gguf");
    fs::write(&exe, b"identity fixture").unwrap();
    fs::write(&file, b"GGUF version 1").unwrap();
    let mut route = Route {
        model: "prism-gguf".into(),
        local: true,
        engine: Some(exe),
        weights: Some(file.clone()),
        ..Default::default()
    };
    route.fingerprint = Some(crate::profiles::inspect(&route).unwrap());
    fs::write(&file, b"GGUF version 2").unwrap();
    {
        let mut db = core.db.lock().unwrap();
        let j = &mut db.jobs[0];
        j.planner = false;
        j.state = "Queued".into();
        j.route = route;
    }
    core.pump().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !core.active.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
    let db = core.db.lock().unwrap();
    let job = db.job(&d.thread).unwrap();
    assert_eq!(job.state, "Held");
    assert!(job.detail.contains("identity changed"));
    assert!(!core.wt(&job.id).unwrap().exists());
}
