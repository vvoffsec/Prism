use super::*;
use std::{
    fs,
    sync::{Arc, Mutex},
};

struct Fixture {
    dir: tempfile::TempDir,
    c: Host,
    reader: String,
    lead: String,
    wt: std::path::PathBuf,
}

fn host(dir: &Path, db: Db) -> Host {
    Arc::new(Core {
        dir: dir.to_owned(),
        db: Mutex::new(db),
        app: Default::default(),
        active: Default::default(),
        queue: Default::default(),
        git: Default::default(),
        checking: Default::default(),
    })
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let repo = root.join("source");
        for path in [&repo, &root.join("wt"), &root.join("chats")] {
            fs::create_dir(path).unwrap()
        }
        git::run(&repo, &["init", "-q"]).unwrap();
        fs::write(repo.join("list.txt"), "pear\n").unwrap();
        git::run(&repo, &["add", "list.txt"]).unwrap();
        git::run(
            &repo,
            &[
                "-c",
                "user.name=QA",
                "-c",
                "user.email=qa@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-qm",
                "sample",
            ],
        )
        .unwrap();
        let (source, common) = git::identity(&repo).unwrap();
        let p = Project {
            id: id(),
            name: "Fruit".into(),
            root: source,
            common,
            limit: 0,
            reviews: Settings {
                enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let author = Job {
            id: id(),
            project: p.id.clone(),
            base: git::head(&repo).unwrap(),
            title: "Fruit".into(),
            state: "Review".into(),
            route: Route {
                model: "gpt-6-luna".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let db = Db {
            version: 1,
            projects: vec![p],
            jobs: vec![author.clone()],
            ..Default::default()
        };
        let c = host(&root, db);
        let wt = c.wt(&author.id).unwrap();
        git::add(&repo, &wt, &author.branch(), &author.base).unwrap();
        fs::write(wt.join("list.txt"), "pear\napple\n").unwrap();
        let patch = diff::snapshot(&c, &author.id).unwrap();
        let batch = preview(
            &c.db.lock().unwrap(),
            &author,
            &patch,
            &[0].into(),
            "Check fruit.",
            &["gpt-6-luna".into()],
        )
        .unwrap();
        let lead = start(&c, &batch).unwrap();
        let reader = batch.readers[0].id.clone();
        Self {
            dir,
            c,
            reader,
            lead,
            wt,
        }
    }
    fn reopen(&mut self) {
        let root = dunce::canonicalize(self.dir.path()).unwrap();
        let db = Db::open(&root).unwrap();
        db.save(&root).unwrap();
        self.c = host(&root, db);
        restart(&self.c).unwrap();
        assert!(self.c.active.lock().unwrap().is_empty());
    }
    fn job(&self, key: &str) -> Job {
        self.c.db.lock().unwrap().job(key).unwrap().clone()
    }
    fn begin(&self, key: &str) -> Job {
        let mut j = self.job(key);
        if j.planner {
            j.prompt = synthesis(&self.c, &j).unwrap()
        }
        let p = self.c.db.lock().unwrap().projects[0].clone();
        git::add(&p.root, &self.c.wt(key).unwrap(), &j.branch(), &j.base).unwrap();
        self.c
            .change(|d| {
                let job = d.update(key, "Running", "")?;
                if !job.planner {
                    job.session = Some(id())
                }
                Ok(())
            })
            .unwrap();
        j
    }
    fn send(&self, key: &str) -> Job {
        let j = self.begin(key);
        before_send(&self.c, &j, &Default::default()).unwrap();
        assert!(before_send(&self.c, &j, &Default::default()).is_err());
        self.job(key)
    }
    fn output(&self, j: &Job, complete: bool) {
        let entry = |kind: &str, text: &str| serde_json::json!({"id":id(),"kind":kind,"status":"completed","text":text,"detail":"","at":now()});
        let mut chat = Chat::default();
        chat.entries = serde_json::from_value(serde_json::json!([
            entry("user", &j.prompt),
            entry("assistant", "BALLOT [\"keep\"]\nFine.")
        ]))
        .unwrap();
        if complete {
            chat.mark_test_review(j).unwrap()
        }
        fs::write(
            self.c.chat_path(&j.id).unwrap(),
            serde_json::to_vec(&chat).unwrap(),
        )
        .unwrap()
    }
}

#[test]
fn newer_transcript_overrides_unsent_state_and_missing_consent_blocks_synthesis() {
    let mut f = Fixture::new();
    let j = f.begin(&f.reader);
    let previous = f.c.db.lock().unwrap().clone();
    before_send(&f.c, &j, &Default::default()).unwrap();
    f.output(&f.job(&f.reader), true);
    previous.save(&f.c.dir).unwrap();
    f.reopen();
    let restored = f.job(&f.reader);
    assert_eq!(restored.state, "Answered");
    assert!(restored.attempt.unwrap().sent);
    let lead = f.job(&f.lead);
    synthesis(&f.c, &lead).unwrap();
    f.c.change(|db| {
        db.jobs[1].attempt = None;
        Ok(())
    })
    .unwrap();
    assert!(synthesis(&f.c, &lead).is_err());
}
#[test]
fn delayed_resumption_cannot_overwrite_a_newer_receipt() {
    let f = Fixture::new();
    let mut old = f.begin(&f.reader);
    before_send(&f.c, &old, &Default::default()).unwrap();
    let sent = f.job(&f.reader);
    f.output(&sent, true);
    let path = f.c.chat_path(&f.reader).unwrap();
    let original = fs::read(&path).unwrap();
    for state in ["Waiting", "Held"] {
        old.state = state.into();
        let (control, pipes) = crate::chat::controls();
        control
            .stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let error = crate::chat::worker(&f.c, &old, &f.wt, pipes, None).unwrap_err();
        assert!(error.contains("already has a transcript"));
        assert_eq!(fs::read(&path).unwrap(), original);
    }
}
#[test]
fn closing_during_review_startup_does_not_turn_a_notice_into_a_response() {
    let mut f = Fixture::new();
    let j = f.begin(&f.reader);
    let (control, pipes) = crate::chat::controls();
    crate::native::close(&f.c).unwrap();
    control
        .stop
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let error = crate::chat::worker(&f.c, &j, &f.wt, pipes, None).unwrap_err();
    assert_eq!(error, "Stopped before CLI startup.");
    f.c.record_failure(&j.id, &control, &error).unwrap();
    let log = Chat::load(&f.c.chat_path(&j.id).unwrap()).unwrap();
    assert_eq!(log.entries.len(), 1);
    assert_eq!(log.entries[0].kind, "user");
    f.reopen();
    assert_eq!(f.job(&j.id).state, "Queued");
    assert!(!f.job(&j.id).attempt.unwrap().sent);
}
#[test]
fn closing_during_capacity_check_resumes_only_if_not_stopped_by_user() {
    for explicit in [false, true] {
        let mut f = Fixture::new();
        let id = f.reader.clone();
        let c = f.c.clone();
        c.change(|db| {
            db.update(&id, "Checking", "")?;
            Ok(())
        })
        .unwrap();
        let (control, _pipes) = crate::chat::controls();
        c.active.lock().unwrap().insert(id.clone(), control.clone());
        if explicit {
            c.stop(&id).unwrap();
        }
        let worker = std::thread::spawn(move || {
            let start = std::time::Instant::now();
            while !c.db.lock().unwrap().closing
                || !control.stop.load(std::sync::atomic::Ordering::Acquire)
            {
                if start.elapsed().as_secs() > 5 {
                    c.active.lock().unwrap().remove(&id);
                    panic!("Shutdown did not stop the worker");
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let result = c.record_failure(&id, &control, "Stopped before launch");
            c.active.lock().unwrap().remove(&id);
            result.unwrap();
            c.pump().unwrap();
        });
        crate::native::close(&f.c).unwrap();
        worker.join().unwrap();
        f.reopen();
        let j = f.job(&f.reader);
        assert_eq!(j.state, if explicit { "Stopped" } else { "Queued" });
        assert!(!j.attempt.unwrap().sent);
    }
}
#[test]
fn shutdown_stops_the_last_pump_and_does_not_consume_approval() {
    let mut f = Fixture::new();
    let mut db = f.c.db.lock().unwrap().clone();
    db.projects[0].limit = 4;
    assert_eq!(db.next().as_deref(), Some(f.reader.as_str()));
    db.closing = true;
    assert!(db.next().is_none());
    let j = f.begin(&f.reader);
    assert!(before_send(&f.c, &j, &std::sync::atomic::AtomicBool::new(true)).is_err());
    f.c.db.lock().unwrap().closing = true;
    assert!(before_send(&f.c, &j, &Default::default()).is_err());
    assert!(!f.job(&f.reader).attempt.unwrap().sent);
    f.reopen();
    assert!(!f.c.db.lock().unwrap().closing);
    assert_eq!(f.job(&f.reader).state, "Queued");
}
#[test]
fn completed_cli_reply_and_planner_survive_lost_final_state_writes() {
    let mut f = Fixture::new();
    let j = f.send(&f.reader);
    f.output(&j, true);
    f.reopen();
    assert_eq!(f.job(&j.id).state, "Answered");
    assert_eq!(f.job(&j.id).session, j.session);
    let lead = f.job(&f.lead);
    assert_eq!(lead.state, "Queued");
    assert_eq!(lead.round.unwrap().ballots[&j.id], ["keep"]);
    assert!(retry(&f.c, &f.lead, &j.id).is_err());
    f.reopen();
    assert_eq!(f.job(&f.lead).state, "Queued");
    let planner = f.send(&f.lead);
    let plan = Plan {
        reply: "All agree.".into(),
        tasks: vec![],
    };
    save_plan(&f.c, &planner, &plan).unwrap();
    let checkpoint = f.c.db.lock().unwrap().clone();
    for state in ["Stopped", "Failed"] {
        let mut interrupted = checkpoint.clone();
        interrupted.update(&f.lead, state, "").unwrap();
        interrupted.save(&f.c.dir).unwrap();
        f.reopen();
        assert_eq!(f.job(&f.lead).plan.unwrap().reply, plan.reply);
    }
    checkpoint.save(&f.c.dir).unwrap();
    f.reopen();
    f.reopen();
    let lead = f.job(&f.lead);
    assert_eq!(lead.state, "Answered");
    assert_eq!(lead.plan.unwrap().reply, plan.reply);
    assert!(retry(&f.c, &f.lead, &f.lead).is_err());
}
#[test]
fn ambiguous_review_never_replays_without_a_single_explicit_retry() {
    let mut f = Fixture::new();
    let j = f.send(&f.reader);
    f.output(&j, false);
    f.reopen();
    f.reopen();
    assert!(uncertain(&f.job(&j.id)));
    assert!(f.c.db.lock().unwrap().queue_hold(&j.id, false).is_err());
    assert!(retry(&f.c, "other", &j.id).is_err());
    retry(&f.c, &f.lead, &j.id).unwrap();
    let queued = f.job(&j.id);
    assert_eq!(queued.state, "Queued");
    assert!(queued.session.is_none());
    assert_eq!(queued.route.model, j.route.model);
    assert!(retry(&f.c, &f.lead, &j.id).is_err());
}
#[test]
fn unsent_review_resumes_on_its_approved_route_but_changed_patch_does_not() {
    let mut f = Fixture::new();
    let reader = f.begin(&f.reader);
    f.reopen();
    let ready = f.job(&f.reader);
    assert_eq!(ready.state, "Queued", "{}", ready.detail);
    assert!(ready.session.is_none());
    assert_eq!(reader.route.model, ready.route.model);
    fs::write(f.wt.join("list.txt"), "different").unwrap();
    f.reopen();
    assert_eq!(f.job(&f.reader).state, "Interrupted");
    assert!(!uncertain(&f.job(&f.reader)));
    assert!(retry(&f.c, &f.lead, &f.reader).is_err());
}
#[test]
fn paused_cancelled_and_changed_destinations_stay_stopped() {
    let mut f = Fixture::new();
    f.c.change(|d| d.queue_hold(&f.reader, true)).unwrap();
    f.reopen();
    assert_eq!(f.job(&f.reader).state, "Held");
    f.c.change(|d| d.queue_hold(&f.reader, false)).unwrap();
    f.c.change(|d| {
        d.jobs[1].route.model = "gpt-6-sol".into();
        Ok(())
    })
    .unwrap();
    f.reopen();
    assert_eq!(f.job(&f.reader).state, "Interrupted");
    f.c.change(|d| {
        d.jobs[1].route.model = "gpt-6-luna".into();
        d.jobs[1].state = "Queued".into();
        Ok(())
    })
    .unwrap();
    cancel(&f.c, &f.lead).unwrap();
    f.reopen();
    assert_ne!(f.job(&f.reader).state, "Queued");
    assert_eq!(f.job(&f.lead).state, "Stopped");
}
