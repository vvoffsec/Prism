//! Permanent reclamation of one expired recovery copy. Never derive a
//! deletion target from a project path, or enumerate the recovery directory.
use super::*;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    revision: String,
    owner: String,
    pub moved: u64,
    pub reclaimed: Option<u64>,
    automatic: Option<String>,
    pub problem: String,
}
fn owner(p: &Project, j: &Job, attempt: &str, x: &Output) -> String {
    format!(
        "{}/{}/{}/{}/{}",
        p.id,
        j.id,
        attempt,
        x.token,
        x.relative.display()
    )
}
impl Receipt {
    pub(super) fn new(p: &Project, j: &Job, attempt: &str, x: &Output) -> Self {
        let verified = j
            .observations
            .iter()
            .any(|r| r.attempt == attempt && automatic::verified_claim(r, x, p.expire_builds));
        Self {
            revision: id(),
            owner: owner(p, j, attempt, x),
            moved: now(),
            reclaimed: None,
            automatic: if verified {
                p.file_retention.automatic.clone()
            } else {
                None
            },
            problem: String::new(),
        }
    }
    pub fn enrolled(&self, p: &Project) -> bool {
        self.automatic
            .as_ref()
            .is_some_and(|key| !key.is_empty() && Some(key) == p.file_retention.automatic.as_ref())
            && self.problem.is_empty()
            && self.reclaimed.is_none()
    }
}

pub fn deadline(p: &Project, r: &Report, x: &Output) -> Option<u64> {
    let receipt = x.recovery.as_ref()?;
    if x.location != Location::Quarantined || receipt.reclaimed.is_some() {
        return None;
    }
    p.file_retention.due(receipt.moved, r.at)
}
pub fn confirmation(p: &Project, j: &Job, r: &Report, x: &Output) -> Option<String> {
    let due = deadline(p, r, x)?;
    if due > now() {
        return None;
    }
    Some(format!(
        "delete-file:{}:{}:{}:{due}",
        j.id,
        x.token,
        x.recovery.as_ref()?.revision
    ))
}

enum Consent<'a> {
    Manual(&'a str),
    Automatic,
}
fn check(d: &Db, j: &Job, r: &Report, x: &Output, root: &Path, consent: &Consent) -> Result<()> {
    let p = d.project(&j.project)?;
    let receipt = x
        .recovery
        .as_ref()
        .ok_or("No recorded move date. Keep the file.")?;
    if receipt.owner != owner(p, j, &r.attempt, x)
        || receipt.revision.is_empty()
        || deadline(p, r, x).is_none_or(|t| t > now())
        || r.missing != 0
        || !unique_token(d, &x.token)
    {
        return Err("File is still protected or its recovery record changed.".into());
    }
    match consent {
        Consent::Manual(key) if confirmation(p, j, r, x).as_deref() == Some(*key) => {}
        Consent::Automatic
            if receipt.enrolled(p)
                && automatic::verified_claim(r, x, p.expire_builds)
                && !d.jobs.iter().any(Job::live)
                && d.testing.is_none()
                && d.installing.is_none() => {}
        _ => return Err("File deletion is no longer authorized.".into()),
    }
    ready(d, j, r, root, false)?;
    ownership::verify_binding(r, j, x, root)
}

pub fn delete_confirmed(core: &Host, job: &str, token: &str, confirmation: &str) -> Result<()> {
    reclaim(core, job, token, Consent::Manual(confirmation))
}

fn verify_workspace(p: &Project, j: &Job, root: &Path, item: &Output) -> Result<Vec<File>> {
    let dirs = parents(root, &item.relative, !p.direct)?;
    if identities(&dirs)? != item.parents {
        return Err("Original parent changed. Recovery copy kept.".into());
    }
    if p.direct {
        if Some(digest_after_move(root)?) != j.folder_check {
            return Err("Folder changed after approval. Recovery copy kept.".into());
        }
    } else {
        check_git(p, j, root, &item.relative, true)?;
        let name = git::path(&item.relative)?.replace('\\', "/");
        git::run(root, &["check-ignore", "-q", "--", &name])
            .map_err(|_| "File is no longer ignored. Recovery copy kept.")?;
        let e = crate::completion::inspect(p, j, root)?;
        if !j.evidence.as_ref().is_some_and(|old| old.same(&e)) {
            return Err("The approved revision changed.".into());
        }
    }
    if !absent(&root.join(&item.relative)) {
        return Err("Original path occupied. Recovery copy kept.".into());
    }
    Ok(dirs)
}

