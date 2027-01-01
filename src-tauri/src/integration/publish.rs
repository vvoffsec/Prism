//! The durable intent is an Unknown receipt. Neither a restart nor a
//! cancelled caller authorizes a second write. Keep previously observed
//! successes separate from the latest remote observation.
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub remote: String,
    pub branch: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    Push,
    OpenDraft,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Destination {
    pub host: String,
    pub account: String,
    pub account_id: String,
    pub repository: String,
    pub repository_id: String,
    pub fetch: String,
    pub push: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Confirmed,
    Absent,
    Divergent,
    Unknown,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    pub state: String,
    pub draft: bool,
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub base_oid: String,
    #[serde(default)]
    pub head: String,
    #[serde(default)]
    pub head_oid: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub target: Target,
    pub destination: Destination,
    pub base_oid: String,
    pub head: String,
    pub head_oid: String,
    #[serde(default)]
    pub observed_base_oid: Option<String>,
    #[serde(default)]
    pub observed_head_oid: Option<String>,
    pub step: Step,
    pub outcome: Outcome,
    pub shared: bool,
    // A successful CLI response can precede drift or unavailable readback.
    pub created: bool,
    pub created_url: Option<String>,
    pub pr: Option<PullRequest>,
}

#[cfg(not(feature = "webview"))]
pub use native::*;

#[cfg(not(feature = "webview"))]
mod native {
    use super::*;
    use crate::{
        chat,
        core::Core,
        err, git,
        integration::{
            capture::object_id,
            github::{self, Installed, Publication, Transport},
            operations, Candidate,
        },
        state,
        verification::targets,
        Result,
    };
    use serde_json::Value;
    use std::{
        path::Path,
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::Duration,
    };

    const PAUSED: &str = "Check the saved GitHub branch or pull request before continuing. External changes can race these checks.";
    const CHANGED: &str = "Publication changed. Review the current destination again.";
    const UNKNOWN: &str = "Could not verify the full GitHub pull request history.";

    pub fn next(c: &Candidate) -> Result<Step> {
        let Some(r) = c.publication.as_deref() else {
            return Ok(Step::Push);
        };
        if r.pr.is_some() || r.created || r.created_url.is_some() {
            return Err("Inspect the existing pull request on GitHub.".into());
        }
        match (r.step, r.outcome, r.shared) {
            (Step::Push, Outcome::Absent, false) => Ok(Step::Push),
            (Step::Push, Outcome::Confirmed, true) | (Step::OpenDraft, Outcome::Absent, true) => {
                Ok(Step::OpenDraft)
            }
            _ => Err(PAUSED.into()),
        }
    }

    pub(crate) fn check_binding(p: &Publication) -> Result<()> {
        if let Some(r) = p.candidate.publication.as_deref() {
            if r.destination != p.destination
                || r.target != p.target
                || r.base_oid != p.base_oid
                || r.head != p.head
                || r.head_oid != p.head_oid
            {
                return Err(CHANGED.into());
            }
        }
        Ok(())
    }

    pub(crate) fn send(
        root: &Path,
        url: &str,
        branch: &str,
        oid: &str,
        stop: &AtomicBool,
    ) -> Result<()> {
        let mut cmd = git::transport(root)?;
        #[cfg(test)]
        integration_publication::isolate_hooks(&mut cmd, Path::new(url))?;
        let reference = format!("refs/heads/{branch}");
        cmd.env(
            "GIT_ALLOW_PROTOCOL",
            if cfg!(test) { "file" } else { "https" },
        )
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GCM_INTERACTIVE", "Never")
        .env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES")
        .args([
            "-c",
            "http.followRedirects=false",
            "-c",
            "push.pushOption=",
            "-c",
            "push.negotiate=false",
            "push",
            "--porcelain",
            "--no-follow-tags",
            "--recurse-submodules=no",
            &format!("--force-with-lease={reference}:"),
            "--",
            url,
            &format!("{oid}:{reference}"),
        ]);
        match git::bounded(cmd, &[], 64 * 1024, stop) {
            // An identical concurrent creation gives exit zero and '='.
            // Only '*' acknowledges creation. Readback can still prove sharing.
            Ok((0, bytes))
                if bytes
                    .split(|b| *b == b'\n')
                    .any(|row| row.starts_with(b"*\t")) =>
            {
                Ok(())
            }
            _ => Err(PAUSED.into()),
        }
    }

