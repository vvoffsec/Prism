//! A seeded author patch. Four live reviews and synthesis, followed by repairs
//! unless the fixture is exercising recovery.
use super::*;
use crate::review::panel::{self, recovery};

const LUNA: &str = "gpt-6-luna";
const PRIVATE: &str = "Orchard memory M-4189";
const FILES: [(&str, &str, &str); 2] = [
    ("apple.txt", "aple", "apple"),
    ("banana.txt", "bananna", "banana"),
];
const CRITERIA: &str = "Check two independent, low-severity spelling issues. \
    apple.txt must contain exactly apple and one LF (fix:spell-apple). \
    banana.txt must contain exactly banana and one LF (fix:spell-banana). \
    Use these exact decisions for the respective corrections. After the ballot write one short line \
    per incorrect file in the form 'low path:1 replace ACTUAL with EXPECTED'. No tools.";

fn spelling_criteria() -> String {
    format!(
        "{CRITERIA}\n\nReview body format (plain text only, no JSON objects or Markdown). \
        Example for a different file with a misspelling:\nlow peach.txt:1 replace pech with peach\n\
        Use this exact line format for the actual errors in the patch. /no_think"
    )
}

mod stress;

fn local_profile(w: &mut Window) -> Route {
    assert_eq!(
        path("PRISM_GGUF").file_name().unwrap(),
        "Qwen3-4B-Q4_K_M.gguf"
    );
    save_local_profile(w, "Qwen3 4B");
    // SaveProfile hashes the actual binaries. Read only matching capability
    // evidence, without opening or performing recovery on the source profile.
    #[derive(serde::Deserialize)]
    struct Evidence {
        local_tests: HashMap<String, crate::profiles::TestResult>,
    }
    let local = w.db().selected();
    let key = local.fingerprint.as_ref().unwrap();
    let mut evidence: Evidence =
        serde_json::from_slice(&fs::read(path("PRISM_PANEL_EVIDENCE")).unwrap()).unwrap();
    let result = evidence
        .local_tests
        .remove(key)
        .expect("No test for this engine and weights");
    w.core
        .change(|d| {
            d.local_tests.insert(key.clone(), result);
            Ok(())
        })
        .unwrap();
    assert!(
        w.db().qualified(&local),
        "Local qualification failed or expired"
    );
    local
}

fn launch(w: &mut Window, author: &Job, local: &Route, paths: &[&str], criteria: &str) {
    w.click("panel:usage");
    w.click("claude");
    for (cli, model) in [("codex", LUNA), ("agy", GEMINI), ("claude", CLAUDE)] {
        w.click(&format!("usage:{cli}"));
        w.db().allowance(cli).unwrap().check(Some(model)).unwrap();
    }
    w.click("panel:");
    w.click(&format!("thread:{}", author.id));
    w.click("panel:settings");
    w.click("multi-on");
    let index = panel::choices(&w.db())
        .iter()
        .position(|(_, r)| r == local)
        .unwrap();
    w.click(&format!("multi-model:{index}"));
    w.click("multi-ask");
    w.click("multi-auto");
    w.click("panel:");
    let db = w.db();
    let p = &db.projects[0];
    assert!(p.routing.current.rows.is_empty() && !db.auto_kev && p.reviews.auto_fixes);
    assert_eq!(
        p.reviews.models,
        [LUNA, CLAUDE, GEMINI, local.fingerprint.as_deref().unwrap()]
    );
    w.click("review-multi");
    for i in 0..paths.len() {
        w.click(&format!("review-toggle:{i}"));
    }
    w.submit("review-combine", "rv-criteria", criteria);
    let preview = w.frame().data;
    for text in [
        "GPT-6 Luna    /    Advisory · Same publisher",
        "Claude Haiku 5.5",
        "Gemini Helium Low",
        "Local · Qwen3 4B",
        "Planner    /    Hosted · GPT-6 Luna",
        "Automatic fixes are on",
    ]
    .into_iter()
    .chain(paths.iter().copied())
    {
        assert!(preview.contains(text), "Missing {text}");
    }
    if criteria.starts_with(CRITERIA) {
        assert!(preview.contains("+aple") && preview.contains("+bananna"));
    } else {
        for (file, _) in stress::FILES {
            assert!(preview.contains(&format!("+++ b/{file}")));
        }
    }
    assert!(preview.contains(criteria) && !preview.contains(PRIVATE));
    w.click("review-start-round");
}

