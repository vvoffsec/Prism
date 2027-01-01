use super::*;
use crate::{
    integration::Sharing,
    verification::{
        audit::{evaluate, Output},
        Kind,
    },
};

fn allow_sessions(f: &Fixture) -> Result<()> {
    f.core.change(|db| {
        for j in &mut db.jobs {
            j.sharing = Sharing::NeedsApproval;
            if f.workers.contains(&j.id) {
                j.session = Some(format!("offline-{}", j.id));
            }
        }
        Ok(())
    })
}

fn fail(
    f: &Fixture,
    d: &mut Desk,
    target: Target,
    id: &str,
    path: &str,
    excerpt: bool,
) -> Result<Frame> {
    let core = &f.core;
    let inv = discovery::scan(&f.repo, &f.base, &RUN)?;
    core.change(|db| {
        // No job, including the queued reply, can take a provider slot.
        db.projects[0].limit = 0;
        if !db.verification.contains_key(&d.project) {
            db.verification
                .entry(d.project.clone())
                .or_default()
                .apply(&inv, &[".:Node"], Default::default())?;
        }
        Ok(())
    })?;
    // The fixture just built the combined tree. Seed from that receipt and
    // let the real Inspect checks action revalidate every contributor.
    let (revision, repo) = if target == Target::Candidate {
        let db = core.db.lock().unwrap();
        let c = &db.candidates[id];
        let checkout = c.checkout.as_ref().unwrap();
        (
            crate::verification::state::Revision {
                kind: target,
                project: c.project.clone(),
                target: id.into(),
                base: c.base.clone(),
                head: checkout.commit.clone(),
                tree: checkout.tree.clone(),
                patch: checkout.snapshot.clone(),
                contributors: f.workers.iter().cloned().collect(),
            },
            checkout.path.clone(),
        )
    } else {
        let s = queue::Source::inspect(core, target, id, &RUN)?;
        (s.revision, s.repo)
    };
    let key = ".:Node";
    let runtime = run::runtime(&inv.checks[0], &repo, &revision.head, &RUN)?;
    core.change(|db| {
        let p = db.verification.get_mut(&d.project).unwrap();
        let proof = p.checks[key].proof(&runtime);
        let rec = p.records.entry(id.to_string()).or_default();
        rec.record(Run {
            revision,
            original: false,
            manual: false,
            at: now(),
            results: vec![ResultRow {
                proof,
                outcome: Outcome {
                    status: Status::Failed,
                    failed: 1,
                    code: Some(1),
                    diagnostic_code: Some("ERR_ASSERTION".into()),
                    location: Some((path.into(), 7)),
                    ..Default::default()
                },
            }],
        });
        if excerpt {
            rec.diagnostics
                .insert(key.into(), "Assertion failed".into());
        }
        Ok(())
    })?;
    Ok(perform(core, d, "verify-inspect"))
}

