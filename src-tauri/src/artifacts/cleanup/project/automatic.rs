//! One opportunity per verified worker turn. Never sweep the filesystem,
//! replay a saved intent, or schedule a retry when a check fails.
use super::*;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Policy {
    enrollment: String,
    builds: bool,
}

impl Policy {
    pub fn new(builds: bool) -> Self {
        Self {
            enrollment: id(),
            builds,
        }
    }
    pub fn label(&self) -> &'static str {
        if self.builds {
            "Exact edits and build reports"
        } else {
            "Exact edits only"
        }
    }
    fn matches(&self, r: &Report, x: &Output) -> bool {
        x.location == Location::Original
            && x.automatic.is_none()
            && !self.enrollment.is_empty()
            && verified_claim(r, x, self.builds)
    }
}
pub(super) fn verified_claim(r: &Report, x: &Output, builds: bool) -> bool {
    let mut claims = r
        .declarations
        .iter()
        .filter(|d| d.relative == x.relative || d.output.as_deref() == Some(&x.token));
    let Some(d) = claims.next() else { return false };
    claims.next().is_none()
        && d.relative == x.relative
        && d.output.as_deref() == Some(&x.token)
        && (d.status.content_matched() || builds && d.status.build_report())
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum Outcome {
    Moved,
    Kept(String),
}

fn latest(j: &Job) -> Option<&Report> {
    j.observations.iter().rev().find(|r| !r.cleanup.tests)
}

pub fn planned<'a>(p: &Project, j: &'a Job) -> Option<(&'a Report, &'a Policy)> {
    let r = latest(j)?;
    let policy = r.auto_files.as_ref()?;
    (p.auto_files.as_ref() == Some(policy)
        && r.complete
        && r.succeeded
        && r.skipped == 0
        && r.missing == 0
        && !j.archived
        && !j.removed
        && !j.planner
        && j.review.is_none())
    .then_some((r, policy))
}

pub fn includes(p: &Project, j: &Job, r: &Report, x: &Output) -> bool {
    planned(p, j).is_some_and(|(last, policy)| last.attempt == r.attempt && policy.matches(r, x))
}

// Only the acceptance hook owns this capability. A per-file UI action can
// never request automatic mode or supply a path.
pub(super) struct Request {
    event: u64,
    attempt: String,
    policy: Policy,
}
impl Request {
    pub(super) fn check(&self, p: &Project, j: &Job, r: &Report, x: &Output) -> Result<()> {
        if j.archived
            || j.event != self.event
            || p.auto_files.as_ref() != Some(&self.policy)
            || r.attempt != self.attempt
            || r.auto_files.is_some()
            || r.missing != 0
            || latest(j).is_none_or(|last| last.attempt != self.attempt)
            || !self.policy.matches(r, x)
        {
            return Err("The task, automatic recovery setting or ownership changed.".into());
        }
        Ok(())
    }
}

pub(crate) fn after_accept(core: &Host, job: &str) -> Result<()> {
    let request = {
        let db = core.db.lock().map_err(err)?;
        let j = db.job(job)?;
        if j.state != "Accepted" {
            return Ok(());
        }
        let Some((r, policy)) = planned(db.project(&j.project)?, j) else {
            return Ok(());
        };
        Request {
            event: j.event,
            attempt: r.attempt.clone(),
            policy: policy.clone(),
        }
    };
    // Consume before the first rename, including when a dependency or an
    // overlapping folder prevents any moves. Recovery always remains manual.
    let tokens = core.change(|db| {
        let j = db.job(job)?;
        if j.event != request.event || j.state != "Accepted" || !unique(db, &request.attempt) {
            return Ok(vec![]);
        }
        let Some((r, policy)) = planned(db.project(&j.project)?, j) else {
            return Ok(vec![]);
        };
        if r.attempt != request.attempt || policy != &request.policy {
            return Ok(vec![]);
        }
        let keys = r
            .outputs
            .iter()
            .filter(|x| policy.matches(r, x))
            .map(|x| x.token.clone())
            .collect::<Vec<_>>();
        report_mut(db, job, &request.attempt)?.auto_files = None;
        Ok(keys)
    })?;
    for token in tokens {
        if let Err(reason) = transfer_checked(core, job, &token, false, Some(&request)) {
            core.change(|db| {
                let x = item_mut(db, job, &request.attempt, &token)?;
                if x.location == Location::Original && x.automatic.is_none() {
                    x.automatic = Some(Outcome::Kept(reason.chars().take(240).collect()));
                }
                Ok(())
            })?;
        }
    }
    Ok(())
}
