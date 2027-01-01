//! A committed intent describes what might have happened. Only the current
//! process can reserve a slot, stop work or release the affected source jobs.
use super::Phase;
use crate::state::Db;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operation {
    Capture,
    Build,
    Inspect,
    Test(super::checks::TestCommand),
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Intent {
    pub id: String,
    #[serde(default)]
    pub selected: u64,
    pub revision: u64,
    pub op: Operation,
}

pub fn recover(db: &mut Db) {
    for candidate in db.candidates.values_mut() {
        if candidate.intent.take().is_some()
            || matches!(candidate.phase, Phase::Capturing | Phase::Combining)
        {
            db.revision += 1;
            candidate.revision = db.revision;
            candidate.phase = Phase::Interrupted;
            if let Some(check) = &mut candidate.check {
                check.verified = false;
            }
            candidate.detail =
                "Interrupted. Inspect the saved local work before continuing.".into();
        }
    }
}

#[cfg(not(feature = "webview"))]
pub use native::*;

#[cfg(not(feature = "webview"))]
mod native {
    use super::{Intent, Operation, Phase};
    use crate::{
        chat,
        core::Host,
        err,
        integration::{checks, eligible, Candidate},
        state::{self, Db},
        Result,
    };
    use std::sync::atomic::Ordering;

    impl Candidate {
        fn draft(db: &Db, lead: &str, workers: &[String], id: String) -> Result<Self> {
            let scopes = eligible(db, lead, workers)?;
            let lead = db.job(lead)?;
            let original = db.job(&lead.parent)?;
            let project = db.project(&lead.project)?;
            let round = lead.round.as_ref().ok_or("Missing review round.")?;
            let mut sharing = original.sharing.max(lead.sharing);
            let mut events = std::collections::BTreeMap::new();
            for source in [&lead.id, &original.id]
                .into_iter()
                .chain(&round.members)
                .chain(workers)
            {
                let job = db.job(source)?;
                sharing = sharing.max(job.sharing);
                events.insert(source.clone(), job.event);
            }
            Ok(Self {
                id,
                project: project.id.clone(),
                root: project.root.clone(),
                common: project.common.clone(),
                lead: lead.id.clone(),
                original: original.id.clone(),
                base: lead.base.clone(),
                scopes,
                events,
                sharing,
                routing_revision: project.routing.revision,
                require_review: project.require_review,
                suite: project.suite,
                phase: Phase::Selected,
                revision: db.revision,
                intent: None,
                author: None,
                frozen: Vec::new(),
                checkout: None,
                conflict: None,
                check: None,
                publication: None,
                decisions: Default::default(),
                detail: String::new(),
            })
        }

        pub fn validate_sources(&self, db: &Db) -> Result<()> {
            let workers = self
                .scopes
                .iter()
                .map(|s| s.worker.clone())
                .collect::<Vec<_>>();
            let now = Self::draft(db, &self.lead, &workers, self.id.clone())?;
            if now.project != self.project
                || now.common != self.common
                || now.root != self.root
                || now.original != self.original
                || now.base != self.base
                || now.events != self.events
                || now.scopes != self.scopes
                || now.routing_revision != self.routing_revision
                || now.sharing != self.sharing
                || now.suite != self.suite
                || now.require_review != self.require_review
            {
                return Err(
                    "Integration sources or project settings changed. Preview again.".into(),
                );
            }
            Ok(())
        }

        pub fn original_branch(&self, db: &Db) -> Result<String> {
            self.validate_sources(db)?;
            Ok(db.job(&self.original)?.branch())
        }
    }

    pub fn select(core: &Host, lead: &str, workers: &[String]) -> Result<String> {
        core.change(|db| {
            if db.closing {
                return Err("Prism is closing.".into());
            }
            let id = state::id();
            let candidate = Candidate::draft(db, lead, workers, id.clone())?;
            db.candidates.insert(id.clone(), candidate);
            Ok(id)
        })
    }

    pub(crate) fn available<'a>(
        db: &'a Db,
        active: &std::collections::HashMap<String, chat::Control>,
        id: &str,
        expected: u64,
    ) -> Result<&'a Candidate> {
        let c = db.candidates.get(id).ok_or("Missing integration.")?;
        if c.id != id
            || c.revision != expected
            || c.intent.is_some()
            || active.contains_key(id)
            || db.integrating.contains_key(id)
            || db.installing.as_deref() == Some("Prism")
        {
            return Err("Integration changed or busy. Check the current attempt.".into());
        }
        db.check_slot(db.project(&c.project)?)?;
        for job in c.events.keys() {
            db.ensure_source_free(job)?;
            if active.contains_key(job) {
                return Err("A source task is still finishing.".into());
            }
        }
        Ok(c)
    }

    // Admission only. The caller does the work without any of these locks
    // and must pass this operation's saved intent back to finish.
    pub fn start(core: &Host, id: &str, expected: u64, op: Operation) -> Result<()> {
        let _queue = core.queue.lock().map_err(err)?;
        let _git = core.git.lock().map_err(err)?;
        let mut active = core.active.lock().map_err(err)?;
        core.change(|db| {
            let c = available(db, &active, id, expected)?;
            if op == Operation::Remove
                && c.publication.as_ref().is_some_and(|p| {
                    p.shared || p.outcome != super::super::publish::Outcome::Absent
                })
            {
                return Err(
                    "Retain the checkout for inspection of shared or uncertain work.".into(),
                );
            }
            let phase = match (&op, c.phase) {
                (Operation::Capture, Phase::Selected) => Phase::Capturing,
                (Operation::Build, Phase::Combining)
                    if !c.frozen.is_empty() && c.checkout.is_none() && c.conflict.is_none() =>
                {
                    Phase::Combining
                }
                (Operation::Test(command), Phase::Inspectable) => {
                    if db.verification.contains_key(&c.project) {
                        return Err("Use project verification.".into());
                    }
                    db.check_verification_slot(db.project(&c.project)?)?;
                    checks::validate_command(c, command)?;
                    Phase::Inspectable
                }
                (Operation::Inspect | Operation::Remove, phase)
                    if c.checkout.is_some() && phase != Phase::Removed =>
                {
                    phase
                }
                _ => return Err("Integration is not ready for this operation.".into()),
            };
            c.validate_sources(db)?;
            let token = state::id();
            db.integrating.insert(id.into(), token.clone());
            let c = db.candidates.get_mut(id).unwrap();
            if matches!(op, Operation::Test(_)) {
                c.check = None;
            }
            c.revision = db.revision;
            c.phase = phase;
            c.intent = Some(Intent {
                id: token,
                selected: expected,
                revision: c.revision,
                op,
            });
            Ok(())
        })?;
        active.insert(id.into(), chat::controls().0);
        Ok(())
    }

    pub fn finish(core: &Host, id: &str, intent: &Intent, result: Result<()>) -> Result<()> {
        let queue = core.queue.lock().map_err(err)?;
        let mut active = core.active.lock().map_err(err)?;
        let control = active.get(id).ok_or("Integration is no longer active.")?;
        let mut owns = false;
        let mut dispatch = None;
        let saved = core.change(|db| {
            let c = db.candidates.get(id).ok_or("Missing integration.")?;
            if db.integrating.get(id) != Some(&intent.id) || c.intent.as_ref() != Some(intent) {
                return Err("Integration operation changed.".into());
            }
            owns = true;
            if c.revision != intent.revision {
                return Err("Integration revision changed.".into());
            }
            let (phase, outcome) = if control.stop.load(Ordering::Acquire) || db.closing {
                (
                    Phase::Stopped,
                    Err("Integration stopped. Inspect local work.".to_string()),
                )
            } else if let Err(reason) = c.validate_sources(db) {
                (Phase::Stale, Err(reason))
            } else if matches!(intent.op, Operation::Test(_))
                && db.project(&c.project)?.completion_policy_revision >= intent.revision
            {
                (
                    Phase::Stale,
                    Err("Test policy changed. Inspect the checkout and run tests again.".into()),
                )
            } else if result.is_err() {
                (Phase::Failed, result)
            } else {
                match &intent.op {
                    Operation::Capture => (Phase::Combining, Ok(())),
                    Operation::Build if c.conflict.is_some() => (Phase::Conflict, Ok(())),
                    Operation::Build | Operation::Inspect if c.checkout.is_some() => {
                        (Phase::Inspectable, Ok(()))
                    }
                    Operation::Remove => (Phase::Removed, Ok(())),
                    Operation::Test(command)
                        if c.check
                            .as_ref()
                            .is_some_and(|r| r.command == *command && r.complete) =>
                    {
                        (Phase::Inspectable, Ok(()))
                    }
                    Operation::Test(_) => (Phase::Failed, Err("Missing test result.".into())),
                    _ => (Phase::Failed, Err("Missing combined checkout.".into())),
                }
            };
            let c = db.candidates.get_mut(id).unwrap();
            if let Some(check) = &mut c.check {
                if outcome.is_err() || phase == Phase::Removed {
                    check.verified = false;
                }
            }
            c.phase = phase;
            c.intent = None;
            c.revision = db.revision;
            c.detail = outcome
                .as_ref()
                .err()
                .cloned()
                .or_else(|| c.conflict.as_ref().map(|x| x.detail.clone()))
                .unwrap_or_default();
            db.integrating.remove(id);
            if matches!(intent.op, Operation::Build) && phase == Phase::Inspectable {
                dispatch = crate::verification::targets::Trigger::candidate(db, id);
            }
            Ok(outcome)
        });
        if !owns {
            return saved?;
        }
        // On save failure the durable intent remains available for recovery.
        active.remove(id);
        if saved.is_err() {
            core.db.lock().map_err(err)?.integrating.remove(id);
        }
        drop(active);
        drop(queue);
        core.resume_queue();
        saved??;
        if let Some(trigger) = dispatch {
            trigger.dispatch(core, &std::sync::atomic::AtomicBool::new(false));
        }
        Ok(())
    }
}

