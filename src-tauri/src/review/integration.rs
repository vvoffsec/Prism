//! One explicit review of selected combined hunks. The durable request
//! identifies the bytes to regenerate, never another copy of the patch.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    pub criteria: String,
    pub digest: String,
    pub authors: BTreeMap<String, String>,
    pub publishers: BTreeMap<String, BTreeSet<String>>,
    source: String,
    revision: u64,
}

impl Request {
    pub(crate) fn matches(&self, text: &str) -> bool {
        !text.is_empty() && format!("{:x}", Sha256::digest(text)) == self.digest
    }
}

#[cfg(not(feature = "webview"))]
pub use native::*;

#[cfg(not(feature = "webview"))]
mod native {
    use super::*;
    use crate::{
        core::{Core, Host},
        err, git,
        integration::{checks, Candidate, Phase, Sharing},
        review::{
            diff::Snapshot,
            panel::{
                self,
                recovery::{consent, Attempt},
            },
            publisher, weights, Record,
        },
        routing::{self, LocalWorkers},
        state::{id, now, Db, Job, Route},
        Result,
    };
    use std::sync::atomic::AtomicBool;

    // A newer test or human disposition does not change a completed review.
    // Bind the immutable inputs, contributor routes (in the scope approvals)
    // and combined checkout independently of the operation revision.
    fn source(c: &Candidate) -> Result<String> {
        let bytes = serde_json::to_vec(&(
            &c.original,
            &c.events,
            &c.scopes,
            &c.frozen,
            &c.checkout,
            c.sharing,
            c.routing_revision,
            c.require_review,
            c.suite,
        ))
        .map_err(err)?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    impl Request {
        pub(crate) fn matches_source(&self, c: &Candidate) -> Result<bool> {
            Ok(self.id == c.id && self.source == source(c)?)
        }
    }

    fn declarations(
        db: &Db,
        c: &Candidate,
        paths: &[String],
        names: &BTreeMap<String, String>,
    ) -> Result<(BTreeMap<String, String>, BTreeMap<String, BTreeSet<String>>)> {
        let checkout = c.checkout.as_ref().ok_or("Missing combined checkout.")?;
        let mut authors = BTreeMap::new();
        let mut publishers = BTreeMap::new();
        for path in paths {
            let file = checkout.files.get(path).ok_or("Unknown combined path.")?;
            if file.workers.is_empty() || publishers.contains_key(path) {
                return Err("Missing contributors or duplicate path.".into());
            }
            let mut set = BTreeSet::new();
            for worker in &file.workers {
                if !c
                    .scopes
                    .iter()
                    .any(|s| s.worker == *worker && s.paths.contains(path))
                {
                    return Err("Unknown contributor.".into());
                }
                let route = &db.job(worker)?.route;
                let name = publisher(route, names.get(worker).map_or("", String::as_str));
                authors.insert(worker.clone(), name.clone());
                set.insert(name);
            }
            publishers.insert(path.clone(), set);
        }
        Ok((authors, publishers))
    }

    pub fn preview(
        db: &Db,
        c: &Candidate,
        snap: &Snapshot,
        selected: &BTreeSet<usize>,
        criteria: &str,
        route: &Route,
    ) -> Result<Job> {
        preview_with_publishers(db, c, snap, selected, criteria, route, &BTreeMap::new(), "")
    }

    pub fn preview_with_publishers(
        db: &Db,
        c: &Candidate,
        snap: &Snapshot,
        selected: &BTreeSet<usize>,
        criteria: &str,
        route: &Route,
        names: &BTreeMap<String, String>,
        reviewer: &str,
    ) -> Result<Job> {
        if db.candidates.get(&c.id) != Some(c) {
            return Err("Combination changed. Inspect it again.".into());
        }
        let (files, prompt) = snap.packet(selected, criteria)?;
        let (authors, publishers) = declarations(db, c, &files, names)?;
        let request = Request {
            id: c.id.clone(),
            revision: c.revision,
            source: source(c)?,
            criteria: criteria.into(),
            digest: format!("{:x}", Sha256::digest(&prompt)),
            authors,
            publishers,
        };
        let mut reader = Job {
            id: id(),
            parent: c.lead.clone(),
            project: c.project.clone(),
            base: c.base.clone(),
            sharing: c.sharing.restrict(criteria),
            route: route.clone(),
            title: "Combined fixes review".into(),
            state: "Queued".into(),
            at: now(),
            candidate: Some(Box::new(request)),
            prompt,
            review: Some(Record {
                snapshot: snap.id.clone(),
                files,
                created: now(),
                reviewer_publisher: publisher(route, reviewer),
                ..Default::default()
            }),
            ..Default::default()
        };
        reader.attempt = Some(Attempt::approved(&reader)?);
        validate(db, &reader)?;
        panel::cached_usage(db, route)?;
        Ok(reader)
    }

    pub fn validate(db: &Db, reader: &Job) -> Result<()> {
        let req = reader
            .candidate
            .as_deref()
            .ok_or("Missing combination ID.")?;
        let r = reader.review.as_ref().ok_or("Missing combined review.")?;
        let c = db.candidates.get(&req.id).ok_or("Missing combination.")?;
        let project = db.project(&reader.project)?;
        let attempt = consent(reader)?;
        let completed = reader.state == "Answered";
        if c.phase != Phase::Inspectable
            || (!completed
                && (c.intent.is_some()
                    || db.integrating.contains_key(&c.id)
                    || c.revision != req.revision))
            || reader.project != c.project
            || reader.parent != c.lead
            || reader.base != c.base
            || reader.sharing != c.sharing.restrict(&req.criteria)
            || reader.planner
            || reader.round.is_some()
            || reader.decision.is_some()
            || reader.repair.is_some()
            || !reader.fix_paths.is_empty()
            || !reader.after.is_empty()
            || !reader.memory.is_empty()
            || reader.followup.is_some()
            || !r.round.is_empty()
            || !r.author_publisher.is_empty()
            || r.files.is_empty()
            || r.snapshot.is_empty()
            || c.checkout.as_ref().is_none_or(|o| o.snapshot != r.snapshot)
            || !req.matches_source(c)?
            || req.criteria.trim().is_empty()
            || req.criteria.len() > 4000
            || !reader.prompt.is_empty() && !req.matches(&reader.prompt)
            || !reader.approved && (reader.prompt.is_empty() || reader.state != "Queued")
            || completed
                && (!attempt.sent
                    || reader
                        .session
                        .as_ref()
                        .is_none_or(|id| uuid::Uuid::parse_str(id).is_err()))
        {
            return Err("Combined review changed. Preview the current selection again.".into());
        }
        c.validate_sources(db)?;
        let (authors, publishers) = declarations(db, c, &r.files, &req.authors)?;
        let route = &reader.route;
        if authors != req.authors
            || publishers != req.publishers
            || r.reviewer_publisher != publisher(route, &r.reviewer_publisher)
        {
            return Err("Combined publisher declarations changed.".into());
        }
        let mut ai = false;
        let mut local = reader.sharing != Sharing::NeedsApproval
            || routing::local_only(&req.criteria)
            || routing::local_only(&reader.prompt);
        for id in [&c.original, &c.lead]
            .into_iter()
            .chain(c.scopes.iter().map(|s| &s.worker))
        {
            let author = db.job(id)?;
            ai |= panel::restricted(db, project, author, &req.criteria);
            local |= panel::local_only(db, author);
            if author.route.local
                && (weights(&author.route).is_none_or(str::is_empty)
                    || weights(&author.route) == weights(route))
            {
                return Err("Local work needs a qualified reviewer with different weights.".into());
            }
        }
        if route.local {
            if project.routing.current.local_workers == LocalWorkers::Off
                || !db.profiles.iter().any(|p| p.route == *route)
                || !db.qualified(route)
                || weights(route).is_none_or(str::is_empty)
                || route.cli() != "codex"
            {
                return Err(
                    "Enable a different local model with a passing capability test.".into(),
                );
            }
        } else {
            if local {
                return Err("Hosted review is blocked. Independent approval needs a different qualified local model.".into());
            }
            panel::allowed_host(db, route)?;
        }
        ai |= crate::state::is_ai(&reader.prompt);
        if ai && (r.reviewer_publisher == "Anthropic" || authors.values().any(|p| p == "Anthropic"))
        {
            return Err("Claude is excluded for AI work.".into());
        }
        route.validate(ai, false)
    }

    pub fn packet(core: &Core, reader: &Job) -> Result<String> {
        checked_packet(core, reader, &AtomicBool::new(false))
    }

    pub(crate) fn checked_packet(core: &Core, reader: &Job, stop: &AtomicBool) -> Result<String> {
        let c = {
            let db = core.db.lock().map_err(err)?;
            validate(&db, reader)?;
            db.candidates[&reader.candidate.as_ref().unwrap().id].clone()
        };
        let req = reader.candidate.as_ref().unwrap();
        let r = reader.review.as_ref().unwrap();
        let snap = checks::inspect(core, &c, stop)?;
        let paths: BTreeSet<_> = r.files.iter().collect();
        let selected = snap
            .files
            .iter()
            .enumerate()
            .filter_map(|(i, f)| paths.contains(&f.path).then_some(i))
            .collect();
        let (files, text) = snap.packet(&selected, &req.criteria)?;
        if files != r.files || !req.matches(&text) {
            return Err("Combined packet changed. Preview again.".into());
        }
        Ok(text)
    }

    // Keep the history of a failed launch. Only an intact, unsent approval
    // with no review decision can be replaced by a new confirmation.
    pub(crate) fn unsent_terminal(reader: &Job) -> bool {
        matches!(reader.state.as_str(), "Failed" | "Stopped")
            && reader.candidate.is_some()
            && reader
                .review
                .as_ref()
                .is_some_and(|r| r.decided.is_none() && r.disposition.is_empty())
            && consent(reader).is_ok_and(|a| !a.sent)
    }

    pub fn enqueue(core: &Host, preview: &Job) -> Result<String> {
        if preview.approved
            || preview.session.is_some()
            || preview.state != "Queued"
            || consent(preview)?.sent
            || packet(core, preview)? != preview.prompt
        {
            return Err("Confirm a fresh combined review preview.".into());
        }
        let (id, added) = core.change(|db| {
            validate(db, preview)?;
            if db.closing {
                return Err("Prism is closing.".into());
            }
            let r = preview.review.as_ref().unwrap();
            let req = preview.candidate.as_ref().unwrap();
            // Retire queued approvals for an older candidate revision in
            // the same transaction. Never touch active or uncertain work.
            let stale: Vec<_> = db
                .jobs
                .iter()
                .filter(|j| {
                    j.candidate
                        .as_ref()
                        .is_some_and(|old| old.id == req.id && old.revision != req.revision)
                        && matches!(j.state.as_str(), "Queued" | "Held" | "Waiting")
                        && consent(j).is_ok_and(|a| !a.sent)
                })
                .map(|j| j.id.clone())
                .collect();
            for id in stale {
                db.update(&id, "Stopped", "Replaced by a fresh review approval")?;
            }
            for prior in &db.jobs {
                let Some(old) = &prior.candidate else {
                    continue;
                };
                if old.id == req.id
                    && !unsent_terminal(prior)
                    && old.digest == req.digest
                    && old.criteria == req.criteria
                    && old.source == req.source
                    && old.authors == req.authors
                    && prior.route == preview.route
                    && prior.base == preview.base
                    && prior.review.as_ref().is_some_and(|p| {
                        p.files == r.files
                            && p.snapshot == r.snapshot
                            && p.reviewer_publisher == r.reviewer_publisher
                    })
                {
                    validate(db, prior)?;
                    return Ok((prior.id.clone(), false));
                }
            }
            panel::cached_usage(db, &preview.route)?;
            if db.job(&preview.id).is_ok() || r.decided.is_some() || !r.disposition.is_empty() {
                return Err("Review already exists or has a decision.".into());
            }
            let mut job = preview.clone();
            job.prompt = String::new();
            job.event = db.revision;
            job.approved = true;
            db.jobs.push(job);
            Ok((preview.id.clone(), true))
        })?;
        if added {
            core.pump()?;
        }
        Ok(id)
    }

    // Navigation only. An unavailable predecessor cannot suppress any paths.
    // The suite currently records no file-level failure attribution.
    pub fn suggest(
        db: &Db,
        c: &Candidate,
        snap: &Snapshot,
        failing: &BTreeSet<String>,
    ) -> BTreeSet<usize> {
        let previous = db
            .candidates
            .values()
            .filter(|p| {
                p.lead == c.lead
                    && p.base == c.base
                    && p.revision < c.revision
                    && p.checkout.is_some()
            })
            .max_by_key(|p| p.revision);
        let diff = previous.and_then(|p| {
            let a = &p.checkout.as_ref()?.tree;
            let b = &c.checkout.as_ref()?.tree;
            if ![a, b]
                .iter()
                .all(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return None;
            }
            git::Git::new(&c.root, &AtomicBool::new(false))
                .text(&["diff", "--no-renames", "--name-only", "-z", a, b, "--"])
                .ok()
        });
        let changed = diff
            .as_ref()
            .map(|d| d.split_terminator('\0').collect::<BTreeSet<_>>());
        snap.files
            .iter()
            .enumerate()
            .filter_map(|(i, f)| {
                let shared = c
                    .checkout
                    .as_ref()
                    .and_then(|o| o.files.get(&f.path))
                    .is_some_and(|file| file.workers.len() > 1);
                (shared
                    || failing.contains(&f.path)
                    || changed.as_ref().is_none_or(|d| d.contains(f.path.as_str())))
                .then_some(i)
            })
            .collect()
    }
}

#[cfg(all(test, not(feature = "webview")))]
pub(crate) mod integration_reader {
    use super::*;
    use crate::{
        chat::Chat,
        err, git,
        integration::{
            capture::integration_capture::Fixture,
            findings::{self, integration_findings::publishable},
            merge::{self, integration_merge::combine},
            Candidate, Sharing,
        },
        review::{diff::Snapshot, panel::recovery},
        state::{id, now, Db, Job, Route},
        Result,
    };
    use std::{collections::BTreeMap, fs};