// There can be a gap between the last reviewer exiting and the planner
// starting. Wait for queued jobs as well as running processes.
fn wait(w: &mut Window, repairs: bool) -> Db {
    let start = Instant::now();
    let mut previous = vec![];
    let mut overlap = false;
    loop {
        let db = w.db();
        let events = db.jobs.iter().map(|j| j.event).collect::<Vec<_>>();
        if events != previous {
            for (i, j) in db.jobs.iter().enumerate() {
                if previous.get(i) != Some(&j.event) {
                    println!("{} {} {} {}", j.title, j.route.model, j.state, j.detail);
                }
                assert!(
                    !matches!(
                        j.state.as_str(),
                        "Approval" | "Held" | "Failed" | "Stopped" | "Waiting"
                    ),
                    "{}",
                    j.detail
                );
            }
            previous = events;
            w.show();
        }
        assert!(start.elapsed().as_secs() < 1800, "Panel timeout");
        overlap |= db
            .jobs
            .iter()
            .filter(|j| !j.fix_paths.is_empty() && j.state == "Running" && j.session.is_some())
            .count()
            == 2;
        if w.core.active.lock().unwrap().is_empty()
            && !db.jobs.iter().any(|j| j.live() || j.state == "Queued")
        {
            if !repairs || db.jobs.last().unwrap().state != "Awaiting commit" {
                assert!(!repairs || overlap, "Repairs did not overlap");
                // Check persisted evidence and approval state without running startup recovery.
                let state = fs::read(w.core.dir.join("state.json")).unwrap();
                return serde_json::from_slice(&state).unwrap();
            }
            assert!(
                w.core.app.fault.lock().unwrap().is_none(),
                "Commit watcher failed"
            );
            assert!(
                start.elapsed().as_secs() < 60,
                "Commit watcher did not dispatch fixes"
            );
        }
        thread::sleep(Duration::from_millis(120));
    }
}

fn review_body<'a>(answer: &'a str, saved: &[String]) -> &'a str {
    let (marker, body) = answer
        .trim_start()
        .split_once('\n')
        .expect("Missing review");
    let ballot: Vec<String> =
        serde_json::from_str(marker.strip_prefix("BALLOT ").expect("Missing ballot")).unwrap();
    assert_eq!(ballot, saved, "Saved ballot differs from reviewer reply");
    body
}

#[test]
#[should_panic(expected = "Saved ballot differs")]
fn prose_cannot_substitute_for_the_reviewers_ballot() {
    review_body(
        "BALLOT [\"fix:fifo\"]\nConsider fix:lifo.",
        &["fix:lifo".into()],
    );
}

fn check_corrections(model: &str, answer: &str) {
    for (file, typo, word) in FILES {
        let correction = format!("{file}:1 replace {typo} with {word}");
        assert!(
            answer
                .lines()
                .any(|line| line.trim().ends_with(&correction)),
            "{model} missing {file} correction"
        );
    }
}

fn spelling_fix(task: &Item, file: &str, word: &str) -> bool {
    let header = format!("Severity: low\nFile: {file}\n\nRemedies: fix:spell-{word}\n");
    task.after.is_empty()
        && task.prompt.strip_prefix(&header).is_some_and(|body| {
            body.replace(file, "")
                .split(|c: char| !c.is_alphabetic())
                .any(|s| s == word)
        })
}

#[test]
fn spelling_metadata_cannot_substitute_for_a_correction() {
    let mut task = Item {
        prompt: "Severity: low\nFile: apple.txt\n\nRemedies: fix:spell-apple\nCheck apple.txt."
            .into(),
        ..Default::default()
    };
    assert!(!spelling_fix(&task, "apple.txt", "apple"));
    task.prompt.push_str(" Replace aple with apple.");
    assert!(spelling_fix(&task, "apple.txt", "apple"));
}

