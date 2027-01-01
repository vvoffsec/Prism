#[cfg(not(feature = "live-fixtures"))]
mod integration_view {
    use super::*;
    use crate::integration::{capture::integration_capture::Fixture, Phase};

    pub(super) fn desk(f: &Fixture) -> Desk {
        let mut d = Desk::default();
        d.open(&f.core.db.lock().unwrap().projects[0].id, &f.lead);
        d
    }

    pub(super) fn finish(core: &Host, d: &mut Desk) {
        let deadline = Instant::now() + Duration::from_secs(300);
        while d.combining.is_some() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(25));
            d.receive_integration(core);
        }
    }

    pub(super) fn wait(core: &Host, d: &mut Desk) -> Frame {
        finish(core, d);
        assert!(d.message.is_empty(), "{}", d.message);
        render(core, d)
    }

    #[test]
    fn closure_combine_explains_approved_automatic_baseline() -> Result<()> {
        for enabled in [false, true] {
            let f = Fixture::pair()?;
            let mut d = desk(&f);
            let core = &f.core;
            if enabled {
                core.change(|db| {
                    db.verification.entry(d.project.clone()).or_default();
                    Ok(())
                })?;
            }
            click(core, &mut d, "combine-open");
            click(core, &mut d, "combine-preview");
            wait(core, &mut d);
            click(core, &mut d, "combine-local");
            let consent = render(core, &d);
            assert_eq!(consent.data.contains("No tests"), !enabled);
            assert_eq!(consent.data.contains("automatically"), enabled);
        }
        Ok(())
    }
    #[test]
    fn changed_original_hides_the_chooser() -> Result<()> {
        let (_dir, core, mut d) = fixture();
        let (mut db, lead, workers) = crate::review::panel::tests::integration_repairs(true);
        d.open(&db.projects[0].id, &lead);
        let author = db.job(&lead)?.parent.clone();
        db.revision += 1;
        db.update(&author, "Review", "")?.evidence = None;
        assert!(crate::integration::eligible(&db, &lead, &workers).is_err());
        assert!(!d.view(&core, &db)?.buttons.contains("combine-open"));
        Ok(())
    }

    #[test]
    fn rapid_navigation_bounds_abandoned_previews_and_discards_the_result() -> Result<()> {
        let f = Fixture::pair()?;
        let core = &f.core;
        let mut d = desk(&f);
        click(core, &mut d, "combine-open");
        click(core, &mut d, "combine-preview");
        // Defer the normal host result pump across repeated Escape and reopen.
        for _ in 0..8 {
            click(core, &mut d, "combine-close");
            assert!(
                d.combining.is_some(),
                "lost the busy slot while the read could still be running"
            );
            click(core, &mut d, "combine-open");
            assert!(!render(core, &d).buttons.contains("combine-preview"));
        }
        let frame = wait(core, &mut d);
        assert!(frame.buttons.contains("combine-preview"));
        assert!(!frame.buttons.contains("combine-local"));
        Ok(())
    }

    fn sample_combination(contract: &str) -> Result<(Fixture, crate::integration::Candidate)> {
        let f = Fixture::with_files(
            &[&["a.txt"], &["b.txt"]],
            &[("contract.test.cjs", contract)],
        )?;
        f.write(0, "a.txt", "first\n");
        f.write(1, "b.txt", "second\n");
        f.core.change(|db| {
            db.projects[0].suite = crate::completion::Suite::Node;
            let round = db.job(&f.lead)?.round.clone().unwrap();
            for j in &mut db.jobs {
                j.sharing = crate::integration::Sharing::NeedsApproval;
                if let Some(mut s) = j.repair.take() {
                    j.route.model = if j.id == f.workers[0] {
                        "gpt-6-luna"
                    } else {
                        crate::quota::GEMINI
                    }
                    .into();
                    j.decision.as_mut().unwrap().route = j.route.clone();
                    s.approval = s.stamp(&round, j)?;
                    j.repair = Some(s);
                }
            }
            Ok(())
        })?;
        let c =
            crate::integration::merge::integration_merge::combine(&f, &f.capture(&f.preview()?)?)?;
        Ok((f, c))
    }

    #[test]
    fn mixed_publishers_show_independent_and_advisory_paths() -> Result<()> {
        let (f, _) = sample_combination("")?;
        let core = &f.core;
        let mut d = desk(&f);
        click(core, &mut d, "combine-open");
        wait(core, &mut d);
        click(core, &mut d, "combine-review");
        let frame = render(core, &d);
        handle(
            &mut d,
            &frame,
            core,
            &event(&frame, "combine-reader:0", "combine-criteria", "Check both"),
        )?;
        let packet = render(core, &d);
        assert!(packet
            .data
            .contains("1 of 2 files eligible for independent review"));
        assert!(packet.data.contains("Advisory · a.txt"));
        assert!(packet.data.contains("Independent · b.txt"));
        assert!(core
            .db
            .lock()
            .unwrap()
            .jobs
            .iter()
            .all(|j| j.candidate.is_none()));
        Ok(())
    }

    #[test]
    fn untracked_suite_output_preserves_inspection_evidence_and_stale_history() -> Result<()> {
        let (f,c)=sample_combination("require('node:test')('write',()=>require('node:fs').writeFileSync('new.txt','keep'))\n")?;
        let core = &f.core;
        let mut d = desk(&f);
        click(core, &mut d, "combine-open");
        wait(core, &mut d);
        click(core, &mut d, "combine-tests");
        wait(core, &mut d);
        click(core, &mut d, "combine-yes");
        click(core, &mut d, "combine-close");
        wait(core, &mut d);
        let path = &c.checkout.as_ref().unwrap().path;
        assert_eq!(
            fs::read_to_string(path.join("new.txt")).map_err(err)?,
            "keep"
        );
        click(core, &mut d, "combine-open");
        let deadline = Instant::now() + Duration::from_secs(300);
        while d.combining.is_some() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(25));
            d.receive_integration(core);
        }
        d.message.clear();
        let blocked = render(core, &d);
        assert!(blocked.data.contains(path.to_str().unwrap()));
        assert!(blocked.data.contains("node --test --test-reporter=tap"));
        assert!(blocked.data.contains("Checkout verification failed"));
        assert!(blocked.data.contains("Unverified"));
        for key in [
            "combine-tests",
            "combine-review",
            "combine-remove",
            "combine-push",
        ] {
            assert!(!blocked.buttons.contains(key));
        }
        click(core, &mut d, "combine-close");
        core.change(|db| {
            db.update(&c.original, "Review", "")?.evidence = None;
            Ok(())
        })?;
        click(core, &mut d, "combine-open");
        let historical = render(core, &d);
        assert!(historical.data.contains(path.to_str().unwrap()));
        assert!(!historical.buttons.contains("combine-new"));
        assert!(d.combining.is_none());
        Ok(())
    }

    #[test]
    fn choose_once_only_in_the_current_round_and_restore_the_review() -> Result<()> {
        let (_dir, core, mut d) = fixture();
        let (mut db, lead, _) = crate::review::panel::tests::integration_repairs(true);
        db.version = 1;
        d.open(&db.projects[0].id, &lead);
        db.projects[0].direct = true;
        assert!(!d.view(&core, &db)?.buttons.contains("combine-open"));
        db.projects[0].direct = false;
        let mut newer = db.job(&lead)?.clone();
        newer.id = id();
        db.jobs.push(newer);
        assert!(!d.view(&core, &db)?.buttons.contains("combine-open"));
        db.jobs.pop();
        *core.db.lock().unwrap() = db;
        let draft = format!("reply-{}", d.thread);
        d.fields.insert(draft.clone(), "unfinished".into());
        d.expanded.insert("reviewers".into());
        let before = render(&core, &d);
        let choose_fixes_count = before.data.matches("Choose fixes").count();
        assert_eq!(choose_fixes_count, 1);
        click(&core, &mut d, "combine-open");
        let blocked = render(&core, &d);
        assert!(blocked.data.contains("Worklist") && blocked.data.contains("hold"));
        assert!(!blocked.buttons.contains("combine-push"));
        assert!(!blocked.buttons.contains("combine-local"));
        click(&core, &mut d, "back");
        assert_eq!(render(&core, &d).data, before.data);
        assert_eq!(d.fields[&draft], "unfinished");
        Ok(())
    }

    #[test]
    fn preview_staged_and_new_files_then_decline_or_combine_without_a_suite() -> Result<()> {
        let f = Fixture::new(&[&["a.txt"], &["new.txt"]])?;
        let core = &f.core;
        let mut d = desk(&f);
        let jobs = core.db.lock().unwrap().jobs.len();
        f.write(0, "a.txt", "index version\n");
        git::run(&f.wt(0), &["add", "a.txt"])?;
        f.write(0, "a.txt", "working version\n");
        f.write(1, "new.txt", "addition\n");
        click(core, &mut d, "combine-open");
        click(core, &mut d, "combine-preview");
        let preview = wait(core, &mut d);
        assert!(!preview.buttons.contains("combine-local"));
        assert!(preview.data.contains("working file wins"));
        click(core, &mut d, "combine-file:0:0");
        let patch = render(core, &d);
        assert!(patch.data.contains("index version") && patch.data.contains("working version"));
        click(core, &mut d, "combine-include:1:0");
        click(core, &mut d, "combine-local");
        let stale = render(core, &d);
        core.change(|_| Ok(()))?;
        assert!(handle(&mut d, &stale, core, &event(&stale, "combine-yes", "", "")).is_err());
        assert!(d.combining.is_none());
        click(core, &mut d, "combine-local");
        click(core, &mut d, "combine-cancel");
        assert!(!render(core, &d).buttons.contains("combine-yes"));
        assert!(core
            .db
            .lock()
            .unwrap()
            .candidates
            .values()
            .all(|c| c.checkout.is_none()));
        click(core, &mut d, "combine-local");
        click(core, &mut d, "combine-yes");
        let blocked = wait(core, &mut d);
        assert!(blocked.data.contains("No project suite"));
        assert!(!blocked.buttons.contains("combine-tests"));
        assert!(!blocked.buttons.contains("combine-push"));
        click(core, &mut d, "combine-close");
        assert!(d.integration.is_none());
        assert_eq!(core.db.lock().unwrap().jobs.len(), jobs);
        assert!(core.active.lock().unwrap().is_empty());
        Ok(())
    }

    #[test]
    fn conflict_and_stopped_work_never_offer_a_checkout_that_does_not_exist() -> Result<()> {
        let f = Fixture::new(&[&["a.txt"], &["a.txt"]])?;
        f.write(0, "a.txt", "one\n");
        f.write(1, "a.txt", "two\n");
        let core = &f.core;
        let mut d = desk(&f);
        click(core, &mut d, "combine-open");
        click(core, &mut d, "combine-preview");
        wait(core, &mut d);
        click(core, &mut d, "combine-local");
        click(core, &mut d, "combine-yes");
        let blocked = wait(core, &mut d);
        assert!(blocked.data.contains("Conflict"));
        assert!(!blocked.buttons.contains("combine-remove"));
        assert!(!blocked.buttons.contains("combine-tests"));
        assert!(core
            .db
            .lock()
            .unwrap()
            .candidates
            .values()
            .all(|c| c.phase == Phase::Conflict && c.checkout.is_none()));
        Ok(())
    }

    #[test]
    fn verified_partial_result_and_advisory_preview_spend_nothing() -> Result<()> {
        let (f, c, snap) = crate::review::integration::integration_reader::ready()?;
        let core = &f.core;
        let jobs = core.db.lock().unwrap().jobs.len();
        let mut d = desk(&f);
        click(core, &mut d, "combine-open");
        let checked = wait(core, &mut d);
        assert!(checked.data.contains("Confirmed") && checked.data.contains("Excluded"));
        assert!(checked.data.contains("Partial") && checked.data.contains("passed"));
        click(core, &mut d, "combine-tests");
        let permission = wait(core, &mut d);
        assert!(
            permission.data.contains("Windows") && permission.data.contains("--test-reporter=tap")
        );
        assert!(permission
            .data
            .contains(c.checkout.as_ref().unwrap().path.to_str().unwrap()));
        click(core, &mut d, "combine-cancel");
        click(core, &mut d, "combine-review");
        let frame = render(core, &d);
        handle(
            &mut d,
            &frame,
            core,
            &event(&frame, "combine-reader:0", "combine-criteria", "Check both"),
        )?;
        let packet = wait(core, &mut d);
        assert!(packet.data.contains("Advisory") && packet.data.contains("Check both"));
        click(core, &mut d, "combine-cancel");
        assert_eq!(core.db.lock().unwrap().jobs.len(), jobs);
        assert!(core.active.lock().unwrap().is_empty());
        // Install a synthetic completed answer. No enqueue, scheduler or provider.
        let mut answer = crate::review::integration::preview(
            &core.db.lock().unwrap(),
            &c,
            &snap,
            &[0, 1].into(),
            "Check both",
            &crate::review::integration::integration_reader::gemini(),
        )?;
        answer.state = "Answered".into();
        answer.approved = true;
        answer.prompt.clear();
        answer.attempt.as_mut().unwrap().sent = true;
        answer.session = Some(id());
        let key = answer.id.clone();
        core.change(|db| {
            db.jobs.push(answer);
            Ok(())
        })?;
        click(core, &mut d, "combine-review");
        assert_eq!(
            render(core, &d)
                .data
                .matches(&format!("thread:{key}"))
                .count(),
            1
        );
        click(core, &mut d, &format!("thread:{key}"));
        let frame = render(core, &d);
        handle(
            &mut d,
            &frame,
            core,
            &event(
                &frame,
                "review-verdict:Approved",
                &format!("findings-{key}"),
                "Checked both files",
            ),
        )?;
        wait(core, &mut d);
        assert_eq!(
            core.db
                .lock()
                .unwrap()
                .job(&key)?
                .review
                .as_ref()
                .unwrap()
                .disposition,
            "Approved"
        );
        click(core, &mut d, "back");
        click(core, &mut d, "combine-open");
        let independent = wait(core, &mut d);
        assert!(independent
            .data
            .contains("2 of 2 files independently approved"));
        core.change(|db| {
            let c = db.candidates.get_mut(&c.id).unwrap();
            c.phase = Phase::Stopped;
            c.detail = "Stopped tests".into();
            c.revision = db.revision;
            Ok(())
        })?;
        let blocked = render(core, &d);
        assert!(blocked.data.contains("Stopped tests"));
        assert!(!blocked.buttons.contains("combine-tests"));
        assert!(!blocked.buttons.contains("combine-push"));
        Ok(())
    }
}