    pub fn gemini() -> Route {
        Route {
            model: crate::quota::GEMINI.into(),
            ..Default::default()
        }
    }

    // No CLI can start. Exercise the durable dispatch boundary directly.
    pub fn ready() -> Result<(Fixture, Candidate, Snapshot)> {
        let (f, c) = publishable()?;
        f.core.change(|d| {
            d.projects[0].limit = 0;
            Ok(())
        })?;
        let snap = merge::inspect(&f.core, &c)?;
        Ok((f, c, snap))
    }

    fn begin(f: &Fixture, reader: &Job) -> Result<()> {
        git::add(
            &f.repo,
            &f.core.wt(&reader.id)?,
            &reader.branch(),
            &reader.base,
        )?;
        f.core.change(|db| {
            db.update(&reader.id, "Running", "")?.session = Some(id());
            Ok(())
        })
    }

    fn reopen(f: &Fixture) -> Result<()> {
        *f.core.db.lock().unwrap() = Db::open(&f.core.dir)?;
        recovery::restart(&f.core)
    }

    #[test]
    fn paused_rollback_checks_for_transcripts_before_resume_or_supersession() -> Result<()> {
        let dir = tempfile::tempdir().map_err(err)?;
        let home = dir.path();
        fs::create_dir(home.join("chats")).map_err(err)?;
        let mut db = Db {
            version: 1,
            auto_resume: true,
            ..Default::default()
        };
        let mut cases = Vec::new();
        for state in ["Held", "Waiting", "Failed", "Stopped"] {
            for receipt in [false, true] {
                let mut reader = Job {
                    id: id(),
                    state: state.into(),
                    reset: Some(1),
                    approved: true,
                    candidate: Some(Box::new(Request {
                        id: id(),
                        criteria: "Check".into(),
                        digest: "digest".into(),
                        authors: Default::default(),
                        publishers: Default::default(),
                        revision: 1,
                        source: "source".into(),
                    })),
                    review: Some(Default::default()),
                    ..Default::default()
                };
                reader.attempt = Some(recovery::Attempt::approved(&reader)?);
                if receipt {
                    let chat = serde_json::json!({"entries":[{"id":id(),"kind":"user","status":"completed","text":"Check","detail":"","at":now()}],"cut":false});
                    fs::write(
                        home.join("chats").join(format!("{}.json", reader.id)),
                        serde_json::to_vec(&chat).unwrap(),
                    )
                    .map_err(err)?;
                }
                cases.push((reader.id.clone(), state, receipt));
                db.jobs.push(reader);
            }
        }
        db.save(home)?;
        let mut opened = Db::open(home)?;
        for (id, state, receipt) in &cases {
            let job = opened.job(id)?;
            if *receipt {
                assert_eq!(job.state, "Recovering", "rollback from {state}");
                assert!(!unsent_terminal(job));
                assert!(opened.queue_hold(id, false).is_err());
            } else {
                assert_eq!(&job.state, state);
                assert_eq!(unsent_terminal(job), matches!(*state, "Stopped" | "Failed"));
            }
        }
        opened.wake(2);
        for (id, state, receipt) in cases {
            if receipt {
                assert_eq!(opened.job(&id)?.state, "Recovering");
            } else if state == "Waiting" {
                assert_eq!(opened.job(&id)?.state, "Queued");
            }
        }
        Ok(())
    }