#[cfg(all(test, not(feature = "webview")))]
mod integration_operations {
    use super::*;
    use crate::{
        commands::{apply, Action},
        completion::{self, Evidence, Suite},
        core::{Core, Host},
        state::{Db, Job, Project},
        Result,
    };
    use std::{fs, sync::Arc, thread, time::Duration};

    struct Fixture {
        _home: tempfile::TempDir,
        core: Host,
        lead: String,
        workers: Vec<String>,
    }
    impl Fixture {
        fn new() -> Self {
            let (mut db, lead, workers) = crate::review::panel::tests::integration_repairs(true);
            db.version = 1;
            db.projects[0].common = "repo/.git".into();
            db.projects[0].root = "repo".into();
            let accepted = db.update(&workers[0], "Accepted", "").unwrap();
            accepted.accepted_revision = Some("e".repeat(40));
            accepted.evidence = Some(Evidence {
                head: "e".repeat(40),
                snapshot: "checked".into(),
                committed: true,
                files: vec!["a.txt".into()],
                ..Default::default()
            });
            db.update(&workers[1], "Review", "").unwrap().session = Some("session".into());
            let home = tempfile::tempdir().unwrap();
            let core = Arc::new(Core {
                dir: home.path().to_owned(),
                db: db.into(),
                app: Default::default(),
                active: Default::default(),
                git: Default::default(),
                queue: Default::default(),
                checking: Default::default(),
            });
            Self {
                _home: home,
                core,
                lead,
                workers,
            }
        }