fn check_reviews(w: &Window, author: &Job, local: &Route, db: &Db, paths: &[&str], criteria: &str) {
    assert_eq!(db.jobs.len(), 6);
    let lead = &db.jobs[5];
    assert!(lead.planner && lead.route == author.route && lead.parent == author.id);
    assert_eq!(lead.state, "Awaiting commit", "{}", lead.detail);
    let round = lead.round.as_ref().unwrap();
    assert!(round.automatic && round.members.len() == 4);
    assert_eq!(round.paths(), paths);
    assert_eq!(round.ballots.len(), round.members.len());
    let mut sessions = HashSet::new();
    let saved_fixture = std::env::var_os("PRISM_QA_SAVED_PANEL").is_some();
    let mut invalid = false;
    let opposed = criteria == stress::criteria(true);
    for (id, model) in round
        .members
        .iter()
        .zip([LUNA, CLAUDE, GEMINI, "prism-gguf"])
    {
        let j = db.job(id).unwrap();
        let r = j.review.as_ref().unwrap();
        assert_eq!(j.route.model, model);
        assert_eq!(j.route == *local, model == "prism-gguf");
        assert_eq!(j.state, "Answered");
        assert!(sessions.insert(j.session.as_ref().unwrap()));
        assert_eq!(r.independent(), matches!(model, CLAUDE | GEMINI));
        assert_eq!(r.files, paths);
        assert!(j.parent == author.id && j.base == author.base && r.round == lead.id);
        assert!(j.memory.is_empty() && j.prompt.contains(criteria) && !j.prompt.contains(PRIVATE));
        let wt = w.core.wt(id).unwrap();
        git::verify(&w.source, &wt, &j.branch()).unwrap();
        assert_eq!(git::head(&wt).unwrap(), author.base);
        assert!(git::status(&wt, &author.base).unwrap().is_empty());
        let chat = commands::read_chat(&w.core, id).unwrap();
        assert!(
            !chat.cut
                && !chat
                    .entries
                    .iter()
                    .any(|e| matches!(e.kind.as_str(), "tool" | "edit" | "command"))
        );
        let answer = chat
            .entries
            .iter()
            .filter(|e| e.kind == "assistant" && e.status == "completed")
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        println!("{model}: {}", answer.chars().take(280).collect::<String>());
        let answer = if saved_fixture && round.ballots[id].is_empty() {
            // A complete reply can still fail the strict ballot grammar.
            // Preserve it exactly, and require manual approval for every file.
            assert_eq!(chat.verified_review(j).unwrap(), answer);
            assert!(answer.starts_with("BALLOT\n[") || answer.starts_with("BALLOT\r\n["));
            invalid = true;
            answer.to_lowercase()
        } else {
            review_body(&answer, &round.ballots[id]).to_lowercase()
        };
        if !criteria.starts_with(CRITERIA) {
            stress::check_answer(&answer, opposed);
            continue;
        }
        check_corrections(model, &answer);
    }
    let synthesis = panel::synthesis(&w.core, lead).unwrap();
    assert!(!synthesis.contains(PRIVATE));
    let packet: serde_json::Value =
        serde_json::from_str(synthesis.lines().nth(1).unwrap()).unwrap();
    let plan = lead.plan.as_ref().unwrap();
    println!("Combined review: {}", plan.reply);
    if !criteria.starts_with(CRITERIA) {
        assert_eq!(
            packet["requires_approval"],
            serde_json::json!(["priority.cjs"])
        );
        stress::check_ballots(round, opposed);
        stress::check_plan(plan, opposed);
        if opposed {
            let frame = w.frame();
            assert!(frame.data.contains("priority.cjs · Unresolved"));
            assert!(frame.data.contains("fix:fifo") && frame.data.contains("fix:lifo"));
            assert!(
                frame.buttons.contains("expand:interpretation")
                    && frame.data.contains("Show interpretation")
            );
            // No unrelated routing gate should explain the policy hold.
            let routes = db
                .preview(
                    &lead.project,
                    Some(&lead.id),
                    &plan.tasks,
                    &[None, None, None],
                    None,
                )
                .unwrap();
            for route in routes {
                assert!(route.blocked.is_none() && !route.needs_security_audit);
                assert!(matches!(route.risk_level.as_str(), "low" | "medium"));
            }
        }
        return;
    }
    if invalid {
        assert!(round.conflicted());
        assert_eq!(packet["requires_approval"], serde_json::json!(paths));
        println!("Malformed ballot preserved. All reviewed files require approval.");
    } else {
        assert_eq!(packet["requires_approval"], serde_json::json!([]));
    }
    assert_eq!(plan.tasks.len(), 2);
    for (file, _, word) in FILES {
        assert_eq!(
            round.consensus(file),
            (!invalid).then_some(format!("fix:spell-{word}").as_str())
        );
        assert!(
            plan.tasks.iter().any(|t| spelling_fix(t, file, word)),
            "Expected separate low-severity fix for {file}"
        );
    }
}