    #[test]
    fn newer_receipt_beats_unsent_state_without_synthesis() -> Result<()> {
        let (f, c, snap) = ready()?;
        let core = &f.core;
        let db = || core.db.lock().unwrap().clone();
        let request =
            |criteria: &str| preview(&db(), &c, &snap, &[0, 1].into(), criteria, &gemini());
        let initial = db().jobs.len();
        let mut navigation = db();
        let mut previous = c.clone();
        previous.id = id();
        previous.revision -= 1;
        navigation.candidates.insert(previous.id.clone(), previous);
        assert_eq!(
            suggest(&navigation, &c, &snap, &["left.cjs".into()].into()),
            [0].into()
        );
        let mut shared = c.clone();
        shared
            .checkout
            .as_mut()
            .unwrap()
            .files
            .get_mut("right.cjs")
            .unwrap()
            .workers
            .push(f.workers[0].clone());
        assert_eq!(
            suggest(&navigation, &shared, &snap, &BTreeSet::new()),
            [1].into()
        );
        let reader = request("Check both")?;
        let again = request("Check both")?;
        assert_eq!(initial, db().jobs.len());
        assert!(core.active.lock().unwrap().is_empty());
        let key = enqueue(core, &reader)?;
        assert_eq!(key, enqueue(core, &again)?);
        assert!(findings::gate(&db(), &c).is_err());
        let old = db();
        begin(&f, &reader)?;
        core.before_send(&reader, &Default::default())?;
        assert!(core.before_send(&reader, &Default::default()).is_err());
        let mut chat = Chat::default();
        let entry = |kind: &str, text: &str| serde_json::json!({"id":id(),"kind":kind,"status":"completed","text":text,"detail":"","at":now()});
        chat.entries = serde_json::from_value(serde_json::json!([
            entry("user", &reader.prompt),
            entry("assistant", "Looks good.")
        ]))
        .unwrap();
        let sent = db().job(&key)?.clone();
        let mut failed = db();
        failed.update(&key, "Failed", "No receipt")?;
        assert!(
            findings::gate(&failed, &c).is_err(),
            "A missing answer may already have been billed."
        );
        chat.mark_test_review(&sent)?;
        let file = core.chat_path(&key)?;
        fs::create_dir_all(file.parent().unwrap()).map_err(err)?;
        fs::write(&file, serde_json::to_vec(&chat).unwrap()).map_err(err)?;
        for state in ["Queued", "Held", "Waiting"] {
            let mut rollback = old.clone();
            rollback.update(&key, state, "")?;
            rollback.save(&core.dir)?;
            reopen(&f)?;
            let latest = db();
            let restored = latest.job(&key)?;
            assert_eq!(restored.state, "Answered", "rollback from {state}");
            assert_eq!(restored.session, sent.session);
            assert!(restored.attempt.as_ref().unwrap().sent);
            chat.verified_review(restored)?;
            assert!(!unsent_terminal(restored));
        }
        chat.entries[0].text.push_str("different");
        assert!(chat.mark_test_review(db().job(&key)?).is_err());
        assert!(recovery::retry(core, &c.id, &key).is_err());
        assert_eq!(key, enqueue(core, &again)?);
        let additional_sends = db()
            .jobs
            .iter()
            .filter(|j| j.candidate.is_some() && (j.live() || j.state == "Queued"))
            .count();
        let synthesis_jobs = db().jobs[initial..].iter().filter(|j| j.planner).count();
        assert_eq!(additional_sends, 0);
        assert_eq!(synthesis_jobs, 0);
        let mut approved = db();
        let r = approved
            .update(&key, "Answered", "")?
            .review
            .as_mut()
            .unwrap();
        r.disposition = "Approved".into();
        r.decided = Some(now());
        approved
            .jobs
            .iter_mut()
            .find(|j| j.id == f.workers[0])
            .unwrap()
            .decision
            .as_mut()
            .unwrap()
            .needs_security_audit = true;
        findings::gate(&approved, &c)?;
        approved
            .jobs
            .last_mut()
            .unwrap()
            .candidate
            .as_mut()
            .unwrap()
            .digest
            .clear();
        assert!(findings::gate(&approved, &c).is_err());
        let other = request("Check just the interface")?;
        assert_ne!(key, enqueue(core, &other)?);
        Ok(())
    }