        fn selected(&self) -> Result<(String, u64)> {
            let id = select(&self.core, &self.lead, &self.workers)?;
            let revision = self.core.db.lock().unwrap().candidates[&id].revision;
            Ok((id, revision))
        }

        fn capturing(&self) -> Result<(String, Intent)> {
            let (id, revision) = self.selected()?;
            start(&self.core, &id, revision, Operation::Capture)?;
            let intent = self.core.db.lock().unwrap().candidates[&id]
                .intent
                .clone()
                .unwrap();
            Ok((id, intent))
        }
    }

    #[test]
    fn old_profile_and_concurrent_starts_preserve_jobs_on_restart() -> Result<()> {
        let f = Fixture::new();
        let core = &f.core;
        let worker = f.workers[0].clone();
        let original = core.db.lock().unwrap().clone();
        let before = original.job(&worker)?.accepted_revision.clone();
        let mut legacy = serde_json::to_value(&original).unwrap();
        legacy.as_object_mut().unwrap().remove("candidates");
        fs::write(core.dir.join("state.json"), legacy.to_string()).unwrap();
        assert!(Db::open(&core.dir)?.candidates.is_empty());
        assert!(select(core, &f.lead, &f.workers[..1]).is_err());
        let (id, revision) = f.selected()?;
        let draft = Db::open(&core.dir)?;
        assert_eq!(draft.candidates[&id].phase, Phase::Selected);
        assert!(draft.candidates[&id].intent.is_none());
        assert!(start(core, &id, revision - 1, Operation::Capture).is_err());
        let begin = || start(core, &id, revision, Operation::Capture);
        let successful_starts = thread::scope(|s| {
            let a = s.spawn(begin);
            let b = s.spawn(begin);
            [a, b]
                .into_iter()
                .map(|t| t.join().unwrap())
                .filter(Result::is_ok)
                .count()
        });
        assert_eq!(successful_starts, 1);
        assert_eq!(core.active.lock().unwrap().len(), 1);
        let persisted: Db =
            serde_json::from_slice(&fs::read(core.dir.join("state.json")).unwrap()).unwrap();
        assert_eq!(persisted.candidates[&id].phase, Phase::Capturing);
        let intent = persisted.candidates[&id].intent.as_ref().unwrap();
        let db = Db::open(&core.dir)?;
        assert_eq!(db.candidates[&id].phase, Phase::Interrupted);
        assert!(db.candidates[&id].intent.is_none());
        assert!(db.integrating.is_empty());
        assert_eq!(db.job(&worker)?.accepted_revision, before);
        assert_eq!(db.jobs.len(), original.jobs.len());
        assert_eq!(db.job(&f.lead)?.state, original.job(&f.lead)?.state);
        assert!(!core.dir.join("wt").exists());
        finish(core, &id, intent, Ok(()))?;
        assert_eq!(
            core.db.lock().unwrap().candidates[&id].phase,
            Phase::Combining
        );
        Ok(())
    }