    const PULLS: &str =
        "query=query Pulls($owner:String!, $name:String!, $head:String!, $after:String) {
        viewer { login id }
        repository(owner:$owner,name:$name) {
            id nameWithOwner url isFork viewerPermission
            pullRequests(first:50,after:$after,headRefName:$head,states:[OPEN,CLOSED,MERGED]) {
                totalCount pageInfo { hasNextPage endCursor }
                nodes { number url state isDraft headRefName baseRefName headRefOid baseRefOid
                    baseRepository { id nameWithOwner } headRepository { id nameWithOwner }
                }
            }
        }
    }";

    fn remote<'a>(response: &'a Value, d: &Destination) -> Result<&'a Value> {
        let repo = &response["data"]["repository"];
        if response["data"]["viewer"]["id"] != d.account_id
            || repo["id"] != d.repository_id
            || repo["nameWithOwner"] != d.repository
            || d.host != "github.com"
            || d.account != github::ACCOUNT
        {
            return Err(CHANGED.into());
        }
        Ok(repo)
    }

    fn link(d: &Destination, number: u64) -> String {
        format!("https://github.com/{}/pull/{number}", d.repository)
    }

    fn search(
        transport: &dyn Transport,
        r: &Receipt,
        stop: &AtomicBool,
    ) -> Result<(Outcome, Option<PullRequest>)> {
        let d = &r.destination;
        let (owner, name) = d.repository.split_once('/').ok_or(UNKNOWN)?;
        let mut after = String::new();
        let mut total = None;
        let mut seen = std::collections::BTreeSet::new();
        let mut found = None;
        let mut divergent = false;
        for _ in 0..10 {
            let owner = format!("owner={owner}");
            let name = format!("name={name}");
            let head = format!("head={}", r.head);
            let mut args = vec![
                "api",
                "graphql",
                "--hostname",
                "github.com",
                "-f",
                PULLS,
                "-f",
                &owner,
                "-f",
                &name,
                "-f",
                &head,
            ];
            if !after.is_empty() {
                args.extend(["-f", &after]);
            }
            let bytes = transport.gh(&args, stop).map_err(|_| UNKNOWN)?;
            let response = github::verified(&bytes, &d.repository)?;
            let page = &remote(&response, d)?["pullRequests"];
            let count = page["totalCount"].as_u64().ok_or(UNKNOWN)?;
            let nodes = page["nodes"].as_array().ok_or(UNKNOWN)?;
            if total.replace(count).is_some_and(|old| old != count)
                || count > 500
                || nodes.len() > 50
            {
                return Err(UNKNOWN.into());
            }
            for node in nodes {
                let number = node["number"].as_u64().filter(|n| *n > 0).ok_or(UNKNOWN)?;
                if !seen.insert(number) || node["headRefName"] != r.head {
                    return Err(UNKNOWN.into());
                }
                let base = &node["baseRepository"];
                let head = &node["headRepository"];
                if base["id"] != d.repository_id || base["nameWithOwner"] != d.repository {
                    return Err(UNKNOWN.into());
                }
                if head["id"] != d.repository_id || head["nameWithOwner"] != d.repository {
                    if head["id"]
                        .as_str()
                        .is_some_and(|id| !id.is_empty() && id != d.repository_id)
                        && head["nameWithOwner"].as_str().is_some_and(|name| {
                            !name.is_empty() && !name.eq_ignore_ascii_case(&d.repository)
                        })
                    {
                        continue; // Same branch name in another repository.
                    }
                    return Err(UNKNOWN.into());
                }
                let url = link(d, number);
                let state = node["state"].as_str().ok_or(UNKNOWN)?;
                if node["url"] != url || !matches!(state, "OPEN" | "CLOSED" | "MERGED") {
                    return Err(UNKNOWN.into());
                }
                if found.is_some()
                    || r.created_url.as_ref().is_some_and(|u| *u != url)
                    || r.pr.as_ref().is_some_and(|p| p.number != number)
                {
                    divergent = true;
                    continue;
                }
                let pr = PullRequest {
                    number,
                    url,
                    state: state.into(),
                    draft: node["isDraft"].as_bool().ok_or(UNKNOWN)?,
                    base: node["baseRefName"]
                        .as_str()
                        .filter(|s| {
                            !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control)
                        })
                        .ok_or(UNKNOWN)?
                        .into(),
                    base_oid: object_id(node["baseRefOid"].as_str().ok_or(UNKNOWN)?)?.into(),
                    head: r.head.clone(),
                    head_oid: object_id(node["headRefOid"].as_str().ok_or(UNKNOWN)?)?.into(),
                };
                divergent |= pr.base != r.target.branch
                    || pr.head_oid != r.head_oid
                    || pr.base_oid != r.base_oid;
                found = Some(pr);
            }
            let info = &page["pageInfo"];
            if !info["hasNextPage"].as_bool().ok_or(UNKNOWN)? {
                if seen.len() as u64 != count {
                    return Err(UNKNOWN.into());
                }
                return Ok(
                    if divergent
                        || found.is_none()
                            && (r.created || r.created_url.is_some() || r.pr.is_some())
                    {
                        // Refresh a known PR even if it was subsequently
                        // closed or retargeted. Do not adopt an ambiguous PR.
                        let known = found.filter(|p| {
                            r.pr.as_ref().is_some_and(|old| old.number == p.number)
                                || r.created_url.as_ref() == Some(&p.url)
                        });
                        (Outcome::Divergent, known)
                    } else if found.is_some() {
                        (Outcome::Confirmed, found)
                    } else {
                        (Outcome::Absent, None)
                    },
                );
            }
            let cursor = info["endCursor"]
                .as_str()
                .filter(|c| {
                    !c.is_empty()
                        && c.len() < 4096
                        && c.is_ascii()
                        && !c.chars().any(char::is_control)
                })
                .ok_or(UNKNOWN)?;
            if nodes.is_empty() || seen.len() as u64 >= count || after == format!("after={cursor}")
            {
                return Err(UNKNOWN.into());
            }
            after = format!("after={cursor}");
        }
        Err(UNKNOWN.into())
    }

    fn observed_oid(reference: &Value, branch: &str) -> Result<Option<String>> {
        if reference.is_null() {
            return Ok(None);
        }
        let oid = object_id(reference["target"]["oid"].as_str().ok_or(PAUSED)?)?;
        if !github::matches_ref(reference, branch, oid) {
            return Err(PAUSED.into());
        }
        Ok(Some(oid.into()))
    }

    // Observe the original and shared refs independently. A moved original
    // must not erase evidence of a successful write.
    fn observe(r: &mut Receipt, transport: &dyn Transport, stop: &AtomicBool) -> Result<Outcome> {
        let pulls = if r.step == Step::OpenDraft {
            let (outcome, pr) = search(transport, r, stop).unwrap_or((Outcome::Unknown, None));
            if let Some(pr) = pr {
                r.pr = Some(pr);
            }
            outcome
        } else {
            Outcome::Confirmed
        };
        let data = github::observe(
            transport,
            stop,
            &r.destination.repository,
            &r.target.branch,
            &r.head,
        )?;
        let repo = remote(&data, &r.destination)?;
        r.observed_head_oid = observed_oid(repo.get("head").ok_or(PAUSED)?, &r.head)?;
        let exact = r.observed_head_oid.as_ref() == Some(&r.head_oid);
        r.shared |= exact;
        r.observed_base_oid = observed_oid(repo.get("base").ok_or(PAUSED)?, &r.target.branch)?;
        if r.observed_base_oid.as_ref() != Some(&r.base_oid) {
            return Ok(Outcome::Divergent);
        }
        if exact {
            Ok(pulls)
        } else if r.observed_head_oid.is_none() && !r.shared && r.step == Step::Push {
            Ok(Outcome::Absent)
        } else {
            Ok(Outcome::Divergent)
        }
    }

    fn save(core: &Core, expected: &Candidate, receipt: &Receipt) -> Result<Candidate> {
        core.change(|db| {
            let c = db.candidates.get_mut(&expected.id).ok_or(CHANGED)?;
            if c != expected {
                return Err(CHANGED.into());
            }
            c.publication = Some(Box::new(receipt.clone()));
            c.revision = db.revision;
            Ok(c.clone())
        })
    }

    // Receipt updates advance the revision needed to resume a sent or
    // queued reader. Keep it stable until the review has finished.
    pub(crate) fn review_pending(db: &state::Db, id: &str) -> bool {
        db.jobs.iter().any(|j| {
            j.candidate.as_ref().is_some_and(|r| r.id == id)
                && (j.live()
                    || crate::review::panel::recovery::uncertain(j)
                    || matches!(
                        j.state.as_str(),
                        "Recovering" | "Queued" | "Waiting" | "Held"
                    ))
        })
    }

    // Register with shutdown and the scheduler even for recovery. Reading
    // remote state remains possible after local edits or policy changes.
    fn reserved<T>(
        core: &Core,
        c: &Candidate,
        cancel: &AtomicBool,
        run: impl FnOnce(&AtomicBool, &str) -> Result<T>,
    ) -> Result<T> {
        let token = state::id();
        let control = chat::controls().0;
        let stop = control.stop.clone();
        {
            let _queue = core.queue.lock().map_err(err)?;
            let _git = core.git.lock().map_err(err)?;
            let mut active = core.active.lock().map_err(err)?;
            let mut db = core.db.lock().map_err(err)?;
            if review_pending(&db, &c.id) {
                return Err("Finish the pending review before checking GitHub.".into());
            }
            if cancel.load(Ordering::Acquire)
                || operations::available(&db, &active, &c.id, c.revision)? != c
            {
                return Err(CHANGED.into());
            }
            db.integrating.insert(c.id.clone(), token.clone());
            active.insert(c.id.clone(), control);
        }
        // The UI's navigation cancellation and Core::stop/close must both
        // interrupt the same bounded child. This relay lives only for the call.
        let result = std::thread::scope(|scope| {
            let (tx, rx) = mpsc::channel::<()>();
            let flag = stop.clone();
            scope.spawn(move || {
                while matches!(
                    rx.recv_timeout(Duration::from_millis(25)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    if cancel.load(Ordering::Acquire) {
                        flag.store(true, Ordering::Release);
                        break;
                    }
                }
            });
            let result = run(&stop, &token);
            drop(tx);
            result
        });
        let mut active = core.active.lock().map_err(err)?;
        core.db.lock().map_err(err)?.integrating.remove(&c.id);
        active.remove(&c.id);
        result
    }

    pub fn reconcile(core: &Core, id: &str) -> Result<Outcome> {
        reconcile_with(core, id, &Installed, &AtomicBool::new(false))
    }

    pub(crate) fn reconcile_with(
        core: &Core,
        id: &str,
        transport: &dyn Transport,
        cancel: &AtomicBool,
    ) -> Result<Outcome> {
        let c = core
            .db
            .lock()
            .map_err(err)?
            .candidates
            .get(id)
            .cloned()
            .ok_or(CHANGED)?;
        let mut r = c.publication.as_deref().cloned().ok_or(CHANGED)?;
        reserved(core, &c, cancel, |stop, _| {
            r.outcome = observe(&mut r, transport, stop).unwrap_or(Outcome::Unknown);
            save(core, &c, &r)?;
            Ok(r.outcome)
        })
    }

    pub fn push(core: &Core, p: &Publication, stop: &AtomicBool) -> Result<Receipt> {
        write_with(core, p, Step::Push, &Installed, stop)
    }

    pub fn open_draft(core: &Core, p: &Publication, stop: &AtomicBool) -> Result<Receipt> {
        write_with(core, p, Step::OpenDraft, &Installed, stop)
    }

    pub(crate) fn write_with(
        core: &Core,
        p: &Publication,
        step: Step,
        transport: &dyn Transport,
        cancel: &AtomicBool,
    ) -> Result<Receipt> {
        let c = &p.candidate;
        if step != p.step || next(c)? != step {
            return Err(CHANGED.into());
        }
        check_binding(p)?;
        reserved(core, c, cancel, |stop, owner| {
            let mut r = Receipt {
                target: p.target.clone(),
                destination: p.destination.clone(),
                base_oid: p.base_oid.clone(),
                head: p.head.clone(),
                head_oid: p.head_oid.clone(),
                observed_head_oid: None,
                observed_base_oid: None,
                step,
                outcome: Outcome::Unknown,
                shared: step == Step::OpenDraft,
                created: false,
                created_url: None,
                pr: None,
            };
            github::verify_owned(core, p, step, transport, stop, Some(owner))?;
            if step == Step::OpenDraft {
                r.outcome = observe(&mut r, transport, stop).unwrap_or(Outcome::Unknown);
                if r.outcome != Outcome::Absent {
                    save(core, c, &r)?;
                    return if r.outcome == Outcome::Confirmed {
                        Ok(r)
                    } else {
                        Err(PAUSED.into())
                    };
                }
                r.outcome = Outcome::Unknown;
            }
            // Recheck every live source and the exact registered checkout
            // after potentially slow GitHub reads, before saving consent.
            let (_, verification) = targets::publication(core, c, Some(owner), stop)?;
            if verification != p.verification {
                return Err(CHANGED.into());
            }
            if github::urls(git::Git::new(&c.root, stop), &p.target.remote)?
                != (p.destination.fetch.clone(), p.destination.push.clone())
            {
                return Err(CHANGED.into());
            }
            // A confirmation is consumed by advancing the saved revision.
            // Nothing that can send code or draft text runs before this save.
            let pending = core.change(|db| {
                if db.closing || stop.load(Ordering::Acquire) || cancel.load(Ordering::Acquire) {
                    return Err(PAUSED.into());
                }
                targets::validate_publication(db, c, p.verification.as_ref(), Some(owner))?;
                if !p.current_readers(db) {
                    return Err(CHANGED.into());
                }
                let current = db.candidates.get_mut(&c.id).ok_or(CHANGED)?;
                current.revision = db.revision;
                current.publication = Some(Box::new(r.clone()));
                Ok(current.clone())
            })?;
            if cancel.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
                return Err(PAUSED.into());
            }
            match step {
                Step::Push => {
                    r.shared = transport
                        .push(&c.root, &p.destination.push, &p.head, &p.head_oid, stop)
                        .is_ok();
                }
                Step::OpenDraft => {
                    let repo = format!("github.com/{}", p.destination.repository);
                    let args = [
                        "pr",
                        "create",
                        "--repo",
                        &repo,
                        "--base",
                        &p.target.branch,
                        "--head",
                        &p.head,
                        "--draft",
                        "--title",
                        &p.draft.title,
                        "--body",
                        &p.draft.body,
                    ];
                    if let Ok(bytes) = transport.gh(&args, stop) {
                        r.created = true;
                        let url = std::str::from_utf8(&bytes).unwrap_or_default().trim();
                        if let Some(n) = url.rsplit('/').next().and_then(|s| s.parse::<u64>().ok())
                        {
                            if n > 0 && url == link(&r.destination, n) {
                                r.created_url = Some(url.into());
                            }
                        }
                    }
                }
            }
            r.outcome = observe(&mut r, transport, stop).unwrap_or(Outcome::Unknown);
            save(core, &pending, &r).map_err(|_| PAUSED)?;
            if r.outcome == Outcome::Confirmed {
                Ok(r)
            } else {
                Err(PAUSED.into())
            }
        })
    }
}