fn reopen(w: Window, before_answer: Option<Db>, budget: usize) -> Window {
    assert!(w.core.active.lock().unwrap().is_empty());
    let saved = w.db();
    let lead = &saved.jobs[5];
    let round = lead.round.as_ref().unwrap();
    let replies = round
        .ballots
        .keys()
        .map(|id| (id, fs::read(w.core.chat_path(id).unwrap()).unwrap()))
        .collect::<Vec<_>>();
    let dir = w.core.dir.clone();
    let old = Arc::downgrade(&w.core);
    drop(w);
    // The final worker drops its active entry just before its last pump.
    let until = Instant::now() + Duration::from_secs(10);
    while old.strong_count() != 0 && Instant::now() < until {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(old.upgrade().is_none(), "Previous scheduler still active");
    let lock = crate::profile_lock(&dir).unwrap();
    if let Some(previous) = before_answer {
        // Simulate loss of the last database write in this disposable profile.
        // Leave the actual CLI transcript, receipt and checkout untouched.
        previous.save(&dir).unwrap();
    }
    recovery::test_budget(budget);
    let db = Db::open(&dir).unwrap();
    db.save(&dir).unwrap();
    let mut w = Window::start(dir, db, lock);
    recovery::restart(&w.core).unwrap();
    w.click(&format!("thread:{}", lead.id));
    let db = w.db();
    let restored = db.job(&lead.id).unwrap().round.as_ref().unwrap();
    assert_eq!(restored.members, round.members);
    for (id, bytes) in replies {
        let reader = db.job(id).unwrap();
        assert_eq!(reader.state, "Answered", "{}", reader.detail);
        assert_eq!(reader.session, saved.job(id).unwrap().session);
        assert!(fs::read(w.core.chat_path(id).unwrap()).unwrap() == bytes);
        assert_eq!(restored.ballots[id], round.ballots[id]);
    }
    w
}

fn recover_reviews(mut w: Window) -> Window {
    let initial = w.db();
    let lead = &initial.jobs[5];
    let members = &lead.round.as_ref().unwrap().members;
    assert_eq!(members.len(), 4);
    for (index, id) in members.iter().enumerate() {
        w.finish();
        let saved = w.db();
        let reader = saved.job(id).unwrap();
        assert_eq!(reader.state, "Answered", "{}", reader.detail);
        assert!(reader.session.is_some());
        assert_eq!(recovery::test_sends(), members[..=index]);
        let ballots = &saved.job(&lead.id).unwrap().round.as_ref().unwrap().ballots;
        assert_eq!(ballots.len(), index + 1);
        assert!(ballots.contains_key(id));
        let previous: Db =
            serde_json::from_slice(&fs::read(w.core.dir.join("state.previous.json")).unwrap())
                .unwrap();
        assert_eq!(previous.revision + 1, saved.revision);
        let running = previous.job(id).unwrap();
        assert_eq!(running.state, "Running");
        assert_eq!(running.session, reader.session);
        let pending = previous.job(&lead.id).unwrap();
        assert_eq!(pending.state, "Collecting");
        assert!(!pending.round.as_ref().unwrap().ballots.contains_key(id));

        // Allow just the next reviewer. After the fourth, pause synthesis so
        // we can interrupt again with all answers already recorded.
        w = reopen(w, Some(previous), usize::from(index + 1 < members.len()));
        println!("Recovered {} from its saved CLI reply", reader.route.model);
    }
    let saved = w.db();
    assert_eq!(saved.job(&lead.id).unwrap().state, "Queued");
    assert_eq!(&recovery::test_sends(), members);
    println!("Reopening with four saved replies and synthesis queued");
    let w = reopen(w, None, 1);
    assert_ne!(w.db().job(&lead.id).unwrap().state, "Queued");
    w
}

pub(super) fn saved() {
    assert!(std::env::var_os("PRISM_QA_SAVED_PANEL").is_some());
    assert!(std::env::var_os("PRISM_QA_CONTINUE").is_some());
    recovery::test_budget(0);
    let mut w = reopen(Window::new(), None, 0);
    let db = w.db();
    assert!(db.jobs[1..]
        .iter()
        .all(|j| j.attempt.as_ref().unwrap().sent));
    let paths = FILES.iter().map(|x| x.0).collect::<Vec<_>>();
    check_reviews(&w, &db.jobs[0], &db.selected(), &db, &paths, CRITERIA);
    assert!(w.frame().buttons.contains("review-check-commit"));
    w.idle();
    assert!(recovery::test_sends().is_empty());
    assert_eq!(w.db().jobs.len(), 6);
}

pub(super) fn run() {
    let mode = std::env::var("PRISM_PANEL_LIVE");
    let recovery = mode.as_deref() == Ok("recovery");
    let stress = match mode.as_deref() {
        Ok("1" | "recovery" | "local") => false,
        Ok("stress" | "opposed") => true,
        _ => panic!("Use the opt-in live panel driver"),
    };
    let paths = if stress {
        stress::FILES.iter().map(|x| x.0).collect::<Vec<_>>()
    } else {
        FILES.iter().map(|x| x.0).collect()
    };
    let criteria = if stress {
        stress::criteria(mode.as_deref() == Ok("opposed"))
    } else {
        spelling_criteria()
    };
    assert!(std::env::var_os("PRISM_QA_CONTINUE").is_none());
    assert_eq!(CLAUDE, "claude-haiku-5-5");
    assert_eq!(GEMINI, "gemini-helium-low");
    let mut w = Window::new();
    let local = local_profile(&mut w);
    let p = w.db().projects[0].clone();
    let author = Job {
        id: id(),
        project: p.id.clone(),
        base: p.head.clone(),
        title: if stress {
            "Orchard dispatch"
        } else {
            "Fruit labels"
        }
        .into(),
        state: "Review".into(),
        memory: PRIVATE.into(),
        route: Route {
            model: LUNA.into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let wt = w.core.wt(&author.id).unwrap();
    git::run(&w.source, &["config", "--local", "core.autocrlf", "false"]).unwrap();
    git::add(&p.root, &wt, &author.branch(), &author.base).unwrap();
    if stress {
        for (file, text) in stress::FILES {
            fs::write(wt.join(file), text).unwrap();
        }
    } else {
        for (file, typo, _) in FILES {
            fs::write(wt.join(file), format!("{typo}\n")).unwrap();
        }
    }
    w.core
        .change(|d| {
            d.projects[0].routing.current.rows.clear();
            if mode.as_deref() == Ok("local") {
                d.projects[0].reviews.enabled = true;
            }
            d.jobs.push(author.clone());
            Ok(())
        })
        .unwrap();
    if mode.as_deref() == Ok("local") {
        // One local reader only. Hold the planner behind a hard send budget.
        recovery::test_budget(1);
        let snapshot = crate::review::diff::snapshot(&w.core, &author.id).unwrap();
        let batch = panel::preview(
            &w.db(),
            &author,
            &snapshot,
            &[0, 1].into(),
            &criteria,
            &[local.fingerprint.clone().unwrap()],
        )
        .unwrap();
        assert_eq!(batch.readers.len(), 1);
        let reader = &batch.readers[0];
        assert!(reader.route.local && reader.route == local);
        let lead = panel::start(&w.core, &batch).unwrap();
        w.core.pump().unwrap();
        w.finish();
        // The budget is process-local. Do not leave a hosted request eligible
        // for automatic restart if this disposable profile is opened again.
        w.core.change(|db| db.queue_hold(&lead, true)).unwrap();
        let db = w.db();
        assert_eq!(recovery::test_sends(), [reader.id.clone()]);
        assert_eq!(db.job(&lead).unwrap().state, "Held");
        let reply = commands::read_chat(&w.core, &reader.id)
            .unwrap()
            .verified_review(db.job(&reader.id).unwrap())
            .unwrap();
        println!("{reply}");
        let ballot = &db.job(&lead).unwrap().round.as_ref().unwrap().ballots[&reader.id];
        let body = review_body(&reply, ballot);
        assert_eq!(ballot, &["fix:spell-apple", "fix:spell-banana"]);
        check_corrections(&local.model, &body.to_lowercase());
        return;
    }
    if recovery {
        recovery::test_budget(1);
    }
    launch(&mut w, &author, &local, &paths, &criteria);
    if recovery {
        w = recover_reviews(w);
    }
    let reviewed = wait(&mut w, false);
    if recovery {
        recovery::test_budget(0);
        let lead = &reviewed.jobs[5];
        let mut expected = lead.round.as_ref().unwrap().members.clone();
        expected.push(lead.id.clone());
        assert_eq!(recovery::test_sends(), expected);
    }
    check_reviews(&w, &author, &local, &reviewed, &paths, &criteria);
    assert!(w.frame().buttons.contains("review-check-commit"));
    if recovery {
        w.idle();
        assert_eq!(recovery::test_sends().len(), 5);
        assert_eq!(w.db().jobs.len(), 6);
        println!("Four reviews and one synthesis verified across five restarts");
        return;
    }
    git::run(&wt, &[&["add", "--"][..], &paths].concat()).unwrap();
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
            &author.title,
        ],
    )
    .unwrap();
    let head = git::head(&wt).unwrap();
    tick(&w.core, now()).unwrap();
    let db = wait(&mut w, true);
    assert_eq!(db.jobs.len(), 8);
    let before = reviewed.jobs[5].round.as_ref().unwrap();
    let after = db.jobs[5].round.as_ref().unwrap();
    assert_eq!(after.members, before.members);
    assert_eq!(after.paths(), before.paths());
    assert_eq!(after.ballots, before.ballots);
    assert_ne!(db.jobs[6].branch(), db.jobs[7].branch());
    if stress {
        stress::check_repairs(&w, &db, &head, reviewed.jobs[5].plan.as_ref().unwrap());
    } else {
        check_labels(&w, &db, &head, &wt);
    }
    git::verify(&p.root, &wt, &author.branch()).unwrap();
    assert_eq!(git::head(&wt).unwrap(), head);
    assert!(git::status(&wt, &head).unwrap().is_empty());
    assert_eq!(git::head(&p.root).unwrap(), p.head);
    assert_eq!(
        git::run(&p.root, &["status", "--porcelain"]).unwrap(),
        "MM list.txt\n?? private.txt"
    );
    assert_eq!(git::run(&p.root, &["show", ":list.txt"]).unwrap(), "staged");
    assert_eq!(fs::read(p.root.join("list.txt")).unwrap(), b"private\n");
    assert_eq!(fs::read(p.root.join("private.txt")).unwrap(), b"untouched");
    println!("Four reviews, one synthesis and two concurrent isolated repairs verified");
    w.idle();
}
fn check_labels(w: &Window, db: &Db, head: &str, wt: &std::path::Path) {
    let p = &db.projects[0];
    let author = &db.jobs[0];
    let lead = &db.jobs[5];
    assert_eq!(lead.state, "Dispatched");
    for (file, typo, word) in FILES {
        let fix = db.jobs[6..].iter().find(|j| j.fix_paths == [file]).unwrap();
        assert_eq!(fix.state, "Review", "{}", fix.detail);
        assert!(fix.base == head && fix.parent == lead.id && fix.route == author.route);
        assert_eq!(fix.decision.as_ref().unwrap().risk_level, "low");
        let dir = w.core.wt(&fix.id).unwrap();
        git::verify(&p.root, &dir, &fix.branch()).unwrap();
        assert_eq!(git::head(&dir).unwrap(), head);
        assert_eq!(
            git::run(&dir, &["status", "--porcelain", "--untracked-files=all"]).unwrap(),
            format!(" M {file}")
        );
        assert_eq!(
            fs::read(dir.join(file)).unwrap(),
            format!("{word}\n").as_bytes()
        );
        for (other, original, _) in FILES {
            if other != file {
                assert_eq!(
                    fs::read(dir.join(other)).unwrap(),
                    format!("{original}\n").as_bytes()
                );
            }
        }
        assert_eq!(
            fs::read(wt.join(file)).unwrap(),
            format!("{typo}\n").as_bytes()
        );
        assert!(!dir.join("private.txt").exists());
    }
}
