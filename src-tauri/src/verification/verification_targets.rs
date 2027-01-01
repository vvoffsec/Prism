use super::targets::*;
use super::{
    discovery,
    queue::Permissions,
    state::{Reason, Status, Target},
    Kind,
};
use crate::{
    git,
    integration::{capture::integration_capture::Fixture, merge::integration_merge::combine},
    Result,
};
use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
static RUN: AtomicBool = AtomicBool::new(false);

fn fixture() -> Result<Fixture> {
    let f = Fixture::with_files(
        &[&["a.txt"], &["b.txt"]],
        &[
            ("package.json", "{}"),
            (
                "contract.test.js",
                r#"
 require('node:test')('contract',()=>{
 const changed=p=>require('node:fs').readFileSync(p,'utf8').startsWith('change')
 require('node:assert')(!(changed('a.txt') && changed('b.txt')))
 })"#,
            ),
        ],
    )?;
    f.write(0, "a.txt", "change a\n");
    f.write(1, "b.txt", "change b\n");
    let inv = discovery::scan(&f.repo, &f.base, &RUN)?;
    let key = &inv
        .checks
        .iter()
        .find(|c| c.kind == Kind::Node)
        .unwrap()
        .key;
    f.core.change(|d| {
        d.verification
            .entry(d.projects[0].id.clone())
            .or_default()
            .apply(&inv, &[key], Default::default())
    })?;
    Ok(f)
}
fn settle(f: &Fixture) {
    let started = Instant::now();
    while !f.core.db.lock().unwrap().batches.is_empty() {
        assert!(started.elapsed() < Duration::from_secs(240));
        std::thread::sleep(Duration::from_millis(100));
    }
}
#[test]
fn clean_external_commit_requires_explicit_acceptance_and_exact_proof() -> Result<()> {
    let f = fixture()?;
    let id = &f.workers[0];
    let view = || inspect(&f.core, Target::Worker, id, &RUN);
    assert!(view().is_err());
    let (project, job) = {
        let d = f.core.db.lock().unwrap();
        (d.projects[0].clone(), d.job(id)?.clone())
    };
    let e = crate::completion::inspect(&project, &job, &f.wt(0))?;
    assert!(!e.committed);
    f.core.change(|db| {
        db.update(id, "Review", "pending")?.evidence = Some(e);
        Ok(())
    })?;
    git::run(&f.wt(0), &["commit", "-am", "change"])?;
    let before = view()?;
    let event = f.core.db.lock().unwrap().job(id)?.event;
    assert!(before
        .reasons
        .iter()
        .any(|r| matches!(r, Reason::Missing(_))));
    assert!(accept(&f.core, &before, &RUN).is_err());
    assert!(crate::commands::apply(
        f.core.clone(),
        crate::commands::Action::Accept { id: id.clone() }
    )
    .is_err());
    on_return(&f.core, &RUN)?;
    settle(&f);
    let pass = view()?;
    let observed = f.core.db.lock().unwrap().verification[&project.id].records[id]
        .observed_head
        .clone();
    assert_eq!(observed, pass.source.revision.head);
    assert_eq!(event, f.core.db.lock().unwrap().job(id)?.event);
    let mut d = f.core.db.lock().unwrap().clone();
    let mut dependent = crate::state::Job::default();
    dependent.project = project.id.clone();
    dependent.id = "dependent".into();
    dependent.after = vec![id.clone()];
    dependent.state = "Queued".into();
    d.jobs.push(dependent);
    assert_ne!(d.next().as_deref(), Some("dependent"));
    f.core.change(|db| {
        db.verification.get_mut(&project.id).unwrap().policy += 1;
        Ok(())
    })?;
    on_return(&f.core, &RUN)?;
    assert!(f.core.db.lock().unwrap().batches.is_empty());
    assert!(accept(&f.core, &pass, &RUN).is_err());
    let pass = view()?;
    assert!(pass.reasons.is_empty(), "{:?}", pass.reasons);
    assert_eq!(f.core.db.lock().unwrap().job(id)?.state, "Review");
    assert!(accept(&f.core, &before, &RUN).is_err());
    git::run(&f.wt(0), &["update-index", "--assume-unchanged", "a.txt"])?;
    assert!(accept(&f.core, &pass, &RUN).is_err());
    git::run(
        &f.wt(0),
        &["update-index", "--no-assume-unchanged", "a.txt"],
    )?;
    accept(&f.core, &pass, &RUN)?;
    let accepted = f.core.db.lock().unwrap().job(id)?.clone();
    assert_eq!(accepted.state, "Accepted");
    *d.jobs.iter_mut().find(|j| j.id == *id).unwrap() = accepted;
    assert_eq!(d.next().as_deref(), Some("dependent"));
    assert!(accept(&f.core, &pass, &RUN).is_err());
    Ok(())
}
#[test]
fn combined_failure_blocks_after_exact_original_and_never_retries() -> Result<()> {
    let f = fixture()?;
    git::run(&f.wt(0), &["add", "a.txt"])?;
    let c = combine(&f, &f.capture(&f.preview()?)?)?;
    settle(&f);
    let view = || inspect(&f.core, Target::Candidate, &c.id, &RUN);
    let failed = view()?;
    assert!(failed
        .publication
        .iter()
        .any(|r| matches!(r, Reason::Failed(_))));
    let keys = failed.checks.keys().cloned().collect();
    request(&f.core, &failed, keys, true, Permissions::default(), &RUN)?;
    settle(&f);
    check_again(&f.core, Target::Candidate, &c.id, &RUN)?;
    settle(&f);
    let compared = view()?;
    assert_eq!(compared.record.history.len(), 2);
    assert_eq!(
        compared
            .record
            .originals
            .values()
            .next()
            .unwrap()
            .1
            .outcome
            .status,
        Status::Passed
    );
    assert!(compared
        .publication
        .iter()
        .any(|r| matches!(r, Reason::Failed(_))));
    assert_eq!(
        git::run(&f.wt(0), &["diff", "--cached", "--name-only"])?,
        "a.txt"
    );
    assert_eq!(git::run(&f.wt(1), &["diff", "--name-only"])?, "b.txt");
    f.write(1, "b.txt", "edited\n");
    assert!(view().is_err());
    Ok(())
}
#[test]
fn publication_checks_prevent_legacy_fallback_and_duplicate_writes() -> Result<()> {
    use super::state::{Issue, Outcome, Protection, ResultRow, Run};
    use crate::integration::{
        findings,
        github::{self, integration_destination::setup, Draft, Step},
        publish::{integration_publication::Offline, write_with},
    };
    let (f, c, target, _) = setup()?;
    let core = &f.core;
    let fake = Offline::new(&f.repo, core.dir.join("bare.git"), &target.branch, &c.base)?;
    let preview = |step| {
        let saved = core.db.lock().unwrap().candidates[&c.id].clone();
        github::preview_with(core, &saved, &target, &Draft::default(), step, &fake, &RUN)
    };
    core.change(|d| {
        d.verification.entry(c.project.clone()).or_default();
        Ok(())
    })?;
    let view = || inspect(core, Target::Candidate, &c.id, &RUN);
    let empty = view()?;
    assert!(empty.publication.contains(&Reason::NoSuite));
    assert!(preview(Step::Push).is_err());
    let inv = &empty.inventory;
    let check = inv.checks.iter().find(|s| s.kind == Kind::Node).unwrap();
    let proof = super::run::runtime(check, &empty.source.repo, &empty.source.revision.head, &RUN)?;
    core.change(|d| {
        let p = d.verification.get_mut(&c.project).unwrap();
        p.apply(
            inv,
            &[&check.key],
            [(
                "contract".into(),
                Protection {
                    paths: ["left.cjs".into(), "right.cjs".into()].into(),
                    checks: [check.key.clone()].into(),
                },
            )]
            .into(),
        )?;
        let row = ResultRow {
            proof: p.checks[&check.key].proof(&proof),
            outcome: Outcome {
                status: Status::Passed,
                passed: 1,
                ..Default::default()
            },
        };
        p.records.entry(c.id.clone()).or_default().record(Run {
            revision: empty.source.revision.clone(),
            manual: true,
            original: false,
            at: 1,
            results: vec![row],
        });
        d.candidates.get_mut(&c.id).unwrap().decisions.remove(&0);
        Ok(())
    })?;
    let before = view()?;
    let issue = before
        .inspection
        .required
        .iter()
        .find(|d| matches!(d.issue, Issue::Protection(_)))
        .unwrap()
        .clone();
    let fix = findings::Decision {
        round: c.lead.clone(),
        position: 0,
        snapshot: before.source.revision.patch.clone(),
        action: findings::Action::Confirm {
            complementary: false,
            tests: false,
        },
    };
    let action = Change::Review {
        fix: Some(fix),
        issues: vec![issue],
    };
    let mut seen = before.presentation(&action)?;
    assert_eq!(seen.remedies.len(), 1);
    assert!(seen.paths.remove("right.cjs"));
    assert!(decide(core, &before, &action, &seen, &RUN).is_err());
    seen.paths.insert("right.cjs".into());
    decide(core, &before, &action, &seen, &RUN)?;
    assert!(decide(core, &before, &action, &seen, &RUN).is_err());
    let p = preview(Step::Push)?;
    assert!(write_with(core, &p, Step::OpenDraft, &fake, &RUN).is_err());
    core.change(|db| {
        db.verification.get_mut(&c.project).unwrap().policy += 1;
        Ok(())
    })?;
    assert!(write_with(core, &p, Step::Push, &fake, &RUN).is_err());
    assert_eq!(*fake.pushes.lock().unwrap(), 0);
    let p = preview(Step::Push)?;
    write_with(core, &p, Step::Push, &fake, &RUN)?;
    assert!(write_with(core, &p, Step::Push, &fake, &RUN).is_err());
    assert_eq!(*fake.pushes.lock().unwrap(), 1);
    assert!(fake.creates.lock().unwrap().is_empty());
    let d = preview(Step::OpenDraft)?;
    write_with(core, &d, Step::OpenDraft, &fake, &RUN)?;
    assert!(write_with(core, &d, Step::OpenDraft, &fake, &RUN).is_err());
    assert_eq!(fake.creates.lock().unwrap().len(), 1);
    Ok(())
}