#[cfg(all(test, not(feature = "webview")))]
pub(crate) mod integration_publication {
    use super::*;
    use crate::{
        err, git,
        integration::github::{
            self,
            integration_destination::{setup, URL},
            Draft, Step, Transport,
        },
        state::Db,
        Result,
    };
    use serde_json::{json, Value};
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::{
            atomic::{AtomicBool, Ordering},
            Mutex,
        },
    };

    static RUN: AtomicBool = AtomicBool::new(false);

    // The sender gets a controlled hook directory outside both template
    // locations. The local receive-pack drops command overrides, so its
    // repository also starts without templates or inherited hook settings.
    fn sender_hooks(bare: &Path) -> PathBuf {
        bare.join("fixture-sender-hooks")
    }

    fn init_bare(bare: &Path) -> Result<()> {
        fs::create_dir(bare).map_err(err)?;
        git::run(bare, &["init", "--bare", "--template="])?;
        fs::create_dir(sender_hooks(bare)).map_err(err)
    }

    pub(super) fn isolate_hooks(cmd: &mut std::process::Command, bare: &Path) -> Result<()> {
        let hooks = sender_hooks(bare);
        cmd.env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG_COUNT")
            .env("GIT_CONFIG_GLOBAL", "NUL")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", &format!("core.hooksPath={}", git::path(&hooks)?)]);
        Ok(())
    }

    // Real pre-push hooks and receive-pack, restricted to a disposable file transport.
    pub struct Offline {
        pub bare: PathBuf,
        pub response: Mutex<Value>,
        pub pages: Mutex<Vec<Value>>,
        pub creates: Mutex<Vec<Vec<String>>>,
        pub pushes: Mutex<usize>,
        pub fail_save: Mutex<Option<PathBuf>>,
        pub edit_during_read: Mutex<Option<PathBuf>>,
        pub cancel_create: AtomicBool,
    }

    impl Offline {
        pub fn new(root: &Path, bare: PathBuf, branch: &str, base: &str) -> Result<Self> {
            init_bare(&bare)?;
            send(root, git::path(&bare)?, branch, base, &RUN)?;
            Ok(Self {
                bare,
                response: Mutex::new(github::integration_destination::fake(branch, base).response),
                pages: Mutex::new(Vec::new()),
                creates: Default::default(),
                pushes: Default::default(),
                fail_save: Default::default(),
                edit_during_read: Default::default(),
                cancel_create: Default::default(),
            })
        }
        pub fn pr(&self, state: &str) -> Value {
            let response = self.response.lock().unwrap();
            let r = &response["data"]["repository"];
            let repo = json!({"id":"repo-1","nameWithOwner":"vvoffsec/Prism"});
            json!({"number":17,"state":state,"isDraft":state=="OPEN",
                "url":"https://github.com/vvoffsec/Prism/pull/17",
                "baseRepository":repo,"headRepository":repo,
                "baseRefName":r["base"]["name"],"headRefName":r["head"]["name"],
                "baseRefOid":r["base"]["target"]["oid"],"headRefOid":r["head"]["target"]["oid"]})
        }
    }
    pub fn page(nodes: Value, total: usize, more: bool) -> Value {
        json!({"nodes":nodes,"totalCount":total,
            "pageInfo":{"hasNextPage":more,"endCursor":"cursor-1"}})
    }
    impl Transport for Offline {
        fn push(
            &self,
            root: &Path,
            url: &str,
            branch: &str,
            oid: &str,
            stop: &AtomicBool,
        ) -> Result<()> {
            assert_eq!(url, URL);
            *self.pushes.lock().unwrap() += 1;
            send(root, git::path(&self.bare)?, branch, oid, stop)?;
            self.response.lock().unwrap()["data"]["repository"]["head"] = json!({"name":branch,"prefix":"refs/heads/","target":{"__typename":"Commit","oid":oid}});
            if let Some(path) = self.fail_save.lock().unwrap().take() {
                fs::remove_file(&path).map_err(err)?;
                fs::create_dir(path).map_err(err)?;
                return Err("Lost response".into());
            }
            Ok(())
        }
        fn gh(&self, args: &[&str], stop: &AtomicBool) -> Result<Vec<u8>> {
            if stop.load(Ordering::Acquire) {
                return Err("Cancelled".into());
            }
            if args.starts_with(&["pr", "create"]) {
                self.creates
                    .lock()
                    .unwrap()
                    .push(args.iter().map(|s| s.to_string()).collect());
                *self.pages.lock().unwrap() = vec![page(json!([self.pr("OPEN")]), 1, false)];
                if self.cancel_create.load(Ordering::Acquire) {
                    stop.store(true, Ordering::Release);
                }
                return Ok(b"https://github.com/vvoffsec/Prism/pull/17\n".to_vec());
            }
            assert!(args.starts_with(&["api", "graphql"]));
            if let Some(path) = self.edit_during_read.lock().unwrap().take() {
                fs::write(path, "module.exports=42\n").map_err(err)?;
            }
            let mut response = self.response.lock().unwrap().clone();
            if args.iter().any(|s| s.contains("pullRequests(")) {
                let pages = self.pages.lock().unwrap();
                let after = args.contains(&"after=cursor-1");
                response["data"]["repository"]["pullRequests"] = if pages.is_empty() {
                    page(json!([]), 0, false)
                } else {
                    pages
                        .get(usize::from(after))
                        .ok_or("Unavailable page")?
                        .clone()
                };
            }
            Ok(response.to_string().into_bytes())
        }
    }

    #[test]
    fn integration_publication_bounded_push_stops_a_blocking_hook() -> Result<()> {
        use std::{
            thread,
            time::{Duration, Instant},
        };
        let dir = tempfile::tempdir().map_err(err)?;
        let repo = dir.path();
        git::run(repo, &["init"])?;
        git::run(
            repo,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--allow-empty",
                "-m",
                "test",
            ],
        )?;
        let oid = git::head(repo)?;
        let bare = repo.join("protected.git");
        init_bare(&bare)?;
        fs::write(
            sender_hooks(&bare).join("pre-push"),
            "#!/bin/sh\necho started > hook-started\nsleep 2\necho leaked > hook-survived\n",
        )
        .map_err(err)?;
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            let push = scope.spawn(|| send(repo, git::path(&bare)?, "test", &oid, &stop));
            let start = Instant::now();
            while !repo.join("hook-started").exists()
                && !push.is_finished()
                && start.elapsed() < Duration::from_secs(15)
            {
                thread::sleep(Duration::from_millis(20));
            }
            stop.store(true, Ordering::Release);
            assert!(push.join().unwrap().is_err());
        });
        assert!(repo.join("hook-started").exists());
        thread::sleep(Duration::from_millis(2600));
        assert!(!repo.join("hook-survived").exists());
        assert!(git::run(&bare, &["for-each-ref"])?.is_empty());
        Ok(())
    }

    #[test]
    fn integration_publication_new_ref_only_hook_lease_and_tags() -> Result<()> {
        let d = tempfile::tempdir().map_err(err)?;
        let repo = d.path();
        let run = |args: &[&str]| git::run(repo, args);
        run(&["init"])?;
        run(&["config", "user.name", "Test"])?;
        run(&["config", "user.email", "test@example.invalid"])?;
        run(&["commit", "--allow-empty", "-m", "initial"])?;
        let original = git::head(repo)?;
        let fake = Offline::new(repo, repo.join("remote.git"), "original", &original)?;
        run(&["commit", "--allow-empty", "-m", "combined"])?;
        let oid = git::head(repo)?;
        run(&["config", "push.followTags", "true"])?;
        run(&["tag", "-a", "unapproved", "-m", "private"])?;
        let remote = |args: &[&str]| git::run(&fake.bare, args);
        let push = || send(repo, git::path(&fake.bare)?, "approved", &oid, &RUN);
        let hook = sender_hooks(&fake.bare).join("pre-push");
        fs::write(&hook, "#!/bin/sh\nexit 1\n").map_err(err)?;
        assert!(push().is_err());
        fs::remove_file(hook).map_err(err)?;
        assert_eq!(
            remote(&["for-each-ref", "--format=%(refname)"])?,
            "refs/heads/original"
        );
        push()?;
        let new_refs = remote(&["for-each-ref", "--format=%(refname)"])?
            .lines()
            .filter(|s| *s != "refs/heads/original")
            .map(String::from)
            .collect::<Vec<_>>();
        assert_eq!(new_refs, vec!["refs/heads/approved"]);
        assert_eq!(remote(&["rev-parse", "approved"])?, oid);
        // An up-to-date ref is not proof that this command created it.
        assert!(push().is_err());
        let remote_parents = remote(&["show", "-s", "--format=%P", "approved"])?
            .split_whitespace()
            .map(String::from)
            .collect::<Vec<_>>();
        assert_eq!(remote_parents, vec![original.clone()]);
        // The advertised absence could have changed after the preview.
        remote(&["update-ref", "refs/heads/race", &original])?;
        assert!(send(repo, git::path(&fake.bare)?, "race", &oid, &RUN).is_err());
        assert_eq!(remote(&["rev-parse", "race"])?, original);
        Ok(())
    }

    #[test]
    fn integration_publication_lost_push_and_separate_draft() -> Result<()> {
        let (f, c, target, _) = setup()?;
        let core = &f.core;
        let fake = Offline::new(&f.repo, core.dir.join("bare.git"), &target.branch, &c.base)?;
        let saved = || core.db.lock().unwrap().candidates[&c.id].clone();
        let preview = |step| {
            github::preview_with(
                core,
                &saved(),
                &target,
                &Draft::default(),
                step,
                &fake,
                &RUN,
            )
        };
        let p = preview(Step::Push)?;
        let push = || write_with(core, &p, Step::Push, &fake, &RUN);
        assert!(write_with(core, &p, Step::OpenDraft, &fake, &RUN).is_err());
        let cancelled = AtomicBool::new(true);
        assert!(write_with(core, &p, Step::Push, &fake, &cancelled).is_err());
        for flag in ["assume-unchanged", "skip-worktree"] {
            let path = &c.checkout.as_ref().unwrap().path;
            git::run(path, &["update-index", &format!("--{flag}"), "left.cjs"])?;
            let reason = push().err().expect("Hidden index flag must block sharing");
            assert!(reason.contains("hidden"), "{reason}");
            git::run(path, &["update-index", &format!("--no-{flag}"), "left.cjs"])?;
        }
        assert_eq!(*fake.pushes.lock().unwrap(), 0);
        let worker = f.wt(0).join("left.cjs");
        let original = fs::read(&worker).map_err(err)?;
        *fake.edit_during_read.lock().unwrap() = Some(worker.clone());
        let reason = push().err().expect("worker edit during verification");
        assert!(reason.contains(&f.workers[0]), "{reason}");
        assert_eq!(*fake.pushes.lock().unwrap(), 0);
        fs::write(&worker, &original).map_err(err)?;
        let backup = core.dir.join("state.previous.json");
        fs::remove_file(&backup).map_err(err)?;
        fs::create_dir(&backup).map_err(err)?;
        assert!(push().is_err());
        assert_eq!(*fake.pushes.lock().unwrap(), 0);
        assert!(saved().publication.is_none());
        fs::remove_dir(&backup).map_err(err)?;
        core.change(|_| Ok(()))?;
        *fake.fail_save.lock().unwrap() = Some(backup.clone());
        assert!(push().is_err());
        assert_eq!(*fake.pushes.lock().unwrap(), 1);
        fs::remove_dir(backup).map_err(err)?;
        *core.db.lock().unwrap() = Db::open(&core.dir)?;
        assert!(push().is_err());
        let change_base = |oid: &str| {
            fake.response.lock().unwrap()["data"]["repository"]["base"]["target"]["oid"] =
                json!(oid)
        };
        let check = || reconcile_with(core, &c.id, &fake, &RUN);
        change_base(&"d".repeat(40));
        assert_eq!(check()?, Outcome::Divergent);
        assert!(saved().publication.as_ref().unwrap().shared);
        let drift = Db::open(&core.dir)?.candidates[&c.id]
            .publication
            .clone()
            .unwrap();
        assert_eq!(drift.observed_base_oid, Some("d".repeat(40)));
        assert_eq!(drift.observed_head_oid.as_ref(), Some(&p.head_oid));
        assert_eq!(drift.base_oid, c.base);
        assert!(preview(Step::OpenDraft).is_err());
        assert!(fake.creates.lock().unwrap().is_empty());
        change_base(&c.base);
        assert_eq!(check()?, Outcome::Confirmed);
        assert!(preview(Step::Push).is_err());
        let pages = |data| *fake.pages.lock().unwrap() = data;
        let mut other = fake.pr("OPEN");
        other["number"] = json!(16);
        other["url"] = json!("https://github.com/vvoffsec/Prism/pull/16");
        other["headRepository"]["id"] = json!("another");
        other["headRepository"]["nameWithOwner"] = json!("another/Prism");
        let first = page(json!([other]), 2, true);
        let interrupted = preview(Step::OpenDraft)?;
        *fake.edit_during_read.lock().unwrap() = Some(worker.clone());
        let reason = write_with(core, &interrupted, Step::OpenDraft, &fake, &RUN)
            .err()
            .expect("worker edit during PR verification");
        assert!(reason.contains(&f.workers[0]), "{reason}");
        assert!(fake.creates.lock().unwrap().is_empty());
        fs::write(&worker, &original).map_err(err)?;

        // Split the existing-PR case from the lost-response case using
        // the same disposable checkout and approved pre-create state.
        let before_existing = core.db.lock().unwrap().clone();
        pages(vec![
            first.clone(),
            page(json!([fake.pr("CLOSED")]), 2, false),
        ]);
        let existing = write_with(core, &interrupted, Step::OpenDraft, &fake, &RUN)?;
        assert_eq!(existing.pr.unwrap().state, "CLOSED");
        assert!(fake.creates.lock().unwrap().is_empty());
        *core.db.lock().unwrap() = before_existing;
        pages(vec![first.clone()]);
        assert!(write_with(core, &interrupted, Step::OpenDraft, &fake, &RUN).is_err());
        assert_eq!(saved().publication.unwrap().outcome, Outcome::Unknown);
        assert!(fake.creates.lock().unwrap().is_empty());
        let mut moved = fake.pr("CLOSED");
        moved["baseRefName"] = json!("other");
        pages(vec![page(json!([moved]), 1, false)]);
        assert_eq!(check()?, Outcome::Divergent);
        assert!(preview(Step::OpenDraft).is_err());
        pages(vec![]);
        assert_eq!(check()?, Outcome::Absent);
        assert!(write_with(core, &interrupted, Step::OpenDraft, &fake, &RUN).is_err());
        assert!(fake.creates.lock().unwrap().is_empty());
        let draft = preview(Step::OpenDraft)?;
        let create = || write_with(core, &draft, Step::OpenDraft, &fake, &RUN);
        fake.cancel_create.store(true, Ordering::Release);
        assert!(create().is_err());
        let pending = saved().publication.unwrap();
        assert_eq!(pending.outcome, Outcome::Unknown);
        assert_eq!(
            pending.created_url.as_deref(),
            Some("https://github.com/vvoffsec/Prism/pull/17")
        );
        assert!(create().is_err());
        *core.db.lock().unwrap() = Db::open(&core.dir)?;
        assert_eq!(check()?, Outcome::Confirmed);
        let approved = saved().publication.unwrap();
        assert_eq!(
            approved.pr.as_ref().unwrap().url,
            "https://github.com/vvoffsec/Prism/pull/17"
        );
        assert_eq!(*fake.pushes.lock().unwrap(), 1);
        let calls = fake.creates.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0],
            [
                "pr",
                "create",
                "--repo",
                "github.com/vvoffsec/Prism",
                "--base",
                &target.branch,
                "--head",
                &draft.head,
                "--draft",
                "--title",
                &draft.draft.title,
                "--body",
                &draft.draft.body
            ]
        );
        drop(calls);
        let mut retargeted = fake.pr("CLOSED");
        retargeted["baseRefName"] = json!("other");
        retargeted["baseRefOid"] = json!("b".repeat(40));
        pages(vec![page(json!([retargeted]), 1, false)]);
        assert_eq!(check()?, Outcome::Divergent);
        *core.db.lock().unwrap() = Db::open(&core.dir)?;
        let observed = saved().publication.unwrap();
        assert_eq!(observed.pr.as_ref().unwrap().state, "CLOSED");
        assert_eq!(observed.pr.as_ref().unwrap().base, "other");
        assert_eq!(observed.pr.as_ref().unwrap().base_oid, "b".repeat(40));
        assert_eq!(observed.base_oid, c.base);
        assert!(next(&saved()).is_err());
        pages(vec![first.clone()]);
        assert_eq!(check()?, Outcome::Unknown);
        pages(vec![page(json!([]), 1, false)]);
        assert_eq!(check()?, Outcome::Unknown);
        for state in ["CLOSED", "MERGED"] {
            pages(vec![first.clone(), page(json!([fake.pr(state)]), 2, false)]);
            assert_eq!(check()?, Outcome::Confirmed);
            assert_eq!(saved().publication.unwrap().pr.unwrap().state, state);
        }
        for field in ["baseRefName", "baseRefOid", "headRefOid", "baseRepository"] {
            let mut retargeted = fake.pr("CLOSED");
            retargeted[field] = json!("changed");
            pages(vec![page(json!([retargeted]), 1, false)]);
            assert_ne!(check()?, Outcome::Absent);
            assert!(preview(Step::OpenDraft).is_err());
        }
        assert_eq!(fake.creates.lock().unwrap().len(), 1);
        Ok(())
    }
}