#[test]
fn worker_draft_is_editable_private_and_expires_on_route_or_failure_change() -> Result<()> {
    let (f, mut d) = worker()?;
    allow_sessions(&f)?;
    let core = &f.core;
    let id = &f.workers[0];
    let frame = fail(&f, &mut d, Target::Worker, id, "a.txt", false)?;
    assert!(frame.buttons.contains("verify-follow:0"));
    click(core, &mut d, "review-open");
    click(core, &mut d, "review-setup");
    let selection = perform(core, &mut d, "review-toggle:0");
    assert!(
        selection.data.contains("Mentioned in failure") && selection.data.contains("Add to review")
    );
    assert!(
        selection.data.contains("link\0review-toggle:0")
            && selection.data.contains("picked\0review-toggle:1")
    );
    let added = perform(core, &mut d, "review-toggle:0");
    assert!(added.data.contains("picked\0review-toggle:0"));
    click(core, &mut d, "review-back");
    click(core, &mut d, "review-close");
    let state = || serde_json::to_value(&*core.db.lock().unwrap()).unwrap();
    let before = state();
    let draft = perform(core, &mut d, "verify-follow:0");
    let text = &draft.inputs["verify-message"];
    assert!(!draft.data.contains(".:Node"));
    for value in ["Node tests", "ERR_ASSERTION", "a.txt:7", "b.txt"] {
        assert!(text.contains(value), "{text}");
    }
    assert!(draft.data.contains("expired") && !draft.buttons.contains("verify-excerpt"));
    assert!(!text.contains("threshold 100.01"));
    assert!(handle(
        &mut d,
        &draft,
        core,
        &event(
            &draft,
            "verify-preview-send",
            "verify-message",
            "Keep this local"
        )
    )
    .is_err());
    let edit = render(core, &d);
    handle(
        &mut d,
        &edit,
        core,
        &event(&edit, "panel:", "verify-message", "My unsent edit"),
    )?;
    perform(core, &mut d, "verify-inspect");
    let edit = perform(core, &mut d, "verify-follow:0");
    assert_eq!(edit.inputs["verify-message"], "My unsent edit");
    handle(
        &mut d,
        &edit,
        core,
        &event(
            &edit,
            "verify-preview-send",
            "verify-message",
            "Fix the threshold",
        ),
    )?;
    let preview = render(core, &d);
    assert!(preview.buttons.contains("verify-send") && preview.data.contains("Fix the threshold"));
    assert_eq!(before, state());
    let route = core.db.lock().unwrap().job(id)?.route.clone();
    core.db
        .lock()
        .unwrap()
        .jobs
        .iter_mut()
        .find(|j| &j.id == id)
        .unwrap()
        .route
        .model = "gpt-6-other".into();
    assert!(handle(
        &mut d,
        &preview,
        core,
        &event(&preview, "verify-send", "", "")
    )
    .is_err());
    {
        let mut db = core.db.lock().unwrap();
        let j = db.jobs.iter_mut().find(|j| &j.id == id).unwrap();
        j.route = route;
        j.sharing = Sharing::LocalOnly;
    }
    assert!(!render(core, &d).buttons.contains("verify-send"));
    {
        let mut db = core.db.lock().unwrap();
        db.jobs.iter_mut().find(|j| &j.id == id).unwrap().sharing = Sharing::NeedsApproval;
        db.verification
            .get_mut(&d.project)
            .unwrap()
            .records
            .get_mut(id)
            .unwrap()
            .serial += 1;
    }
    let stale = render(core, &d);
    assert!(!stale.buttons.contains("verify-send") && stale.data.contains("Fix the threshold"));
    assert!(handle(
        &mut d,
        &preview,
        core,
        &event(&preview, "verify-send", "", "")
    )
    .is_err());
    assert!(core.db.lock().unwrap().job(id)?.followup.is_none());
    Ok(())
}

#[test]
fn local_followup_requires_the_original_profile_and_current_qualification() -> Result<()> {
    let (f, mut d) = worker()?;
    let core = &f.core;
    let id = &f.workers[0];
    let engine = core.dir.join("llama-server.exe");
    let weights = core.dir.join("offline.gguf");
    fs::write(&engine, "engine").map_err(err)?;
    fs::write(&weights, "GGUF fixture").map_err(err)?;
    let mut route = Route {
        model: "prism-gguf".into(),
        local: true,
        engine: Some(engine),
        weights: Some(weights),
        approved_non_claude: true,
        ..Default::default()
    };
    let key = crate::profiles::inspect(&route)?;
    route.fingerprint = Some(key.clone());
    core.change(|db| {
        db.projects[0].routing.current.local_workers = LocalWorkers::Rules;
        db.record_test(key.clone(), None);
        let j = db.jobs.iter_mut().find(|j| &j.id == id).unwrap();
        j.route = route.clone();
        let decision = j.decision.as_mut().unwrap();
        decision.route = route.clone();
        decision.target_cli = route.cli().into();
        decision.source = "rule".into();
        db.profiles.push(crate::profiles::Profile {
            name: "Offline".into(),
            route,
        });
        Ok(())
    })?;
    fail(&f, &mut d, Target::Worker, id, "a.txt", false)?;
    click(core, &mut d, "verify-follow:0");
    let preview = perform(core, &mut d, "verify-preview-send");
    assert!(preview.buttons.contains("verify-send"));
    let send = event(&preview, "verify-send", "", "");
    core.db
        .lock()
        .unwrap()
        .record_test(key.clone(), Some("revoked".into()));
    assert!(!render(core, &d).buttons.contains("verify-send"));
    assert!(handle(&mut d, &preview, core, &send).is_err());
    {
        let mut db = core.db.lock().unwrap();
        db.record_test(key, None);
        db.profiles.clear();
    }
    assert!(!render(core, &d).buttons.contains("verify-send"));
    assert!(handle(&mut d, &preview, core, &send).is_err());
    assert!(core.db.lock().unwrap().job(id)?.followup.is_none());
    Ok(())
}