#[cfg(not(feature = "live-fixtures"))]
mod integration_publication_view {
    use super::{
        integration_view::{desk, finish, wait},
        *,
    };
    use crate::integration::{
        github::integration_destination::setup,
        publish::integration_publication::{page, Offline},
        Sharing,
    };
    use serde_json::json;

    #[test]
    fn pending_reader_keeps_receipt_and_blocks_remote_check() -> Result<()> {
        use crate::integration::{operations, publish, Phase};
        let (_dir, core, mut d) = fixture();
        let (mut db, lead, workers) = crate::review::panel::tests::integration_repairs(true);
        db.version = 1;
        d.open(&db.projects[0].id, &lead);
        *core.db.lock().unwrap() = db;
        let key = operations::select(&core, &lead, &workers)?;
        let mut db = core.db.lock().unwrap().clone();
        let c = db.candidates.get_mut(&key).unwrap();
        c.phase = Phase::Interrupted;
        c.publication = Some(
            serde_json::from_value(json!({
                "target":{"remote":"origin","branch":format!("prism/{}",c.original)},
                "destination":{"account":"vvoffsec","account_id":"user","host":"github.com",
                    "repository":"vvoffsec/Prism","repository_id":"repo","fetch":"","push":""},
                "base_oid":c.base,"head":"new","head_oid":"a".repeat(40),
                "step":"Push","outcome":"Unknown","shared":true,"created":false
            }))
            .unwrap(),
        );
        let before = c.revision;
        let original = c.original.clone();
        let reader = Job {
            id: id(),
            parent: lead,
            project: c.project.clone(),
            state: "Recovering".into(),
            candidate: Some(
                serde_json::from_value(json!({
                    "id":key,"criteria":"Check","digest":"","authors":{},"publishers":{},
                    "source":"","revision":before
                }))
                .unwrap(),
            ),
            attempt: Some(serde_json::from_value(json!({"consent":"","sent":true})).unwrap()),
            ..Job::default()
        };
        *core.db.lock().unwrap() = db.clone();
        click(&core, &mut d, "combine-open");
        let old = render(&core, &d);
        assert!(old.buttons.contains("combine-check"));
        db.jobs.push(reader);
        for state in [
            "Recovering",
            "Running",
            "Held",
            "Waiting",
            "Queued",
            "Stopped",
        ] {
            db.jobs.last_mut().unwrap().state = state.into();
            let blocked = d.view(&core, &db)?;
            assert!(blocked.data.contains("Branch shared"));
            assert!(!blocked.buttons.contains("combine-check"), "{state}");
        }
        db.update(&original, "Review", "")?.evidence = None;
        *core.db.lock().unwrap() = db;
        assert!(!render(&core, &d).buttons.contains("combine-check"));
        assert!(handle(&mut d, &old, &core, &event(&old, "combine-check", "", "")).is_err());
        assert!(publish::reconcile(&core, &key).is_err());
        assert_eq!(core.db.lock().unwrap().candidates[&key].revision, before);
        core.db.lock().unwrap().jobs.last_mut().unwrap().state = "Answered".into();
        assert!(render(&core, &d).buttons.contains("combine-check"));
        Ok(())
    }

