use super::{Check, Inventory, Kind, Stage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Profile {
    pub policy: u64,
    group_generations: BTreeMap<String, u64>,
    pub checks: BTreeMap<String, Selected>,
    pub protections: BTreeMap<String, Protection>,
    pub records: BTreeMap<String, Record>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Protection {
    pub paths: BTreeSet<String>,
    pub checks: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selected {
    pub check: Check,
    /// Git mode and blob ID only. Older profiles have the aggregate stamp.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inputs: BTreeMap<String, String>,
    // Only tracked file scopes can also cover their deepest owner.
    file_owners: BTreeSet<String>,
    pub generation: u64,
}

impl Inventory {
    pub(crate) fn runnable(&self, key: &str) -> Option<&Check> {
        let mut matches = self.checks.iter().filter(|c| c.key == key);
        let check = matches.next()?;
        (matches.next().is_none() && check.blocked.is_none() && !check.setup.is_empty())
            .then_some(check)
    }
}

impl Profile {
    pub(super) fn settings(&self) -> Self {
        Self {
            policy: self.policy,
            checks: self.checks.clone(),
            protections: self.protections.clone(),
            group_generations: self.group_generations.clone(),
            records: Default::default(),
        }
    }
    fn applicable_policy(&self, issue: &Issue) -> Vec<u64> {
        match issue {
            Issue::Protection(name) => self
                .group_generations
                .get(name)
                .copied()
                .into_iter()
                .collect(),
            Issue::Gap(root) => self
                .checks
                .values()
                .filter(|s| s.check.scope.contains(root) || s.file_owners.contains(root))
                .map(|s| s.generation)
                .collect(),
            Issue::TestChange(key) => self
                .checks
                .get(key)
                .map(|s| s.generation)
                .into_iter()
                .collect(),
        }
    }
    /// Only accept keys resolved against the inspected inventory. A profile-wide
    /// clock avoids keeping tombstones when a removed check is added again.
    pub fn apply(
        &mut self,
        inventory: &Inventory,
        keys: &[&str],
        protections: BTreeMap<String, Protection>,
    ) -> crate::Result<()> {
        let next = self
            .policy
            .checked_add(1)
            .ok_or("Policy generation exhausted.")?;
        let mut checks = BTreeMap::new();
        for &key in keys {
            let check = inventory
                .runnable(key)
                .filter(|_| !checks.contains_key(key))
                .ok_or("Unknown, blocked or ambiguous verification check.")?;
            let generation = self
                .checks
                .get(key)
                .filter(|s| s.check == *check)
                .map_or(next, |s| s.generation);
            checks.insert(
                key.to_owned(),
                Selected {
                    check: check.clone(),
                    inputs: inventory.inputs.get(key).cloned().unwrap_or_default(),
                    file_owners: check
                        .scope
                        .iter()
                        .filter(|scope| inventory.files.contains(*scope))
                        .filter_map(|path| inventory.owner(path))
                        .map(str::to_owned)
                        .collect(),
                    generation,
                },
            );
        }
        let mut groups = BTreeMap::new();
        for (name, group) in &protections {
            let unchanged = self.protections.get(name) == Some(group);
            if name.trim().is_empty()
                || group.paths.is_empty()
                || group.checks.is_empty()
                || !group.paths.is_subset(&inventory.files)
                || group.checks.iter().any(|k| !checks.contains_key(k))
            {
                return Err("Replace or retire missing paths and select approved checks for each protection.".into());
            }
            let stable = unchanged
                && group
                    .checks
                    .iter()
                    .all(|key| self.checks.get(key) == checks.get(key));
            groups.insert(
                name.clone(),
                if stable {
                    self.group_generations.get(name).copied().unwrap_or(next)
                } else {
                    next
                },
            );
        }
        if checks != self.checks || protections != self.protections {
            self.group_generations = groups;
            self.policy = next;
            self.checks = checks;
            self.protections = protections;
            let mut records = std::mem::take(&mut self.records);
            for rec in records.values_mut() {
                rec.decisions
                    .retain(|d| d.policy == self.applicable_policy(&d.issue));
            }
            self.records = records;
        }
        Ok(())
    }

    pub fn decision(&self, revision: &Revision, issue: Issue, evidence: &str) -> Decision {
        Decision {
            revision: revision.clone(),
            policy: self.applicable_policy(&issue),
            issue,
            evidence: evidence.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    Worker,
    Candidate,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    pub project: String,
    pub target: String,
    pub kind: Target,
    pub base: String,
    pub head: String,
    pub tree: String,
    pub patch: String,
    pub contributors: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proof {
    pub key: String,
    pub kind: Kind,
    pub generation: u64,
    pub definition: String,
    /// Digest of executable, versions, dependencies and relevant environment.
    pub runtime: String,
}
impl Selected {
    /// Comparing edited tests is safe to offer only when the selected
    /// runner, file set, configuration and dependencies are unchanged.
    pub(crate) fn comparison(&self, original: &Inventory) -> Option<(Check, Vec<String>)> {
        let key = &self.check.key;
        let check = original.runnable(key)?;
        if check == &self.check {
            return Some((check.clone(), Vec::new()));
        }
        let mut expected = self.check.clone();
        expected.setup.clone_from(&check.setup);
        let inputs = original.inputs.get(key)?;
        if *check != expected || !inputs.keys().eq(self.inputs.keys()) {
            return None;
        }
        let mut paths = Vec::new();
        for (path, identity) in inputs {
            if self.inputs[path] == *identity {
                continue;
            }
            let relative = if check.cwd == "." {
                path.as_str()
            } else {
                path.strip_prefix(&check.cwd)?.strip_prefix('/')?
            };
            let entry = match check.kind {
                Kind::Node => check
                    .argv
                    .iter()
                    .skip(2)
                    .any(|arg| arg.strip_prefix("./").unwrap_or(arg) == relative),
                Kind::Jest | Kind::Vitest | Kind::Playwright => {
                    let file = relative.rsplit('/').next()?;
                    (file.contains(".test.") || file.contains(".spec."))
                        && !file.contains(".config.")
                }
                _ => false,
            };
            if !entry {
                return None;
            }
            paths.push(path.clone());
        }
        (!paths.is_empty()).then(|| (check.clone(), paths))
    }

    pub fn proof(&self, runtime: &str) -> Proof {
        let bytes =
            serde_json::to_vec(&self.check).expect("Check contains only serializable fields");
        Proof {
            key: self.check.key.clone(),
            kind: self.check.kind,
            generation: self.generation,
            definition: format!("{:x}", Sha256::digest(bytes)),
            runtime: runtime.into(),
        }
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Passed,
    Failed,
    Flaky,
    Setup,
    #[default]
    Incomplete,
    Interrupted,
}

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub status: Status,
    pub passed: u32,
    pub failed: u32,
    pub skipped: u32,
    pub elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<(String, u32)>,
    /// Digests of uniquely identified executed tests, never the test titles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub identities: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultRow {
    pub proof: Proof,
    pub outcome: Outcome,
}

impl ResultRow {
    pub(super) fn failed(&self) -> bool {
        matches!(self.outcome.status, Status::Failed | Status::Flaky) || self.outcome.failed > 0
    }
    fn clean(&self) -> bool {
        self.outcome.status == Status::Passed
            && self.outcome.failed == 0
            && !self.proof.runtime.is_empty()
            && (self.outcome.passed > 0
                || matches!(
                    self.proof.kind,
                    Kind::CargoFmt | Kind::CargoCheck | Kind::Blood | Kind::NativeBuild
                ))
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Run {
    pub revision: Revision,
    /// Comparison is always on revision.base and never updates target evidence.
    pub original: bool,
    pub manual: bool,
    pub at: u64,
    pub results: Vec<ResultRow>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Failure {
    pub revision: Revision,
    pub first: ResultRow,
    pub retry: Option<ResultRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Issue {
    Gap(String),
    Protection(String),
    TestChange(String),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub revision: Revision,
    pub issue: Issue,
    pub policy: Vec<u64>,
    pub evidence: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    InvalidRevision,
    MissingProtection(String, String),
    NoSuite,
    Changed(String),
    Missing(String),
    Unsuccessful(String, Status),
    Failed(String),
    Review(Issue),
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Record {
    #[serde(default)]
    pub(crate) serial: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) observed_head: String,
    #[serde(skip)]
    pub diagnostics: BTreeMap<String, String>,
    pub history: VecDeque<Run>,
    pub current: BTreeMap<String, (Revision, ResultRow)>,
    pub originals: BTreeMap<String, (Revision, ResultRow)>,
    pub failures: Vec<Failure>,
    pub decisions: Vec<Decision>,
    pub corrections: BTreeMap<String, Revision>,
    /// Operation IDs of private locations still requiring cleanup.
    pub receipts: BTreeSet<String>,
}

impl Record {
    pub fn record(&mut self, mut run: Run) {
        self.serial = self.serial.saturating_add(1);
        // Only a revalidated target run supersedes evidence. Keep unresolved
        // failures even across a revert to an earlier head.
        if !run.original && !run.results.is_empty() {
            self.failures
                .retain(|f| f.revision == run.revision || f.retry.is_none());
            self.decisions.retain(|d| d.revision == run.revision);
            self.corrections.retain(|_, rev| *rev == run.revision);
            self.current.retain(|_, (rev, _)| *rev == run.revision);
        }
        for row in &mut run.results {
            let key = &row.proof.key;
            let entry = (run.revision.clone(), row.clone());
            row.outcome.identities = Vec::new();
            if run.original {
                // Failed or interrupted attempts remain in history. They must
                // never erase a comparable original and its unresolved review.
                let comparable = |(rev, row): &(Revision, ResultRow)| {
                    rev == &run.revision && row.clean() && !row.outcome.identities.is_empty()
                };
                if comparable(&entry) || !self.originals.get(key).is_some_and(comparable) {
                    self.originals.insert(key.clone(), entry);
                }
                continue;
            }
            self.current.insert(key.clone(), entry);
            let existing = self.failures.iter_mut().find(|f| {
                f.revision == run.revision && f.first.proof.definition == row.proof.definition
            });
            if row.failed() {
                if let Some(f) = existing {
                    f.retry = None;
                } else {
                    self.failures.push(Failure {
                        revision: run.revision.clone(),
                        first: row.clone(),
                        retry: None,
                    });
                }
            } else if run.manual && row.clean() {
                if let Some(f) = existing {
                    f.retry = Some(row.clone());
                }
            }
        }
        self.history.push_front(run);
        self.history.truncate(10);
    }

    pub fn correct_setup(&mut self, revision: &Revision, key: &str) -> bool {
        if !self.current.get(key).is_some_and(|(rev, row)| {
            rev == revision && row.outcome.status == Status::Setup && row.outcome.failed == 0
        }) {
            return false;
        }
        self.serial = self.serial.saturating_add(1);
        self.corrections.insert(key.into(), revision.clone());
        self.current.remove(key);
        true
    }

    pub fn acknowledge(&mut self, d: Decision) -> bool {
        if d.evidence.is_empty() || self.decisions.contains(&d) {
            return false;
        }
        self.serial = self.serial.saturating_add(1);
        self.decisions.push(d);
        true
    }
    pub fn undo(&mut self, d: &Decision) -> bool {
        let n = self.decisions.len();
        self.decisions.retain(|stored| stored != d);
        if self.decisions.len() != n {
            self.serial = self.serial.saturating_add(1);
            true
        } else {
            false
        }
    }

    /// Call with a fresh inventory, runtime digests and all current inspection
    /// requirements. The caller owns source validation and the inspected diff.
    pub fn gate(
        &self,
        profile: &Profile,
        revision: &Revision,
        stage: Stage,
        inventory: &Inventory,
        runtimes: &BTreeMap<String, String>,
        required: &[Decision],
    ) -> Vec<Reason> {
        let mut reasons = Vec::new();
        if inventory.head != revision.head
            || [
                &revision.project,
                &revision.target,
                &revision.base,
                &revision.head,
                &revision.tree,
                &revision.patch,
            ]
            .iter()
            .any(|s| s.is_empty())
        {
            reasons.push(Reason::InvalidRevision);
        }
        for (group, protection) in &profile.protections {
            for path in protection.paths.difference(&inventory.files) {
                reasons.push(Reason::MissingProtection(group.clone(), path.clone()));
            }
        }
        for failure in &self.failures {
            if failure.revision == *revision && failure.retry.is_none() {
                reasons.push(Reason::Failed(failure.first.proof.key.clone()));
            }
        }
        let mut suite = false;
        for (key, selected) in &profile.checks {
            let check = &selected.check;
            if stage == Stage::Baseline && check.stage == Stage::Publication {
                continue;
            }
            let Some(runtime) = runtimes
                .get(key)
                .filter(|s| !s.is_empty() && inventory.runnable(key) == Some(check))
            else {
                reasons.push(Reason::Changed(key.clone()));
                continue;
            };
            suite |= matches!(
                check.kind,
                Kind::Node
                    | Kind::Jest
                    | Kind::Vitest
                    | Kind::Playwright
                    | Kind::CargoTest
                    | Kind::Sampler
            );
            match self.current.get(key) {
                Some((rev, row)) if rev == revision && row.proof == selected.proof(runtime) => {
                    if !row.clean() {
                        reasons.push(Reason::Unsuccessful(key.clone(), row.outcome.status));
                    }
                }
                _ => reasons.push(Reason::Missing(key.clone())),
            }
        }
        if stage == Stage::Publication && !suite {
            reasons.push(Reason::NoSuite);
        }
        for d in required {
            if d.revision != *revision
                || d.policy != profile.applicable_policy(&d.issue)
                || (matches!(d.issue, Issue::Protection(_)) && d.policy.is_empty())
                || d.evidence.is_empty()
                || !self.decisions.contains(d)
            {
                reasons.push(Reason::Review(d.issue.clone()));
            }
        }
        reasons
    }
}
#[cfg(test)]
pub(super) mod verification_state {
    use super::*;
    use crate::state::{Db, Job};

    pub(in crate::verification) fn fixture(
    ) -> (Profile, Revision, Inventory, BTreeMap<String, String>) {
        let rev = Revision {
            project: "p".into(),
            target: "t".into(),
            kind: Target::Worker,
            base: "b".into(),
            head: "h".into(),
            tree: "tree".into(),
            patch: "diff".into(),
            contributors: BTreeSet::new(),
        };
        let inv = Inventory {
            head: rev.head.clone(),
            files: BTreeSet::from(["helper".into(), "new".into()]),
            checks: ["a", "b"]
                .map(|key| Check {
                    key: key.into(),
                    version: 1,
                    kind: Kind::Node,
                    argv: vec!["node".into(), "--test".into()],
                    cwd: ".".into(),
                    stage: Stage::Baseline,
                    scope: vec![".".into()],
                    setup: "stamp".into(),
                    preparation: super::super::Preparation::None,
                    blocked: None,
                })
                .into(),
            ..Default::default()
        };
        let mut p = Profile::default();
        p.apply(&inv, &["a"], BTreeMap::new()).unwrap();
        (
            p,
            rev,
            inv,
            BTreeMap::from([("a".into(), "node22".into()), ("b".into(), "node22".into())]),
        )
    }
    fn run(p: &Profile, rev: &Revision, status: Status) -> Run {
        Run {
            revision: rev.clone(),
            original: false,
            manual: false,
            at: 1,
            results: vec![ResultRow {
                proof: p.checks["a"].proof("node22"),
                outcome: Outcome {
                    status,
                    passed: 1,
                    ..Default::default()
                },
            }],
        }
    }
    #[test]
    fn legacy_and_accepted_jobs_survive_settings() {
        let old = Db {
            version: 1,
            jobs: vec![Job {
                accepted_revision: Some("h".into()),
                event: 7,
                ..Default::default()
            }],
            ..Default::default()
        };
        let json = serde_json::to_value(old).unwrap();
        assert!(json.get("verification").is_none());
        let mut db: Db = serde_json::from_value(json.clone()).unwrap();
        assert!(db.verification.is_empty());
        db.verification.insert("p".into(), fixture().0);
        let saved: Db = serde_json::from_slice(&serde_json::to_vec(&db).unwrap()).unwrap();
        assert!(saved.verification["p"].records.is_empty());
        assert_eq!(serde_json::to_value(saved.jobs).unwrap(), json["jobs"]);
    }
    #[test]
    fn restoring_a_does_not_restore_pass_or_invalidate_b() {
        let (mut p, r, i, m) = fixture();
        p.apply(&i, &["a", "b"], BTreeMap::new()).unwrap();
        let mut batch = run(&p, &r, Status::Passed);
        batch.results.push(ResultRow {
            proof: p.checks["b"].proof("node22"),
            outcome: batch.results[0].outcome.clone(),
        });
        let mut rec = Record::default();
        rec.record(batch);
        assert!(rec.gate(&p, &r, Stage::Baseline, &i, &m, &[]).is_empty());
        p.apply(&i, &["b"], BTreeMap::new()).unwrap();
        assert!(rec.gate(&p, &r, Stage::Baseline, &i, &m, &[]).is_empty());
        p.apply(&i, &["a", "b"], BTreeMap::new()).unwrap();
        assert_eq!(
            rec.gate(&p, &r, Stage::Baseline, &i, &m, &[]),
            [Reason::Missing("a".into())]
        );
    }
    #[test]
    fn flaky_survives_history_removal_and_automatic_pass_until_manual_retry() {
        let (mut p, r, i, m) = fixture();
        let mut rec = Record::default();
        rec.record(run(&p, &r, Status::Flaky));
        for _ in 0..10 {
            rec.record(run(&p, &r, Status::Passed));
        }
        let mut rec: Record = serde_json::from_slice(&serde_json::to_vec(&rec).unwrap()).unwrap();
        assert_eq!(rec.history.len(), 10);
        p.apply(&i, &[], BTreeMap::new()).unwrap();
        assert!(rec
            .gate(&p, &r, Stage::Publication, &i, &m, &[])
            .contains(&Reason::Failed("a".into())));
        p.apply(&i, &["a"], BTreeMap::new()).unwrap();
        assert!(!rec.correct_setup(&r, "a"));
        let mut retry = run(&p, &r, Status::Passed);
        retry.manual = true;
        rec.record(retry);
        assert!(rec.gate(&p, &r, Stage::Baseline, &i, &m, &[]).is_empty());
        assert!(rec.failures[0].retry.is_some());
    }
    #[test]
    fn incomplete_setup_and_original_never_prove_a_pass() {
        let (p, r, i, m) = fixture();
        let mut rec = Record::default();
        rec.record(run(&p, &r, Status::Setup));
        assert!(rec.correct_setup(&r, "a"));
        let mut original = run(&p, &r, Status::Passed);
        original.original = true;
        rec.record(original);
        assert!(!rec.gate(&p, &r, Stage::Baseline, &i, &m, &[]).is_empty());
        for status in [Status::Incomplete, Status::Interrupted, Status::Passed] {
            let mut attempt = run(&p, &r, status);
            attempt.results[0].outcome.passed = 0;
            rec.record(attempt);
            assert!(!rec.gate(&p, &r, Stage::Baseline, &i, &m, &[]).is_empty());
        }
    }
    #[test]
    fn changed_target_runtime_or_scope_rejects_proof() {
        let (p, r, mut i, mut m) = fixture();
        let mut rec = Record::default();
        rec.record(run(&p, &r, Status::Passed));
        for changed in [
            Revision {
                target: "other".into(),
                ..r.clone()
            },
            Revision {
                head: "other".into(),
                ..r.clone()
            },
            Revision {
                kind: Target::Candidate,
                ..r.clone()
            },
        ] {
            i.head = changed.head.clone();
            assert!(!rec
                .gate(&p, &changed, Stage::Baseline, &i, &m, &[])
                .is_empty());
        }
        i.head = r.head.clone();
        m.insert("a".into(), "node23".into());
        assert!(!rec.gate(&p, &r, Stage::Baseline, &i, &m, &[]).is_empty());
        m.insert("a".into(), "node22".into());
        i.checks[0].scope.push("new".into());
        assert!(!rec.gate(&p, &r, Stage::Baseline, &i, &m, &[]).is_empty());
    }
    #[test]
    fn gap_decision_is_reversible_and_bound_to_policy_evidence_and_revision() {
        let (mut p, r, i, m) = fixture();
        let mut rec = Record::default();
        rec.record(run(&p, &r, Status::Passed));
        let d = p.decision(&r, Issue::Gap("nested".into()), "digest");
        assert!(rec.acknowledge(d.clone()));
        assert!(!rec.acknowledge(d.clone()));
        let gate = |rec: &Record, p: &Profile, e| {
            rec.gate(
                p,
                &r,
                Stage::Baseline,
                &i,
                &m,
                &[p.decision(&r, d.issue.clone(), e)],
            )
        };
        assert!(gate(&rec, &p, "digest").is_empty());
        assert!(!gate(&rec, &p, "changed").is_empty());
        assert!(rec.undo(&d));
        assert!(!gate(&rec, &p, "digest").is_empty());
        rec.acknowledge(d.clone());
        p.apply(
            &i,
            &["a"],
            BTreeMap::from([(
                "memory".into(),
                Protection {
                    paths: BTreeSet::from(["helper".into()]),
                    checks: BTreeSet::from(["a".into()]),
                },
            )]),
        )
        .unwrap();
        assert!(gate(&rec, &p, "digest").is_empty());
        let group = p.decision(&r, Issue::Protection("memory".into()), "diff");
        rec.acknowledge(group.clone());
        let mut protections = p.protections.clone();
        protections
            .get_mut("memory")
            .unwrap()
            .paths
            .insert("new".into());
        p.apply(&i, &["a"], protections).unwrap();
        assert!(!rec
            .gate(&p, &r, Stage::Baseline, &i, &m, &[group])
            .is_empty());
        assert!(gate(&rec, &p, "digest").is_empty());
        assert!(rec.gate(&p, &r, Stage::Baseline, &i, &m, &[]).is_empty());
    }
    #[test]
    fn ambiguous_rescan_and_invalid_edits_fail_closed() {
        let (mut p, r, mut i, m) = fixture();
        let mut rec = Record::default();
        rec.record(run(&p, &r, Status::Passed));
        let mut extra = i.checks[0].clone();
        extra.setup = "other".into();
        i.checks.push(extra);
        assert!(p.apply(&i, &["a"], BTreeMap::new()).is_err());
        assert_eq!(
            rec.gate(&p, &r, Stage::Baseline, &i, &m, &[]),
            [Reason::Changed("a".into())]
        );
        i.checks.pop();
        assert!(rec.gate(&p, &r, Stage::Baseline, &i, &m, &[]).is_empty());
    }
    #[test]
    fn different_command_cannot_resolve_failure_or_publish_with_compile_only() {
        let (mut p, r, mut i, m) = fixture();
        let mut rec = Record::default();
        rec.record(run(&p, &r, Status::Failed));
        i.checks[0].kind = Kind::CargoCheck;
        i.checks[0].argv = vec!["cargo".into(), "check".into()];
        p.apply(&i, &["a"], BTreeMap::new()).unwrap();
        let mut attempt = run(&p, &r, Status::Passed);
        attempt.manual = true;
        attempt.results[0].outcome.passed = 0;
        rec.record(attempt);
        assert_eq!(
            rec.gate(&p, &r, Stage::Publication, &i, &m, &[]),
            [Reason::Failed("a".into()), Reason::NoSuite]
        );
    }
    #[test]
    fn closure_missing_member_blocks_even_after_review_until_replaced() {
        use crate::review::diff::{File, Snapshot};
        let (mut p, r, mut inv, m) = fixture();
        let protection = |path: &str| {
            BTreeMap::from([(
                "g".into(),
                Protection {
                    paths: [path.into()].into(),
                    checks: ["a".into()].into(),
                },
            )])
        };
        p.apply(&inv, &["a"], protection("helper")).unwrap();
        let mut rec = Record::default();
        rec.record(run(&p, &r, Status::Passed));
        let old = p.decision(&r, Issue::Protection("g".into()), "reviewed");
        rec.acknowledge(old.clone());
        inv.files.remove("helper");
        for stage in [Stage::Baseline, Stage::Publication] {
            assert!(!rec.gate(&p, &r, stage, &inv, &m, &[old.clone()]).is_empty());
        }
        assert!(p.apply(&inv, &["a"], protection("helper")).is_err());
        p.apply(&inv, &["a"], protection("new")).unwrap();
        let snapshot = Snapshot {
            files: vec![File {
                path: "new".into(),
                patch: "@@ -1 +1 @@\n-old\n+new".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let review = crate::verification::audit::inspect(&p, &r, &rec, &snapshot);
        let reasons = rec.gate(&p, &r, Stage::Publication, &inv, &m, &review.required);
        assert_eq!(reasons, [Reason::Review(Issue::Protection("g".into()))]);
        rec.acknowledge(review.required[0].clone());
        assert!(rec
            .gate(&p, &r, Stage::Publication, &inv, &m, &review.required)
            .is_empty());
    }

    #[test]
    fn protection_requires_tracked_paths_and_selected_checks() {
        let (mut p, r, i, _) = fixture();
        for (path, key) in [("untracked", "a"), ("helper", "b")] {
            let groups = BTreeMap::from([(
                "g".into(),
                Protection {
                    paths: BTreeSet::from([path.into()]),
                    checks: BTreeSet::from([key.into()]),
                },
            )]);
            assert!(p.apply(&i, &["a"], groups).is_err());
        }
        let d = p.decision(&r, Issue::Gap("nested".into()), "stamp");
        p.records
            .entry("t".into())
            .or_default()
            .acknowledge(d.clone());
        let g = BTreeMap::from([(
            "g".into(),
            Protection {
                paths: BTreeSet::from(["helper".into()]),
                checks: BTreeSet::from(["a".into()]),
            },
        )]);
        p.apply(&i, &["a"], g).unwrap();
        assert_eq!(p.records["t"].decisions, [d]);
    }
    #[test]
    fn parent_gap_survives_selection_of_independent_nested_project() {
        let (mut p, r, mut inv, _) = fixture();
        inv.roots.insert(".".into(), Default::default());
        inv.roots.insert("nested".into(), Default::default());
        inv.files.insert("nested/test.js".into());
        inv.checks[0].scope = vec!["helper".into()];
        inv.checks[1].scope = vec!["nested".into(), "nested/test.js".into()];
        p.apply(&inv, &["a"], BTreeMap::new()).unwrap();
        let parent = p.decision(&r, Issue::Gap(".".into()), "stamp");
        let nested = p.decision(&r, Issue::Gap("nested".into()), "stamp");
        let rec = p.records.entry(r.target.clone()).or_default();
        rec.acknowledge(parent.clone());
        rec.acknowledge(nested);
        p.apply(&inv, &["a", "b"], BTreeMap::new()).unwrap();
        assert_eq!(p.records[&r.target].decisions, [parent]);
    }
    #[test]
    fn file_scope_add_remove_invalidates_only_its_gap() {
        let (mut p, r, mut inv, _) = fixture();
        inv.roots.insert("nested".into(), Default::default());
        inv.files.insert("nested/test.js".into());
        inv.checks[1].scope = vec!["nested/test.js".into()];
        let gap = p.decision(&r, Issue::Gap("nested".into()), "stamp");
        let other = p.decision(&r, Issue::Gap("sibling".into()), "stamp");
        let rec = p.records.entry(r.target.clone()).or_default();
        rec.acknowledge(gap.clone());
        rec.acknowledge(other.clone());
        p.apply(&inv, &["a", "b"], BTreeMap::new()).unwrap();
        p.apply(&inv, &["a"], BTreeMap::new()).unwrap();
        assert_eq!(p.records[&r.target].decisions, [other]);
    }

    #[test]
    fn opted_in_state_requires_new_host_on_disk() {
        let home = tempfile::tempdir().unwrap();
        let mut db = Db::open(home.path()).unwrap();
        db.save(home.path()).unwrap();
        let read_version = || {
            serde_json::from_slice::<serde_json::Value>(
                &std::fs::read(home.path().join("state.json")).unwrap(),
            )
            .unwrap()["version"]
                .clone()
        };
        assert_eq!(read_version(), 1);
        db.verification.insert("p".into(), fixture().0);
        db.save(home.path()).unwrap();
        assert_eq!(read_version(), 2);
        #[cfg(not(feature = "webview"))]
        {
            let saved = Db::open(home.path()).unwrap();
            assert!(saved.verification["p"].checks.contains_key("a"));
            saved.save(home.path()).unwrap();
            assert_eq!(read_version(), 2);
        }
        #[cfg(feature = "webview")]
        assert!(Db::open(home.path()).is_err());
    }

    #[test]
    fn superseded_target_drops_obsolete_reviews_but_comparison_preserves_current_retry_and_receipt()
    {
        let (p, mut r, _, _) = fixture();
        let mut rec = Record::default();
        rec.receipts.insert("private".into());
        for n in 0..12 {
            r.head = n.to_string();
            rec.record(run(&p, &r, Status::Failed));
            rec.acknowledge(p.decision(&r, Issue::Gap("nested".into()), "stamp"));
            let mut retry = run(&p, &r, Status::Passed);
            retry.manual = true;
            rec.record(retry);
        }
        let mut comparison = run(&p, &r, Status::Failed);
        comparison.original = true;
        for _ in 0..11 {
            rec.record(comparison.clone());
        }
        assert_eq!(rec.failures.len(), 1);
        assert!(rec.failures[0].retry.is_some());
        assert_eq!(rec.decisions.len(), 1);
        assert!(rec.receipts.contains("private"));
    }
    #[test]
    #[cfg(not(any(feature = "webview", feature = "blood-host")))]
    fn core_promotes_version_in_memory_and_reopens_after_last_project_removed() {
        let home = tempfile::tempdir().unwrap();
        let core = crate::core::Core {
            dir: home.path().into(),
            db: std::sync::Mutex::new(Db::open(home.path()).unwrap()),
            app: Default::default(),
            active: Default::default(),
            queue: Default::default(),
            git: Default::default(),
            checking: Default::default(),
        };
        core.change(|db| {
            db.verification.insert("p".into(), fixture().0);
            Ok(())
        })
        .unwrap();
        assert_eq!(core.db.lock().unwrap().version, 2);
        core.change(|db| {
            db.verification.clear();
            Ok(())
        })
        .unwrap();
        assert!(Db::open(home.path()).unwrap().verification.is_empty());
    }
}