    #[test]
    fn slots_are_shared_with_workers_and_suites_across_projects() -> Result<()> {
        let f = Fixture::new();
        let core = &f.core;
        let (id, revision) = f.selected()?;
        {
            let mut d = core.db.lock().unwrap();
            d.projects[0].limit = 1;
            d.projects.push(Project {
                id: "other".into(),
                limit: 4,
                ..Default::default()
            });
            for project in ["fruit", "other"] {
                d.jobs.push(Job {
                    id: project.into(),
                    project: project.into(),
                    state: "Queued".into(),
                    ..Default::default()
                });
            }
            for i in 0..4 {
                d.jobs.push(Job {
                    id: i.to_string(),
                    project: "other".into(),
                    state: "Running".into(),
                    ..Default::default()
                });
            }
        }
        assert!(start(core, &id, revision, Operation::Capture).is_err());
        core.db.lock().unwrap().jobs.pop();
        start(core, &id, revision, Operation::Capture)?;
        let intent = {
            let mut d = core.db.lock().unwrap();
            assert_eq!(d.next(), None);
            d.jobs.pop();
            assert_eq!(d.next().as_deref(), Some("other"));
            d.jobs.push(Job {
                id: "suite".into(),
                project: "fruit".into(),
                state: "Review".into(),
                ..Default::default()
            });
            d.candidates[&id].intent.clone().unwrap()
        };
        let reason = completion::start_suite(core, "suite", Suite::Cargo, "", "").unwrap_err();
        assert!(reason.contains("limit"));
        core.db.lock().unwrap().jobs.retain(|j| j.state != "Queued");
        finish(core, &id, &intent, Err("Cannot capture".into())).unwrap_err();
        let db = core.db.lock().unwrap();
        assert_eq!(db.candidates[&id].phase, Phase::Failed);
        assert!(db.candidates[&id].detail.contains("Cannot capture"));
        Ok(())
    }