    #[test]
    fn closure_profile_push_and_draft_each_show_verified_evidence() -> Result<()> {
        use crate::verification::{
            discovery, run,
            state::{Outcome, ResultRow, Run, Status, Target},
            targets,
        };
        let (f, c, target, _) = setup()?;
        let core = &f.core;
        let stop = AtomicBool::new(false);
        let fake = Arc::new(Offline::new(
            &f.repo,
            core.dir.join("bare.git"),
            &target.branch,
            &c.base,
        )?);
        let inv = discovery::scan(&f.repo, &c.base, &stop)?;
        core.change(|db| {
            db.candidates.get_mut(&c.id).unwrap().check = None;
            db.verification.entry(c.project.clone()).or_default().apply(
                &inv,
                &[".:Node"],
                Default::default(),
            )
        })?;
        // The legacy fixture script needs PRISM_SCRATCH. Seed a passing
        // private result with the real current runtime and exact candidate.
        let v = targets::inspect(core, Target::Candidate, &c.id, &stop)?;
        let runtime = run::runtime(
            &v.checks[".:Node"].check,
            &v.source.repo,
            &v.source.revision.head,
            &stop,
        )?;
        core.change(|db| {
            let profile = db.verification.get_mut(&c.project).unwrap();
            let proof = profile.checks[".:Node"].proof(&runtime);
            profile
                .records
                .entry(c.id.clone())
                .or_default()
                .record(Run {
                    revision: v.source.revision,
                    original: false,
                    manual: false,
                    at: now(),
                    results: vec![ResultRow {
                        proof,
                        outcome: Outcome {
                            status: Status::Passed,
                            passed: 1,
                            ..Default::default()
                        },
                    }],
                });
            Ok(())
        })?;
        let mut d = desk(&f);
        click(core, &mut d, "combine-open");
        d.integration.as_mut().unwrap().transport = Some(fake.clone());
        wait(core, &mut d);
        for (action, other) in [
            ("combine-push", "combine-draft"),
            ("combine-draft", "combine-push"),
        ] {
            if action == "combine-draft" {
                click(core, &mut d, "combine-inspect");
                d.integration.as_mut().unwrap().transport = Some(fake.clone());
                wait(core, &mut d);
            }
            assert!(d.integration.as_ref().unwrap().transport.is_some());
            let local = super::verification_ui::perform(core, &mut d, "verify-inspect");
            assert!(
                local.buttons.contains("combine-publication"),
                "{}",
                local.data
            );
            click(core, &mut d, "combine-publication");
            let preview = wait(core, &mut d);
            assert!(
                preview.buttons.contains(action) && !preview.buttons.contains(other),
                "{}",
                preview.data
            );
            assert!(
                preview.data.contains("node --test contract.test.cjs")
                    && preview.data.contains("1 passed")
            );
            assert!(fake.creates.lock().unwrap().is_empty());
            click(core, &mut d, action);
            wait(core, &mut d);
        }
        assert_eq!(*fake.pushes.lock().unwrap(), 1);
        assert_eq!(fake.creates.lock().unwrap().len(), 1);
        Ok(())
    }

