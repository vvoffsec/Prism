use super::*;
use crate::state::{Capacity, Project};
fn fixture() -> Db {
    let mut d = Db {
        version: 1,
        ..Default::default()
    };
    for id in ["a", "b"] {
        d.projects.push(Project {
            id: id.into(),
            limit: 2,
            ..Default::default()
        });
    }
    d.jobs.push(Job {
        id: "plan".into(),
        project: "a".into(),
        base: "abc".into(),
        planner: true,
        plan: Some(Plan::default()),
        state: "Proposed".into(),
        route: Route {
            model: "gpt-6-luna".into(),
            ..Default::default()
        },
        ..Default::default()
    });
    d.capacity = Some(Capacity {
        models: vec!["gpt-6-luna".into(), "gpt-6.3-astra".into()],
        windows: vec![(50, None, None)],
        checked: crate::state::now(),
    });
    d
}
fn task(text: &str) -> Item {
    Item {
        title: "Sample".into(),
        prompt: text.into(),
        after: vec![],
    }
}
fn pick(d: &Db, text: &str, choice: Option<&str>) -> Selection {
    let choices = [choice.map(str::to_owned)];
    let mut result = d
        .preview("a", Some("plan"), &[task(text)], &choices, None)
        .unwrap();
    Selection {
        choice: choices[0].clone(),
        expected: result.remove(0),
    }
}
#[test]
fn preview_is_read_only_and_never_launches_a_substitute() {
    let d = fixture();
    let saved = serde_json::to_vec(&d).unwrap();
    for (prompt, mode, cli) in [
        ("Review architecture", "claude-cvp", "claude"),
        ("Run a browser test", "antigravity", "agy"),
        ("Prepare threat modeling notes", "codex-daybreak", "codex"),
        ("Prove CORRECTNESS", "codex-astra", "codex"),
    ] {
        let r = pick(&d, prompt, None).expected;
        assert_eq!(r.mode, mode);
        assert_eq!(r.target_cli, cli);
        assert_eq!(r.source, "rule");
        assert!(r.confidence.is_none());
        assert_eq!(
            r.blocked.is_some(),
            mode != "codex-astra" || cfg!(feature = "live-fixtures")
        );
    }
    assert_eq!(pick(&d, "architectures", None).expected.source, "default");
    assert_eq!(serde_json::to_vec(&d).unwrap(), saved);
}
#[test]
fn order_enable_and_revision_are_per_project_and_survive_reload() {
    let mut d = fixture();
    let text = "Browser test for multi-file refactor";
    let old = pick(&d, text, None);
    let mut rules = Rules::default();
    rules.rows.swap(2, 3);
    d.save_rules("a", 0, rules.clone()).unwrap();
    assert_eq!(pick(&d, text, None).expected.mode, "claude-cvp");
    assert!(d.save_rules("a", 0, Rules::default()).is_err());
    rules.rows[2].enabled = false;
    d.save_rules("a", 1, rules).unwrap();
    assert!(d
        .approve_routes("plan", vec![task(text)], vec![old], false)
        .is_err());
    let dir = tempfile::tempdir().unwrap();
    d.save(dir.path()).unwrap();
    let restored = Db::open(dir.path()).unwrap();
    assert_eq!(restored.project("b").unwrap().routing.revision, 0);
    assert!(restored.project("a").unwrap().routing.previous.is_some());
    assert_eq!(pick(&restored, text, None).expected.mode, "antigravity");
    assert_eq!(restored.jobs.len(), 1);
}
#[test]
fn reject_invalid_rules_tampering_and_stale_unblocked_choice() {
    let mut d = fixture();
    let mut rules = Rules::default();
    rules.rows[0].mode = "shell".into();
    assert!(d.save_rules("a", 0, rules).is_err());
    assert_eq!(d.projects[0].routing.revision, 0);
    let mut selected = pick(&d, "docs", None);
    selected.expected.target_cli = "agy".into();
    assert!(d
        .approve_routes("plan", vec![task("docs")], vec![selected], false)
        .is_err());
    let selected = pick(&d, "docs", None);
    d.save_rules(
        "a",
        0,
        Rules {
            rows: vec![],
            ..Default::default()
        },
    )
    .unwrap();
    assert!(d
        .approve_routes("plan", vec![task("docs")], vec![selected], false)
        .is_err());
    assert_eq!(d.jobs.len(), 1);
}
#[test]
fn exhausted_and_mixed_routes_fail_atomically_even_on_manual_override() {
    let mut d = fixture();
    let one = pick(&d, "docs", Some("coordinator"));
    let two = pick(&d, "docs", Some("antigravity"));
    assert!(d
        .approve_routes("plan", vec![task("docs"); 2], vec![one, two], false)
        .is_err());
    let selected = pick(&d, "docs", Some("codex-luna"));
    d.capacity.as_mut().unwrap().windows.push((100, None, None));
    assert!(pick(&d, "docs", Some("codex-luna"))
        .expected
        .blocked
        .is_some());
    assert!(d
        .approve_routes("plan", vec![task("docs")], vec![selected], false)
        .is_err());
    assert_eq!(d.jobs.len(), 1);
    assert!(!d.jobs[0].approved);
}
#[test]
fn manual_override_requires_confirmed_risk_and_never_reroutes() {
    let mut d = fixture();
    let text = "Document permissions for browser automation";
    let risk = pick(&d, text, Some("codex-luna"));
    assert!(risk.expected.needs_security_audit);
    assert!(d
        .approve_routes("plan", vec![task(text)], vec![risk], false)
        .is_err());
    let selected = pick(&d, text, Some("codex-luna"));
    d.approve_routes("plan", vec![task(text)], vec![selected], true)
        .unwrap();
    let before = serde_json::to_vec(&d.jobs).unwrap();
    d.save_rules(
        "a",
        0,
        Rules {
            rows: vec![],
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(serde_json::to_vec(&d.jobs).unwrap(), before);
    assert_eq!(d.jobs[1].decision.as_ref().unwrap().source, "manual");
}
#[test]
fn local_path_change_and_ai_scope_are_checked_before_enqueue() {
    let mut d = fixture();
    let dir = tempfile::tempdir().unwrap();
    let engine = dir.path().join("llama-server.exe");
    let model = dir.path().join("test.gguf");
    for f in [&engine, &model] {
        std::fs::write(f, []).unwrap()
    }
    d.engine = Some(engine);
    d.weights = Some(model.clone());
    let mut route = d.selected();
    route.fingerprint = Some("test".into());
    d.profiles.push(crate::profiles::Profile {
        name: "test".into(),
        route,
    });
    d.select_profile("test".into()).unwrap();
    let mut rules = Rules::default();
    rules.rows[0] = Rule {
        mode: LOCAL.id.into(),
        phrases: "docs".into(),
        enabled: true,
    };
    d.save_rules("a", 0, rules.clone()).unwrap();
    assert!(pick(&d, "docs", None).expected.blocked.is_some());
    rules.local_workers = LocalWorkers::Rules;
    d.save_rules("a", 1, rules).unwrap();
    assert!(pick(&d, "docs", None)
        .expected
        .blocked
        .unwrap()
        .contains("capability test"));
    assert!(pick(&d, "docs", Some(LOCAL.id)).expected.blocked.is_none());
    d.record_test("test".into(), None);
    let selected = pick(&d, "docs", None);
    assert!(selected.expected.blocked.is_none());
    d.weights = Some(dir.path().join("other.gguf"));
    assert!(d
        .approve_routes("plan", vec![task("docs")], vec![selected], false)
        .is_err());
    d.weights = Some(model);
    let restricted = d
        .preview(
            "a",
            Some("plan"),
            &[task("Build LLM tools"), task("docs")],
            &[Some("claude-cvp".into()), Some(LOCAL.id.into())],
            None,
        )
        .unwrap();
    assert!(restricted
        .iter()
        .all(|r| r.blocked.as_deref().unwrap().contains("AI development")));
    d.capacity = None;
    let one = pick(&d, "docs", None);
    let two = pick(&d, "format", None);
    d.approve_routes(
        "plan",
        vec![task("docs"), task("format")],
        vec![one, two],
        false,
    )
    .unwrap();
    assert!(d.jobs[1].route.local);
    assert!(!d.jobs[2].route.local);
    assert_ne!(d.jobs[1].branch(), d.jobs[2].branch());
}
#[test]
fn disabled_local_workers_cannot_be_selected_manually() {
    let mut d = fixture();
    d.save_rules(
        "a",
        0,
        Rules {
            local_workers: LocalWorkers::Off,
            ..Default::default()
        },
    )
    .unwrap();
    let s = pick(&d, "format", Some(LOCAL.id));
    assert!(s
        .expected
        .blocked
        .as_deref()
        .unwrap()
        .contains("off for this project"));
    assert!(d
        .approve_routes("plan", vec![task("format")], vec![s], false)
        .is_err());
}

#[test]
fn paused_work_preserves_dependencies_and_route_until_released() {
    let mut d = fixture();
    let selections = vec![pick(&d, "docs", None), pick(&d, "format", None)];
    let mut dependent = task("format");
    dependent.after.push(0);
    d.approve_routes("plan", vec![task("docs"), dependent], selections, false)
        .unwrap();
    let id = d.jobs[1].id.clone();
    let original = d.jobs[1].decision.clone();
    d.queue_hold(&id, true).unwrap();
    assert!(d.next().is_none());
    assert!(d.queue_hold(&id, true).is_err());
    d.queue_hold(&id, false).unwrap();
    assert_eq!(d.next(), Some(id.clone()));
    assert_eq!(d.jobs[1].decision, original);
    d.jobs[1].state = "Running".into();
    assert!(d.queue_hold(&id, true).is_err());
    assert!(d.next().is_none());
    d.jobs[1].state = "Accepted".into();
    assert_eq!(d.next(), Some(d.jobs[2].id.clone()));
}
#[test]
fn kev_is_advisory_and_bound_to_content_revision_and_project() {
    let mut db = fixture();
    let text = "Correct spelling";
    let k = crate::kev::key("a", Some("plan"), &task(text), &Rules::default(), 0, false);
    db.suggestions.insert(
        k,
        crate::kev::Suggestion {
            mode: "codex-luna".into(),
            confidence: 0.95,
            audit: true,
            risk: "high".into(),
        },
    );
    let chosen = pick(&db, text, None);
    assert_eq!(chosen.expected.source, "kev");
    assert_eq!(chosen.expected.confidence, Some(0.95));
    assert_eq!(chosen.expected.risk_level, "high");
    assert_eq!(pick(&db, "Changed", None).expected.source, "default");
    assert_eq!(
        pick(&db, text, Some("coordinator")).expected.source,
        "manual"
    );
    let mut rules = Rules::default();
    rules.rows.clear();
    db.save_rules("a", 0, rules).unwrap();
    assert_eq!(pick(&db, text, None).expected.source, "default");
    assert!(db
        .approve_routes("plan", vec![task(text)], vec![chosen], true)
        .is_err());
}
#[test]
fn ai_exclusion_local_requests_and_provider_windows_are_independent() {
    let mut db = fixture();
    db.claude_enabled = true;
    for (cli, model) in [
        ("claude", crate::quota::CLAUDE),
        ("agy", crate::quota::GEMINI),
    ] {
        let mut c = db.capacity.clone().unwrap();
        c.models = vec![model.into()];
        db.allowances.insert(cli.into(), c);
    }
    db.capacity.as_mut().unwrap().windows[0].0 = 100;
    assert_eq!(
        pick(&db, "Write docs", Some("claude-opus"))
            .expected
            .blocked
            .is_none(),
        !cfg!(feature = "live-fixtures")
    );
    for mode in ["claude-cvp", "claude-opus"] {
        assert!(
            pick(&db, "Update the model evaluation pipeline", Some(mode))
                .expected
                .blocked
                .unwrap()
                .contains("AI development")
        );
    }
    assert!(
        pick(&db, "Use my local model for this", Some("antigravity"))
            .expected
            .blocked
            .is_some()
    );
    assert!(rule_request("From now on use local workers for tests"));
    for request in [
        "Change Model rules",
        "Edit the model rules",
        "Update routing rules",
    ] {
        assert!(rule_request(request));
        assert!(pick(&db, request, None)
            .expected
            .blocked
            .unwrap()
            .contains("Model rules"));
    }
    db.jobs[0].route.model = crate::quota::CLAUDE.into();
    assert!(pick(&db, "Fine-tune a language model", None)
        .expected
        .blocked
        .is_some());
}