    #[test]
    fn ambiguous_send_requires_one_explicit_retry_and_live_sources() -> Result<()> {
        let (f, c, snap) = ready()?;
        let core = &f.core;
        let request = |i| {
            preview(
                &core.db.lock().unwrap(),
                &c,
                &snap,
                &[i].into(),
                "Check each",
                &gemini(),
            )
        };
        let reader = request(0)?;
        let key = enqueue(core, &reader)?;
        let paused = enqueue(core, &request(1)?)?;
        core.change(|d| d.queue_hold(&paused, true))?;
        let before = core.db.lock().unwrap().clone();
        let file = core.chat_path(&key)?;
        fs::create_dir_all(file.parent().unwrap()).map_err(err)?;
        let chat = serde_json::json!({"entries":[{"id":id(),"kind":"user","status":"completed","text":reader.prompt,"detail":"","at":now()}],"cut":false});
        fs::write(&file, serde_json::to_vec(&chat).unwrap()).map_err(err)?;
        begin(&f, &reader)?;
        let mut swapped = reader.clone();
        swapped.prompt.push_str("changed");
        assert!(core.before_send(&swapped, &Default::default()).is_err());
        core.before_send(&reader, &Default::default())?;
        let db = || core.db.lock().unwrap().clone();
        for state in ["Queued", "Held", "Waiting"] {
            let mut rollback = before.clone();
            rollback.update(&key, state, "")?;
            rollback.save(&core.dir)?;
            reopen(&f)?;
            assert_eq!(db().jobs.iter().filter(|j| j.state == "Queued").count(), 0);
            assert!(file.exists());
            assert!(
                recovery::uncertain(db().job(&key)?),
                "rollback from {state}"
            );
        }
        assert_eq!(db().job(&key)?.state, "Interrupted");
        assert!(recovery::retry(core, &c.lead, &key).is_err());
        recovery::retry(core, &c.id, &key)?;
        assert!(recovery::retry(core, &c.id, &key).is_err());
        assert_eq!(db().job(&paused)?.state, "Held");
        assert_eq!(db().jobs.iter().filter(|j| j.state == "Queued").count(), 1);
        core.change(|db| {
            db.update(&key, "Running", "")?;
            Ok(())
        })?;
        f.write(0, "left.cjs", "edited after preview\n");
        assert!(core.before_send(&reader, &Default::default()).is_err());
        assert!(!db().job(&key)?.attempt.as_ref().unwrap().sent);
        Ok(())
    }