    #[test]
    fn gated_preview_separate_consent_and_recovery() -> Result<()> {
        let (f, c, target, _) = setup()?;
        let core = &f.core;
        let fake = Arc::new(Offline::new(
            &f.repo,
            core.dir.join("bare.git"),
            &target.branch,
            &c.base,
        )?);
        let writes = || *fake.pushes.lock().unwrap() + fake.creates.lock().unwrap().len();
        let mut d = desk(&f);
        let open = |d: &mut Desk| {
            click(core, d, "combine-open");
            d.integration.as_mut().unwrap().transport = Some(fake.clone());
            wait(core, d)
        };
        let local = open(&mut d);
        assert!(local
            .data
            .contains(&format!("Only eligible target · {}", target.branch)));
        assert!(
            local.buttons.contains("combine-publication"),
            "{}",
            local.data
        );
        let mut db = core.db.lock().unwrap().clone();
        db.candidates.get_mut(&c.id).unwrap().check = None;
        assert!(!d.view(core, &db)?.buttons.contains("combine-publication"));
        let candidate = db.candidates.get_mut(&c.id).unwrap();
        candidate.check = c.check.clone();
        candidate.sharing = Sharing::LocalOnly;
        assert!(!d.view(core, &db)?.buttons.contains("combine-publication"));

        click(core, &mut d, "combine-publication");
        click(core, &mut d, "combine-stop-publication");
        let stopped = wait(core, &mut d);
        assert!(!stopped.buttons.contains("combine-push"));
        fake.response.lock().unwrap()["data"]["viewer"]["login"] = json!("wrong");
        click(core, &mut d, "combine-publication");
        finish(core, &mut d);
        assert!(std::mem::take(&mut d.message).contains("account"));
        assert!(!render(core, &d).buttons.contains("combine-push"));
        fake.response.lock().unwrap()["data"]["viewer"]["login"] = json!("vvoffsec");
        click(core, &mut d, "combine-publication");
        let preview = wait(core, &mut d);
        let author = c.author.as_ref().unwrap();
        let checkout = c.checkout.as_ref().unwrap();
        for detail in [
            "vvoffsec/Prism",
            &target.branch,
            &c.base,
            &checkout.branch,
            &checkout.commit,
            &author.email,
            &author.message,
            "c.txt",
            "CI",
        ] {
            assert!(preview.data.contains(detail), "{detail}");
        }
        assert!(!preview.buttons.contains("combine-draft"));
        let mut refresh = core.db.lock().unwrap().clone();
        refresh.revision += 1;
        let expired = d.view(core, &refresh)?;
        // Blood preserves unsubmitted edits only while the input keys stay mounted.
        assert_eq!(expired.inputs, preview.inputs);
        assert!(!expired.buttons.contains("combine-push"));
        assert!(expired.buttons.contains("combine-cancel"));
        click(core, &mut d, "combine-file:0");
        let file = render(core, &d);
        assert!(file.data.contains("module.exports"), "{}", file.data);
        let edited = "Fix the two checks";
        let request = event(&file, "combine-push", "combine-title", edited);
        assert!(handle(&mut d, &file, core, &request)
            .unwrap_err()
            .contains("changed"));
        assert!(!render(core, &d).buttons.contains("combine-push"));
        let form = render(core, &d);
        handle(
            &mut d,
            &form,
            core,
            &event(&form, "combine-publication", "combine-body", ""),
        )?;
        finish(core, &mut d);
        assert!(std::mem::take(&mut d.message).contains("plain title"));
        let fix = render(core, &d);
        assert_eq!(fix.inputs["combine-body"], "");
        assert!(!fix.buttons.contains("combine-push"));
        handle(
            &mut d,
            &fix,
            core,
            &event(
                &fix,
                "combine-publication",
                "combine-body",
                "First line\nSecond line",
            ),
        )?;
        let current = wait(core, &mut d);
        assert_eq!(current.inputs["combine-title"], edited);
        assert_eq!(current.inputs["combine-body"], "First line\nSecond line");
        let writes_after_preview = writes();
        assert_eq!(writes_after_preview, 0);
        let backup = core.dir.join("state.previous.json");
        *fake.fail_save.lock().unwrap() = Some(backup.clone());
        click(core, &mut d, "combine-push");
        finish(core, &mut d);
        assert!(!std::mem::take(&mut d.message).is_empty());
        let after_push = render(core, &d);
        let writes_after_push = writes();
        assert_eq!(writes_after_push, 1);
        assert!(!after_push.buttons.contains("combine-push"));
        assert!(after_push.data.contains("Check remote branch"));
        click(core, &mut d, "combine-close");
        std::fs::remove_dir(backup).map_err(err)?;
        *core.db.lock().unwrap() = Db::open(&core.dir)?;
        let restored = open(&mut d);
        assert!(!restored.buttons.contains("combine-publication"));
        let moved = "d".repeat(40);
        let set_base = |oid: &str| {
            fake.response.lock().unwrap()["data"]["repository"]["base"]["target"]["oid"] =
                json!(oid)
        };
        set_base(&moved);
        click(core, &mut d, "combine-check");
        let changed = wait(core, &mut d);
        for value in ["Branch shared", &moved, &c.base] {
            assert!(changed.data.contains(value), "{value}");
        }
        assert!(!changed.buttons.contains("combine-publication"));
        set_base(&c.base);
        click(core, &mut d, "combine-check");
        let shared = wait(core, &mut d);
        assert!(
            shared.buttons.contains("combine-publication"),
            "{}",
            shared.data
        );
        assert!(!shared.buttons.contains("combine-draft"));
        click(core, &mut d, "combine-publication");
        let draft = wait(core, &mut d);
        assert!(draft.buttons.contains("combine-draft"));
        assert!(!draft.buttons.contains("combine-push"));
        // Incomplete PR history pauses the attempt before creation. Only
        // a complete negative read and a new preview allow another try.
        *fake.pages.lock().unwrap() = vec![page(json!([]), 1, true)];
        click(core, &mut d, "combine-draft");
        finish(core, &mut d);
        assert!(!std::mem::take(&mut d.message).is_empty());
        assert_eq!(writes(), 1);
        fake.pages.lock().unwrap().clear();
        click(core, &mut d, "combine-check");
        let absent = wait(core, &mut d);
        assert!(absent.data.contains("No matching PR found"));
        assert!(!absent.buttons.contains("combine-draft"));
        click(core, &mut d, "combine-publication");
        let retry = wait(core, &mut d);
        assert!(!retry.buttons.contains("combine-push"));
        fake.cancel_create.store(true, Ordering::Release);
        click(core, &mut d, "combine-draft");
        finish(core, &mut d);
        assert!(!std::mem::take(&mut d.message).is_empty());
        let uncertain = render(core, &d);
        assert!(uncertain.data.contains("Check for existing PR"));
        assert!(!uncertain.buttons.contains("combine-publication"));
        let link = "https://github.com/vvoffsec/Prism/pull/17";
        let copy = format!("copy\0\0{link}\0");
        assert!(!uncertain.data.contains(&copy));
        click(core, &mut d, "combine-check");
        let verified = wait(core, &mut d);
        assert!(verified.data.contains(&copy));
        assert!(verified.data.contains("Draft PR"));
        assert!(!verified.buttons.contains("combine-draft"));
        click(core, &mut d, "combine-close");
        core.change(|db| {
            db.update(&c.original, "Review", "")?.evidence = None;
            Ok(())
        })?;
        let historical = open(&mut d);
        assert!(historical.data.contains(&copy));
        assert!(!historical.buttons.contains("combine-publication"));
        let mut existing = fake.pr("CLOSED");
        existing["baseRefName"] = json!("retargeted");
        *fake.pages.lock().unwrap() = vec![page(json!([existing]), 1, false)];
        click(core, &mut d, "combine-check");
        let closed = wait(core, &mut d);
        for value in [&copy[..], "CLOSED", "retargeted"] {
            assert!(closed.data.contains(value), "{value}");
        }
        assert_eq!(*fake.pushes.lock().unwrap(), 1);
        assert_eq!(writes(), 2);
        Ok(())
    }
}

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
#[test]
fn integration_operations_verdict_waits_then_invalidates_an_earlier_draft() -> Result<()> {
    use crate::integration::operations::{finish, select, start, Operation};
    let (_dir, core, _) = fixture();
    let (mut db, lead, workers) = crate::review::panel::tests::integration_repairs(true);
    db.version = 1;
    let member = db.job(&lead)?.round.as_ref().unwrap().members[0].clone();
    let snapshot = db.job(&member)?.review.as_ref().unwrap().snapshot.clone();
    *core.db.lock().unwrap() = db;
    let draft = select(&core, &lead, &workers)?;
    let id = select(&core, &lead, &workers)?;
    let revision = |key: &str| core.db.lock().unwrap().candidates[key].revision;
    let expected = revision(&draft);
    start(&core, &id, revision(&id), Operation::Capture)?;
    let intent = core.db.lock().unwrap().candidates[&id]
        .intent
        .clone()
        .unwrap();
    let decide = || {
        core.change(|d| {
            review_ui::record_verdict(
                d,
                &member,
                &snapshot,
                "Checked both files".into(),
                "Approved",
            )
        })
    };
    assert!(decide().is_err());
    finish(&core, &id, &intent, Ok(()))?;
    decide()?;
    let saved = Db::open(&core.dir)?;
    assert!(saved
        .job(&member)?
        .review
        .as_ref()
        .unwrap()
        .decided
        .is_some());
    assert!(start(&core, &draft, expected, Operation::Capture).is_err());
    Ok(())
}
#[test]
fn plain_folder_is_direct_and_never_exposes_checkout_removal() {
    let (_dir, c, mut d) = fixture();
    let plain = tempfile::tempdir().unwrap();
    let path = plain.path().join("untracked.txt");
    fs::write(&path, "original").unwrap();
    let project = commands::add_folder(&c, plain.path()).unwrap();
    assert_eq!(commands::add_folder(&c, plain.path()).unwrap(), project);
    let worker = id();
    c.change(|db| {
        let p = db.project(&project)?;
        assert!(p.direct && p.head.is_empty() && p.limit == 1);
        p.verify_folder()?;
        db.jobs.push(Job {
            id: worker.clone(),
            project: project.clone(),
            state: "Review".into(),
            ..Default::default()
        });
        Ok(())
    })
    .unwrap();
    d.open(&project, &worker);
    let f = render(&c, &d);
    assert!(
        f.buttons.contains("accept")
            && !f.buttons.contains("review-open")
            && !f.buttons.contains("review-multi")
            && !f.buttons.contains("remove")
    );
    commands::apply(c.clone(), Action::Accept { id: worker.clone() }).unwrap();
    assert_eq!(c.db.lock().unwrap().job(&worker).unwrap().state, "Accepted");
    assert!(commands::apply(c.clone(), Action::Remove { id: worker }).is_err());
    assert_eq!(fs::read(path).unwrap(), b"original");
    assert!(!plain.path().join(".git").exists());
}
#[test]
fn selecting_a_subfolder_never_promotes_it_to_the_parent_repository() {
    let (_dir, c, _) = fixture();
    let repo = tempfile::tempdir().unwrap();
    git::run(repo.path(), &["init", "-q"]).unwrap();
    let empty = commands::add_folder(&c, repo.path()).unwrap();
    assert!(c.db.lock().unwrap().project(&empty).unwrap().direct);
    git::run(
        repo.path(),
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--allow-empty",
            "-qm",
            "base",
        ],
    )
    .unwrap();
    let child = repo.path().join("nested");
    fs::create_dir(&child).unwrap();
    let nested = commands::add_folder(&c, &child).unwrap();
    let mut db = c.db.lock().unwrap();
    let p = db.project(&nested).unwrap();
    assert!(p.direct && p.root == dunce::canonicalize(&child).unwrap());
    db.jobs.push(Job {
        state: "Running".into(),
        project: empty,
        ..Default::default()
    });
    db.jobs.push(Job {
        id: id(),
        state: "Queued".into(),
        project: nested,
        ..Default::default()
    });
    assert!(db.next().is_none());
    db.jobs[1].state = "Accepted".into();
    assert!(db.next().is_some());
}
#[test]
fn update_drawer_requires_confirmation_and_never_shows_release_urls() {
    let (_dir, c, mut d) = fixture();
    let f = render(&c, &d);
    assert!(!f.data.contains("pending-updates"));
    for key in [
        "panel:commands",
        "panel:usage",
        "panel:updates",
        "theme",
        "add",
    ] {
        assert!(f.buttons.contains(key));
    }
    c.change(|db| {
        db.record_release(Release {
            name: "codex".into(),
            installed: "1.0.0".into(),
            offered: "1.1.0".into(),
            status: "New upstream release".into(),
            checked: 1,
            url: "https://example.org/releases".into(),
        });
        Ok(())
    })
    .unwrap();
    assert!(render(&c, &d).data.contains("Updates  1"));
    click(&c, &mut d, "panel:updates");
    let f = render(&c, &d);
    assert!(!f.data.contains("https://") && f.data.contains("Queued"));
    assert!(!f.buttons.contains("upgrade:codex:1.1.0"));
    handle(&mut d, &f, &c, &event(&f, "update-now:codex:1.1.0", "", "")).unwrap();
    let f = render(&c, &d);
    assert!(f.data.contains("interrupt") && f.buttons.contains("upgrade:codex:1.1.0"));
    handle(&mut d, &f, &c, &event(&f, "dismiss", "", "")).unwrap();
    let f = render(&c, &d);
    handle(&mut d, &f, &c, &event(&f, "later:codex", "", "")).unwrap();
    assert!(render(&c, &d).buttons.contains("enqueue:codex:1.1.0"));
    assert!(!render(&c, &d).data.contains("pending-updates"));
}
fn event(f: &Frame, op: &str, edit: &str, value: &str) -> String {
    let mut s = format!("0\0{op}\0");
    for (k, v) in &f.inputs {
        s.push_str(&format!("{k}\0{}\0", if k == edit { value } else { v }))
    }
    s
}
fn click(c: &Host, d: &mut Desk, op: &str) {
    let f = render(c, d);
    handle(d, &f, c, &event(&f, op, "", "")).unwrap_or_else(|e| panic!("{op} · {e}"));
}