    #[test]
    fn capture_excludes_mutations_then_releases_sources_and_invalidates_old_drafts() -> Result<()> {
        let f = Fixture::new();
        let core = &f.core;
        let (other, revision) = f.selected()?;
        let (id, intent) = f.capturing()?;
        assert!(start(core, &other, revision, Operation::Capture).is_err());
        let worker = f.workers[1].clone();
        for action in [
            Action::Archive { id: worker.clone() },
            Action::Remove { id: worker.clone() },
            Action::Archive { id: f.lead.clone() },
            Action::Reply {
                id: worker.clone(),
                text: "correct this".into(),
            },
        ] {
            assert!(apply(core.clone(), action)
                .unwrap_err()
                .contains("integration"));
        }
        assert!(
            crate::artifacts::cleanup::change(core, &worker, "turn", true)
                .unwrap_err()
                .contains("integration")
        );
        assert!(crate::artifacts::cleanup::project::transfer_one(
            core,
            &worker,
            &"a".repeat(32),
            true
        )
        .unwrap_err()
        .contains("integration"));
        core.stop(&id)?;
        assert!(finish(core, &id, &intent, Ok(())).is_err());
        assert_eq!(
            core.db.lock().unwrap().candidates[&id].phase,
            Phase::Stopped
        );
        for _ in 0..2 {
            apply(core.clone(), Action::Archive { id: worker.clone() })?;
        }
        assert!(start(core, &other, revision, Operation::Capture).is_err());
        Ok(())
    }

    #[test]
    fn archive_and_admission_have_only_one_winner() -> Result<()> {
        let f = Fixture::new();
        let core = &f.core;
        let (id, revision) = f.selected()?;
        let worker = f.workers[1].clone();
        let barrier = std::sync::Barrier::new(2);
        let (started, archived) = thread::scope(|s| {
            let a = s.spawn(|| {
                barrier.wait();
                start(core, &id, revision, Operation::Capture)
            });
            barrier.wait();
            let b = apply(core.clone(), Action::Archive { id: worker.clone() });
            (a.join().unwrap(), b)
        });
        assert_ne!(started.is_ok(), archived.is_ok());
        assert_eq!(
            core.db.lock().unwrap().job(&worker)?.archived,
            archived.is_ok()
        );
        if started.is_ok() {
            let intent = core.db.lock().unwrap().candidates[&id]
                .intent
                .clone()
                .unwrap();
            finish(core, &id, &intent, Ok(()))?;
        }
        Ok(())
    }

    #[test]
    fn automatic_recovery_cannot_consume_permission_while_reserved() -> Result<()> {
        use crate::artifacts::{cleanup, Report};
        let f = Fixture::new();
        let core = &f.core;
        let worker = &f.workers[0];
        let policy = cleanup::project::automatic::Policy::new(false);
        core.change(|d| {
            d.projects[0].auto_files = Some(policy.clone());
            d.jobs
                .iter_mut()
                .find(|j| j.id == *worker)
                .unwrap()
                .observations
                .push(Report {
                    attempt: "turn".into(),
                    complete: true,
                    succeeded: true,
                    auto_files: Some(policy),
                    ..Default::default()
                });
            Ok(())
        })?;
        let (id, intent) = f.capturing()?;
        let _ = cleanup::after_accept(core, worker);
        assert!(core.db.lock().unwrap().job(worker)?.observations[0]
            .auto_files
            .is_some());
        finish(core, &id, &intent, Ok(()))?;
        cleanup::after_accept(core, worker)?;
        assert!(core.db.lock().unwrap().job(worker)?.observations[0]
            .auto_files
            .is_none());
        Ok(())
    }

