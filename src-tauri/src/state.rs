use crate::{err, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
pub(crate) fn profile_lock(dir: &std::path::Path) -> Result<std::fs::File> {
    let f = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(dir.join("desktop.lock"))
        .map_err(err)?;
    f.try_lock().map_err(|_| {
        "This Prism profile is already open. Close the other window before reopening it."
            .to_string()
    })?;
    Ok(f)
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
pub(crate) fn validate_task_id(id: &str) -> Result<()> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid task ID.".into());
    }
    Ok(())
}

pub(crate) fn transcript_path(dir: &Path, id: &str) -> Result<PathBuf> {
    validate_task_id(id)?;
    Ok(dir.join("chats").join(format!("{id}.json")))
}
pub const MEMORY_LIMIT: usize = 24 * 1024;
pub fn memory_stamp(text: &str, route: &Route) -> Result<String> {
    use sha2::{Digest, Sha256};
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(text, route)).map_err(err)?)
    ))
}
pub fn check_memory(text: &str, route: &Route) -> Result<()> {
    if !route.local && crate::routing::local_only(text) {
        return Err("These notes require local execution. Choose a local model.".into());
    }
    if is_ai(text) && (route.cli() == "claude" || (route.local && !route.approved_non_claude)) {
        return Err("These notes cover AI development. Choose a non-Claude model.".into());
    }
    Ok(())
}
// Windows can temporarily refuse to replace a file while another reader
// closes its handle. Retry the rename only, never the operation it records.
pub fn persist(mut tmp: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    for attempt in 0..=5 {
        match tmp.persist(path) {
            Ok(_) => return Ok(()),
            Err(e) if attempt < 5 && matches!(e.error.raw_os_error(), Some(5 | 32 | 33)) => {
                tmp = e.file;
                std::thread::sleep(std::time::Duration::from_millis(15 << attempt));
            }
            Err(e) => return Err(format!("Could not save {}: {}", path.display(), e.error)),
        }
    }
    unreachable!()
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Project {
    #[serde(default)]
    pub reviews: crate::review::panel::Settings,
    #[serde(default)]
    pub retention: crate::artifacts::cleanup::retention::Policy,
    #[serde(default)]
    pub file_retention: crate::artifacts::cleanup::retention::Policy,
    #[serde(default)]
    pub expire_builds: bool,
    #[serde(default)]
    pub auto_quarantine: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_files: Option<crate::artifacts::cleanup::project::automatic::Policy>,
    #[serde(default)]
    pub require_review: bool,
    #[serde(default)]
    pub suite: crate::completion::Suite,
    // A restored setting still invalidates combined tests admitted before the edit.
    #[serde(default)]
    pub completion_policy_revision: u64,
    #[serde(default)]
    pub direct: bool,
    #[serde(default)]
    pub chat_detail: String,
    pub id: String,
    pub name: String,
    pub root: PathBuf,
    pub common: PathBuf,
    pub head: String,
    pub seen: u64,
    pub notes: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub memory: String,
    pub limit: usize,
    #[serde(default)]
    pub routing: crate::routing::Policy,
}
impl Project {
    pub fn verify_folder(&self) -> Result<()> {
        if !self.direct
            || !self.root.is_dir()
            || dunce::canonicalize(&self.root).map_err(err)? != self.root
        {
            return Err("Project folder moved or is unavailable. Reopen the folder.".into());
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Route {
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub approved_non_claude: bool,
    pub model: String,
    pub local: bool,
    #[serde(default)]
    pub engine: Option<PathBuf>,
    #[serde(default)]
    pub weights: Option<PathBuf>,
}
impl Route {
    pub fn cli(&self) -> &'static str {
        match self.model.as_str() {
            // The disabled CVP preview remains an Opus route even when the
            // standard Claude test worker is pinned to Haiku.
            #[cfg(all(test, feature = "economy-tests"))]
            "claude-opus-5-6" => "claude",
            crate::quota::CLAUDE => "claude",
            crate::quota::GEMINI => "agy",
            _ => "codex",
        }
    }
    pub fn validate(&self, ai: bool, planner: bool) -> Result<()> {
        if self.local {
            if (ai && (!self.approved_non_claude || self.fingerprint.is_none())) || planner {
                return Err(
                    "Use hosted GPT for coordination and AI development until local model identity is verified.".into(),
                );
            }
            if !self.engine.as_ref().is_some_and(|p| {
                p.is_file()
                    && p.file_name()
                        .is_some_and(|f| f.eq_ignore_ascii_case("llama-server.exe"))
            }) || !self.weights.as_ref().is_some_and(|p| {
                p.is_file()
                    && p.extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case("gguf"))
            }) {
                return Err("Select a trusted llama-server.exe and a GGUF model.".into());
            }
        } else if (!self.model.starts_with("gpt-")
            && (self.cli() == "codex" || (ai && (planner || self.cli() == "claude"))))
            || self.engine.is_some()
            || self.weights.is_some()
        {
            return Err("Choose a hosted GPT model.".into());
        }
        if self.model.len() > 80
            || self.model.is_empty()
            || !self
                .model
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
        {
            return Err("Invalid model identifier.".into());
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Item {
    pub title: String,
    pub prompt: String,
    pub after: Vec<usize>,
}
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Plan {
    pub reply: String,
    pub tasks: Vec<Item>,
}
impl Plan {
    pub fn check(&self) -> Result<()> {
        if self.tasks.len() > 8 || self.reply.len() > 16000 {
            return Err("Plan is too large. Split the goal into smaller steps.".into());
        }
        for (i, t) in self.tasks.iter().enumerate() {
            crate::artifacts::ownership::paths(&t.prompt)?;
            if t.title.trim().is_empty()
                || t.title.len() > 180
                || t.prompt.trim().is_empty()
                || t.prompt.len() > 8000
                || t.prompt.contains('\0')
                || t.after.iter().any(|p| *p >= i)
            {
                return Err(
                    "Check task text and dependencies. Tasks may depend only on earlier rows."
                        .into(),
                );
            }
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Job {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate: Option<Box<crate::review::integration::Request>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair: Option<Box<crate::integration::RepairScope>>,
    #[serde(default)]
    pub sharing: crate::integration::Sharing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<crate::review::panel::recovery::Attempt>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fix_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<crate::review::panel::Round>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_check: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<crate::completion::Evidence>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub observations: Vec<crate::artifacts::Report>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<crate::review::Comment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<crate::review::Record>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub memory: String,
    #[serde(default)]
    pub reset: Option<u64>,
    pub id: String,
    pub project: String,
    pub parent: String,
    pub title: String,
    pub prompt: String,
    pub route: Route,
    #[serde(default)]
    pub decision: Option<crate::routing::Decision>,
    pub base: String,
    pub after: Vec<String>,
    pub planner: bool,
    pub state: String,
    pub detail: String,
    pub changes: String,
    #[serde(default)]
    pub accepted_revision: Option<String>,
    pub at: u64,
    pub event: u64,
    pub session: Option<String>,
    #[serde(default)]
    pub followup: Option<String>,
    pub plan: Option<Plan>,
    pub approved: bool,
    pub archived: bool,
    pub removed: bool,
}
impl Job {
    pub fn include_memory(&mut self) {
        if !self.memory.is_empty()
            && self.session.is_none()
            && self.followup.is_none()
            && !self.planner
        {
            self.prompt.push_str("\n\nProject reference notes\n");
            self.prompt.push_str(&self.memory);
        }
    }
    pub fn live(&self) -> bool {
        matches!(
            self.state.as_str(),
            "Starting" | "Running" | "Checking" | "Approval" | "Testing"
        )
    }
    pub fn branch(&self) -> String {
        format!("prism/{}", self.id)
    }
}
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Release {
    pub name: String,
    pub installed: String,
    pub offered: String,
    pub status: String,
    pub checked: u64,
    pub url: String,
}
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Db {
    #[cfg(not(feature = "webview"))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub batches: Vec<crate::verification::queue::Batch>,
    #[serde(skip)]
    pub agent_turn: bool,
    // Native verification reservations, keyed by project. Never restored.
    #[serde(skip)]
    pub verifying: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub verification: HashMap<String, crate::verification::state::Profile>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub candidates: HashMap<String, crate::integration::Candidate>,
    // Live candidate ID -> operation ID. A saved intent is never a live reservation.
    #[serde(skip)]
    pub integrating: HashMap<String, String>,
    #[serde(skip)]
    pub closing: bool,
    #[serde(default)]
    pub updates: HashMap<String, crate::updates::Update>,
    #[serde(skip_deserializing)]
    pub installing: Option<String>,
    #[serde(default)]
    pub local_tests: HashMap<String, crate::profiles::TestResult>,
    #[serde(skip)]
    pub testing: Option<String>,
    #[serde(default)]
    pub profiles: Vec<crate::profiles::Profile>,
    #[serde(default)]
    pub selected_profile: Option<String>,
    #[serde(default)]
    pub kev: Option<PathBuf>,
    #[serde(default)]
    pub kev_generation: u64,
    #[serde(default)]
    pub auto_kev: bool,
    #[serde(skip)]
    pub suggestions: HashMap<String, crate::kev::Suggestion>,
    #[serde(default)]
    pub allowances: HashMap<String, Capacity>,
    #[serde(default)]
    pub auto_resume: bool,
    #[serde(default)]
    pub claude_enabled: bool,
    pub version: u32,
    pub revision: u64,
    pub projects: Vec<Project>,
    pub jobs: Vec<Job>,
    pub releases: Vec<Release>,
    pub later: HashMap<String, String>,
    pub capacity: Option<Capacity>,
    pub theme: String,
    pub engine: Option<PathBuf>,
    pub weights: Option<PathBuf>,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Capacity {
    #[serde(default)]
    pub models: Vec<String>,
    pub windows: Vec<(u64, Option<u64>, Option<u64>)>,
    pub checked: u64,
}
impl Capacity {
    pub fn check(&self, model: Option<&str>) -> Result<()> {
        if !self.available() {
            return Err("Usage unavailable or exhausted. Check Usage before retrying.".into());
        }
        if model.is_some_and(|m| !self.models.iter().any(|s| s == m)) {
            return Err(
                "The CLI did not confirm this model. Choose an available model in a new plan."
                    .into(),
            );
        }
        Ok(())
    }
    pub fn available(&self) -> bool {
        !self.windows.is_empty()
            && self
                .windows
                .iter()
                .all(|(used, _, reset)| *used < 100 && reset.is_none_or(|r| r > now()))
    }
}
impl Db {
    #[cfg(not(feature = "webview"))]
    pub(crate) fn cycle_completion_policy(&mut self, id: &str, approval: bool) -> Result<()> {
        use crate::completion::Suite;
        let p = self
            .projects
            .iter_mut()
            .find(|p| p.id == id && !p.direct)
            .ok_or("Git project required.")?;
        p.completion_policy_revision = self.revision;
        if approval {
            p.require_review = !p.require_review;
        } else {
            p.suite = match p.suite {
                Suite::Off => Suite::Node,
                Suite::Node => Suite::Cargo,
                Suite::Cargo => Suite::Off,
            };
        }
        Ok(())
    }

    pub fn record_release(&mut self, mut info: Release) {
        if let Some(index) = self.releases.iter().position(|x| x.name == info.name) {
            let prev = &self.releases[index];
            if info.checked == 0 {
                info.checked = prev.checked;
            }
            if info.checked >= prev.checked {
                self.offer_update(&info);
                self.releases[index] = info;
            }
        } else {
            self.offer_update(&info);
            self.releases.push(info)
        }
    }
    pub fn open(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir).map_err(err)?;
        let path = dir.join("state.json");
        if !path.exists() {
            return Ok(Self {
                version: 1,
                theme: "dark".into(),
                ..Self::default()
            });
        }
        let mut db: Self = serde_json::from_slice(&fs::read(path).map_err(err)?).map_err(err)?;
        if !matches!(db.version, 1 | 2) {
            return Err("Unsupported state version. Data left intact.".into());
        }
        #[cfg(feature = "webview")]
        if !db.verification.is_empty() {
            return Err(
                "Open this verification profile in the native desktop. Data left intact.".into(),
            );
        }
        crate::integration::operations::recover(&mut db);
        #[cfg(not(feature = "webview"))]
        crate::verification::queue::recover(&mut db);
        for j in &mut db.jobs {
            for report in &mut j.observations {
                crate::artifacts::ownership::interrupt(report);
                crate::artifacts::cleanup::recover(dir, report);
            }
            if j.state == "Testing" {
                db.revision += 1;
                j.event = db.revision;
                j.state = "Review".into();
                j.detail = "Test run interrupted. Check the worktree and rerun tests.".into();
                j.evidence = None;
                continue;
            }
            // A restored pause, quota wait or failed launch may predate a
            // dispatch. Reserve its receipt before resume or supersession.
            // Only the native reconciliation path can verify the saved text.
            let receipt = j.candidate.is_some()
                && matches!(j.state.as_str(), "Held" | "Waiting" | "Failed" | "Stopped")
                && j.attempt.as_ref().is_some_and(|a| !a.sent)
                && transcript_path(dir, &j.id)?.try_exists().unwrap_or(true);
            if receipt {
                j.attempt.as_mut().unwrap().sent = true;
                j.reset = None;
            }
            if receipt
                || j.attempt.as_ref().is_some_and(|a| {
                    j.live()
                        || matches!(j.state.as_str(), "Queued" | "Recovering")
                        || (a.saved_plan() && matches!(j.state.as_str(), "Stopped" | "Failed"))
                })
            {
                db.revision += 1;
                j.event = db.revision;
                j.state = "Recovering".into();
                j.detail = "Checking saved review".into();
                continue;
            }
            // Queued and checking jobs never reached git worktree add. Require an explicit retry.
            if matches!(j.state.as_str(), "Queued" | "Checking")
                && !dir.join("wt").join(&j.id).exists()
            {
                db.revision += 1;
                j.event = db.revision;
                j.state = "Held".into();
                j.detail =
                    "Paused on restart before launch. Retry to check the route again.".into();
                continue;
            }
            if j.live() || j.state == "Queued" {
                db.revision += 1;
                j.event = db.revision;
                j.state = "Interrupted".into();
                j.detail =
                    "Prism restarted. Verify the session and checkout before continuing.".into();
            }
        }
        Ok(db)
    }
    pub(crate) fn storage_version(&self) -> u32 {
        if self.version == 1 && !self.verification.is_empty() {
            2
        } else {
            self.version
        }
    }
    pub fn save(&self, dir: &Path) -> Result<()> {
        let path = dir.join("state.json");
        let tmp = tempfile::NamedTempFile::new_in(dir).map_err(err)?;
        // Legacy hosts ignore unknown fields. Use a version they reject before
        // they can recover jobs or overwrite verification data.
        let upgraded;
        let version = self.storage_version();
        let state = if version != self.version {
            upgraded = Self {
                version,
                ..self.clone()
            };
            &upgraded
        } else {
            self
        };
        serde_json::to_writer(tmp.as_file(), state).map_err(err)?;
        tmp.as_file().sync_all().map_err(err)?;
        if path.exists() {
            fs::copy(&path, dir.join("state.previous.json")).map_err(err)?;
        }
        persist(tmp, &path)
    }
    pub fn project(&self, id: &str) -> Result<&Project> {
        self.projects
            .iter()
            .find(|p| p.id == id)
            .ok_or("Project not found.".into())
    }
    pub fn job(&self, id: &str) -> Result<&Job> {
        self.jobs
            .iter()
            .find(|j| j.id == id)
            .ok_or("Task not found.".into())
    }
    pub fn update(&mut self, id: &str, state: &str, detail: &str) -> Result<&mut Job> {
        self.ensure_source_free(id)?;
        let j = self
            .jobs
            .iter_mut()
            .find(|j| j.id == id)
            .ok_or("Task not found.")?;
        j.event = self.revision;
        j.at = now();
        j.state = state.into();
        j.detail = detail.into();
        Ok(j)
    }
    pub fn reply(&mut self, id: &str, text: String) -> Result<()> {
        let j = self.job(id)?;
        if j.planner
            || j.review.is_some()
            || j.archived
            || j.removed
            || j.session.is_none()
            || !matches!(
                j.state.as_str(),
                "Review" | "No changes" | "Failed" | "Stopped" | "Interrupted"
            )
        {
            return Err("This task is unavailable for replies.".into());
        }
        if text.trim().is_empty() || text.len() > 8000 || text.contains('\0') {
            return Err("Enter a message up to 8,000 bytes.".into());
        }
        let restricted = self.project(&j.project)?.routing.current.ai_project;
        j.route.validate(is_ai(&text) || restricted, false)?;
        let j = self.update(id, "Queued", "Follow-up queued")?;
        j.sharing = j.sharing.restrict(&text);
        j.evidence = None;
        j.followup = Some(text);
        Ok(())
    }
    pub fn queue_hold(&mut self, id: &str, pause: bool) -> Result<()> {
        let j = self.job(id)?;
        if j.attempt.as_ref().is_some_and(|a| a.sent) {
            return Err(
                "Review may have been sent. Check its saved result before retrying.".into(),
            );
        }
        let (from, to, reason) = if pause {
            (
                if j.state == "Waiting" {
                    "Waiting"
                } else {
                    "Queued"
                },
                "Held",
                "Paused by you",
            )
        } else {
            ("Held", "Queued", "Waiting for a task slot")
        };
        if j.archived || j.removed || j.state != from {
            return Err("This task has left the queue or changed state.".into());
        }
        self.update(id, to, reason)?.reset = None;
        Ok(())
    }
    fn integrations(&self) -> impl Iterator<Item = &crate::integration::Candidate> {
        self.integrating
            .keys()
            .filter_map(|id| self.candidates.get(id))
    }
    pub fn ensure_source_free(&self, id: &str) -> Result<()> {
        if self.integrations().any(|c| c.events.contains_key(id)) {
            return Err("Wait for the integration to finish before changing this task.".into());
        }
        Ok(())
    }
    fn integrations_in(&self, project: &str) -> usize {
        self.integrations().filter(|c| c.project == project).count()
            + usize::from(self.verifying.contains_key(project))
    }
    #[cfg(not(feature = "webview"))]
    pub fn check_verification_slot(&self, project: &Project) -> Result<()> {
        self.check_slot(project)?;
        let legacy = self
            .jobs
            .iter()
            .filter(|j| j.state == "Testing")
            .map(|j| &j.project)
            .chain(
                self.integrations()
                    .filter(|c| {
                        matches!(
                            c.intent.as_ref().map(|i| &i.op),
                            Some(crate::integration::operations::Operation::Test(_))
                        )
                    })
                    .map(|c| &c.project),
            );
        let mut count = self.verifying.len();
        for id in legacy {
            if id == &project.id {
                return Err("Wait for this project's tests to finish.".into());
            }
            count += 1;
        }
        if count >= 2
            || self.verifying.contains_key(&project.id)
            || self.installing.as_deref() == Some("Prism")
        {
            return Err("Wait for an available verification slot.".into());
        }
        Ok(())
    }
    pub fn check_slot(&self, project: &Project) -> Result<()> {
        if self.closing
            || self.jobs.iter().filter(|j| j.live()).count()
                + self.integrating.len()
                + self.verifying.len()
                >= 4
        {
            return Err("Wait for an available task slot.".into());
        }
        if self
            .jobs
            .iter()
            .filter(|j| j.live() && j.project == project.id)
            .count()
            + self.integrations_in(&project.id)
            >= project.limit
        {
            return Err("Project is at its parallel task limit.".into());
        }
        Ok(())
    }
    pub fn next(&self) -> Option<String> {
        if self.closing {
            return None;
        }
        #[cfg(all(test, feature = "economy-tests", not(feature = "webview")))]
        if !crate::review::panel::recovery::test_slot(self) {
            return None;
        }
        let live: Vec<_> = self.jobs.iter().filter(|j| j.live()).collect();
        if live.len() + self.integrating.len() + self.verifying.len() >= 4 {
            return None;
        }
        let done: HashSet<_> = self
            .jobs
            .iter()
            .filter(|j| j.state == "Accepted")
            .map(|j| &j.id)
            .collect();
        self.jobs
            .iter()
            .filter(|j| {
                j.state == "Queued"
                    && (!cfg!(feature = "webview") || j.candidate.is_none())
                    && self.installing.as_deref() != Some(j.route.cli())
                    && !j.archived
                    && j.after.iter().all(|d| done.contains(d))
                    && (!j.route.local
                        || (self.testing.is_none() && !live.iter().any(|x| x.route.local)))
                    && self.project(&j.project).is_ok_and(|p| {
                        live.iter().filter(|x| x.project == j.project).count()
                            + self.integrations_in(&j.project)
                            < p.limit
                            && (!p.direct
                                || !live.iter().any(|other| {
                                    self.project(&other.project).is_ok_and(|q| {
                                        q.direct
                                            && (q.root.starts_with(&p.root)
                                                || p.root.starts_with(&q.root))
                                    })
                                }))
                    })
            })
            .min_by_key(|j| j.session.is_none())
            .map(|j| j.id.clone())
    }
}
pub fn is_ai(s: &str) -> bool {
    let s = s.to_lowercase();
    s.split(|c: char| !c.is_alphanumeric()).any(|t| {
        matches!(
            t,
            "ai" | "llm"
                | "llms"
                | "llama"
                | "gpt"
                | "claude"
                | "gemini"
                | "kev"
                | "codex"
                | "gguf"
                | "inference"
                | "prism"
                | "rag"
                | "llamaindex"
                | "lora"
                | "embeddings"
                | "transformer"
                | "transformers"
                | "finetune"
        )
    }) || [
        "language model",
        "fine-tun",
        "neural network",
        "machine learning",
        "model training",
        "model evaluation",
        "fine tun",
        "prompt engineering",
        "agent orchestration",
        "vector search",
        "train a model",
        "model weights",
    ]
    .iter()
    .any(|v| s.contains(v))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn approve(db: &mut Db, items: Vec<Item>, route: Route) -> Result<()> {
        let choices = vec![None; items.len()];
        let selections = db
            .preview("a", Some("plan"), &items, &choices, None)?
            .into_iter()
            .map(|mut expected| {
                expected.route = route.clone();
                crate::routing::Selection {
                    choice: None,
                    expected,
                }
            })
            .collect();
        db.approve_routes("plan", items, selections, false)
    }
    fn fixture() -> (Db, Route, Vec<Item>) {
        let mut db = Db {
            version: 1,
            ..Default::default()
        };
        db.projects.push(Project {
            id: "a".into(),
            limit: 2,
            ..Default::default()
        });
        db.jobs.push(Job {
            id: "plan".into(),
            project: "a".into(),
            route: Route {
                model: "gpt-6-luna".into(),
                ..Default::default()
            },
            planner: true,
            state: "Proposed".into(),
            plan: Some(Plan::default()),
            ..Default::default()
        });
        let items = (0..3)
            .map(|i| Item {
                title: format!("Part {i}"),
                prompt: "Document a feature".into(),
                after: if i == 2 { vec![0] } else { vec![] },
            })
            .collect();
        (
            db,
            Route {
                model: "gpt-6-luna".into(),
                ..Default::default()
            },
            items,
        )
    }
    #[test]
    fn integration_scope_and_sharing_ordinary_plans_inherit_restrictions_without_scope() {
        use crate::integration::Sharing;
        for (text, expected) in [
            ("Use the local model", Sharing::NeedsApproval),
            ("Offline only", Sharing::LocalOnly),
            ("Do not send to the cloud", Sharing::LocalOnly),
            ("Keep this local", Sharing::LocalOnly),
        ] {
            let (mut db, route, items) = fixture();
            db.jobs[0].sharing = Sharing::NeedsApproval.restrict(text);
            approve(&mut db, items, route).unwrap();
            assert!(
                db.jobs[1..]
                    .iter()
                    .all(|j| j.sharing == expected && j.repair.is_none()),
                "{text}"
            );
        }
    }
    #[test]
    fn integration_scope_and_sharing_legacy_history_stays_unknown() {
        use crate::integration::{eligible, Sharing};
        let (mut db, route, items) = fixture();
        approve(&mut db, items, route).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut legacy = serde_json::to_value(&db).unwrap();
        for j in legacy["jobs"].as_array_mut().unwrap() {
            j.as_object_mut().unwrap().remove("sharing");
            j.as_object_mut().unwrap().remove("repair");
        }
        fs::write(dir.path().join("state.json"), legacy.to_string()).unwrap();
        let db = Db::open(dir.path()).unwrap();
        assert_eq!(db.jobs[1].sharing, Sharing::Unknown);
        assert!(db.jobs[1].repair.is_none());
        assert!(eligible(&db, "plan", &[db.jobs[1].id.clone(), db.jobs[2].id.clone()]).is_err());
    }

    #[cfg(not(feature = "webview"))]
    #[test]
    fn integration_scope_and_sharing_notes_and_consumed_local_replies_survive_restart() {
        use crate::{
            commands::{apply, Action},
            core::Core,
            integration::Sharing,
            routing::Selection,
        };
        let dir = tempfile::tempdir().unwrap();
        let mut db = Db::open(dir.path()).unwrap();
        db.closing = true; // No scheduler launches.
        let root = dunce::canonicalize(dir.path()).unwrap();
        let route = Route {
            model: "qwen3-4b".into(),
            local: true,
            fingerprint: Some("engine:qwen".into()),
            engine: Some(root.join("llama-server.exe")),
            weights: Some(root.join("qwen.gguf")),
            ..Default::default()
        };
        fs::write(route.engine.as_ref().unwrap(), b"fixture").unwrap();
        fs::write(route.weights.as_ref().unwrap(), b"fixture").unwrap();
        db.profiles.push(crate::profiles::Profile {
            name: "Qwen".into(),
            route: route.clone(),
        });
        db.select_profile("Qwen".into()).unwrap();
        let notes = "Offline only. Keep the examples here.";
        db.projects.push(Project {
            id: "a".into(),
            direct: true,
            root,
            memory: notes.into(),
            ..Default::default()
        });
        let core = std::sync::Arc::new(Core {
            db: std::sync::Mutex::new(db),
            dir: dir.path().into(),
            app: Default::default(),
            active: Default::default(),
            queue: Default::default(),
            git: Default::default(),
            checking: Default::default(),
        });
        let plan = apply(
            core.clone(),
            Action::Plan {
                id: "a".into(),
                prompt: "Use my local model to fix labels".into(),
                base: String::new(),
                model: "local/gguf".into(),
            },
        )
        .unwrap();
        let mut items = vec![
            Item {
                title: "Label".into(),
                prompt: "Fix a label".into(),
                after: vec![]
            };
            4
        ];
        items[2].title = "Local-only edits".into();
        items[3].prompt.push_str(". Never send to cloud.");
        let selections = core
            .db
            .lock()
            .unwrap()
            .preview("a", Some(&plan), &items, &[None, None, None, None], None)
            .unwrap()
            .into_iter()
            .map(|expected| Selection {
                choice: None,
                expected,
            })
            .collect();
        apply(
            core,
            Action::Approve {
                attachments: vec![(1, memory_stamp(notes, &route).unwrap())],
                id: plan,
                items,
                selections,
                confirm_risk: false,
            },
        )
        .unwrap();
        let db = Db::open(dir.path()).unwrap();
        assert_eq!(db.jobs[0].sharing, Sharing::NeedsApproval);
        assert_eq!(db.jobs[1].sharing, Sharing::NeedsApproval);
        assert!(db.jobs[2..].iter().all(|j| j.sharing == Sharing::LocalOnly));
        let id = db.jobs[1].id.clone();
        for instruction in [
            "OFFLINE-only",
            "Keep these changes local",
            "Keep changes local",
            "Keep all changes local",
            "No sharing",
            "No GitHub",
            "Do not post to GitHub",
            "Keep this offline",
            "No uploads",
        ] {
            let mut db = db.clone();
            db.jobs[1].session = Some("qwen".into());
            for text in [instruction, "Continue with the tests"] {
                db.update(&id, "Review", "").unwrap();
                db.reply(&id, text.into()).unwrap();
                db.update(&id, "Running", "").unwrap().followup = None;
            }
            db.update(&id, "Review", "").unwrap();
            db.save(dir.path()).unwrap();
            let saved = Db::open(dir.path()).unwrap();
            let reloaded = saved.job(&id).unwrap();
            assert_eq!(reloaded.sharing, Sharing::LocalOnly, "{instruction}");
        }
    }
    #[test]
    fn deferred_updates_and_offline_checks_do_not_change_work() {
        let (mut db, route, items) = fixture();
        approve(&mut db, items, route).unwrap();
        db.jobs[1].state = "Running".into();
        db.jobs[3].state = "Held".into();
        let jobs = serde_json::to_vec(&db.jobs).unwrap();
        db.record_release(Release {
            name: "codex".into(),
            installed: "1.0.0".into(),
            offered: "1.1.0".into(),
            checked: 3,
            ..Default::default()
        });
        db.later.insert("codex".into(), "1.1.0".into());
        for status in ["Couldn’t check", "Not installed"] {
            db.record_release(Release {
                name: "codex".into(),
                status: status.into(),
                ..Default::default()
            });
            assert_eq!(db.releases[0].checked, 3);
            assert!(db.releases[0].offered.is_empty());
        }
        for checked in [10, 5] {
            db.record_release(Release {
                name: "codex".into(),
                checked,
                offered: format!("1.2.{checked}"),
                ..Default::default()
            });
        }
        assert_eq!(db.releases.len(), 1);
        assert_eq!(db.releases[0].offered, "1.2.10");
        assert_ne!(db.later["codex"], db.releases[0].offered);
        assert_eq!(jobs, serde_json::to_vec(&db.jobs).unwrap());
    }
    #[test]
    fn missing_local_artifacts_and_incompatible_routes_fail_closed() {
        let (mut db, r, items) = fixture();
        let local = Route {
            local: true,
            model: "prism-gguf".into(),
            ..Default::default()
        };
        assert!(approve(&mut db, items.clone(), local).is_err());
        let changed = Route {
            model: "gpt-other".into(),
            ..r
        };
        assert!(approve(&mut db, items, changed).is_err());
        assert_eq!(db.jobs.len(), 1);
        assert!(!db.jobs[0].approved);
    }
    #[test]
    fn approve_once_and_wait_for_commit() {
        let (mut db, r, items) = fixture();
        approve(&mut db, items.clone(), r.clone()).unwrap();
        assert!(approve(&mut db, items, r).is_err());
        assert_eq!(db.jobs.len(), 4);
        for n in [1, 2] {
            assert_eq!(db.next(), Some(db.jobs[n].id.clone()));
            db.jobs[n].state = "Running".into();
        }
        assert_eq!(db.next(), None);
        db.jobs[1].state = "Review".into();
        assert_eq!(db.next(), None);
        db.jobs[1].state = "Accepted".into();
        assert_eq!(db.next(), Some(db.jobs[3].id.clone()));
    }
    #[test]
    fn reject_cycle_and_wrong_destination() {
        let (mut db, r, mut items) = fixture();
        items[0].after = vec![2];
        assert!(approve(&mut db, items, r).is_err());
        assert_eq!(db.jobs.len(), 1);
        assert!(is_ai("Build an LLM router"));
        assert!(Route {
            model: "claude".into(),
            ..Default::default()
        }
        .validate(true, true)
        .is_err());
        assert!(Route {
            model: "local".into(),
            local: true,
            ..Default::default()
        }
        .validate(true, false)
        .is_err());
    }
    #[test]
    fn restart_preserves_project_boundaries_without_replay() {
        let (mut db, r, items) = fixture();
        db.projects[0].notes = "private".into();
        db.projects.push(Project {
            id: "b".into(),
            ..Default::default()
        });
        approve(&mut db, items, r).unwrap();
        db.jobs[1].state = "Running".into();
        let dir = tempfile::tempdir().unwrap();
        db.save(dir.path()).unwrap();
        db.save(dir.path()).unwrap();
        let db = Db::open(dir.path()).unwrap();
        assert_eq!(db.next(), None);
        assert!(db.project("b").unwrap().notes.is_empty());
        assert_eq!(db.project("a").unwrap().notes, "private");
        assert_eq!(db.jobs[1].state, "Interrupted");
        assert!(db.jobs.iter().skip(2).all(|j| j.state == "Held"));
        assert!(dir.path().join("state.previous.json").exists());
    }
}