#[test]
fn shared_and_untouched_require_selection_and_one_send_invalidates_publication() -> Result<()> {
    let f = Fixture::with_files(
        &[&["a.txt", "b.txt"], &["d.txt"], &["a.txt", "c.txt"]],
        &[
            ("package.json", "{}"),
            (
                "contract.test.js",
                "require('node:test')('contract',()=>{})",
            ),
        ],
    )?;
    allow_sessions(&f)?;
    f.write(0, "a.txt", "left\noriginal a\n");
    f.write(2, "a.txt", "original a\nright\n");
    f.write(0, "b.txt", "mine\n");
    f.write(1, "d.txt", "recipient's change\n");
    f.write(2, "c.txt", "sibling content\n");
    let c = combine(&f, &f.capture(&f.preview()?)?)?;
    let core = &f.core;
    let mut d = integration_view::desk(&f);
    click(core, &mut d, "combine-open");
    integration_view::wait(core, &mut d);
    let untouched = fail(
        &f,
        &mut d,
        Target::Candidate,
        &c.id,
        "contract.test.js",
        false,
    )?;
    assert!(untouched.data.contains("outside the changed files"));
    let picker = perform(core, &mut d, "verify-follow:0");
    assert!(
        !picker.inputs.contains_key("verify-message")
            && !picker.buttons.contains("verify-preview-send")
    );
    assert!(picker.data.contains("b.txt") && picker.data.contains("c.txt"));
    let draft = perform(core, &mut d, "verify-worker:1");
    assert!(draft.inputs["verify-message"].contains("contract.test.js:7"));
    click(core, &mut d, "panel:");
    fail(&f, &mut d, Target::Candidate, &c.id, "a.txt", true)?;
    let before = core.db.lock().unwrap().revision;
    let picker = perform(core, &mut d, "verify-follow:0");
    assert!(
        picker.buttons.contains("verify-worker:0") && picker.buttons.contains("verify-worker:1")
    );
    assert!(!picker.inputs.contains_key("verify-message"));
    let edit = perform(core, &mut d, "verify-worker:0");
    let text = &edit.inputs["verify-message"];
    assert!(text.contains("a.txt:7") && text.contains("b.txt"));
    assert!(!text.contains("c.txt") && !text.contains("Assertion failed"));
    click(core, &mut d, "verify-discard");
    click(core, &mut d, "verify-follow:0");
    // The other two workers share a.txt. The selected worker touched only d.txt.
    let edit = perform(core, &mut d, "verify-worker:1");
    let text = &edit.inputs["verify-message"];
    assert!(text.contains("d.txt") && !text.contains("a.txt"), "{text}");
    let preview = perform(core, &mut d, "verify-preview-send");
    let dialog = preview.data.split("dialog\0modal").last().unwrap();
    assert!(
        !dialog.contains("a.txt")
            && !dialog.contains("c.txt")
            && !dialog.contains("Assertion failed")
    );
    click(core, &mut d, "verify-edit-send");
    click(core, &mut d, "verify-path:0");
    let preview = perform(core, &mut d, "verify-preview-send");
    assert!(preview
        .data
        .split("dialog\0modal")
        .last()
        .unwrap()
        .contains("a.txt:7"));
    click(core, &mut d, "verify-edit-send");
    click(core, &mut d, "verify-path:0");
    handle(
        &mut d,
        &edit,
        core,
        &event(
            &edit,
            "verify-path:2",
            "verify-message",
            &format!("{text} Check this"),
        ),
    )?;
    let preview = perform(core, &mut d, "verify-preview-send");
    let dialog = preview.data.split("dialog\0modal").last().unwrap();
    assert!(dialog.contains("c.txt") && !dialog.contains("Assertion failed"));
    click(core, &mut d, "verify-edit-send");
    click(core, &mut d, "verify-excerpt");
    let preview = perform(core, &mut d, "verify-preview-send");
    let dialog = preview.data.split("dialog\0modal").last().unwrap();
    assert!(dialog.contains("chat history") && dialog.contains("combination"));
    assert!(dialog.contains("Check this") && dialog.contains("Assertion failed"));
    assert_eq!(before, core.db.lock().unwrap().revision);
    let send = event(&preview, "verify-send", "", "");
    f.write(2, "c.txt", "external edit\n");
    handle(&mut d, &preview, core, &send)?;
    finish(core, &mut d);
    assert!(!d.message.is_empty());
    assert_eq!(before, core.db.lock().unwrap().revision);
    d.message.clear();
    f.write(2, "c.txt", "sibling content\n");
    handle(&mut d, &preview, core, &send)?;
    assert!(handle(&mut d, &preview, core, &send).is_err());
    finish(core, &mut d);
    assert!(d.message.is_empty(), "{}", d.message);
    assert!(handle(&mut d, &preview, core, &send).is_err());
    let db = core.db.lock().unwrap();
    assert_eq!(db.revision, before + 1);
    let j = db.job(&f.workers[1])?;
    assert_eq!(j.state, "Queued");
    let sent = j.followup.as_ref().unwrap();
    assert!(
        sent.contains("Check this") && sent.contains("c.txt") && sent.contains("Assertion failed")
    );
    assert!(
        !sent.contains("a.txt") && !sent.contains("sibling content") && !sent.contains("Severity:")
    );
    assert_eq!(j.route, j.decision.as_ref().unwrap().route);
    assert!(db.job(&f.workers[0])?.followup.is_none());
    assert!(db.job(&f.workers[2])?.followup.is_none());
    assert!(db.candidates[&c.id].validate_sources(&db).is_err());
    Ok(())
}