fn select_chat_detail(c: &Host, d: &mut Desk, mode: &str) {
    click(c, d, "panel:settings");
    click(c, d, &format!("chat-detail:{mode}"));
    click(c, d, "panel:");
}

#[test]
fn chat_detail_defaults_to_standard_and_persists_per_project() {
    let (dir, c, mut d) = fixture();
    d.thread.clear();
    let mut legacy = serde_json::to_value(Project {
        id: id(),
        direct: true,
        ..Default::default()
    })
    .unwrap();
    legacy.as_object_mut().unwrap().remove("chat_detail");
    let folder: Project = serde_json::from_value(legacy).unwrap();
    let folder_id = folder.id.clone();
    c.db.lock().unwrap().projects.push(folder);
    let frame = render(&c, &d);
    assert!(!frame.buttons.contains("chat-detail:summary"));
    click(&c, &mut d, "panel:settings");
    assert!(render(&c, &d).data.contains("Chat detail · Standard"));
    click(&c, &mut d, "chat-detail:summary");
    d.open(&folder_id, "");
    click(&c, &mut d, "panel:settings");
    assert!(render(&c, &d).data.contains("Chat detail · Standard"));
    click(&c, &mut d, "chat-detail:detailed");
    let db = Db::open(dir.path()).unwrap();
    assert_eq!(db.projects[0].chat_detail, "summary");
    assert_eq!(db.project(&folder_id).unwrap().chat_detail, "detailed");
}

#[test]
fn transcript_groups_only_adjacent_successes_on_the_current_page() {
    let (_dir, c, mut d) = fixture();
    c.change(|db| {
        let j = db.update(&d.thread, "Review", "")?;
        j.planner = false;
        j.plan = None;
        Ok(())
    })
    .unwrap();
    let entries = [
        ("command", "completed", "first command"),
        ("tool", "completed", "second tool"),
        ("edit", "completed", "fruit.txt"),
        ("command", "failed", "failing test"),
        ("command", "running", "running test"),
        ("tool", "incomplete", "interrupted tool"),
        ("decision", "completed", "permission granted"),
        ("command", "completed", "single command"),
        ("user", "completed", "change direction"),
        ("command", "completed", "third command"),
        ("command", "completed", "fourth command"),
        ("assistant", "completed", "final answer"),
    ];
    let mut chat = serde_json::json!({"entries": [], "cut": false});
    let log = chat["entries"].as_array_mut().unwrap();
    for (i, (kind, status, text)) in entries.into_iter().enumerate() {
        log.push(
            serde_json::json!({"id":i.to_string(), "kind":kind, "status":status,
            "text":text, "detail":format!("output {i}"), "at":0}),
        );
    }
    let path = c.chat_path(&d.thread).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, chat.to_string()).unwrap();
    let frame = render(&c, &d);
    assert_eq!(frame.data.matches("Show 2 completed tool calls").count(), 2);
    for (_, _, text) in &entries[2..9] {
        assert!(frame.data.contains(text), "{text}");
    }
    assert!(frame.data.contains("final answer"));
    assert!(!frame.data.contains("first command") && !frame.buttons.contains("expand:entry-0"));
    click(&c, &mut d, "expand:entry-group-0");
    click(&c, &mut d, "expand:entry-1");
    let frame = render(&c, &d);
    assert!(frame.data.contains("first command") && frame.data.contains("output 1"));
    assert!(!frame.data.contains("third command"));
    click(&c, &mut d, "expand:entry-group-0");
    assert!(!render(&c, &d).data.contains("output 1"));
    select_chat_detail(&c, &mut d, "summary");
    let summary = render(&c, &d);
    assert!(summary.data.contains("Show 1 completed tool call"));
    assert!(!summary.data.contains("single command"));
    for (_, _, text) in &entries[2..7] {
        assert!(summary.data.contains(text), "{text}");
    }
    assert!(summary.data.contains("change direction") && summary.data.contains("final answer"));
    click(&c, &mut d, "expand:entry-group-7");
    click(&c, &mut d, "expand:entry-7");
    assert!(render(&c, &d).data.contains("output 7"));
    select_chat_detail(&c, &mut d, "detailed");
    let detailed = render(&c, &d);
    assert!(!detailed.data.contains("completed tool calls"));
    for i in [0, 1, 7, 9, 10] {
        assert!(detailed.buttons.contains(&format!("expand:entry-{i}")));
    }
    select_chat_detail(&c, &mut d, "standard");
    // One call from the original pair now falls on either side of a page boundary.
    let log = chat["entries"].as_array_mut().unwrap();
    log.resize(37, log.last().unwrap().clone());
    fs::write(path, chat.to_string()).unwrap();
    let frame = render(&c, &d);
    assert!(frame.data.contains("second tool") && !frame.data.contains("first command"));
    click(&c, &mut d, "older");
    let earlier = render(&c, &d);
    assert!(earlier.data.contains("first command") && !earlier.data.contains("second tool"));
}

