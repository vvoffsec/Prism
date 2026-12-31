//! Durable repair approvals. Selecting fixes never authorizes sharing.
use crate::{
    review::panel,
    state::{Db, Job},
    Result,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[cfg(not(feature = "webview"))]
pub mod capture;
pub mod checks;
pub mod findings;
#[cfg(not(feature = "webview"))]
pub mod github;
#[cfg(not(feature = "webview"))]
pub mod merge;
pub mod operations;
pub mod publish;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Selected,
    Capturing,
    Combining,
    Inspectable,
    Conflict,
    Failed,
    Stale,
    Stopped,
    Interrupted,
    Removed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub workers: Vec<String>,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contribution {
    // Multiple workers require explicit inspection of the combined hunks.
    pub workers: Vec<String>,
    pub tests: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkout {
    pub branch: String,
    pub path: std::path::PathBuf,
    pub directory: Option<(u64, u64, u64)>,
    pub commit: String,
    pub tree: String,
    pub snapshot: String,
    pub files: std::collections::BTreeMap<String, Contribution>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Author {
    pub name: String,
    pub email: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frozen {
    pub worker: String,
    pub head: String,
    // Separate from the full capture stamp, which includes staging and consent.
    #[serde(default)]
    pub review_snapshot: String,
    pub snapshot: String,
    pub tree: String,
    pub commit: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub id: String,
    pub project: String,
    pub root: std::path::PathBuf,
    pub common: std::path::PathBuf,
    pub lead: String,
    pub original: String,
    pub base: String,
    // The approved scopes also carry the ordered worker IDs.
    pub scopes: Vec<RepairScope>,
    pub events: std::collections::BTreeMap<String, u64>,
    pub sharing: Sharing,
    pub routing_revision: u64,
    pub require_review: bool,
    pub suite: crate::completion::Suite,
    pub phase: Phase,
    pub revision: u64,
    pub intent: Option<operations::Intent>,
    #[serde(default)]
    pub author: Option<Author>,
    #[serde(default)]
    pub frozen: Vec<Frozen>,
    #[serde(default)]
    pub checkout: Option<Checkout>,
    #[serde(default)]
    pub conflict: Option<Conflict>,
    #[serde(default)]
    pub check: Option<checks::CheckResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication: Option<Box<publish::Receipt>>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub decisions: std::collections::BTreeMap<usize, findings::Decision>,
    pub detail: String,
}

// Ordered from least to most restrictive. Missing history cannot acquire
// permission from a later ordinary prompt or a model's response.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Sharing {
    NeedsApproval,
    #[default]
    Unknown,
    LocalOnly,
}

impl Sharing {
    pub fn restrict(self, text: &str) -> Self {
        if self == Self::LocalOnly || text.is_empty() {
            return self;
        }
        let words = crate::routing::words(text);
        if [
            "local only",
            "only locally",
            "offline only",
            "only offline",
            "keep local",
            "keep this local",
            "keep it local",
            "keep changes local",
            "keep all changes local",
            "keep these changes local",
            "keep the changes local",
            "keep this offline",
            "keep it offline",
            "keep these changes offline",
            "no upload",
            "no cloud",
            "no sharing",
            "no github",
        ]
        .iter()
        .any(|phrase| words.contains(phrase))
            || ["do not ", "don t ", "never "].iter().any(|prefix| {
                words.match_indices(prefix).any(|(pos, _)| {
                    let rest = &words[pos + prefix.len()..];
                    ["send", "share", "publish", "upload", "push", "post "]
                        .iter()
                        .any(|action| rest.starts_with(action))
                        || rest == "post"
                })
            })
        {
            Self::LocalOnly
        } else {
            self
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairScope {
    pub round: String,
    pub original: String,
    pub base: String,
    pub worker: String,
    pub paths: Vec<String>,
    pub remedies: Vec<String>,
    pub manual: bool,
    pub after: Vec<String>,
    pub revision: u64,
    pub(crate) approval: String,
}

impl RepairScope {
    // Bind the approved instructions and ordered ballots without duplicating either.
    // The host can validate a saved scope without inferring approval from prose.
    pub(crate) fn stamp(&self, round: &panel::Round, job: &Job) -> Result<String> {
        let bytes = serde_json::to_vec(&(
            round,
            &job.project,
            &job.title,
            &job.prompt,
            &job.fix_paths,
            &job.route,
            &self.paths,
            &self.remedies,
            self.manual,
            self.revision,
        ))
        .map_err(crate::err)?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }
}

fn committed(job: &Job, head: &str) -> bool {
    job.evidence.as_ref().is_some_and(|e| {
        e.committed
            && e.problem.is_empty()
            && !e.snapshot.is_empty()
            && !e.files.is_empty()
            && matches!(head.len(), 40 | 64)
            && head.bytes().all(|b| b.is_ascii_hexdigit())
            && e.head == head
    })
}

pub(crate) fn source<'a>(db: &'a Db, lead: &Job) -> Result<(&'a Job, &'a crate::state::Project)> {
    let (author, project) = panel::integration_source(db, lead)?;
    let round = lead.round.as_ref().ok_or("Missing review round.")?;
    let checked = round
        .checked_event
        .ok_or("No saved commit check for this round.")?;
    // The original may have been committed after its last automatic check.
    // Keep the original evidence untouched. The panel verified that checkout
    // when it set lead.base and captured the author's event.
    if project.direct
        || !lead.planner
        || lead.removed
        || lead.followup.is_some()
        || !matches!(lead.state.as_str(), "Proposed" | "Dispatched")
        || !matches!(lead.base.len(), 40 | 64)
        || !lead.base.bytes().all(|b| b.is_ascii_hexdigit())
        || (author.event != checked || author.evidence.as_ref().is_some_and(|e| e.committed))
            && !committed(author, &lead.base)
    {
        return Err("Review the original task at the checked commit again.".into());
    }
    Ok((author, project))
}

pub fn eligible(db: &Db, lead: &str, workers: &[String]) -> Result<Vec<RepairScope>> {
    if !(2..=4).contains(&workers.len())
        || workers
            .iter()
            .enumerate()
            .any(|(i, id)| workers[..i].contains(id))
    {
        return Err("Choose two to four distinct repairs.".into());
    }
    let lead = db.job(lead)?;
    let (author, project) = source(db, lead)?;
    let round = lead.round.as_ref().ok_or("Missing review round.")?;
    let mut scopes = Vec::with_capacity(workers.len());
    for job in db.jobs.iter().filter(|job| workers.contains(&job.id)) {
        if scopes.iter().any(|s: &RepairScope| s.worker == job.id) {
            return Err("Duplicate repair record.".into());
        }
        let saved = job.repair.as_deref().ok_or("Missing repair approval.")?;
        let complete = match job.state.as_str() {
            "Review" => job.accepted_revision.is_none(),
            "Accepted" => job
                .accepted_revision
                .as_deref()
                .is_some_and(|head| committed(job, head)),
            _ => false,
        };
        if !complete
            || job.project != project.id
            || job.parent != lead.id
            || job.base != lead.base
            || job.archived
            || job.removed
            || job.planner
            || job.review.is_some()
            || job.round.is_some()
            || job.followup.is_some()
            || !job.after.is_empty()
            || saved.round != lead.id
            || saved.original != author.id
            || saved.worker != job.id
            || saved.base != lead.base
            || saved.after != job.after
            || saved.revision == 0
            || saved.revision > job.event
            || saved.revision > db.revision
            || job
                .decision
                .as_ref()
                .is_none_or(|d| d.revision != project.routing.revision || d.route != job.route)
            || saved.stamp(round, job)? != saved.approval
        {
            return Err(format!(
                "{} needs a current, independent repair approval.",
                job.title
            ));
        }
        scopes.push(saved.clone());
    }
    if scopes.len() != workers.len() {
        return Err("A selected repair is missing.".into());
    }
    Ok(scopes)
}