#[test]
fn external_commit_with_extra_edits_is_not_scheduled() -> Result<()> {
    let f = fixture()?;
    let id = &f.workers[0];
    let (p, j) = {
        let db = f.core.db.lock().unwrap();
        (db.projects[0].clone(), db.job(id)?.clone())
    };
    let e = crate::completion::inspect(&p, &j, &f.wt(0))?;
    f.core.change(|db| {
        db.update(id, "Review", "")?.evidence = Some(e);
        Ok(())
    })?;
    f.write(0, "a.txt", "unseen edit\n");
    git::run(&f.wt(0), &["commit", "-am", "external"])?;
    on_return(&f.core, &RUN)?;
    let db = f.core.db.lock().unwrap();
    assert!(db.batches.is_empty());
    assert!(db.verification[&p.id].records[id].history.is_empty());
    drop(db);
    assert!(check_again(&f.core, Target::Worker, id, &RUN)?.is_some());
    settle(&f);
    let view = inspect(&f.core, Target::Worker, id, &RUN)?;
    assert!(view.reasons.is_empty());
    f.core.change(|db| {
        let rec = db
            .verification
            .get_mut(&p.id)
            .unwrap()
            .records
            .get_mut(id)
            .unwrap();
        rec.current.values_mut().next().unwrap().1.proof.runtime = "old toolchain".into();
        Ok(())
    })?;
    assert!(accept(&f.core, &view, &RUN).is_err());
    Ok(())
}
#[test]
fn host_only_changes_do_not_require_native_steps() -> Result<()> {
    let f = Fixture::with_files(
        &[&["a.txt"], &["b.txt"]],
        &[
            ("desktop/build.ps1", ""),
            ("desktop/package.blood", "Package Demo {}"),
        ],
    )?;
    f.write(0, "a.txt", "host\n");
    git::run(&f.wt(0), &["commit", "-am", "host"])?;
    let inv = discovery::scan(&f.repo, &f.base, &RUN)?;
    let keys = inv
        .checks
        .iter()
        .map(|c| c.key.as_str())
        .collect::<Vec<_>>();
    assert_eq!(keys.len(), 2);
    f.core.change(|db| {
        db.verification
            .entry(db.projects[0].id.clone())
            .or_default()
            .apply(&inv, &keys, Default::default())
    })?;
    let view = inspect(&f.core, Target::Worker, &f.workers[0], &RUN)?;
    assert_eq!(view.conditional.len(), 2);
    assert!(view.reasons.is_empty());
    assert_eq!(view.publication, vec![Reason::NoSuite]);
    Ok(())
}