fn reclaim(core: &Host, job: &str, token: &str, consent: Consent) -> Result<()> {
    if !valid_token(token) {
        return Err("Invalid recovery key.".into());
    }
    let _queue = core.queue.lock().map_err(err)?;
    let _git = core.git.lock().map_err(err)?;
    {
        let active = core.active.lock().map_err(err)?;
        if active.contains_key(job) || matches!(consent, Consent::Automatic) && !active.is_empty() {
            return Err("Work is still active.".into());
        }
    }
    let (p, j, attempt, item, root) = {
        let db = core.db.lock().map_err(err)?;
        let j = db.job(job)?;
        let p = db.project(&j.project)?;
        let root = if p.direct {
            p.root.clone()
        } else {
            core.wt(job)?
        };
        let (r, x) = j
            .observations
            .iter()
            .find_map(|r| r.outputs.iter().find(|x| x.token == token).map(|x| (r, x)))
            .ok_or("Unknown recovery entry.")?;
        check(&db, j, r, x, &root, &consent)?;
        (p.clone(), j.clone(), r.attempt.clone(), x.clone(), root)
    };
    if p.direct && (root.starts_with(&core.dir) || core.dir.starts_with(&root)) {
        return Err("Folder overlaps the Prism profile.".into());
    }
    let _home = pin(&core.dir)?;
    let bin = core.dir.join("project-recovery");
    let _bin = pin(&bin)?;
    let saved = bin.join(token);
    let (file, stamp) = open_sealed(
        &saved,
        item.bytes,
        true,
        Instant::now() + Duration::from_secs(3),
    )?;
    if stamp != item.seal {
        return Err("Recovery copy changed. Nothing deleted.".into());
    }
    core.change(|d| {
        let current = d.job(job)?;
        let r = current
            .observations
            .iter()
            .find(|r| r.attempt == attempt)
            .ok_or("Turn missing.")?;
        let current_project = d.project(&current.project)?;
        if current.event != j.event
            || current.folder_check != j.folder_check
            || current_project.root != p.root
            || current_project.direct != p.direct
            || current_project.common != p.common
            || current_project.file_retention != p.file_retention
            || current_project.expire_builds != p.expire_builds
        {
            return Err("Project, file or policy changed. Review again.".into());
        }
        check(d, current, r, &item, &root, &consent)?;
        let x = item_mut(d, job, &attempt, token)?;
        if x != &item {
            return Err("Recovery selection changed.".into());
        }
        x.location = Location::Reclaiming;
        Ok(())
    })?;
    // Check after hashing and persisting intent. Keep the workspace parents
    // pinned through disposition of the same exclusive, sealed handle.
    let workspace = verify_workspace(&p, &j, &root, &item);
    let attempted = workspace.is_ok();
    let result = workspace.and_then(|_dirs| prism_disposition::mark(&file, true).map_err(err));
    drop(file);
    let result = result.and_then(|()| {
        if absent(&saved) {
            Ok(())
        } else {
            Err("Recovery path still occupied.".into())
        }
    });
    core.change(|d| {
        let x = item_mut(d, job, &attempt, token)?;
        let receipt = x.recovery.as_mut().ok_or("Missing recovery record.")?;
        receipt.automatic = None;
        if let Err(reason) = &result {
            if attempted {
                x.location = Location::Conflict;
                receipt.problem = format!("Check both locations. {reason}");
            } else {
                x.location = Location::Quarantined;
                receipt.problem = reason.clone();
            }
        } else {
            x.location = Location::Reclaimed;
            receipt.reclaimed = Some(now());
            receipt.problem.clear();
        }
        Ok(())
    })?;
    result
}

pub(crate) fn maintain(core: &Host) -> Result<()> {
    let next = {
        let db = core.db.lock().map_err(err)?;
        if db.jobs.iter().any(Job::live) || db.testing.is_some() || db.installing.is_some() {
            return Ok(());
        }
        let at = now();
        db.jobs.iter().find_map(|j| {
            let p = db.project(&j.project).ok()?;
            p.file_retention.automatic.as_ref()?;
            j.observations.iter().find_map(|r| {
                r.outputs.iter().find_map(|x| {
                    let receipt = x.recovery.as_ref()?;
                    (receipt.enrolled(p)
                        && deadline(p, r, x).is_some_and(|due| due <= at)
                        && verified(&db, j, r).is_ok())
                    .then(|| {
                        (
                            j.id.clone(),
                            r.attempt.clone(),
                            x.token.clone(),
                            receipt.revision.clone(),
                        )
                    })
                })
            })
        })
    };
    if let Some((job, attempt, token, revision)) = next {
        if let Err(reason) = reclaim(core, &job, &token, Consent::Automatic) {
            core.change(|d| {
                let x = item_mut(d, &job, &attempt, &token)?;
                if x.location == Location::Quarantined {
                    if let Some(receipt) = x.recovery.as_mut().filter(|m| m.revision == revision) {
                        receipt.automatic = None;
                        receipt.problem = format!(
                            "Automatic deletion skipped. {}",
                            reason.chars().take(200).collect::<String>()
                        );
                    }
                }
                Ok(())
            })?;
        }
    }
    Ok(())
}