#[test]
fn claude_tool_requests_and_results_stay_visible_without_double_counting() {
    let (_dir, c, mut d) = fixture();
    c.change(|db| {
        let j = db.update(&d.thread, "Failed", "")?;
        j.planner = false;
        j.plan = None;
        j.route.model = crate::quota::CLAUDE.into();
        Ok(())
    })
    .unwrap();
    let row = |text: &str, status: &str, detail: &str| {
        serde_json::json!({"id":id(), "kind":"tool", "status":status,
            "text":text, "detail":detail, "at":0})
    };
    let chat = serde_json::json!({"entries":[
        row("Read", "completed", "fruit.txt"),
        row("Output", "completed", "apple"),
        row("Bash", "completed", "run checks"),
        row("Output", "failed", "permission denied"),
    ], "cut":false});
    let path = c.chat_path(&d.thread).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, chat.to_string()).unwrap();
    for mode in ["standard", "summary", "detailed"] {
        select_chat_detail(&c, &mut d, mode);
        let frame = render(&c, &d);
        assert!(!frame.data.contains("completed tool call"));
        assert!(frame.data.contains("Used\x1fRead") && frame.data.contains("Used\x1fBash"));
        assert!(frame.data.contains("Failed\x1fOutput"));
    }
    click(&c, &mut d, "expand:entry-2");
    click(&c, &mut d, "expand:entry-3");
    let expanded = render(&c, &d);
    assert!(expanded.data.contains("run checks") && expanded.data.contains("permission denied"));
}

#[test]
fn review_settings_apply_per_git_project_without_an_open_task() {
    let (dir, c, mut d) = fixture();
    d.thread.clear();
    d.panel = "settings".into();
    c.db.lock().unwrap().projects.push(Project {
        id: id(),
        direct: true,
        ..Default::default()
    });
    assert!(!render(&c, &d).buttons.contains("multi-auto"));
    click(&c, &mut d, "multi-on");
    click(&c, &mut d, "multi-model:1");
    let f = render(&c, &d);
    assert!(f.data.contains("GPT-6 Sol"));
    assert!(handle(&mut d, &f, &c, &event(&f, "multi-auto", "", "")).is_err());
    click(&c, &mut d, "multi-ask");
    assert!(render(&c, &d).data.contains("no automatic merge"));
    assert!(!c.db.lock().unwrap().projects[0].reviews.auto_fixes);
    click(&c, &mut d, "multi-auto");
    let db = Db::open(dir.path()).unwrap();
    let prefs = &db.projects[0].reviews;
    assert!(prefs.enabled && prefs.auto_fixes);
    assert!(prefs.models.contains(&"gpt-6-sol".into()));
    assert!(!prefs.models.contains(&"gpt-6-luna".into()));
    assert_eq!(prefs.generation, 3);
    click(&c, &mut d, "multi-off");
    let prefs = &Db::open(dir.path()).unwrap().projects[0].reviews;
    assert!(!prefs.enabled && !prefs.auto_fixes);
    d.project.clone_from(&db.projects[1].id);
    assert!(!render(&c, &d).buttons.contains("multi-on"));
}

#[test]
fn review_round_requires_confirmation_and_links_individual_opinions() {
    let (dir, mut c, mut d) = fixture();
    Arc::get_mut(&mut c).unwrap().dir = dunce::canonicalize(dir.path()).unwrap();
    let repo = tempfile::tempdir().unwrap();
    git::run(repo.path(), &["init", "-q"]).unwrap();
    fs::write(repo.path().join("list.txt"), "pear\n").unwrap();
    git::run(repo.path(), &["add", "list.txt"]).unwrap();
    git::run(
        repo.path(),
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "base",
        ],
    )
    .unwrap();
    let author = id();
    let wt = c.wt(&author).unwrap();
    let engine = dir.path().join("llama-server.exe");
    let weights = dir.path().join("model.gguf");
    fs::write(&engine, "engine").unwrap();
    fs::write(&weights, "GGUF model").unwrap();
    c.change(|db| {
        let p = &mut db.projects[0];
        (p.root, p.common) = git::identity(repo.path())?;
        p.head = git::head(&p.root)?;
        p.limit = 0; // Exercise the actual queue with provider launches disabled.
        p.reviews.enabled = true;
        p.routing.current.local_workers = LocalWorkers::Manual;
        let j = Job {
            id: author.clone(),
            parent: d.thread.clone(),
            project: d.project.clone(),
            title: "Fruit".into(),
            state: "Review".into(),
            base: p.head.clone(),
            route: db.jobs[0].route.clone(),
            ..Default::default()
        };
        git::add(&p.root, &wt, &j.branch(), &j.base)?;
        db.jobs.push(j);
        db.claude_enabled = false;
        let mut route = Route {
            local: true,
            model: "prism-gguf".into(),
            engine: Some(engine),
            weights: Some(weights),
            ..Default::default()
        };
        let key = crate::profiles::inspect(&route)?;
        route.fingerprint = Some(key.clone());
        db.profiles.push(crate::profiles::Profile {
            name: "Finch".into(),
            route,
        });
        db.record_test(key, None);
        Ok(())
    })
    .unwrap();
    fs::write(wt.join("list.txt"), "plum\n").unwrap();
    fs::write(wt.join("draft.txt"), "private draft").unwrap();
    d.thread.clone_from(&author);
    click(&c, &mut d, "review-multi");
    let f = render(&c, &d);
    assert!(!f.buttons.contains("review-model:3"));
    assert!(f.data.contains("Skipped · Enable Claude Code"));
    assert!(f.buttons.iter().all(|key| !key.contains("gguf")));
    click(&c, &mut d, "review-model:5");
    let f = render(&c, &d);
    handle(
        &mut d,
        &f,
        &c,
        &event(&f, "review-combine", "rv-criteria", "Check the list."),
    )
    .unwrap();
    let f = render(&c, &d);
    for expected in [
        "Advisory · Same publisher",
        "Advisory · Publisher unknown",
        "Local · Finch",
        "hosted planner",
        "Planner    /    Hosted · GPT-6 Luna",
        "Check the list.",
        "+plum",
    ] {
        assert!(f.data.contains(expected), "{expected}");
    }
    assert!(!f.data.contains("private draft"));
    assert_eq!(c.db.lock().unwrap().jobs.len(), 2);
    click(&c, &mut d, "review-back");
    assert_eq!(render(&c, &d).inputs["rv-criteria"], "Check the list.");
    click(&c, &mut d, "review-combine");
    click(&c, &mut d, "review-start-round");
    let lead = d.thread.clone();
    let f = render(&c, &d);
    assert!(f.buttons.contains("review-cancel"));
    assert!(f.buttons.contains("expand:reviewers"));
    assert!(!f.data.contains("Open original replies"));
    assert!(!f.data.contains("Unresolved reviews"));
    assert!(f.buttons.contains(&format!("thread:{author}")));
    let db = c.db.lock().unwrap().clone();
    let members = &db.job(&lead).unwrap().round.as_ref().unwrap().members;
    assert_eq!(members.len(), 3);
    for member in members {
        assert!(f.buttons.contains(&format!("thread:{member}")));
        assert_eq!(db.job(member).unwrap().state, "Queued");
    }
    assert!(c.active.lock().unwrap().is_empty());
    click(&c, &mut d, &format!("thread:{author}"));
    let f = render(&c, &d);
    assert!(!f.buttons.contains("review-multi"));
    assert!(f.data.contains("Combined review"));
    click(&c, &mut d, &format!("thread:{lead}"));
    let local = members
        .iter()
        .find(|id| db.job(id).unwrap().route.local)
        .unwrap();
    c.change(|db| {
        for id in members {
            let state = if id == local {
                "Interrupted"
            } else {
                "Answered"
            };
            db.update(id, state, "")?.attempt.as_mut().unwrap().sent = true;
        }
        Ok(())
    })
    .unwrap();
    let f = render(&c, &d);
    assert!(f.data.contains("Retry Finch once") && f.data.contains("2 of 3 replied"));
    assert!(!f
        .buttons
        .iter()
        .any(|key| key.starts_with("review-retry-now:")));
    assert_eq!(
        f.buttons
            .iter()
            .filter(|key| key.starts_with("review-retry:"))
            .count(),
        1
    );
    click(&c, &mut d, &format!("review-retry:{local}"));
    let f = render(&c, &d);
    assert!(f.buttons.contains(&format!("review-retry-now:{local}")));
    assert!(f.data.contains("allowance") && f.data.contains("Keep paused"));
    click(&c, &mut d, "dismiss");
    let f = render(&c, &d);
    assert!(!f.buttons.contains(&format!("review-retry-now:{local}")));
    for id in members.iter().filter(|id| *id != local) {
        assert!(!f.buttons.contains(&format!("thread:{id}")));
    }
    click(&c, &mut d, "expand:reviewers");
    let f = render(&c, &d);
    assert!(f.data.contains("Open original replies"));
    for id in members {
        assert!(f.buttons.contains(&format!("thread:{id}")));
    }
    click(&c, &mut d, "expand:reviewers");
    c.change(|db| {
        db.update(local, "Answered", "")?;
        db.update(&lead, "Interrupted", "")?
            .attempt
            .as_mut()
            .unwrap()
            .sent = true;
        Ok(())
    })
    .unwrap();
    let f = render(&c, &d);
    assert!(f.data.contains("Retry GPT-6 Luna once") && f.buttons.contains("review-cancel"));
    click(&c, &mut d, &format!("review-retry:{lead}"));
    assert!(render(&c, &d)
        .buttons
        .contains(&format!("review-retry-now:{lead}")));
    click(&c, &mut d, "dismiss");
    c.change(|db| {
        db.update(&lead, "Awaiting commit", "")?.plan = Some(Plan {
            reply: "Fix the fruit.".into(),
            tasks: vec![],
        });
        Ok(())
    })
    .unwrap();
    let f = render(&c, &d);
    assert!(f.buttons.contains("review-check-commit") && !f.data.contains("Fix the fruit."));
    assert!(f.data.contains("Planner’s interpretation"));
    assert!(f
        .data
        .contains("Local · Finch · Missing or invalid decision"));
    click(&c, &mut d, "review-cancel");
    assert_eq!(c.db.lock().unwrap().job(&lead).unwrap().state, "Stopped");
}
#[test]
fn empty_synthesis_preserves_the_dispute_without_authorizing_work() {
    let (_dir, core, desk) = fixture();
    core.change(|db| {
        let lead = db.update(&desk.thread, "Running", "")?;
        lead.round = Some(
            serde_json::from_value(serde_json::json!({
                "members": ["one", "two"], "paths": ["fruit.txt"],
                "ballots": {"one": ["fix:fifo"], "two": ["fix:lifo"]},
                "automatic": true, "ai": false, "snapshot": "patch", "content": "content",
                "revision": 1, "settings": {}
            }))
            .unwrap(),
        );
        Ok(())
    })
    .unwrap();
    crate::review::panel::finish(&core, &desk.thread, Plan::default()).unwrap();
    let frame = render(&core, &desk);
    assert!(frame.data.contains("fruit.txt · Unresolved"));
    assert!(frame.data.contains("fix:fifo") && frame.data.contains("fix:lifo"));
    assert!(!frame
        .buttons
        .iter()
        .any(|op| op.starts_with("approve:") || op.starts_with("risk:")));
    let db = core.db.lock().unwrap();
    assert_eq!(db.jobs.len(), 1);
    assert!(!db.jobs[0].approved && db.jobs[0].detail.contains("Unresolved reviews"));
}

