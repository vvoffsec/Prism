//! Human decisions apply to the combined hunks at one original path position.
//! Keep the original per-reviewer evidence in its round, including any hold.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Confirm { complementary: bool, tests: bool },
    Exclude { independent: bool },
    Reopen,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub round: String,
    pub position: usize,
    pub snapshot: String,
    pub action: Action,
}

#[cfg(not(feature = "webview"))]
pub use native::*;

#[cfg(not(feature = "webview"))]
mod native {
    use super::{Action, Decision};
    use crate::{
        integration::{checks, Candidate, Phase, Sharing},
        review::{self, panel::Round},
        state::{Db, Job},
        Result,
    };
    use std::collections::{BTreeMap, BTreeSet};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Status {
        Open,
        Changed,
        Confirmed,
        Excluded,
    }

    pub struct Finding<'a> {
        pub round: &'a str,
        pub position: usize,
        pub path: &'a str,
        // Reviewer job ID links to its full reply. None means manual inspection.
        pub votes: Vec<(&'a str, Option<&'a str>)>,
        pub status: Status,
        pub shared: bool,
        pub tests: bool,
    }

    fn round<'a>(db: &'a Db, c: &Candidate) -> Result<&'a Round> {
        db.job(&c.lead)?
            .round
            .as_ref()
            .ok_or_else(|| "Missing original review.".into())
    }

    pub fn list<'a>(db: &'a Db, c: &'a Candidate) -> Result<Vec<Finding<'a>>> {
        c.validate_sources(db)?;
        let round = round(db, c)?;
        let checkout = c
            .checkout
            .as_ref()
            .ok_or("Inspect the combined checkout first.")?;
        let complete = round.complete();
        let held = independent_work(db, c);
        let mut rows = Vec::new();
        for (position, path) in round.paths().iter().enumerate() {
            let votes: Vec<_> = round
                .members
                .iter()
                .map(|id| (id.as_str(), round.vote(id, position)))
                .collect();
            let file = checkout.files.get(path);
            // An explicit held proposal can still flag a prose concern even
            // when no reviewer selected a structured remedy.
            if file.is_none()
                && votes.iter().all(|(_, v)| *v == Some("keep"))
                && held
                    .as_ref()
                    .is_ok_and(|paths| !paths.contains(path.as_str()))
            {
                continue;
            }
            let mut row = Finding {
                round: &c.lead,
                position,
                path,
                votes,
                shared: file.is_some_and(|f| f.workers.len() > 1),
                tests: file.is_some_and(|f| f.tests),
                status: if file.is_some() {
                    Status::Changed
                } else {
                    Status::Open
                },
            };
            if let Some(d) = c.decisions.get(&position) {
                if let Ok(status) = validate(c, &row, d, complete) {
                    if status != Status::Excluded || held.is_ok() {
                        row.status = status;
                    }
                }
            }
            rows.push(row);
        }
        Ok(rows)
    }

    fn validate(c: &Candidate, row: &Finding, d: &Decision, complete: bool) -> Result<Status> {
        let checkout = c.checkout.as_ref().ok_or("Missing checkout.")?;
        if d.round != row.round
            || d.position != row.position
            || d.snapshot.is_empty()
            || d.snapshot != checkout.snapshot
        {
            return Err("Review the current combined diff again.".into());
        }
        match d.action {
            Action::Confirm {
                complementary,
                tests,
            } => {
                let file = checkout
                    .files
                    .get(row.path)
                    .ok_or("No combined hunks to confirm.")?;
                if file.workers.is_empty() || row.shared && !complementary || row.tests && !tests {
                    return Err("Confirm shared hunks and test changes explicitly.".into());
                }
                let mut selected = None;
                for worker in &file.workers {
                    let scope = c
                        .scopes
                        .iter()
                        .find(|s| s.worker == *worker)
                        .ok_or("Unknown contributor.")?;
                    let key = scope
                        .paths
                        .iter()
                        .zip(&scope.remedies)
                        .find_map(|(path, key)| (path == row.path).then_some(key.as_str()))
                        .ok_or("Missing approved remedy.")?;
                    if !key.starts_with("fix:")
                        || selected.is_some_and(|old| old != key)
                        || !row.votes.iter().any(|(_, v)| *v == Some(key))
                        || !scope.manual
                            && (!complete || !row.votes.iter().all(|(_, v)| *v == Some(key)))
                    {
                        return Err("Resolve competing or unapproved remedies first.".into());
                    }
                    selected = Some(key);
                }
                Ok(Status::Confirmed)
            }
            Action::Exclude { independent } => {
                if !independent
                    || !complete
                    || checkout.files.contains_key(row.path)
                    || c.scopes.iter().any(|s| {
                        s.paths.iter().any(|p| p.eq_ignore_ascii_case(row.path))
                            || row.votes.iter().any(|(_, v)| {
                                v.is_some_and(|vote| s.remedies.iter().any(|key| key == vote))
                            })
                    })
                {
                    return Err(
                        "Only an unrelated finding with known scope can be excluded.".into(),
                    );
                }
                Ok(Status::Excluded)
            }
            Action::Reopen => Ok(Status::Open),
        }
    }

    // Check the entire remaining scope, not just the path displayed in the row.
    fn independent_work<'a>(db: &'a Db, c: &Candidate) -> Result<BTreeSet<&'a str>> {
        let mut held = BTreeSet::new();
        let lead = db.job(&c.lead)?;
        let round = round(db, c)?;
        let overlaps = |path: &str, key: &str| {
            c.scopes.iter().any(|s| {
                s.paths.iter().any(|p| p.eq_ignore_ascii_case(path))
                    || s.remedies.iter().any(|k| k == key)
            })
        };
        if lead.state == "Proposed" {
            for task in &lead.plan.as_ref().ok_or("Missing held proposals.")?.tasks {
                let proposal = round.proposal(&task.prompt).ok_or("Unknown held scope.")?;
                if !task.after.is_empty() || proposal.iter().any(|&(p, k)| overlaps(p, k)) {
                    return Err("Resolve held dependencies or overlapping proposals first.".into());
                }
                held.extend(proposal.into_iter().map(|(p, _)| p));
            }
        }
        for j in db.jobs.iter().filter(|j| {
            j.parent == c.lead && j.review.is_none() && !c.scopes.iter().any(|s| s.worker == j.id)
        }) {
            let scope = j
                .repair
                .as_deref()
                .ok_or("An omitted repair has unknown scope.")?;
            if scope.worker != j.id
                || scope.round != c.lead
                || scope.base != c.base
                || scope.original != c.original
                || scope.stamp(round, j)? != scope.approval
                || scope.paths.is_empty()
                || scope.paths.len() != scope.remedies.len()
                || !scope.after.is_empty()
                || !j.after.is_empty()
                || scope
                    .paths
                    .iter()
                    .zip(&scope.remedies)
                    .any(|(p, k)| overlaps(p, k))
            {
                return Err("An omitted repair overlaps or has unresolved dependencies.".into());
            }
            held.extend(scope.paths.iter().map(String::as_str));
        }
        Ok(held)
    }

    pub fn decide(db: &mut Db, id: &str, expected: u64, decision: Decision) -> Result<()> {
        let c = db.candidates.get(id).ok_or("Missing combination.")?;
        if db.verification.contains_key(&c.project) {
            return Err("Review the current verification evidence first.".into());
        }
        decide_inspected(db, id, expected, decision)
    }
    pub(crate) fn decide_inspected(
        db: &mut Db,
        id: &str,
        expected: u64,
        decision: Decision,
    ) -> Result<()> {
        let c = db.candidates.get(id).ok_or("Missing combination.")?;
        if c.id != id
            || c.revision != expected
            || c.intent.is_some()
            || c.phase != Phase::Inspectable
            || db.integrating.contains_key(id)
            || db.closing
        {
            return Err("Combination changed or busy. Inspect the current diff.".into());
        }
        let rows = list(db, c)?;
        let row = rows
            .iter()
            .find(|r| r.position == decision.position)
            .ok_or("Unknown finding.")?;
        if validate(c, row, &decision, round(db, c)?.complete())? == Status::Excluded {
            independent_work(db, c)?;
        }
        let c = db.candidates.get_mut(id).unwrap();
        if decision.action == Action::Reopen {
            c.decisions.remove(&decision.position);
        } else {
            c.decisions.insert(decision.position, decision);
        }
        c.revision = db.revision;
        Ok(())
    }

    fn dismissed(j: &Job, current: Option<&str>) -> Result<bool> {
        let record = j.review.as_ref().ok_or("Missing review record.")?;
        if j.live()
            || review::panel::recovery::uncertain(j)
            || matches!(
                j.state.as_str(),
                "Queued" | "Held" | "Waiting" | "Interrupted" | "Recovering"
            )
        {
            return Err("Resolve the pending review first.".into());
        }
        if record.decided.is_some() && record.disposition == "Dismissed" {
            return Ok(true);
        }
        // A decided request on a provably different patch still carries the
        // independent review obligation. It cannot veto the corrected patch.
        if record.disposition == "Changes requested"
            && j.state == "Answered"
            && record.decided.is_some()
            && !record.snapshot.is_empty()
            && current.is_some_and(|id| !id.is_empty() && id != record.snapshot)
        {
            return Ok(false);
        }
        if record.disposition == "Changes requested"
            || j.state == "Answered"
                && (record.decided.is_none() || record.disposition != "Approved")
        {
            return Err("Resolve the outstanding review decision first.".into());
        }
        Ok(false)
    }

    // Historical reviews must retain their original consent and scope even
    // after checkout removal or changes to the workers or test policy.
    fn combined_obligation(db: &Db, c: &Candidate, j: &Job) -> Result<bool> {
        let req = j
            .candidate
            .as_ref()
            .ok_or("Missing combined review identity.")?;
        let owner = db
            .candidates
            .get(&req.id)
            .ok_or("Unknown combined review identity.")?;
        let old = owner
            .checkout
            .as_ref()
            .ok_or("Missing reviewed checkout.")?;
        let current = c.checkout.as_ref().ok_or("Missing combined checkout.")?;
        let r = j.review.as_ref().ok_or("Missing combined review.")?;
        if owner.lead != c.lead
            || owner.original != c.original
            || owner.project != c.project
            || owner.base != c.base
            || j.project != c.project
            || j.base != c.base
            || old.tree.is_empty()
            || current.tree.is_empty()
            || r.snapshot.is_empty()
            || r.snapshot != old.snapshot
            || r.files.is_empty()
            || r.files.iter().any(|p| !old.files.contains_key(p))
            || !req.matches_source(owner)?
        {
            return Err("Unknown combined review identity or scope.".into());
        }
        let attempt = review::panel::recovery::consent(j)?;
        if review::integration::unsent_terminal(j)
            || !r.files.iter().any(|p| {
                c.scopes
                    .iter()
                    .any(|s| s.paths.iter().any(|path| path.eq_ignore_ascii_case(p)))
            })
        {
            return Ok(false);
        }
        if j.state != "Answered" || !attempt.sent || r.decided.is_none() {
            return Err("Resolve the pending combined review first.".into());
        }
        match r.disposition.as_str() {
            "Approved" | "Dismissed" => Ok(false),
            // A different commit or patch rendering can still be the same work.
            "Changes requested" if old.tree != current.tree => Ok(true),
            _ => Err("Resolve the outstanding combined review decision first.".into()),
        }
    }

    pub fn required(db: &Db, c: &Candidate) -> Result<bool> {
        let mut required = db.project(&c.project)?.require_review;
        for id in [&c.original, &c.lead]
            .into_iter()
            .chain(c.scopes.iter().map(|s| &s.worker))
        {
            required |= db
                .job(id)?
                .decision
                .as_ref()
                .is_some_and(|d| d.risk_level == "high" || d.needs_security_audit);
        }
        for j in &db.jobs {
            if j.parent == c.lead && (j.review.is_some() || j.candidate.is_some()) {
                required |= combined_obligation(db, c, j)?;
                continue;
            }
            let Some(r) = &j.review else { continue };
            if j.parent == c.original && r.round.is_empty() {
                // An untracked addition can acquire a new snapshot ID when
                // committed with the same content. Both IDs describe the base.
                let panel = round(db, c)?.snapshot_id();
                let current = if r.snapshot == panel {
                    Some(panel)
                } else {
                    db.job(&c.original)?
                        .evidence
                        .as_ref()
                        .filter(|e| e.committed && e.head == c.base && e.problem.is_empty())
                        .map(|e| e.snapshot.as_str())
                };
                required |= !dismissed(j, current)?;
            } else if c.scopes.iter().any(|s| s.worker == j.parent) {
                let current = c
                    .frozen
                    .iter()
                    .find(|f| f.worker == j.parent)
                    .map(|f| f.review_snapshot.as_str());
                required |= !dismissed(j, current)?;
            }
        }
        Ok(required)
    }

    // Only pass candidate readers with verified consent and route bindings.
    // Local declarations are keyed by contributing worker, never by file alone.
    pub fn coverage<'a>(
        db: &Db,
        c: &Candidate,
        readers: impl IntoIterator<Item = (&'a Job, &'a BTreeMap<String, String>)>,
    ) -> Result<BTreeSet<String>> {
        let checkout = c.checkout.as_ref().ok_or("Missing checkout.")?;
        let mut covered = BTreeSet::new();
        for (reader, names) in readers {
            if dismissed(reader, Some(&checkout.snapshot))?
                || reader.state != "Answered"
                || !reader.approved
            {
                continue;
            }
            let r = reader.review.as_ref().unwrap();
            let publisher = review::publisher(&reader.route, &r.reviewer_publisher);
            if reader.parent != c.lead
                || reader.project != c.project
                || reader.base != c.base
                || !r.round.is_empty()
                || r.snapshot != checkout.snapshot
                || publisher.is_empty()
                || publisher != r.reviewer_publisher
            {
                continue;
            }
            for path in &r.files {
                let file = checkout
                    .files
                    .get(path)
                    .ok_or("Review covers an unknown file.")?;
                let mut independent = !file.workers.is_empty();
                for id in &file.workers {
                    let author = db.job(id)?;
                    let name =
                        review::publisher(&author.route, names.get(id).map_or("", String::as_str));
                    independent &= !name.is_empty() && name != publisher;
                }
                if independent {
                    covered.insert(path.clone());
                }
            }
        }
        Ok(covered)
    }

    // This is a saved-state gate. Also inspect all live checkouts before each write.
    pub fn gate(db: &Db, c: &Candidate) -> Result<()> {
        if db.verification.contains_key(&c.project) {
            return Err("Review project verification before publication.".into());
        }
        requirements(db, c)
    }
    pub fn requirements(db: &Db, c: &Candidate) -> Result<()> {
        if db.candidates.get(&c.id) != Some(c) || c.sharing != Sharing::NeedsApproval {
            return Err("Combination changed or sharing is restricted.".into());
        }
        if !db.verification.contains_key(&c.project) {
            checks::passed(c, db.project(&c.project)?)?;
        }
        let rows = list(db, c)?;
        let files = &c.checkout.as_ref().unwrap().files;
        if files.is_empty()
            || rows
                .iter()
                .filter(|r| r.status == Status::Confirmed)
                .count()
                != files.len()
            || rows
                .iter()
                .any(|r| matches!(r.status, Status::Open | Status::Changed))
            || c.scopes.iter().any(|s| {
                s.paths.is_empty()
                    || s.paths.len() != s.remedies.len()
                    || s.paths.iter().any(|path| {
                        files
                            .get(path)
                            .is_none_or(|f| !f.workers.contains(&s.worker))
                    })
            })
        {
            return Err("Confirm each selected remedy and resolve open findings.".into());
        }
        independent_work(db, c)?;
        let mut readers = Vec::new();
        for j in &db.jobs {
            if let Some(request) = j.candidate.as_ref().filter(|r| r.id == c.id) {
                if review::integration::unsent_terminal(j) {
                    continue;
                }
                review::integration::validate(db, j)?;
                readers.push((j, &request.authors));
            }
        }
        let covered = coverage(db, c, readers)?;
        if required(db, c)? && covered.len() != files.len() {
            return Err(format!(
                "Independent approval needed for {} of {} files.",
                files.len() - covered.len(),
                files.len()
            ));
        }
        Ok(())
    }
}