    #[test]
    fn stale_finish_cannot_consume_a_new_intent_or_publish_changed_inputs() -> Result<()> {
        let f = Fixture::new();
        let core = &f.core;
        let (id, intent) = f.capturing()?;
        let mut stale = intent.clone();
        stale.id = "expired".into();
        assert!(finish(core, &id, &stale, Ok(())).is_err());
        assert!(core.active.lock().unwrap().contains_key(&id));
        let mut stale = intent.clone();
        stale.revision -= 1;
        assert!(finish(core, &id, &stale, Ok(())).is_err());
        assert!(core.active.lock().unwrap().contains_key(&id));
        core.change(|db| {
            db.jobs
                .iter_mut()
                .find(|j| j.id == f.workers[1])
                .unwrap()
                .event += 1;
            Ok(())
        })?;
        assert!(finish(core, &id, &intent, Ok(())).is_err());
        assert!(core.active.lock().unwrap().is_empty());
        let db = Db::open(&core.dir)?;
        assert_eq!(db.candidates[&id].phase, Phase::Stale);
        assert!(!db.candidates[&id].detail.is_empty());
        Ok(())
    }

    #[test]
    fn save_failures_never_leak_slots_or_controls() -> Result<()> {
        let f = Fixture::new();
        let core = &f.core;
        let (id, revision) = f.selected()?;
        let backup = core.dir.join("state.previous.json");
        fs::create_dir(&backup).unwrap();
        assert!(start(core, &id, revision, Operation::Capture).is_err());
        assert!(core.active.lock().unwrap().is_empty());
        assert!(core.db.lock().unwrap().integrating.is_empty());
        fs::remove_dir(&backup).unwrap();
        start(core, &id, revision, Operation::Capture)?;
        let intent = core.db.lock().unwrap().candidates[&id]
            .intent
            .clone()
            .unwrap();
        fs::remove_file(&backup).unwrap();
        fs::create_dir(&backup).unwrap();
        assert!(finish(core, &id, &intent, Ok(())).is_err());
        assert!(core.active.lock().unwrap().is_empty());
        assert!(core.db.lock().unwrap().integrating.is_empty());
        assert_eq!(
            Db::open(&core.dir)?.candidates[&id].phase,
            Phase::Interrupted
        );
        Ok(())
    }

    #[test]
    fn failed_queue_save_still_stops_and_drains_capture_before_close_returns() -> Result<()> {
        close_during_capture(true)
    }

    #[test]
    fn close_cancels_work_and_waits_for_release() -> Result<()> {
        close_during_capture(false)
    }

    fn close_during_capture(fail_save: bool) -> Result<()> {
        let f = Fixture::new();
        let core = &f.core;
        let (id, intent) = f.capturing()?;
        let backup = core.dir.join("state.previous.json");
        if fail_save {
            core.change(|d| {
                d.jobs.push(Job {
                    id: "queued".into(),
                    project: "fruit".into(),
                    state: "Queued".into(),
                    ..Default::default()
                });
                Ok(())
            })?;
            fs::remove_file(&backup).unwrap();
            fs::create_dir(&backup).unwrap();
        }
        let flag = core.active.lock().unwrap()[&id].stop.clone();
        let host = core.clone();
        let close = thread::spawn(move || crate::native::close(&host));
        for _ in 0..200 {
            if flag.load(std::sync::atomic::Ordering::Acquire) || close.is_finished() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(flag.load(std::sync::atomic::Ordering::Acquire));
        assert!(!close.is_finished());
        if fail_save {
            fs::remove_dir(&backup).unwrap();
        }
        assert!(finish(core, &id, &intent, Ok(())).is_err());
        assert_eq!(close.join().unwrap().is_err(), fail_save);
        assert!(core.active.lock().unwrap().is_empty());
        assert_eq!(
            core.db.lock().unwrap().candidates[&id].phase,
            Phase::Stopped
        );
        assert!(f.selected().is_err());
        Ok(())
    }
}