#[test]
fn review_decisions_are_paged_and_conflicts_require_confirmation_even_at_low_risk() {
    let (_dir, c, mut d) = fixture();
    let members = [id(), id()];
    let paths: Vec<_> = (1..=9).map(|i| format!("file{i}.txt")).collect();
    c.change(|db| {
        let mut round: crate::review::panel::Round = serde_json::from_value(serde_json::json!({
            "members": members, "paths": paths, "automatic": false, "ai": false,
            "snapshot": "patch", "content": "content", "revision": 1, "settings": {}
        }))
        .unwrap();
        for (member, model) in members.iter().zip(["gpt-6-luna", "gemini-helium-low"]) {
            db.jobs.push(Job {
                id: member.clone(),
                project: d.project.clone(),
                route: Route {
                    model: model.into(),
                    ..Default::default()
                },
                state: "Answered".into(),
                ..Default::default()
            });
            round
                .ballots
                .insert(member.clone(), vec!["keep".into(); paths.len()]);
        }
        db.jobs[0].round = Some(round);
        Ok(())
    })
    .unwrap();
    let f = render(&c, &d);
    assert!(f.data.contains("file1.txt · All reviewers · keep"));
    assert!(f.data.contains("One task") && !f.buttons.contains("expand:interpretation"));
    assert!(!f.data.contains("file9.txt") && !f.data.contains("Unresolved reviews"));
    let false_claim = "All reviewers agree. There is no disagreement.";
    c.change(|db| {
        let lead = db.update(&d.thread, "Proposed", "")?;
        lead.plan.as_mut().unwrap().reply = false_claim.into();
        let round = lead.round.as_mut().unwrap();
        round.ballots.get_mut(&members[0]).unwrap()[8] = "fix:trim".into();
        round.ballots.get_mut(&members[1]).unwrap()[8] = "hold".into();
        Ok(())
    })
    .unwrap();
    assert!(render(&c, &d).data.contains("Unresolved reviews"));
    let home = render(&c, &Desk::default());
    assert!(home.data.contains("Unresolved reviews") && !home.data.contains(false_claim));
    click(&c, &mut d, "older");
    let f = render(&c, &d);
    assert!(f.data.contains("file9.txt · Unresolved"));
    assert!(f.data.contains("1 · Hosted · GPT-6 Luna · fix:trim"));
    assert!(f.data.contains("2 · Hosted · Gemini Helium Low · hold"));
    assert!(f.data.contains("may misstate reviewer consensus") && !f.data.contains(false_claim));
    assert!(f.inputs.contains_key(&format!("task-{}-0", d.thread)));
    click(&c, &mut d, "expand:interpretation");
    let expanded = render(&c, &d);
    assert!(expanded.data.contains(false_claim));
    assert!(expanded.data.contains("file9.txt · Unresolved"));
    for member in &members {
        let link = format!("thread:{member}");
        assert!(f.buttons.contains(&link) && expanded.buttons.contains(&link));
    }
    click(&c, &mut d, "expand:interpretation");
    let f = render(&c, &d);
    assert!(!f.data.contains(false_claim));
    assert_eq!(f.decisions[0].risk_level, "low");
    let approve = f
        .buttons
        .iter()
        .find(|k| k.starts_with("approve:"))
        .unwrap();
    click(&c, &mut d, approve);
    let f = render(&c, &d);
    assert!(f
        .data
        .contains("Resolve conflicting or incomplete reviews before confirming"));
    assert!(!f.data.contains("High risk."));
    let confirm = f.buttons.iter().find(|k| k.starts_with("risk:")).unwrap();
    c.change(|db| {
        db.update(&d.thread, "Proposed", "Revised plan")?;
        Ok(())
    })
    .unwrap();
    let msg = event(&f, confirm, "", "");
    assert!(handle(&mut d, &f, &c, &msg)
        .unwrap_err()
        .contains("Refresh"));
    assert_eq!(c.db.lock().unwrap().jobs.len(), 3);
}
#[test]
fn model_names_are_for_display_only() {
    for (id, label) in [
        ("gpt-6-luna", "GPT-6 Luna"),
        ("gpt-6-sol", "GPT-6 Sol"),
        ("gpt-6.3-astra", "GPT-6.3 Astra"),
        ("claude-opus-5.6", "Claude Opus 5.6"),
        ("claude-opus-5-6", "Claude Opus 5.6"),
        ("claude-haiku-5-5", "Claude Haiku 5.5"),
        ("gemini-4-neon-medium", "Gemini 4 Neon Medium"),
        ("gemini-helium-low", "Gemini Helium Low"),
        ("local/gguf", "Local GGUF"),
        ("prism-gguf", "Local GGUF"),
        ("My-custom.Model", "My-custom.Model"),
    ] {
        assert_eq!(model_name(id), label);
    }
}
#[test]
fn model_picker_round_trips_raw_ids_and_preserves_routes() {
    let (_dir, c, mut d) = fixture();
    let mut db = c.db.lock().unwrap();
    db.claude_enabled = true;
    db.selected_profile = Some("Local test".into());
    drop(db);
    d.thread.clear();
    for id in [
        "gpt-6.3-astra",
        crate::quota::CLAUDE,
        crate::quota::GEMINI,
        "local/gguf",
    ] {
        d.picker = "model".into();
        let f = render(&c, &d);
        let key = format!("models:{id}");
        let name = model_name(id);
        assert!(f.data.contains(&format!("buttons\0{key}\0{name}\0")));
        handle(&mut d, &f, &c, &event(&f, &key, "", "")).unwrap();
        assert_eq!(d.model, id);
        let selected = render(&c, &d);
        assert!(selected.data.contains(&format!("{name}  ▾")));
        assert!(selected.data.contains("Plan  ·  GPT-6 Luna"));
        assert!(selected.data.contains("GPT-6 Luna   /   default"));
        assert_eq!(selected.decisions[0].route.model, "gpt-6-luna");
    }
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
    assert!(f.data.contains("GPT-6 Luna  /  Waiting"));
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
    let message = "Check gpt-6-luna\n\x60\x60\x60rust\nfn main() {}\n\x60\x60\x60";
    fs::write(&path,serde_json::json!({"cut":false,"entries":[{"id":"1","kind":"assistant","status":"incomplete","text":message,"at":1,"detail":""}]}).to_string()).unwrap();
    let f = render(&c, &d);
    assert!(f
        .data
        .contains(&format!("speaker\0{message}\0GPT-6 Luna\x1f")));
    assert!(f.data.contains("code\0rust\0fn main() {}\0"));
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
    let drawer = f.data.split_once("dialog\0modal\0").unwrap().1;
    assert_eq!(drawer.matches("Check and retry").count(), 3);
    assert_eq!(
        f.buttons.iter().filter(|s| s.starts_with("retry:")).count(),
        3
    );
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

#[test]
fn capability_requires_evidence_and_invalidates_cached_pass() {
    let (dir, core, _) = fixture();
    let route = Route {
        local: true,
        fingerprint: Some("engine:weights".into()),
        ..Default::default()
    };
    core.change(|db| {
        assert!(!db.qualified(&route));
        db.record_test("engine:weights".into(), None);
        Ok(())
    })
    .unwrap();
    let mut db = Db::open(dir.path()).unwrap();
    assert!(db.qualified(&route));
    let mut other = route.clone();
    other.fingerprint = Some("other:weights".into());
    assert!(!db.qualified(&other));
    db.testing = route.fingerprint.clone();
    assert!(!db.qualified(&route));
    db.testing = None;
    db.record_test("engine:weights".into(), Some("Wrong reply".into()));
    db.save(dir.path()).unwrap();
    assert!(!Db::open(dir.path()).unwrap().qualified(&route));
}

#[test]
fn revoked_local_assignment_is_held_before_checkout() {
    let (dir, core, d) = fixture();
    let engine = dir.path().join("llama-server.exe");
    let weights = dir.path().join("model.gguf");
    fs::write(&engine, "engine").unwrap();
    fs::write(&weights, "GGUF model").unwrap();
    let mut route = Route {
        local: true,
        model: "prism-gguf".into(),
        engine: Some(engine),
        weights: Some(weights),
        ..Default::default()
    };
    let key = crate::profiles::inspect(&route).unwrap();
    route.fingerprint = Some(key.clone());
    core.change(|db| {
        db.projects[0].routing.current.local_workers = LocalWorkers::Rules;
        db.projects[0].routing.current.rows.insert(
            0,
            Rule {
                enabled: true,
                phrases: "note".into(),
                mode: "local/gguf".into(),
            },
        );
        db.profiles.push(crate::profiles::Profile {
            name: "Example".into(),
            route,
        });
        db.select_profile("Example".into())?;
        db.record_test(key.clone(), None);
        let (items, choices) = d.items(&db.jobs[0])?;
        let mut preview = db.preview(&d.project, Some(&d.thread), &items, &choices, None)?;
        assert_eq!(preview[0].source, "rule");
        db.approve_routes(
            &d.thread,
            items,
            vec![Selection {
                choice: None,
                expected: preview.remove(0),
            }],
            false,
        )?;
        db.record_test(key, Some("Test failed".into()));
        Ok(())
    })
    .unwrap();
    core.pump().unwrap();
    let start = Instant::now();
    while !core.active.lock().unwrap().is_empty() {
        assert!(start.elapsed().as_secs() < 10);
        thread::sleep(Duration::from_millis(20));
    }
    let db = core.db.lock().unwrap();
    assert_eq!(db.jobs[1].state, "Held");
    assert!(db.jobs[1].detail.contains("capability test"));
    assert!(!core.wt(&db.jobs[1].id).unwrap().exists());
}

#[test]
fn memory_is_opt_in_frozen_and_measured_in_bytes() {
    let (dir, core, mut d) = fixture();
    let key = format!("memory-{}", d.project);
    let text = "é".repeat(MEMORY_LIMIT / 2);
    let over = format!("{text}!");
    let click = |d: &mut Desk, op: &str, value: &str| {
        let f = render(&core, d);
        handle(d, &f, &core, &event(&f, op, &key, value)).unwrap();
    };
    let initial = render(&core, &d).decisions;
    click(&mut d, "panel:memory", "");
    assert!(!render(&core, &d).buttons.contains("approve"));
    click(&mut d, "save-memory", &over);
    assert_eq!(Db::open(dir.path()).unwrap().projects[0].memory, over);
    click(&mut d, "panel:", &over);
    assert!(!render(&core, &d).buttons.contains("pick:memory-0"));
    click(&mut d, "panel:memory", "");
    click(&mut d, "save-memory", &text);
    click(&mut d, "panel:", &text);
    let f = render(&core, &d);
    assert_eq!(initial, f.decisions);
    assert!(!f.data.contains(&text));
    click(&mut d, "pick:memory-0", "");
    let f = render(&core, &d);
    assert!(f.data.contains(&text));
    click(
        &mut d,
        f.buttons.iter().find(|k| k.starts_with("attach:")).unwrap(),
        "",
    );
    let f = render(&core, &d);
    let approve = f
        .buttons
        .iter()
        .find(|k| k.starts_with("approve:"))
        .unwrap();
    core.change(|db| {
        db.projects[0].memory = "different".into();
        Ok(())
    })
    .unwrap();
    assert!(handle(&mut d, &f, &core, &event(&f, approve, "", ""))
        .unwrap_err()
        .contains("changed"));
    assert_eq!(core.db.lock().unwrap().jobs.len(), 1);
    // Keep the approved job queued without launching a CLI.
    core.change(|db| {
        db.projects[0].memory = text.clone();
        db.projects[0].limit = 0;
        Ok(())
    })
    .unwrap();
    click(&mut d, approve, "");
    core.change(|db| {
        db.projects[0].memory.clear();
        Ok(())
    })
    .unwrap();
    let db = Db::open(dir.path()).unwrap();
    assert!(!db.jobs[1].prompt.contains(&text));
    let mut launch = db.jobs[1].clone();
    launch.include_memory();
    assert!(launch.prompt.ends_with(&text));
    let mut follow = db.jobs[1].clone();
    follow.session = Some("same".into());
    follow.include_memory();
    assert_eq!(follow.prompt, db.jobs[1].prompt);
    assert!(check_memory("Local only", &follow.route).is_err());
    assert!(check_memory(
        "Build an LLM router",
        &Route {
            model: crate::quota::CLAUDE.into(),
            ..Default::default()
        }
    )
    .is_err());
}

#[test]
fn inline_approval_uses_the_displayed_plan_and_keeps_goal_draft() {
    let (_dir, core, mut d) = fixture();
    let parent = d.thread.clone();
    d.thread.clear();
    core.change(|db| {
        db.projects[0].limit = 0;
        Ok(())
    })
    .unwrap();
    let key = format!("goal-{}", d.project);
    d.fields.insert(key.clone(), "Unsent draft".into());
    let f = render(&core, &d);
    assert_eq!(f.batch_id, parent);
    let approve = f
        .buttons
        .iter()
        .find(|k| k.starts_with("approve:"))
        .unwrap();
    handle(&mut d, &f, &core, &event(&f, approve, "", "")).unwrap();
    assert_eq!(core.db.lock().unwrap().jobs[1].parent, parent);
    assert_eq!(d.fields[&key], "Unsent draft");
}
#[cfg(not(feature = "live-fixtures"))]
mod verification_ui;