    #[test]
    fn fresh_approval_replaces_only_proven_unsent_requests() -> Result<()> {
        let (f, mut c, snap) = ready()?;
        let core = &f.core;
        let db = || core.db.lock().unwrap().clone();
        let request = |c: &Candidate, route: &Route| {
            preview(&db(), c, &snap, &[0].into(), "Check bounds", route)
        };
        let obsolete = enqueue(core, &request(&c, &gemini())?)?;
        core.change(|db| {
            let d = c.decisions[&0].clone();
            findings::decide(db, &c.id, c.revision, d)?;
            c = db.candidates[&c.id].clone();
            Ok(())
        })?;
        let fresh = enqueue(core, &request(&c, &gemini())?)?;
        assert_ne!(fresh, obsolete);
        assert_ne!(db().job(&obsolete)?.state, "Queued");
        core.change(|db| {
            db.update(&fresh, "Failed", "Not delivered")?;
            Ok(())
        })?;
        let replacement = enqueue(core, &request(&c, &gemini())?)?;
        assert_ne!(fresh, replacement);
        assert_eq!(db().jobs.iter().filter(|j| j.state == "Queued").count(), 1);
        let claude = Route {
            model: crate::quota::CLAUDE.into(),
            ..Default::default()
        };
        let switched = enqueue(core, &request(&c, &claude)?)?;
        assert_ne!(switched, replacement);
        let mut approved = db();
        for id in [&switched, &replacement] {
            let job = approved.update(id, "Answered", "")?;
            job.session = Some(crate::state::id());
            job.attempt.as_mut().unwrap().sent = true;
            let r = job.review.as_mut().unwrap();
            r.decided = Some(now());
            r.disposition = "Approved".into();
        }
        findings::gate(&approved, &c)?;
        Ok(())
    }

