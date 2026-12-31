use super::*;
#[test]
fn defaults_are_off_and_models_switch_by_provider() {
    let db = Db::default();
    let mut policy = Settings::default();
    assert!(!policy.auto_fixes && !policy.enabled);
    policy.toggle(&db, "gpt-6-sol").unwrap();
    assert_eq!(policy.models.len(), 3);
    assert!(!policy.models.contains(&"gpt-6-luna".to_string()));
    policy.toggle(&db, "gpt-6-sol").unwrap();
    assert_eq!(policy.models.len(), 2);
}
fn setup() -> (Db, Job, diff::Snapshot) {
    let author = Job {
        id: id(),
        project: "fruit".into(),
        state: "Review".into(),
        title: "Sort the orchard".into(),
        base: "base".into(),
        route: Route {
            model: "gpt-6-luna".into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let p = Project {
        id: "fruit".into(),
        limit: 4,
        reviews: Settings {
            enabled: true,
            auto_fixes: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let db = Db {
        projects: vec![p],
        jobs: vec![author.clone()],
        claude_enabled: true,
        ..Default::default()
    };
    let snap = diff::Snapshot {
        id: "patch".into(),
        content: "bytes".into(),
        files: [
            "a.txt", "b.txt", "c.txt", "d.txt", "e.txt", "f.txt", "g.txt", "h.txt", "i.txt",
            "j.txt",
        ]
        .map(|name| diff::File {
            path: name.into(),
            patch: format!("+{name}\n"),
            ..Default::default()
        })
        .into(),
    };
    (db, author, snap)
}
fn round(db: &Db, j: &Job, s: &diff::Snapshot) -> Result<Batch> {
    preview(
        db,
        j,
        s,
        &(0..s.files.len()).collect(),
        "Check labels.",
        &db.projects[0].reviews.models,
    )
}
fn task(path: &str) -> Item {
    Item {
        title: format!("Fix {path}"),
        prompt: format!(
            "Severity: low\nFile: {path}\n\nRemedies: fix:label\nFix the label and test it."
        ),
        after: vec![],
    }
}
#[test]
fn stale_selection_or_cancelled_permissions_cannot_start_partial_rounds() {
    let (mut db, j, mut snap) = setup();
    let batch = round(&db, &j, &snap).unwrap();
    snap.id = "different".into();
    assert!(batch.enqueue(&mut db, &snap).is_err());
    snap.id = "patch".into();
    db.claude_enabled = false;
    assert!(batch.enqueue(&mut db, &snap).is_err());
    db.claude_enabled = true;
    db.projects[0].reviews.generation += 1;
    assert!(batch.enqueue(&mut db, &snap).is_err());
    assert_eq!(db.jobs.len(), 1);
    let current = round(&db, &j, &snap).unwrap();
    current.enqueue(&mut db, &snap).unwrap();
    assert!(current.enqueue(&mut db, &snap).is_err());
    assert_eq!(db.jobs.len(), 5);
}
#[test]
fn same_provider_never_counts_as_independent_and_failed_reviews_never_queue_synthesis() {
    let (mut db, j, snap) = setup();
    let b = round(&db, &j, &snap).unwrap();
    let id = b.enqueue(&mut db, &snap).unwrap();
    for (i, reader) in b.readers.iter().enumerate() {
        assert_eq!(reader.review.as_ref().unwrap().independent(), i != 0);
        let state = if i == 0 { "Answered" } else { "Failed" };
        let r = db
            .update(&reader.id, state, "")
            .unwrap()
            .review
            .as_mut()
            .unwrap();
        r.decided = Some(now());
        r.disposition = "Approved".into();
        if i == 0 {
            answered(&mut db, reader, "No decisions.").unwrap()
        }
    }
    let e = crate::completion::Evidence {
        snapshot: snap.id,
        head: "commit".into(),
        files: vec!["a.txt".into()],
        committed: true,
        ..Default::default()
    };
    assert!(e.gate(&db, &db.projects[0], &j).is_err());
    assert_eq!(db.job(&id).unwrap().state, "Collecting");
}
#[test]
fn reader_and_planner_inherit_parent_restrictions() {
    let (mut db, mut j, s) = setup();
    j.parent = id();
    db.jobs[0] = j.clone();
    db.jobs.push(Job {
        id: j.parent.clone(),
        planner: true,
        project: j.project.clone(),
        prompt: "Build an LLM app".into(),
        route: Route {
            model: crate::quota::CLAUDE.into(),
            ..Default::default()
        },
        ..Default::default()
    });
    assert!(round(&db, &j, &s).is_err());
    db.projects[0].reviews.models.remove(1);
    let batch = round(&db, &j, &s).unwrap();
    assert_eq!(batch.lead.route.cli(), "codex");
    assert!(batch.lead.round.as_ref().unwrap().ai);
    db.jobs[1].prompt = "Fix the label".into();
    db.jobs[1].round = batch.lead.round;
    assert!(round(&db, &j, &s).unwrap().lead.round.unwrap().ai);
    db.jobs[1].prompt = "local only".into();
    assert!(round(&db, &j, &s).is_err());
}
#[test]
fn cancellation_and_policy_changes_after_preflight_block_dispatch() {
    let (mut db, j, s) = setup();
    let batch = round(&db, &j, &s).unwrap();
    let lead = batch.enqueue(&mut db, &s).unwrap();
    let reader = &batch.readers[0];
    db.update(&reader.id, "Checking", "").unwrap();
    validate_reader(&db, reader).unwrap();
    db.update(&reader.id, "Running", "").unwrap();
    validate_dispatch(&db, reader).unwrap();
    db.projects[0].reviews.enabled = false;
    assert!(validate_dispatch(&db, reader).is_err());
    db.projects[0].reviews.enabled = true;
    db.update(&lead, "Stopped", "").unwrap();
    assert!(validate_dispatch(&db, reader).is_err());
    for job in &batch.readers {
        db.update(&job.id, "Answered", "").unwrap();
    }
    db.update(&lead, "Running", "").unwrap();
    validate_dispatch(&db, &batch.lead).unwrap();
    db.projects[0].reviews.generation += 1;
    assert!(validate_dispatch(&db, &batch.lead).is_err());
    db.projects[0].reviews.generation -= 1;
    db.update(&lead, "Stopped", "").unwrap();
    assert!(validate_dispatch(&db, &batch.lead).is_err());
}
#[test]
fn expired_usage_does_not_block_a_queued_reader_before_capacity_refresh() {
    let (mut db, j, s) = setup();
    let batch = round(&db, &j, &s).unwrap();
    batch.enqueue(&mut db, &s).unwrap();
    let reader = &batch.readers[0];
    db.capacity = Some(Capacity {
        models: vec![reader.route.model.clone()],
        windows: vec![(100, None, Some(now() - 1))],
        checked: now() - 60,
    });
    assert!(round(&db, &j, &s).is_err());
    crate::review::validate_job(&db, reader).unwrap();
    db.update(&reader.id, "Running", "").unwrap();
    assert!(validate_dispatch(&db, reader).is_err());
    let cap = db.capacity.as_mut().unwrap();
    cap.windows = vec![(0, None, Some(now() + 600))];
    cap.checked = now();
    validate_dispatch(&db, reader).unwrap();
    assert!(round(&db, &j, &s).is_ok());
}
#[test]
fn routing_exclusions_and_capacity_survive_batch_preview() {
    let (mut db, mut j, s) = setup();
    db.projects[0].reviews.models.push("gpt-6-sol".into());
    assert!(round(&db, &j, &s).is_err());
    db.projects[0].reviews.models.pop();
    db.capacity = Some(Capacity {
        models: vec!["gpt-6-luna".into()],
        windows: vec![(100, None, None)],
        checked: now(),
    });
    assert!(round(&db, &j, &s).is_err());
    db.capacity = None;
    j.prompt = "local only".into();
    assert!(round(&db, &j, &s).is_err());
    j.prompt.clear();
    db.projects[0].routing.current.ai_project = true;
    assert!(round(&db, &j, &s).is_err());
    db.projects[0].reviews.models.remove(1);
    let b = round(&db, &j, &s).unwrap();
    assert_eq!(b.lead.route.cli(), "codex");
    assert!(b.readers.iter().all(|r| r.route.cli() != "claude"));
}
#[test]
fn only_qualified_selected_local_profiles_can_join_hosted_work() {
    let (mut d, j, s) = setup();
    let tmp = tempfile::tempdir().unwrap();
    let file = |name: &str| {
        let p = tmp.path().join(name);
        std::fs::write(&p, b"fixture").unwrap();
        Some(p)
    };
    let route = Route {
        local: true,
        model: "prism-gguf".into(),
        fingerprint: Some("engine:weights".into()),
        engine: file("llama-server.exe"),
        weights: file("test.gguf"),
        ..Default::default()
    };
    d.profiles.push(crate::profiles::Profile {
        name: "Orchard".into(),
        route,
    });
    d.projects[0].reviews.models.push("engine:weights".into());
    assert!(round(&d, &j, &s).is_err());
    d.record_test("engine:weights".into(), None);
    let b = round(&d, &j, &s).unwrap();
    assert_eq!(b.readers.len(), 4);
    let local = b.readers.last().unwrap();
    assert!(local.route.local && !local.review.as_ref().unwrap().independent());
    d.projects[0].routing.current.local_workers = LocalWorkers::Off;
    assert!(round(&d, &j, &s).is_err());
}
fn dispatch(tasks: Vec<Item>, enabled: bool) -> (Db, String) {
    dispatch_with(tasks, enabled, |_| {})
}
fn dispatch_with(tasks: Vec<Item>, enabled: bool, edit: impl FnOnce(&mut Round)) -> (Db, String) {
    let (mut d, j, s) = setup();
    d.projects[0].reviews.auto_fixes = enabled;
    let b = round(&d, &j, &s).unwrap();
    let id = b.enqueue(&mut d, &s).unwrap();
    let lead = d.update(&id, "Proposed", "").unwrap();
    let round = lead.round.as_mut().unwrap();
    for member in round.members.clone() {
        round
            .ballots
            .insert(member, vec!["fix:label".into(); round.paths.len()]);
    }
    edit(round);
    lead.plan = Some(Plan {
        reply: "Grouped results".into(),
        tasks,
    });
    auto_queue(&mut d, &id).unwrap();
    (d, id)
}
fn pair(first: &str, second: &str) -> Item {
    Item {
        title: format!("Align {first} and {second}"),
        prompt: format!(
            "Severity: low\nFile: {first}\nFile: {second}\n\nRemedies: fix:label fix:label\nAlign the labels and test both files."
        ),
        after: vec![],
    }
}
pub(crate) fn integration_repairs(automatic: bool) -> (Db, String, Vec<String>) {
    use crate::integration::Sharing;
    let (mut db, mut original, snap) = setup();
    db.revision = 8;
    db.projects[0].reviews.auto_fixes = automatic;
    let base = "a".repeat(40);
    original.evidence = Some(crate::completion::Evidence {
        snapshot: snap.id.clone(),
        committed: true,
        head: base.clone(),
        files: vec!["a.txt".into(), "b.txt".into()],
        ..Default::default()
    });
    original.sharing = Sharing::LocalOnly;
    db.jobs[0] = original.clone();
    let batch = round(&db, &original, &snap).unwrap();
    let id = batch.enqueue(&mut db, &snap).unwrap();
    for reader in batch.readers {
        db.update(&reader.id, "Answered", "").unwrap();
    }
    let lead = db.update(&id, "Proposed", "").unwrap();
    lead.base = base;
    let round = lead.round.as_mut().unwrap();
    round.checked_event = Some(original.event);
    for member in &round.members {
        round
            .ballots
            .insert(member.clone(), vec!["fix:label".into(); round.paths.len()]);
    }
    round.ballots.get_mut(&round.members[0]).unwrap()[2] = "fix:other".into();
    let mut tasks = vec![task("a.txt"), task("b.txt"), task("c.txt")];
    tasks[2].prompt = tasks[2].prompt.replace("fix:label", "hold");
    lead.plan = Some(Plan {
        tasks: tasks.clone(),
        ..Default::default()
    });
    if automatic {
        auto_queue(&mut db, &id).unwrap();
    } else {
        tasks[0] = tasks[2].clone();
        tasks[0].prompt = tasks[0].prompt.replace("hold", "fix:other");
        tasks.push(task("unreviewed.txt"));
        let mut dependent = task("d.txt");
        dependent.after = vec![0];
        tasks.push(dependent);
        let mut malformed = task("a.txt");
        malformed.prompt =
            "File: outside.txt\nFile: a.txt\n\nRemedies: fix:label\nEdit both.".into();
        tasks.push(malformed);
        let selections = db
            .preview("fruit", Some(&id), &tasks, &vec![None; tasks.len()], None)
            .unwrap()
            .into_iter()
            .map(|expected| Selection {
                choice: None,
                expected,
            })
            .collect();
        db.approve_routes(&id, tasks, selections, true).unwrap();
    }
    let workers = db
        .jobs
        .iter_mut()
        .filter(|j| j.parent == id)
        .map(|j| {
            j.state = "Review".into();
            j.id.clone()
        })
        .collect();
    (db, id, workers)
}

#[test]
fn integration_scope_and_sharing_automatic_pair_with_an_unrelated_hold() {
    use crate::integration::{eligible, Sharing};
    let (db, lead, workers) = integration_repairs(true);
    assert_eq!(db.job(&lead).unwrap().state, "Proposed");
    let scopes = eligible(&db, &lead, &workers).unwrap();
    assert_eq!(scopes.len(), 2);
    assert_eq!(scopes[0].paths, ["a.txt"]);
    assert_eq!(scopes[0].remedies, ["fix:label"]);
    assert_eq!(scopes[0].revision, 8);
    assert_eq!(scopes[1].paths, ["b.txt"]);
    assert_eq!(
        eligible(&db, &lead, &[workers[1].clone(), workers[0].clone()]).unwrap(),
        scopes
    );
    assert_eq!(db.job(&workers[0]).unwrap().sharing, Sharing::LocalOnly);
    assert!(eligible(&db, &lead, &workers[..1]).is_err());
    assert!(eligible(&db, &lead, &[workers[0].clone(), workers[0].clone()]).is_err());
    let reject = |edit: fn(&mut Job)| {
        let mut changed = db.clone();
        edit(changed.update(&workers[0], "Review", "").unwrap());
        assert!(eligible(&changed, &lead, &workers).is_err());
    };
    reject(|j| j.base = "b".repeat(40));
    reject(|j| j.repair = None);
    reject(|j| j.archived = true);
    reject(|j| j.removed = true);
    reject(|j| j.project = "another".into());
    reject(|j| j.state = "Running".into());
    reject(|j| j.followup = Some("finish".into()));
    reject(|j| j.after.push("dependency".into()));
    reject(|j| j.fix_paths.clear());
    reject(|j| j.repair.as_mut().unwrap().round = "older".into());
    reject(|j| j.repair.as_mut().unwrap().paths[0] = "b.txt".into());
    reject(|j| j.decision.as_mut().unwrap().revision += 1);
    let stale = |edit: fn(&mut Db)| {
        let mut changed = db.clone();
        edit(&mut changed);
        assert!(eligible(&changed, &lead, &workers).is_err());
    };
    stale(|db| db.projects[0].routing.revision += 1);
    stale(|db| db.projects[0].reviews.generation += 1);
    stale(|db| db.projects[0].direct = true);
    stale(|db| db.jobs[0].evidence.as_mut().unwrap().head = "c".repeat(40));
    stale(|db| db.jobs[0].archived = true);
    stale(|db| db.jobs[0].state = "Queued".into());
    stale(|db| db.jobs[1].removed = true);
    stale(|db| db.jobs[1].state = "Running".into());
    stale(|db| db.jobs[1].review = None);
    stale(|db| {
        db.jobs
            .iter_mut()
            .find_map(|j| j.round.as_mut())
            .unwrap()
            .checked_event = None
    });
    stale(|db| {
        let mut newer = db.jobs.iter().find(|j| j.round.is_some()).unwrap().clone();
        newer.id = id();
        db.jobs.push(newer);
    });
    stale(|db| {
        db.jobs[0].evidence = None;
        db.jobs[0].event += 1;
    });
    stale(|db| {
        db.jobs
            .iter_mut()
            .find_map(|j| j.round.as_mut())
            .unwrap()
            .ballots
            .clear()
    });
}

#[test]
fn integration_scope_and_sharing_four_repairs_can_use_the_panel_commit_check() {
    use crate::integration::eligible;
    let (mut db, lead, mut workers) = integration_repairs(true);
    db.jobs[0].evidence.as_mut().unwrap().committed = false;
    let tasks = ["d.txt", "e.txt", "f.txt"].map(task);
    let selections = db
        .preview("fruit", Some(&lead), &tasks, &[None, None, None], None)
        .unwrap()
        .into_iter()
        .map(|expected| Selection {
            choice: None,
            expected,
        })
        .collect();
    db.approve_routes(&lead, tasks.into(), selections, true)
        .unwrap();
    for job in db.jobs.iter_mut().filter(|j| j.state == "Queued") {
        job.state = "Review".into();
        workers.push(job.id.clone());
    }
    assert_eq!(workers.len(), 5);
    assert_eq!(eligible(&db, &lead, &workers[..4]).unwrap().len(), 4);
    assert!(eligible(&db, &lead, &workers).is_err());
}

#[test]
fn integration_scope_and_sharing_manual_approval_binds_edits_and_acceptance() {
    use crate::integration::eligible;
    let (db, lead, workers) = integration_repairs(false);
    let mut db: Db = serde_json::from_slice(&serde_json::to_vec(&db).unwrap()).unwrap();
    let manual = db.job(&workers[0]).unwrap();
    assert!(manual.fix_paths.is_empty());
    let scopes = eligible(&db, &lead, &workers[..2]).unwrap();
    assert_eq!(scopes[0].paths, ["c.txt"]);
    assert_eq!(scopes[0].remedies, ["fix:other"]);
    assert!(scopes[0].manual);
    assert!(db.job(&workers[5]).unwrap().repair.is_none());
    let mut changed = db.clone();
    changed
        .update(&workers[0], "Review", "")
        .unwrap()
        .prompt
        .push_str(" Use a different remedy.");
    assert!(eligible(&changed, &lead, &workers[..2]).is_err());
    let round = changed
        .update(&lead, "Dispatched", "")
        .unwrap()
        .round
        .as_mut()
        .unwrap();
    round.ballots.get_mut(&round.members[1]).unwrap()[2] = "keep".into();
    changed
        .update(&workers[0], "Review", "")
        .unwrap()
        .prompt
        .clone_from(&manual.prompt);
    assert!(eligible(&changed, &lead, &workers[..2]).is_err());
    for worker in &workers[2..] {
        assert!(eligible(&db, &lead, &[workers[0].clone(), worker.clone()]).is_err());
    }
    assert_eq!(
        db.job(&workers[4]).unwrap().repair.as_ref().unwrap().after,
        [workers[0].clone()]
    );
    let accepted = db.update(&workers[0], "Accepted", "").unwrap();
    accepted.accepted_revision = Some("e".repeat(40));
    accepted.evidence = Some(crate::completion::Evidence {
        head: "e".repeat(40),
        snapshot: "patch2".into(),
        committed: true,
        files: vec!["c.txt".into()],
        ..Default::default()
    });
    assert!(eligible(&db, &lead, &workers[..2]).is_ok());
    db.update(&workers[0], "Accepted", "")
        .unwrap()
        .accepted_revision = Some("f".repeat(40));
    assert!(eligible(&db, &lead, &workers[..2]).is_err());
}
#[test]
fn integration_scope_and_sharing_manual_approval_inherits_later_original_reply() {
    use crate::integration::Sharing;
    let items = vec![task("a.txt"), task("b.txt")];
    let (mut db, lead) = dispatch(items.clone(), false);
    let original = db.jobs[0].id.clone();
    db.jobs[0].session = Some("author".into());
    db.jobs[0].sharing = Sharing::NeedsApproval;
    let plan = db.update(&lead, "Proposed", "").unwrap();
    plan.sharing = Sharing::NeedsApproval;
    plan.base = "a".repeat(40);
    plan.round.as_mut().unwrap().checked_event = Some(0);
    let selections = db
        .preview("fruit", Some(&lead), &items, &[None, None], None)
        .unwrap()
        .into_iter()
        .map(|expected| Selection {
            choice: None,
            expected,
        })
        .collect();
    db.revision += 1;
    db.reply(&original, "Do not publish".into()).unwrap();
    db.update(&original, "Running", "").unwrap().followup = None;
    db.update(&original, "Review", "").unwrap().evidence = Some(crate::completion::Evidence {
        head: "a".repeat(40),
        committed: true,
        files: vec!["a.txt".into(), "b.txt".into()],
        snapshot: "patch".into(),
        ..Default::default()
    });
    let first = db.jobs.len();
    db.approve_routes(&lead, items, selections, false).unwrap();
    assert_eq!(db.jobs.len(), first + 2);
    assert!(db.jobs[first..]
        .iter()
        .all(|j| j.sharing == Sharing::LocalOnly));
    assert_eq!(db.job(&lead).unwrap().sharing, Sharing::LocalOnly);
}
fn assert_held(db: &Db, id: &str, expected: &[Item]) {
    let lead = db.job(id).unwrap();
    assert_eq!(lead.state, "Proposed");
    assert!(!lead.approved);
    assert_eq!(
        serde_json::json!(lead.plan.as_ref().unwrap().tasks),
        serde_json::json!(expected)
    );
}

#[test]
fn conflicting_positions_survive_save_and_require_confirmed_approval() {
    for vote in ["keep", "hold", "fix:alternative"] {
        let disputed = pair("a.txt", "b.txt");
        let (db, id) = dispatch_with(vec![disputed.clone(), task("c.txt")], true, |r| {
            r.ballots.get_mut(&r.members[0]).unwrap()[1] = vote.into();
        });
        let mut db: Db = serde_json::from_slice(&serde_json::to_vec(&db).unwrap()).unwrap();
        assert_held(&db, &id, std::slice::from_ref(&disputed));
        let queued = db
            .jobs
            .iter()
            .filter(|j| j.parent == id)
            .collect::<Vec<_>>();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].fix_paths, ["c.txt"]);
        let approve = |db: &mut Db, confirm| {
            let items = vec![disputed.clone()];
            let expected = db
                .preview("fruit", Some(&id), &items, &[None], None)?
                .remove(0);
            db.approve_routes(
                &id,
                items,
                vec![Selection {
                    choice: None,
                    expected,
                }],
                confirm,
            )
        };
        assert!(approve(&mut db, false)
            .unwrap_err()
            .contains("disagreements"));
        assert_held(&db, &id, std::slice::from_ref(&disputed));
        approve(&mut db, true).unwrap();
        assert_eq!(db.jobs.iter().filter(|j| j.parent == id).count(), 2);
        assert!(approve(&mut db, true).is_err());
    }
}

#[test]
fn missing_or_invalid_evidence_and_unanimous_keep_never_authorize_a_fix() {
    for case in 0..4 {
        let (db, id) = dispatch_with(vec![task("a.txt")], true, |r| match case {
            0 => r.ballots.clear(),
            1 => r.record(&r.members[0].clone(), "I agree with reviewer two."),
            2 => r
                .ballots
                .values_mut()
                .for_each(|votes| votes[0] = "keep".into()),
            _ => r
                .ballots
                .values_mut()
                .for_each(|votes| votes[0] = "hold".into()),
        });
        assert!(db.jobs.iter().all(|job| job.parent != id));
        assert_held(&db, &id, &[task("a.txt")]);
    }
}

#[test]
fn no_automatic_repairs_for_invented_or_incomplete_remedies() {
    let mut duplicate = task("a.txt");
    duplicate.prompt.push_str("\nRemedies: hold");
    let (db, id) = dispatch(vec![duplicate.clone()], true);
    assert_held(&db, &id, &[duplicate]);
    for keys in [
        "",
        "fix:label",
        "fix:wrong fix:label",
        "fix:label fix:label fix:label",
    ] {
        let mut item = pair("a.txt", "b.txt");
        item.prompt = item.prompt.replace(
            "Remedies: fix:label fix:label\n",
            &if keys.is_empty() {
                String::new()
            } else {
                format!("Remedies: {keys}\n")
            },
        );
        let (db, id) = dispatch(vec![item.clone()], true);
        assert!(db.jobs.iter().all(|job| job.parent != id));
        assert_held(&db, &id, &[item]);
    }
    let (db, id) = dispatch_with(vec![task("a.txt")], true, |r| {
        r.ballots.get_mut(&r.members[1]).unwrap()[2] = "hold".into();
    });
    assert!(db.jobs.iter().all(|job| job.parent != id));
    assert_held(&db, &id, &[task("a.txt")]);
}

#[test]
fn queued_fix_rechecks_original_agreement_before_launch() {
    let (mut db, id) = dispatch(vec![task("a.txt")], true);
    let fix = db.jobs.last().unwrap().clone();
    let round = db
        .update(&id, "Dispatched", "")
        .unwrap()
        .round
        .as_mut()
        .unwrap();
    for votes in round.ballots.values_mut() {
        votes[0] = "fix:other".into();
    }
    let core = Core {
        db: std::sync::Mutex::new(db),
        dir: Default::default(),
        app: Default::default(),
        active: Default::default(),
        queue: Default::default(),
        git: Default::default(),
        checking: Default::default(),
    };
    assert!(verify_fix(&core, &fix)
        .unwrap_err()
        .contains("did not agree"));
}
#[test]
fn overlapping_repairs_stay_held_in_every_chain_order() {
    let chain = [
        pair("a.txt", "b.txt"),
        pair("b.txt", "c.txt"),
        pair("c.txt", "d.txt"),
    ];
    let mut high = pair("e.txt", "f.txt");
    high.prompt = high.prompt.replace("low", "high");
    let rename = |label: &str| {
        Item {
        title: format!("Use {label}"),
        prompt: format!(
            "Severity: medium\nFile: h.txt\n\nRemedies: fix:label\nChange the label to {label} and test it."
        ),
        after: vec![],
    }
    };
    for [a, b, c] in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let held = vec![
            chain[a].clone(),
            rename("Pear"),
            pair("g.txt", "f.txt"),
            chain[b].clone(),
            high.clone(),
            rename("Plum"),
            chain[c].clone(),
        ];
        let mut tasks = held.clone();
        tasks.insert(3, pair("i.txt", "j.txt"));
        let (db, id) = dispatch(tasks, true);
        let fixes: Vec<_> = db.jobs.iter().filter(|j| j.parent == id).collect();
        assert_eq!(fixes.len(), 1, "chain order {a}, {b}, {c}");
        assert_eq!(fixes[0].state, "Queued");
        assert_eq!(fixes[0].fix_paths, ["i.txt", "j.txt"]);
        assert_held(&db, &id, &held);
    }
}
#[test]
fn independent_repairs_stop_at_four_and_a_late_dependency_holds_the_whole_plan() {
    let paths = [
        ("i.txt", "j.txt"),
        ("a.txt", "b.txt"),
        ("c.txt", "d.txt"),
        ("e.txt", "f.txt"),
        ("g.txt", "h.txt"),
    ];
    let mut tasks = paths.map(|(a, b)| pair(a, b)).to_vec();
    let (db, id) = dispatch(tasks.clone(), true);
    let fixes: Vec<_> = db.jobs.iter().filter(|j| j.parent == id).collect();
    assert_eq!(fixes.len(), 4);
    for (fix, (a, b)) in fixes.iter().zip(paths) {
        assert_eq!(fix.state, "Queued");
        assert_eq!(fix.fix_paths, [a, b]);
    }
    assert_held(&db, &id, &tasks[4..]);

    tasks[4].after.push(0);
    let (db, id) = dispatch(tasks.clone(), true);
    assert!(db.jobs.iter().all(|j| j.parent != id));
    assert_held(&db, &id, &tasks);
}
#[test]
fn revoking_auto_fixes_during_startup_blocks_the_first_prompt() {
    let (mut db, lead) = dispatch(vec![task("a.txt")], true);
    let mut fix = db.jobs.iter().find(|j| j.parent == lead).unwrap().clone();
    // Codex records its new session before sending the first turn.
    db.update(&fix.id, "Running", "").unwrap().session = Some("started".into());
    db.projects[0].reviews.auto_fixes = false;
    let core = Core {
        db: std::sync::Mutex::new(db),
        dir: Default::default(),
        app: Default::default(),
        active: Default::default(),
        queue: Default::default(),
        git: Default::default(),
        checking: Default::default(),
    };
    let stop = Default::default();
    let reason = core.before_send(&fix, &stop).unwrap_err();
    assert!(reason.contains("settings changed"), "{reason}");
    fix.session = Some("started".into());
    fix.followup = Some("Continue".into());
    core.before_send(&fix, &stop).unwrap();
}
#[test]
fn hold_overlapping_unreviewed_high_risk_and_sensitive_fixes() {
    let mut high = task("c.txt");
    high.prompt = high.prompt.replace("low", "high");
    let mut sensitive = task("d.txt");
    sensitive.prompt.push_str(" Check authentication.");
    let (d, id) = dispatch(
        vec![
            task("a.txt"),
            task("a.txt"),
            task("b.txt"),
            task("other.txt"),
            high,
            sensitive,
        ],
        true,
    );
    let fixes = d.jobs.iter().filter(|j| j.parent == id).collect::<Vec<_>>();
    assert_eq!(fixes.len(), 1);
    assert_eq!(fixes[0].title, "Fix b.txt");
    assert_eq!(fixes[0].fix_paths, ["b.txt"]);
    let mut check = crate::completion::Evidence {
        files: vec!["b.txt".into()],
        committed: true,
        snapshot: "new".into(),
        ..Default::default()
    };
    assert!(check.gate(&d, &d.projects[0], fixes[0]).is_ok());
    check.files.push("outside.txt".into());
    assert!(check.gate(&d, &d.projects[0], fixes[0]).is_err());
    let lead = d.job(&id).unwrap();
    assert_eq!(lead.state, "Proposed");
    assert_eq!(lead.plan.as_ref().unwrap().tasks.len(), 5);
}
#[test]
fn no_unattended_dispatch_for_missing_opt_in_or_incomplete_scopes() {
    let mut malformed = task("a.txt");
    malformed.prompt = "Do some work".into();
    let mut dependent = task("c.txt");
    dependent.after = vec![0];
    for (items, auto) in [
        (vec![task("a.txt")], false),
        (vec![malformed, task("b.txt")], true),
        (vec![task("b.txt"), dependent], true),
    ] {
        let (d, id) = dispatch(items, auto);
        assert_eq!(d.job(&id).unwrap().state, "Proposed");
        assert!(d.jobs.iter().all(|j| j.parent != id));
    }
}