#[cfg(all(test, not(feature = "webview")))]
pub(crate) mod integration_findings {
    use super::*;
    use crate::{
        integration::{
            capture::integration_capture::Fixture, checks::integration_checks::passing, Candidate,
            Sharing,
        },
        review::{panel::Round, Record},
        state::{Db, Job, Route},
        Result,
    };
    use std::collections::BTreeMap;

    fn job<'a>(db: &'a mut Db, id: &str) -> &'a mut Job {
        db.jobs.iter_mut().find(|j| j.id == id).unwrap()
    }

    fn stamp(db: &mut Db, c: &mut Candidate) -> Result<()> {
        let round = db.job(&c.lead)?.round.clone().unwrap();
        for s in &mut c.scopes {
            let worker = job(db, &s.worker);
            s.approval = s.stamp(&round, worker)?;
            worker.repair = Some(Box::new(s.clone()));
        }
        db.candidates.insert(c.id.clone(), c.clone());
        Ok(())
    }

    // Align the synthetic original panel with the two real Node repairs.
    fn prepared() -> Result<(Fixture, Candidate)> {
        let (f, mut c) = passing()?;
        f.core.change(|db| {
            c.sharing = Sharing::NeedsApproval;
            let lead = job(db, &c.lead);
            let mut data = serde_json::to_value(lead.round.as_ref().unwrap()).unwrap();
            data["paths"] = serde_json::json!(["left.cjs", "right.cjs", "c.txt"]);
            let mut round: Round = serde_json::from_value(data).unwrap();
            for votes in round.ballots.values_mut() {
                *votes = vec!["fix:left".into(), "fix:right".into(), "hold".into()];
            }
            lead.round = Some(round.clone());
            for j in &mut db.jobs {
                j.sharing = c.sharing;
                if let Some(record) = &mut j.review {
                    record.files = round.paths().to_vec();
                }
            }
            for (s, key) in c.scopes.iter_mut().zip(["fix:left", "fix:right"]) {
                s.remedies = vec![key.into()];
                let worker = job(db, &s.worker);
                worker.prompt = format!(
                    "Severity: low\nFile: {}\n\nRemedies: {key}\nFix it.",
                    s.paths[0]
                );
                worker.route.model = "gpt-6-luna".into();
                worker.decision.as_mut().unwrap().route = worker.route.clone();
            }
            stamp(db, &mut c)
        })?;
        Ok((f, c))
    }

    const CONFIRM: Action = Action::Confirm {
        complementary: false,
        tests: false,
    };
    const EXCLUDE: Action = Action::Exclude { independent: true };

    fn act(db: &mut Db, c: &mut Candidate, position: usize, action: Action) -> Result<()> {
        let decision = Decision {
            round: c.lead.clone(),
            position,
            snapshot: c.checkout.as_ref().unwrap().snapshot.clone(),
            action,
        };
        decide(db, &c.id, c.revision, decision)?;
        *c = db.candidates[&c.id].clone();
        Ok(())
    }

    pub fn publishable() -> Result<(Fixture, Candidate)> {
        let (f, mut c) = prepared()?;
        for (i, action) in [CONFIRM, CONFIRM, EXCLUDE].into_iter().enumerate() {
            f.core.change(|db| act(db, &mut c, i, action))?;
        }
        gate(&f.core.db.lock().unwrap(), &c)?;
        Ok((f, c))
    }

    // These cases inspect only saved state. Clone it from a single offline
    // checkout and release the worktrees before exercising the gate.
    fn saved() -> Result<(Db, Candidate)> {
        static STATE: std::sync::OnceLock<Result<(Db, Candidate)>> = std::sync::OnceLock::new();
        STATE
            .get_or_init(|| {
                let (f, c) = publishable()?;
                let db = f.core.db.lock().unwrap().clone();
                Ok((db, c))
            })
            .clone()
    }

    #[test]
    fn partial_result_preserves_holds_and_never_schedules_a_reader() -> Result<()> {
        let (f, mut c) = prepared()?;
        let mut db = f.core.db.lock().unwrap().clone();
        let original_ballots = db.job(&c.lead)?.round.as_ref().unwrap().ballots.clone();
        let jobs = serde_json::to_vec(&db.jobs).unwrap();
        let rows = list(&db, &c)?;
        assert_eq!(rows[0].status, Status::Changed);
        assert_eq!(rows[2].status, Status::Open);
        assert_eq!(rows[2].votes.len(), 3);
        assert!(rows[2]
            .votes
            .iter()
            .all(|(id, v)| original_ballots[*id][2] == "hold" && *v == Some("hold")));
        assert!(!required(&db, &c)?);
        assert!(gate(&db, &c).is_err());
        db.revision += 1;
        let stale = c.clone();
        act(&mut db, &mut c, 0, CONFIRM)?;
        assert!(act(&mut db, &mut stale.clone(), 1, CONFIRM).is_err());
        assert!(gate(&db, &stale).is_err());
        db.revision += 1;
        act(&mut db, &mut c, 1, CONFIRM)?;
        let before_exclusion = gate(&db, &c);
        assert!(before_exclusion.is_err());
        assert!(act(&mut db, &mut c, 2, Action::Exclude { independent: false }).is_err());
        let overlapping_exclusion = act(&mut db, &mut c, 0, EXCLUDE);
        assert!(overlapping_exclusion.is_err());
        db.revision += 1;
        act(&mut db, &mut c, 2, EXCLUDE)?;
        let reopened: Db = serde_json::from_slice(&serde_json::to_vec(&db).unwrap()).unwrap();
        let independent_exclusion = gate(&reopened, &reopened.candidates[&c.id]);
        assert!(independent_exclusion.is_ok(), "{independent_exclusion:?}");
        let rows = list(&db, &c)?;
        assert_eq!(rows[0].status, Status::Confirmed);
        assert_eq!(rows[2].status, Status::Excluded);
        let saved_ballots = db.job(&c.lead)?.round.as_ref().unwrap().ballots.clone();
        assert_eq!(original_ballots, saved_ballots);
        assert_eq!(jobs, serde_json::to_vec(&db.jobs).unwrap());
        assert!(f.core.active.lock().unwrap().is_empty());
        db.revision += 1;
        act(&mut db, &mut c, 0, Action::Reopen)?;
        assert_eq!(list(&db, &c)?[0].status, Status::Changed);
        assert!(gate(&db, &c).is_err());
        Ok(())
    }

    #[test]
    fn exclusions_recheck_dependencies_scope_and_missing_or_prose_votes() -> Result<()> {
        let (db, mut c) = saved()?;
        let mut missing = c.clone();
        let mut changed = db.clone();
        let scope = &mut missing.scopes[1];
        scope.paths.push("left.cjs".into());
        scope.remedies.push("fix:left".into());
        let worker = job(&mut changed, &scope.worker);
        worker.prompt =
            "Severity: low\nFile: right.cjs\nFile: left.cjs\n\nRemedies: fix:right fix:left\nBoth."
                .into();
        worker.fix_paths = scope.paths.clone();
        stamp(&mut changed, &mut missing)?;
        assert!(
            gate(&changed, &missing).is_err(),
            "The second worker never changed left.cjs"
        );
        let mut changed = db.clone();
        let task = &mut job(&mut changed, &c.lead).plan.as_mut().unwrap().tasks[0];
        task.after.push(99);
        assert!(gate(&changed, &c).is_err());
        let mut changed = db.clone();
        let task = &mut job(&mut changed, &c.lead).plan.as_mut().unwrap().tasks[0];
        task.prompt = "Unknown scope".into();
        assert!(gate(&changed, &c).is_err());
        let mut changed = db.clone();
        let task = &mut job(&mut changed, &c.lead).plan.as_mut().unwrap().tasks[0];
        task.prompt =
            "Severity: low\nFile: c.txt\nFile: left.cjs\n\nRemedies: hold hold\nTogether.".into();
        assert!(gate(&changed, &c).is_err());
        for vote in ["fix:left", "prose", "missing"] {
            let mut changed = db.clone();
            let round = job(&mut changed, &c.lead).round.as_mut().unwrap();
            let reader = round.members[0].clone();
            match vote {
                "prose" => round.record(&reader, "Also check the fallback."),
                "missing" => {
                    round.ballots.remove(&reader);
                }
                key => round.ballots.get_mut(&reader).unwrap()[2] = key.into(),
            }
            stamp(&mut changed, &mut c)?;
            if vote != "fix:left" {
                let rows = list(&changed, &c)?;
                assert!(rows[2]
                    .votes
                    .iter()
                    .any(|(id, v)| *id == reader && v.is_none()));
            }
            assert!(gate(&changed, &c).is_err(), "{vote}");
        }
        // Unanimous "keep" does not silently close a held proposal arising
        // from prose. The original path position and human action still matter.
        let mut changed = db.clone();
        let round = job(&mut changed, &c.lead).round.as_mut().unwrap();
        for votes in round.ballots.values_mut() {
            votes[2] = "keep".into();
        }
        c.decisions.remove(&2);
        stamp(&mut changed, &mut c)?;
        assert!(
            gate(&changed, &c).is_err(),
            "The held proposal still needs a decision"
        );
        changed.revision += 1;
        act(&mut changed, &mut c, 2, EXCLUDE)?;
        gate(&changed, &c)?;
        Ok(())
    }

    #[test]
    fn explicit_shared_hunk_and_test_confirmation_and_all_contributor_independence() -> Result<()> {
        let (mut db, mut c) = saved()?;
        c.decisions.clear();
        let right = &mut c.scopes[1];
        right.manual = true;
        right.paths.push("left.cjs".into());
        right.remedies.push("fix:left".into());
        let worker = job(&mut db, &right.worker);
        worker.fix_paths.clear();
        worker.prompt = "Severity: low\nFile: right.cjs\nFile: left.cjs\n\nRemedies: fix:right fix:left\nComplementary.".into();
        let file = c
            .checkout
            .as_mut()
            .unwrap()
            .files
            .get_mut("left.cjs")
            .unwrap();
        file.workers.push(right.worker.clone());
        file.tests = true;
        stamp(&mut db, &mut c)?;
        db.revision += 1;
        for (complementary, tests) in [(false, true), (true, false)] {
            assert!(act(
                &mut db,
                &mut c,
                0,
                Action::Confirm {
                    complementary,
                    tests
                }
            )
            .is_err());
        }
        act(
            &mut db,
            &mut c,
            0,
            Action::Confirm {
                complementary: true,
                tests: true,
            },
        )?;
        assert_eq!(list(&db, &c)?[0].status, Status::Confirmed);
        let mut reader = Job {
            parent: c.lead.clone(),
            project: c.project.clone(),
            base: c.base.clone(),
            approved: true,
            state: "Answered".into(),
            route: Route {
                model: crate::quota::GEMINI.into(),
                ..Default::default()
            },
            review: Some(Record {
                files: vec!["left.cjs".into()],
                snapshot: c.checkout.as_ref().unwrap().snapshot.clone(),
                decided: Some(10),
                disposition: "Approved".into(),
                reviewer_publisher: "Google".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let names = BTreeMap::new();
        let count =
            |db: &Db, reader: &Job| coverage(db, &c, [(reader, &names)]).map(|paths| paths.len());
        assert_eq!(count(&db, &reader)?, 1);
        reader
            .review
            .as_mut()
            .unwrap()
            .files
            .push("right.cjs".into());
        assert_eq!(count(&db, &reader)?, 2);
        let worker = &c.scopes[1].worker;
        job(&mut db, worker).route.local = true;
        assert_eq!(count(&db, &reader)?, 0);
        job(&mut db, worker).route = reader.route.clone();
        assert_eq!(count(&db, &reader)?, 0);
        job(&mut db, worker).route = Route {
            model: "gpt-6-luna".into(),
            ..Default::default()
        };
        reader.approved = false;
        assert_ne!(count(&db, &reader), Ok(2));
        reader.approved = true;
        reader.review.as_mut().unwrap().snapshot = "stale".into();
        assert_ne!(count(&db, &reader), Ok(2));
        reader.review.as_mut().unwrap().snapshot = c.checkout.as_ref().unwrap().snapshot.clone();
        reader.review.as_mut().unwrap().disposition = "Changes requested".into();
        assert!(count(&db, &reader).is_err());
        reader.state = "Running".into();
        reader.review.as_mut().unwrap().disposition = "Approved".into();
        assert!(count(&db, &reader).is_err());
        Ok(())
    }

    #[test]
    fn corrected_patch_keeps_the_obligation_without_the_old_veto() -> Result<()> {
        let (f, c) = publishable()?;
        let mut db = f.core.db.lock().unwrap().clone();
        let current = crate::review::diff::checked(&f.wt(0), &c.base)?.id;
        let mut reader = Job {
            parent: c.scopes[0].worker.clone(),
            project: c.project.clone(),
            state: "Answered".into(),
            approved: true,
            review: Some(Record {
                disposition: "Changes requested".into(),
                decided: Some(10),
                snapshot: "older".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut fresh = reader.clone();
        fresh.review.as_mut().unwrap().snapshot = current.clone();
        fresh.review.as_mut().unwrap().disposition = "Approved".into();
        db.jobs.push(reader.clone());
        assert!(required(&db, &c)?);
        assert!(gate(&db, &c).is_err());
        db.jobs.push(fresh);
        assert!(required(&db, &c)?);
        assert!(
            gate(&db, &c).is_err(),
            "Worker approval is not combined coverage"
        );
        db.jobs.pop();
        db.jobs.pop();
        for snapshot in [current, String::new()] {
            reader.review.as_mut().unwrap().snapshot = snapshot;
            db.jobs.push(reader.clone());
            assert!(required(&db, &c).is_err());
            db.jobs.pop();
        }
        reader.parent = c.original.clone();
        let panel = db.job(&c.lead)?.round.as_ref().unwrap();
        let original = db
            .job(&panel.members[0])?
            .review
            .as_ref()
            .unwrap()
            .snapshot
            .clone();
        job(&mut db, &c.original)
            .evidence
            .as_mut()
            .unwrap()
            .snapshot = "committed".into();
        for snapshot in [original, "committed".into(), "older".into()] {
            reader.review.as_mut().unwrap().snapshot = snapshot.clone();
            db.jobs.push(reader.clone());
            if snapshot == "older" {
                assert!(required(&db, &c)?);
                job(&mut db, &c.original).evidence = None;
                assert!(required(&db, &c).is_err());
            } else {
                assert!(required(&db, &c).is_err());
            }
            db.jobs.pop();
        }
        Ok(())
    }

    #[test]
    fn rebuilding_cannot_drop_a_review_or_reuse_old_coverage() -> Result<()> {
        use crate::review::integration::{
            integration_reader::{gemini, ready},
            preview,
        };
        use crate::state::id;
        let (f, c, mut snap) = ready()?;
        let mut db = f.core.db.lock().unwrap().clone();
        let request = |db: &Db,
                       owner: &Candidate,
                       snap: &crate::review::diff::Snapshot,
                       paths: &[usize]|
         -> Result<Job> {
            let mut j = preview(
                db,
                owner,
                snap,
                &paths.iter().copied().collect(),
                "Check fixes",
                &gemini(),
            )?;
            j.approved = true;
            j.prompt.clear();
            Ok(j)
        };
        let answer = |mut j: Job, disposition: &str| {
            j.attempt.as_mut().unwrap().sent = true;
            j.state = "Answered".into();
            j.session = Some(id());
            let r = j.review.as_mut().unwrap();
            r.decided = Some(10);
            r.disposition = disposition.into();
            j
        };
        let fresh = request(&db, &c, &snap, &[0, 1])?;
        // A new commit and changed Git patch formatting can describe the same tree.
        let mut prior = c.clone();
        prior.id = id();
        snap.id = "a".repeat(64);
        let old = prior.checkout.as_mut().unwrap();
        old.commit = "b".repeat(40);
        old.snapshot = snap.id.clone();
        db.candidates.insert(prior.id.clone(), prior.clone());
        let earlier = request(&db, &prior, &snap, &[0])?;
        for j in [&earlier, &fresh] {
            db.jobs.push(j.clone());
            assert!(gate(&db, &c).is_err(), "pending");
            for state in ["Failed", "Stopped"] {
                let last = db.jobs.last_mut().unwrap();
                last.state = state.into();
                last.attempt.as_mut().unwrap().sent = false;
                gate(&db, &c)?;
                db.jobs.last_mut().unwrap().attempt.as_mut().unwrap().sent = true;
                assert!(gate(&db, &c).is_err(), "uncertain {state}");
            }
            db.jobs.pop();
            for disposition in ["Approved", "Dismissed"] {
                db.jobs.push(answer(j.clone(), disposition));
                assert!(!required(&db, &c)?);
                gate(&db, &c)?;
                db.jobs.pop();
            }
            db.jobs.push(answer(j.clone(), "Changes requested"));
            db.jobs.push(answer(fresh.clone(), "Approved"));
            assert!(gate(&db, &c).is_err(), "same tree veto");
            db.jobs.pop();
            db.jobs.pop();
        }

        // A corrected tree still needs new approval of every combined path.
        prior.checkout.as_mut().unwrap().tree = "c".repeat(40);
        db.candidates.insert(prior.id.clone(), prior.clone());
        let veto = request(&db, &prior, &snap, &[0])?;
        let approval = request(&db, &prior, &snap, &[0, 1])?;
        db.jobs.push(answer(veto, "Changes requested"));
        assert!(required(&db, &c)?);
        assert!(gate(&db, &c).is_err());
        db.jobs.push(answer(approval, "Approved"));
        assert!(gate(&db, &c).is_err(), "prior coverage is not transferable");
        db.jobs.push(answer(fresh, "Approved"));
        gate(&db, &c)?;
        db.jobs.pop();
        db.jobs.pop();
        let mut disjoint = c.clone();
        disjoint.scopes.remove(0);
        disjoint.checkout.as_mut().unwrap().files.remove("left.cjs");
        assert!(!required(&db, &disjoint)?);
        let mut damaged = db.clone();
        damaged
            .jobs
            .last_mut()
            .unwrap()
            .review
            .as_mut()
            .unwrap()
            .files
            .clear();
        assert!(required(&damaged, &disjoint).is_err());
        db.candidates
            .get_mut(&prior.id)
            .unwrap()
            .checkout
            .as_mut()
            .unwrap()
            .snapshot
            .clear();
        assert!(required(&db, &c).is_err());
        db.candidates.remove(&prior.id);
        assert!(required(&db, &c).is_err());
        Ok(())
    }

    #[test]
    fn recovering_request_blocks_despite_full_approval() -> Result<()> {
        let (mut db, c) = saved()?;
        let mut pending = Job {
            parent: c.scopes[0].worker.clone(),
            project: c.project.clone(),
            state: "Recovering".into(),
            review: Some(Record::default()),
            ..Default::default()
        };
        db.jobs.push(pending.clone());
        assert!(required(&db, &c).is_err());
        pending.parent = c.lead.clone();
        pending.base = c.base.clone();
        let approved = Job {
            approved: true,
            state: "Answered".into(),
            route: Route {
                model: crate::quota::GEMINI.into(),
                ..Default::default()
            },
            review: Some(Record {
                files: vec!["left.cjs".into(), "right.cjs".into()],
                snapshot: c.checkout.as_ref().unwrap().snapshot.clone(),
                decided: Some(10),
                disposition: "Approved".into(),
                reviewer_publisher: "Google".into(),
                ..Default::default()
            }),
            ..pending.clone()
        };
        let names = BTreeMap::new();
        assert_eq!(coverage(&db, &c, [(&approved, &names)])?.len(), 2);
        assert!(coverage(&db, &c, [(&approved, &names), (&pending, &names)]).is_err());
        pending.state = "Answered".into();
        let record = pending.review.as_mut().unwrap();
        record.decided = Some(10);
        record.disposition = "Changes requested".into();
        record.snapshot = "older".into();
        assert_eq!(
            coverage(&db, &c, [(&approved, &names), (&pending, &names)])?.len(),
            2
        );
        Ok(())
    }

    #[test]
    fn publication_rechecks_sharing_policy_reviews_and_suite() -> Result<()> {
        let (db, mut c) = saved()?;
        for sharing in [Sharing::Unknown, Sharing::LocalOnly] {
            let mut changed = db.clone();
            let mut private = c.clone();
            private.sharing = sharing;
            job(&mut changed, &c.original).sharing = sharing;
            changed.candidates.insert(c.id.clone(), private.clone());
            assert!(gate(&changed, &private).is_err());
        }
        let mut changed = db.clone();
        let mut stale = c.clone();
        stale.check.as_mut().unwrap().count = 0;
        changed.candidates.insert(c.id.clone(), stale.clone());
        assert!(gate(&changed, &stale).is_err());
        let mut changed = db.clone();
        let mut stale = c.clone();
        stale.checkout.as_mut().unwrap().snapshot = "other".into();
        stale.check.as_mut().unwrap().command.snapshot = "other".into();
        changed.candidates.insert(c.id.clone(), stale.clone());
        assert!(gate(&changed, &stale).is_err());
        for id in [&c.original, &c.scopes[1].worker] {
            let mut changed = db.clone();
            let decision = db.job(&c.scopes[0].worker)?.decision.clone().unwrap();
            job(&mut changed, id).decision = Some(decision);
            job(&mut changed, id).decision.as_mut().unwrap().risk_level = "high".into();
            assert!(required(&changed, &c)?);
            assert!(gate(&changed, &c).is_err());
            let decision = job(&mut changed, id).decision.as_mut().unwrap();
            decision.risk_level = "low".into();
            decision.needs_security_audit = true;
            assert!(required(&changed, &c)?);
        }
        let mut db = db;
        db.jobs.push(Job {
            parent: c.lead.clone(),
            project: c.project.clone(),
            state: "Queued".into(),
            review: Some(Record::default()),
            ..Default::default()
        });
        assert!(
            gate(&db, &c).is_err(),
            "Do not ignore an unbound review of the combination."
        );
        db.jobs.last_mut().unwrap().parent = c.scopes[0].worker.clone();
        for state in ["Queued", "Held", "Running", "Answered"] {
            db.jobs.last_mut().unwrap().state = state.into();
            assert!(gate(&db, &c).is_err());
        }
        let review = db.jobs.last_mut().unwrap().review.as_mut().unwrap();
        review.disposition = "Changes requested".into();
        review.decided = Some(10);
        assert!(gate(&db, &c).is_err());
        db.jobs
            .last_mut()
            .unwrap()
            .review
            .as_mut()
            .unwrap()
            .disposition = "Approved".into();
        assert!(required(&db, &c)?);
        assert!(gate(&db, &c).is_err());
        db.jobs
            .last_mut()
            .unwrap()
            .review
            .as_mut()
            .unwrap()
            .disposition = "Dismissed".into();
        gate(&db, &c)?;
        db.projects[0].require_review = true;
        c.require_review = true;
        db.candidates.insert(c.id.clone(), c.clone());
        assert!(required(&db, &c)?);
        assert!(gate(&db, &c).is_err());
        Ok(())
    }
}