    #[test]
    fn compact_request_rebuilds_near_limit_packet_and_rejects_drift() -> Result<()> {
        let f = Fixture::pair()?;
        let marker = "unique-review-only-bytes";
        f.write(0, "a.txt", &format!("{marker}{}\n", "x".repeat(94 * 1024)));
        f.write(1, "b.txt", &format!("{}\n", "z".repeat(8 * 1024)));
        f.core.change(|db| {
            for j in &mut db.jobs {
                j.sharing = Sharing::NeedsApproval;
            }
            Ok(())
        })?;
        let c = combine(&f, &f.capture(&f.preview()?)?)?;
        let core = &f.core;
        let snap = merge::inspect(core, &c)?;
        let db = || core.db.lock().unwrap().clone();
        core.change(|d| {
            d.projects[0].limit = 0;
            Ok(())
        })?;
        let request = |selected| preview(&db(), &c, &snap, &selected, "Check limits", &gemini());
        assert!(request([0, 1].into()).is_err());
        let reader = request([0].into())?;
        assert!(reader.prompt.contains(marker));
        assert!(!reader.prompt.contains("b.txt"));
        let key = enqueue(core, &reader)?;
        let saved_db = fs::read_to_string(core.dir.join("state.json")).map_err(err)?;
        assert!(!saved_db.contains(marker));
        let opened = Db::open(&core.dir)?;
        let saved = opened.job(&key)?;
        assert!(saved.prompt.is_empty());
        assert_eq!(packet(core, saved)?, reader.prompt);
        assert_eq!(
            saved.candidate.as_ref().unwrap().digest,
            reader.candidate.as_ref().unwrap().digest
        );
        begin(&f, &reader)?;
        core.change(|d| {
            d.update(&key, "Running", "")?
                .candidate
                .as_mut()
                .unwrap()
                .digest
                .push('0');
            Ok(())
        })?;
        assert!(core.before_send(&reader, &Default::default()).is_err());
        fs::write(c.checkout.as_ref().unwrap().path.join("a.txt"), "changed\n").map_err(err)?;
        assert!(enqueue(core, &reader).is_err());
        Ok(())
    }