#[test]
fn combined_unique_match_and_explicit_review_selection() -> Result<()> {
    let f = Fixture::with_files(
        &[&["a.txt"], &["b.txt"]],
        &[
            ("package.json", "{}"),
            (
                "contract.test.js",
                "require('node:test')('contract',()=>{})",
            ),
        ],
    )?;
    f.write(0, "a.txt", "first\n");
    f.write(1, "b.txt", "second\n");
    for job in &mut f.core.db.lock().unwrap().jobs {
        if f.workers.contains(&job.id) {
            job.session = Some("offline".into());
        }
    }
    let c = combine(&f, &f.capture(&f.preview()?)?)?;
    let core = &f.core;
    let mut d = integration_view::desk(&f);
    click(core, &mut d, "combine-open");
    integration_view::wait(core, &mut d);
    click(core, &mut d, "combine-review");
    click(core, &mut d, "combine-path:0");
    click(core, &mut d, "combine-path:1");
    click(core, &mut d, "combine-review");
    fail(&f, &mut d, Target::Candidate, &c.id, "a.txt", false)?;
    let draft = perform(core, &mut d, "verify-follow:0");
    let text = &draft.inputs["verify-message"];
    assert!(text.contains("a.txt:7") && !text.contains("b.txt"));
    assert!(!draft.buttons.contains("verify-preview-send") && draft.data.contains("Sharing rules"));
    click(core, &mut d, "panel:");
    let select = perform(core, &mut d, "combine-review");
    assert!(select.data.contains("Mentioned in failure") && select.data.contains("Add to review"));
    assert!(
        select.data.contains("link\0combine-path:0")
            && select.data.contains("link\0combine-path:1")
    );
    let added = perform(core, &mut d, "combine-path:0");
    assert!(
        added.data.contains("picked\0combine-path:0")
            && added.data.contains("link\0combine-path:1")
    );
    Ok(())
}

#[test]
fn node_failure_does_not_claim_a_rust_diagnostic() {
    let (row, excerpt) = evaluate(
        Kind::Node,
        Output {
            stdout: b"code: 'ERR_ASSERTION'\n",
            stderr: b"error[E1234]: test panicked at private value\n",
            ..Default::default()
        },
        &Default::default(),
    );
    assert_eq!(row.diagnostic_code.as_deref(), Some("ERR_ASSERTION"));
    let text = excerpt.unwrap();
    assert!(!text.contains("Rust") && !text.contains("private"));
}
