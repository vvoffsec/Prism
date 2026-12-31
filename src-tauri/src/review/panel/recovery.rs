//! A review request is safe to replay automatically only until the durable send
//! boundary. The CLI may have consumed allowance even if the process died before
//! Prism saw the first response.
use super::*;
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Clone, Serialize, Deserialize)]
pub struct Attempt {
    consent: String,
    pub(crate) sent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) result: Option<Plan>,
}

impl Attempt {
    pub(crate) fn saved_plan(&self) -> bool {
        self.sent && self.result.is_some()
    }

    pub(in crate::review) fn approved(j: &Job) -> Result<Self> {
        let consent = binding(j)?;
        Ok(Self {
            consent,
            sent: false,
            result: None,
        })
    }
}

// Exclude mutable session, timings, findings, and votes. The planner's stored
// prompt is its title. Its actual input is regenerated from verified replies.
fn binding(j: &Job) -> Result<String> {
    let r = j.review.as_ref().map(|r| (&r.round, &r.snapshot, &r.files));
    // The candidate's packet is transient. Its digest and publisher
    // declarations are part of consent. Preserve the original 4M tuple below.
    if let Some(request) = &j.candidate {
        let bytes = serde_json::to_vec(&(
            &j.id,
            &j.parent,
            &j.project,
            &j.base,
            &j.route,
            j.sharing,
            r,
            request,
            &j.review
                .as_ref()
                .ok_or("Missing reviewer.")?
                .reviewer_publisher,
        ))
        .map_err(err)?;
        return Ok(format!("{:x}", Sha256::digest(bytes)));
    }
    let p = j.round.as_ref().map(|p| {
        (
            &p.members,
            &p.snapshot,
            &p.content,
            &p.paths,
            p.revision,
            &p.settings,
            p.automatic,
            p.ai,
        )
    });
    let bytes = serde_json::to_vec(&(
        &j.id, &j.parent, &j.project, &j.base, &j.route, &j.prompt, j.planner, r, p,
    ))
    .map_err(err)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

pub(crate) fn consent(j: &Job) -> Result<&Attempt> {
    let a = j
        .attempt
        .as_ref()
        .ok_or("No saved approval. Start a fresh review.")?;
    if a.consent != binding(j)? || j.removed || j.archived || j.plan.is_some() {
        return Err("The approved review changed. Start a new review.".into());
    }
    Ok(a)
}

fn lead_for<'a>(db: &'a Db, j: &'a Job) -> Result<&'a Job> {
    let lead = if j.round.is_some() {
        j
    } else {
        let record = j.review.as_ref().ok_or("Missing review.")?;
        if !j.approved {
            return Err("Review no longer approved.".into());
        }
        validate_reader(db, j)?;
        db.job(&record.round)?
    };
    consent(lead)?;
    source(db, lead)?;
    Ok(lead)
}

pub(crate) fn matches_packet(job: &Job, text: &str) -> bool {
    match &job.candidate {
        Some(request) => request.matches(text) && (job.prompt.is_empty() || job.prompt == text),
        None => job.prompt == text,
    }
}

// Resolve candidate readers through their own consent. A completed panel
// lead is their parent for navigation only, never a pending synthesis job.
#[cfg(not(feature = "webview"))]
fn target<'a>(db: &'a Db, job: &'a Job) -> Result<&'a str> {
    if let Some(request) = &job.candidate {
        crate::review::integration::validate(db, job)?;
        return Ok(&request.id);
    }
    Ok(&lead_for(db, job)?.id)
}

pub(crate) fn clean_checkout(p: &Project, j: &Job, wt: &Path) -> Result<()> {
    git::verify(&p.root, wt, &j.branch())?;
    if git::head(wt)? != j.base || !git::status(wt, &j.base)?.is_empty() {
        return Err("Review checkout changed. Inspect the checkout before continuing.".into());
    }
    Ok(())
}

fn same_patch(core: &Core, lead: &Job) -> Result<()> {
    let snapshot = diff::snapshot(core, &lead.parent)?;
    if !matches_snapshot(lead.round.as_ref().ok_or("Missing round.")?, &snapshot) {
        return Err("The patch changed. Start a new review.".into());
    }
    Ok(())
}

pub(crate) fn before_send(
    core: &Core,
    job: &Job,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<()> {
    if job.candidate.is_some() {
        #[cfg(feature = "webview")]
        return Err("Use the native app for combined reviews.".into());
        #[cfg(not(feature = "webview"))]
        {
            {
                let db = core.db.lock().map_err(err)?;
                if consent(db.job(&job.id)?)?.sent {
                    return Err("Combined review already sent.".into());
                }
            }
            if crate::review::integration::checked_packet(core, job, stop)? != job.prompt {
                return Err("Combined review input changed.".into());
            }
            let p = core.db.lock().map_err(err)?.project(&job.project)?.clone();
            let _git = core.git.lock().map_err(err)?;
            clean_checkout(&p, job, &core.wt(&job.id)?)?;
        }
    } else {
        let lead = {
            let db = core.db.lock().map_err(err)?;
            lead_for(&db, db.job(&job.id)?)?.clone()
        };
        if job.round.is_some() {
            if synthesis(core, &lead)? != job.prompt {
                return Err("Review input changed.".into());
            }
        } else {
            same_patch(core, &lead)?;
        }
    }
    core.change(|db| {
        if db.closing || stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("Stopped before sending.".into());
        }
        validate_dispatch(db, job)?;
        let current = db.job(&job.id)?;
        #[cfg(not(feature = "webview"))]
        if job.candidate.is_some() {
            target(db, current)?;
            if consent(current)?.consent != consent(job)?.consent {
                return Err("Combined review approval changed.".into());
            }
        }
        if consent(current)?.sent || (job.review.is_some() && !matches_packet(current, &job.prompt))
        {
            return Err("Review already sent or changed. No request repeated.".into());
        }
        let j = db.update(&job.id, "Running", "Waiting for the review result")?;
        j.attempt.as_mut().unwrap().sent = true;
        Ok(())
    })?;
    #[cfg(all(test, feature = "economy-tests", not(feature = "webview")))]
    record_send(&job.id)?;
    Ok(())
}

pub(crate) fn save_plan(core: &Core, j: &Job, plan: &Plan) -> Result<()> {
    core.change(|db| {
        let current = db.job(&j.id)?;
        if !consent(current)?.sent || current.state != "Running" {
            return Err("Review no longer active.".into());
        }
        db.update(&j.id, "Running", "Saving combined review")?
            .attempt
            .as_mut()
            .unwrap()
            .result = Some(plan.clone());
        Ok(())
    })
}

pub(crate) fn uncertain(j: &Job) -> bool {
    !j.archived
        && !j.removed
        && matches!(j.state.as_str(), "Interrupted" | "Failed" | "Stopped")
        && j.attempt
            .as_ref()
            .is_some_and(|a| a.sent && a.result.is_none())
}

#[cfg(not(feature = "webview"))]
fn reconcile(core: &Core, job: &Job, repeat: bool) -> Result<()> {
    let attempt = consent(job)?;
    let (lead, p) = {
        let db = core.db.lock().map_err(err)?;
        let lead = if job.candidate.is_some() {
            None
        } else {
            Some(lead_for(&db, job)?.clone())
        };
        (lead, db.project(&job.project)?.clone())
    };
    if let Some(lead) = &lead {
        same_patch(core, lead)?;
    } else {
        crate::review::integration::packet(core, job)?;
    }
    let path = core.wt(&job.id)?;
    let exists = path.try_exists().map_err(err)?;
    if exists {
        let _git = core.git.lock().map_err(err)?;
        clean_checkout(&p, job, &path)?;
    } else if attempt.sent || job.session.is_some() {
        return Err("The original reviewer checkout is missing.".into());
    }
    let mut reply = None;
    let mut plan = None;
    let mut session = job.session.clone();
    if job.planner {
        synthesis(core, lead.as_ref().ok_or("Missing round.")?)?;
        if let Some(saved) = &attempt.result {
            saved.check()?;
            plan = Some(saved.clone());
        }
    } else {
        // Only the terminal output saved by the official adapter can complete
        // an attempt. Never launch a CLI conversation just to discover status.
        let chat = Chat::load(&core.chat_path(&job.id)?)?;
        if job.candidate.is_some() && session.is_none() {
            session = chat.review_session.clone();
        }
        if exists {
            reply = chat.verified_review(job).ok();
        }
        if job.candidate.is_some() && chat.review_session.is_some() && reply.is_none() {
            return Err("Saved combined review does not match the approved session. Inspect it before retrying.".into());
        }
        // A candidate saves the user packet before dispatch. Even a bare
        // prompt can be newer than a rolled-back DB and may have been billed.
        if job.candidate.is_some() && !attempt.sent && reply.is_none() && !chat.entries.is_empty() {
            return Err("A combined review may already have been sent. Confirm a retry.".into());
        }
        // A restored database may predate the final transcript. Never replace
        // a saved answer, even if the older state still says "unsent".
        if !attempt.sent
            && reply.is_none()
            && (chat.cut
                || chat
                    .entries
                    .iter()
                    .any(|e| e.kind != "user" || !matches_packet(job, &e.text)))
        {
            return Err("Saved output does not match the original request. Review it before starting a new round.".into());
        }
    }
    if attempt.sent && reply.is_none() && plan.is_none() && !repeat {
        return Err("No verified final reply. A retry may use your allowance again.".into());
    }
    core.change(|db| {
        let current = db.job(&job.id)?;
        if db.closing
            || current.state != job.state
            || current.event != job.event
            || consent(current)?.consent != attempt.consent
            || consent(current)?.sent != attempt.sent
        {
            return Err("Review changed while recovering.".into());
        }
        target(db, current)?;
        if let Some(reply) = reply {
            let restored = db.update(&job.id, "Answered", "Restored saved review")?;
            restored.attempt.as_mut().unwrap().sent = true;
            if job.candidate.is_some() {
                restored.session = session;
                return Ok(());
            }
            return answered(db, job, &reply);
        }
        if let Some(plan) = plan {
            let state = if plan.tasks.is_empty() {
                "Answered"
            } else {
                "Awaiting commit"
            };
            let j = db.update(
                &job.id,
                state,
                "Combined review restored. Check the commit before starting fixes.",
            )?;
            j.attempt.as_mut().unwrap().result = None;
            j.plan = Some(plan);
            return Ok(());
        }
        // The worker always starts a fresh read-only session. No continuation
        // or replay of the conversation that may have been billed.
        let mut fresh = job.clone();
        fresh.session = None;
        super::super::validate_job(db, &fresh)?;
        if job.review.is_some() {
            let file = core.chat_path(&job.id)?;
            if file.try_exists().map_err(err)? {
                std::fs::rename(&file, file.with_extension(format!("{}.json", id())))
                    .map_err(err)?;
            }
        }
        let j = db.update(
            &job.id,
            "Queued",
            "Recheck route and allowance before starting",
        )?;
        j.session = None;
        j.attempt.as_mut().unwrap().sent = false;
        Ok(())
    })
}

#[cfg(not(feature = "webview"))]
pub(crate) fn restart(core: &Host) -> Result<()> {
    let jobs: Vec<Job> = core
        .db
        .lock()
        .map_err(err)?
        .jobs
        .iter()
        .filter(|j| j.state == "Recovering")
        .cloned()
        .collect();
    if jobs.is_empty() {
        return Ok(());
    }
    for j in jobs {
        // Candidate readers are never scheduler-eligible while recovering.
        // Their final transaction rechecks the event, consent and state.
        let _queue = if j.candidate.is_none() {
            Some(core.queue.lock().map_err(err)?)
        } else {
            None
        };
        if let Err(reason) = reconcile(core, &j, false) {
            let possible_send =
                j.candidate.is_some() && core.chat_path(&j.id)?.try_exists().unwrap_or(true);
            core.change(|db| {
                let current = db.job(&j.id)?;
                if !db.closing && current.state == "Recovering" && current.event == j.event {
                    let unsent = current.candidate.is_some()
                        && !possible_send
                        && current.attempt.as_ref().is_some_and(|a| !a.sent);
                    let reader = db.update(
                        &j.id,
                        if unsent { "Stopped" } else { "Interrupted" },
                        &reason,
                    )?;
                    if possible_send {
                        if let Some(attempt) = &mut reader.attempt {
                            attempt.sent = true;
                        }
                    }
                }
                Ok(())
            })?;
        }
    }
    core.pump()
}

#[cfg(not(feature = "webview"))]
pub(crate) fn retry(core: &Host, lead: &str, member: &str) -> Result<()> {
    {
        let queue = core.queue.lock().map_err(err)?;
        if core.active.lock().map_err(err)?.contains_key(member) {
            return Err("Wait for the previous review to finish closing.".into());
        }
        let j = {
            let db = core.db.lock().map_err(err)?;
            let j = db.job(member)?;
            if db.closing || !uncertain(j) || target(&db, j)? != lead {
                return Err("This review is no longer awaiting a retry.".into());
            }
            j.clone()
        };
        if j.candidate.is_some() {
            drop(queue);
        }
        reconcile(core, &j, true)?;
    }
    core.pump()
}

// Only the opt-in release test binary sets this gate. Budget reservations are
// counted by Db::next while the existing scheduler queue lock is held.
#[cfg(all(test, feature = "economy-tests", not(feature = "webview")))]
mod probe {
    use super::*;
    use std::sync::Mutex;
    static CALLS: Mutex<Option<(usize, Vec<String>)>> = Mutex::new(None);
    pub(crate) fn test_budget(extra: usize) {
        let mut budget = CALLS.lock().unwrap();
        let (limit, sends) = budget.get_or_insert_with(Default::default);
        *limit = sends.len() + extra;
    }
    pub(crate) fn test_sends() -> Vec<String> {
        CALLS.lock().unwrap().as_ref().unwrap().1.clone()
    }
    pub(crate) fn record_send(id: &str) -> Result<()> {
        if let Some((limit, sends)) = CALLS.lock().unwrap().as_mut() {
            if sends.len() >= *limit || sends.iter().any(|s| s == id) {
                return Err("Unexpected duplicate or over-budget review request.".into());
            }
            sends.push(id.into());
        }
        Ok(())
    }
    pub(crate) fn test_slot(db: &Db) -> bool {
        CALLS.lock().unwrap().as_ref().is_none_or(|(limit, sends)| {
            sends.len()
                + db.jobs
                    .iter()
                    .filter(|j| j.live() && j.attempt.is_some() && !sends.contains(&j.id))
                    .count()
                < *limit
        })
    }
}
#[cfg(all(test, feature = "economy-tests", not(feature = "webview")))]
pub(crate) use probe::*;

#[cfg(all(test, not(feature = "webview")))]
mod tests;