    #[test]
    fn strictest_route_applies_even_when_only_hosted_hunks_selected() -> Result<()> {
        let (f, mut c, snap) = ready()?;
        let mut db = f.core.db.lock().unwrap().clone();
        let claude = Route {
            model: crate::quota::CLAUDE.into(),
            ..Default::default()
        };
        let request = |db: &Db, c: &Candidate, route: &Route| {
            preview(db, c, &snap, &[1].into(), "Review AI code", route)
        };
        assert!(request(&db, &c, &claude).is_err());
        let mut changed = request(&db, &c, &gemini())?;
        changed.route = claude;
        assert!(enqueue(&f.core, &changed).is_err());
        let engine = f.core.dir.join("llama-server.exe");
        fs::write(&engine, b"offline").map_err(err)?;
        let local = |model: &str| -> Result<Route> {
            let weights = f.core.dir.join(format!("{model}.gguf"));
            fs::write(&weights, format!("GGUF{model}")).map_err(err)?;
            let mut route = Route {
                model: model.into(),
                local: true,
                approved_non_claude: true,
                engine: Some(engine.clone()),
                weights: Some(weights),
                ..Default::default()
            };
            route.fingerprint = Some(crate::profiles::inspect(&route)?);
            Ok(route)
        };
        let qwen = local("qwen3")?;
        let different = local("other")?;
        let round = db.job(&c.lead)?.round.clone().unwrap();
        let s = &mut c.scopes[0];
        let worker = db.jobs.iter_mut().find(|j| j.id == s.worker).unwrap();
        worker.route = qwen.clone();
        worker.decision.as_mut().unwrap().route = qwen.clone();
        s.approval = s.stamp(&round, worker)?;
        worker.repair = Some(Box::new(s.clone()));
        db.candidates.insert(c.id.clone(), c.clone());
        db.projects[0].routing.current.local_workers = crate::routing::LocalWorkers::Rules;
        for model in [&qwen, &different] {
            db.profiles.push(crate::profiles::Profile {
                name: model.model.clone(),
                route: model.clone(),
            });
        }
        db.record_test(qwen.fingerprint.clone().unwrap(), None);
        assert!(request(&db, &c, &gemini()).is_err());
        assert!(request(&db, &c, &qwen).is_err());
        assert!(request(&db, &c, &different).is_err());
        db.record_test(different.fingerprint.clone().unwrap(), None);
        let unknown = request(&db, &c, &different)?;
        assert!(unknown.review.unwrap().reviewer_publisher.is_empty());
        let names = BTreeMap::from([(f.workers[0].clone(), "Qwen".into())]);
        let known = preview_with_publishers(
            &db,
            &c,
            &snap,
            &[0, 1].into(),
            "Check it",
            &different,
            &names,
            "Meta",
        )?;
        assert_eq!(
            known.candidate.as_ref().unwrap().authors[&f.workers[0]],
            "Alibaba"
        );
        let mut forged = known;
        forged.candidate.as_mut().unwrap().authors.clear();
        assert!(validate(&db, &forged).is_err());
        Ok(())
    }
}