#[test]
fn profile_save_blocks_open_legacy_failures_and_revalidates_approval() -> Result<()> {
    use super::state::Protection;
    use crate::completion::Suite;
    let f = fixture()?;
    let id = &f.workers[0];
    let project = f.core.change(|d| {
        d.verification.clear();
        d.projects[0].suite = Suite::Node;
        d.update(id, "Review", "")?.evidence = Some(crate::completion::Evidence {
            suite: Suite::Node,
            exit: Some(1),
            ..Default::default()
        });
        Ok(d.projects[0].id.clone())
    })?;
    let scan = || Settings::scan(&f.core, &project, None, &RUN);
    let settings = scan()?;
    let key = &settings.inventory.checks[0].key;
    let save = |s: &Settings| {
        s.save(
            &f.core,
            &[key],
            Default::default(),
            &Default::default(),
            &RUN,
        )
    };
    assert!(save(&settings).is_err());
    f.core.change(|d| {
        d.update(id, "Review", "")?.evidence.as_mut().unwrap().exit = Some(0);
        Ok(())
    })?;
    assert!(save(&settings).is_err());
    let ready = scan()?;
    let group = Protection {
        paths: ["a.txt".into()].into(),
        checks: [key.clone()].into(),
    };
    ready.save(
        &f.core,
        &[key],
        [("contract".into(), group)].into(),
        &Default::default(),
        &RUN,
    )?;
    assert!(save(&ready).is_err());
    let edit = scan()?;
    assert!(save(&edit).is_err());
    edit.save(
        &f.core,
        &[key],
        Default::default(),
        &["contract".into()].into(),
        &RUN,
    )?;
    let d = f.core.db.lock().unwrap();
    assert_eq!(d.projects[0].suite, Suite::Node);
    assert!(d.batches.is_empty());
    assert!(d.verification[&project].records.is_empty());
    Ok(())
}

// Synchronize an external writer between the expensive proof scan and
// authorization. Only the test's own thread observes this barrier.
thread_local! {
 pub(super) static AFTER_PROBES: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}
#[test]
fn late_edit_after_tool_checks_prevents_authorization() -> Result<()> {
    let f = Fixture::pair()?;
    let id = &f.workers[0];
    git::run(&f.wt(0), &["commit", "-am", "worker"])?;
    f.core.change(|d| {
        d.verification.entry(d.projects[0].id.clone()).or_default();
        Ok(())
    })?;
    let shown = inspect(&f.core, Target::Worker, id, &RUN)?;
    assert!(shown.requirements.is_ok() && shown.reasons.is_empty());
    let file = f.wt(0).join("a.txt");
    AFTER_PROBES.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move || {
            std::fs::write(file, "late edit\n").unwrap();
        }))
    });
    let result = accept(&f.core, &shown, &RUN);
    assert!(AFTER_PROBES.with(|slot| slot.borrow().is_none()));
    assert!(result.is_err());
    assert_eq!(f.core.db.lock().unwrap().job(id)?.state, "Review");
    Ok(())
}
