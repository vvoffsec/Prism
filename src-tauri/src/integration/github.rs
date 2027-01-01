//! A publication preview is a local, immutable snapshot. Only the two public
//! ref names and the selected repository go to the GitHub CLI.
use super::{findings, Candidate};
use crate::verification::targets;
use crate::{
    core::Core,
    err,
    git::{self, Git},
    updates, Result,
};
use serde_json::Value;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

pub const ACCOUNT: &str = "vvoffsec";
pub const IDENTITY_NOTICE: &str =
    "The GitHub CLI account is verified. Git can use a different identity to push.";
const HOST: &str = "github.com";
const BAD_REMOTE: &str =
    "Select one configured GitHub HTTPS remote. SSH, credentials, mirrors, URL rewrites and multiple destinations are unsupported.";
const UNVERIFIED: &str =
    "Could not verify GitHub. Check the installed GitHub CLI, signed-in account and repository access.";

pub use super::publish::{Destination, Step, Target};

#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    pub title: String,
    pub body: String,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            title: "Apply reviewed fixes".into(),
            body: "This draft contains only fixes against the original task branch.".into(),
        }
    }
}

fn safe(text: &str, limit: usize, multiline: bool) -> bool {
    !text.trim().is_empty()
        && text.len() <= limit
        && !text.chars().any(|c| {
            (c.is_control() && !(multiline && c == '\n'))
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

impl Draft {
    fn validate(&self) -> Result<()> {
        if !safe(&self.title, 256, false)
            || !safe(&self.body, 8192, true)
            || self.title.starts_with('-')
            || self.body.starts_with('-')
        {
            return Err("Use a plain title and body (256 and 8192 bytes maximum).".into());
        }
        Ok(())
    }
}

// Keep full patches and editable text out of the database. No mutable
// references escape, including through a cloned confirmation in the UI.
#[derive(Clone, PartialEq)]
pub struct Publication(Arc<Details>);

#[derive(PartialEq)]
pub struct Details {
    pub candidate: Candidate,
    pub step: Step,
    pub target: Target,
    pub destination: Destination,
    pub base_oid: String,
    pub head: String,
    pub head_oid: String,
    pub draft: Draft,
    pub patches: Vec<(String, String)>,
    pub omissions: Vec<String>,
    readers: Vec<(String, u64)>,
    pub(crate) verification: Option<targets::Binding>,
}

impl std::ops::Deref for Publication {
    type Target = Details;

    fn deref(&self) -> &Details {
        &self.0
    }
}

impl Publication {
    pub(super) fn current_readers(&self, db: &crate::state::Db) -> bool {
        db.jobs
            .iter()
            .filter(|j| j.review.is_some() && self.candidate.events.contains_key(&j.parent))
            .map(|j| (&j.id, j.event))
            .eq(self.readers.iter().map(|(id, event)| (id, *event)))
    }

    pub fn matches(&self, target: &Target, draft: &Draft) -> bool {
        &self.target == target && &self.draft == draft
    }
}

pub(crate) trait Transport {
    fn gh(&self, args: &[&str], stop: &AtomicBool) -> Result<Vec<u8>>;
    fn push(
        &self,
        _root: &std::path::Path,
        _url: &str,
        _branch: &str,
        _oid: &str,
        _stop: &AtomicBool,
    ) -> Result<()> {
        Err("Push unavailable.".into())
    }
}

pub(crate) struct Installed;

impl Transport for Installed {
    fn push(
        &self,
        root: &std::path::Path,
        url: &str,
        branch: &str,
        oid: &str,
        stop: &AtomicBool,
    ) -> Result<()> {
        repository(url)?;
        super::publish::send(root, url, branch, oid, stop)
    }
    fn gh(&self, args: &[&str], stop: &AtomicBool) -> Result<Vec<u8>> {
        if cfg!(test) {
            return Err(UNVERIFIED.into());
        }
        let mut cmd = git::hidden(updates::gh().map_err(|_| UNVERIFIED)?);
        cmd.env("GH_HOST", HOST)
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
            .env("GH_PAGER", "")
            .env_remove("GH_REPO")
            .env_remove("GH_DEBUG")
            .args(args);
        match git::bounded(cmd, &[], 256 * 1024, stop) {
            Ok((0, bytes)) => Ok(bytes),
            _ => Err(UNVERIFIED.into()),
        }
    }
}

fn repository(url: &str) -> Result<&str> {
    let path = url.strip_prefix("https://github.com/").ok_or(BAD_REMOTE)?;
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/').ok_or(BAD_REMOTE)?;
    if owner.is_empty()
        || owner.len() > 39
        || !owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || owner.starts_with('-')
        || owner.ends_with('-')
        || matches!(name, "" | "." | "..")
        || name.len() > 100
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
    {
        return Err(BAD_REMOTE.into());
    }
    Ok(path)
}

// Compare the exact configured values (including duplicate or empty entries)
// to Git's expansion. No enumeration of general Git configuration or secrets.
pub(crate) fn urls(g: Git, remote: &str) -> Result<(String, String)> {
    if remote.is_empty()
        || remote.len() > 128
        || remote.starts_with('-')
        || !remote
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
    {
        return Err(BAD_REMOTE.into());
    }
    let config = |key: &str| -> Result<Option<String>> {
        let (status, data) = g
            .raw(
                &[
                    "config",
                    "-z",
                    "--get-all",
                    &format!("remote.{remote}.{key}"),
                ],
                &[],
                4096,
            )
            .map_err(|_| BAD_REMOTE)?;
        match (status, data.split_last()) {
            (1, None) => Ok(None),
            (0, Some((0, value))) if !value.contains(&0) => Ok(Some(
                std::str::from_utf8(value)
                    .map_err(|_| BAD_REMOTE)?
                    .to_string(),
            )),
            _ => Err(BAD_REMOTE.into()),
        }
    };
    let fetch = config("url")?.ok_or(BAD_REMOTE)?;
    let push = config("pushurl")?.unwrap_or_else(|| fetch.clone());
    if !repository(&fetch)?.eq_ignore_ascii_case(repository(&push)?)
        || config("mirror")?.is_some()
        || config("vcs")?.is_some()
    {
        return Err(BAD_REMOTE.into());
    }
    let exact = |args: &[&str], raw: &str| -> Result<()> {
        if g.bytes(args, &[], 4096).map_err(|_| BAD_REMOTE)? != format!("{raw}\n").as_bytes() {
            return Err(BAD_REMOTE.into());
        }
        Ok(())
    };
    exact(&["remote", "get-url", "--all", remote], &fetch)?;
    exact(&["remote", "get-url", "--push", "--all", remote], &push)?;
    // A URL-specific setting can outrank the command-line default.
    // Git for Windows also ships overrides for unrelated hosts.
    if g.bytes(
        &[
            "-c",
            "http.followRedirects=false",
            "config",
            "--type=bool",
            "--get-urlmatch",
            "http.followRedirects",
            &push,
        ],
        &[],
        16,
    )
    .map_err(|_| BAD_REMOTE)?
        != b"false\n"
    {
        return Err(BAD_REMOTE.into());
    }
    // A literal URL can itself name a remote. Explicit pushurl can also
    // mask a pushInsteadOf rule that would apply to the literal URL.
    // A zero-byte cap rejects any match without retaining config names.
    if !matches!(
        g.raw(
            &[
                "config",
                "--name-only",
                "--get-regexp",
                r"^remote\.https://|^url\..*\.(push)?insteadof$"
            ],
            &[],
            0,
        ),
        Ok((1, _))
    ) {
        return Err(BAD_REMOTE.into());
    }
    Ok((fetch, push))
}

const QUERY: &str =
    "query=query Destination($owner:String!, $name:String!, $base:String!, $head:String!) {
    viewer { login id }
    repository(owner:$owner, name:$name) {
        id nameWithOwner url isFork viewerPermission
        base: ref(qualifiedName:$base) { prefix name target { __typename oid } }
        head: ref(qualifiedName:$head) { prefix name target { __typename oid } }
    }
}";

pub(super) fn matches_ref(value: &Value, branch: &str, oid: &str) -> bool {
    value["prefix"] == "refs/heads/"
        && value["name"] == branch
        && value["target"]["__typename"] == "Commit"
        && value["target"]["oid"] == oid
}

fn field<'a>(object: &'a Value, name: &str) -> Result<&'a str> {
    object[name]
        .as_str()
        .filter(|s| safe(s, 256, false))
        .ok_or_else(|| UNVERIFIED.into())
}

pub(super) fn observe(
    transport: &dyn Transport,
    stop: &AtomicBool,
    repo: &str,
    base: &str,
    head: &str,
) -> Result<Value> {
    let (owner, name) = repo.split_once('/').ok_or(BAD_REMOTE)?;
    let args = [
        "api",
        "graphql",
        "--hostname",
        HOST,
        "-f",
        QUERY,
        "-f",
        &format!("owner={owner}"),
        "-f",
        &format!("name={name}"),
        "-f",
        &format!("base=refs/heads/{base}"),
        "-f",
        &format!("head=refs/heads/{head}"),
    ];
    let bytes = transport.gh(&args, stop).map_err(|_| UNVERIFIED)?;
    verified(&bytes, repo)
}

pub(super) fn verified(bytes: &[u8], repo: &str) -> Result<Value> {
    let response: Value = serde_json::from_slice(bytes).map_err(|_| UNVERIFIED)?;
    if response.get("errors").is_some() {
        return Err(UNVERIFIED.into());
    }
    let viewer = &response["data"]["viewer"];
    let remote = &response["data"]["repository"];
    if viewer["login"] != ACCOUNT {
        return Err(format!(
            "Verify that the active GitHub CLI account is {ACCOUNT}."
        ));
    }
    let canonical = field(remote, "nameWithOwner")?;
    if !canonical.eq_ignore_ascii_case(repo)
        || remote["url"] != format!("https://{HOST}/{canonical}")
        || remote["isFork"] != false
        || !matches!(
            field(remote, "viewerPermission")?,
            "WRITE" | "MAINTAIN" | "ADMIN"
        )
    {
        return Err(
            "Select the same GitHub repository with write access. Forks are unsupported.".into(),
        );
    }
    field(remote, "id")?;
    field(viewer, "id")?;
    Ok(response)
}

fn check_remote(
    transport: &dyn Transport,
    stop: &AtomicBool,
    repo: &str,
    base: &str,
    base_oid: &str,
    head: &str,
    head_oid: &str,
    step: Step,
) -> Result<(String, String, String)> {
    let response = observe(transport, stop, repo, base, head)?;
    let remote = &response["data"]["repository"];
    let viewer = &response["data"]["viewer"];
    let canonical = field(remote, "nameWithOwner")?;
    if !matches_ref(&remote["base"], base, base_oid) {
        return Err(
            "The published original branch is missing or changed. Check the original revision."
                .into(),
        );
    }
    match step {
        Step::Push if remote.get("head") != Some(&Value::Null) => {
            return Err("The new branch is not confirmed absent.".into())
        }
        Step::OpenDraft if !matches_ref(&remote["head"], head, head_oid) => {
            return Err("The shared branch is missing or changed.".into())
        }
        _ => {}
    }
    Ok((
        field(viewer, "id")?.into(),
        canonical.into(),
        field(remote, "id")?.into(),
    ))
}

pub fn preview(
    core: &Core,
    candidate: &Candidate,
    target: &Target,
    draft: &Draft,
) -> Result<Publication> {
    preview_with(
        core,
        candidate,
        target,
        draft,
        super::publish::next(candidate)?,
        &Installed,
        &AtomicBool::new(false),
    )
}

pub(crate) fn preview_with(
    core: &Core,
    c: &Candidate,
    target: &Target,
    draft: &Draft,
    step: Step,
    transport: &dyn Transport,
    stop: &AtomicBool,
) -> Result<Publication> {
    preview_owned(core, c, target, draft, step, transport, stop, None)
}
fn preview_owned(
    core: &Core,
    c: &Candidate,
    target: &Target,
    draft: &Draft,
    step: Step,
    transport: &dyn Transport,
    stop: &AtomicBool,
    owner: Option<&str>,
) -> Result<Publication> {
    draft.validate()?;
    if super::publish::next(c)? != step {
        return Err("Review the current publication step.".into());
    }
    let checkout = c.checkout.as_ref().ok_or("Missing combined checkout.")?;
    let author = c.author.as_ref().ok_or("Missing author.")?;
    if !safe(&author.name, 256, false)
        || !safe(&author.email, 320, false)
        || !safe(&author.message, 256, false)
        || author.name.contains(['<', '>'])
        || author.email.contains(['<', '>'])
    {
        return Err("Check the combined commit author and message.".into());
    }
    {
        let db = core.db.lock().map_err(err)?;
        if target.branch != c.original_branch(&db)? || target.branch == checkout.branch {
            return Err("Select the published original task branch explicitly.".into());
        }
        findings::requirements(&db, c)?;
    }
    let g = Git::new(&c.root, stop);
    let (fetch, push) = urls(g, &target.remote)?;
    let (snapshot, verification) = targets::publication(core, c, owner, stop)?;
    let (account_id, repository, repository_id) = check_remote(
        transport,
        stop,
        repository(&push)?,
        &target.branch,
        &c.base,
        &checkout.branch,
        &checkout.commit,
        step,
    )?;
    if urls(g, &target.remote)? != (fetch.clone(), push.clone()) {
        return Err("Remote changed. Preview again.".into());
    }
    let (omissions, readers) = {
        let db = core.db.lock().map_err(err)?;
        if db.closing || stop.load(Ordering::Acquire) {
            return Err("Publication check cancelled.".into());
        }
        targets::validate_publication(&db, c, verification.as_ref(), owner)?;
        let omissions = findings::list(&db, c)?
            .into_iter()
            .filter(|r| r.status == findings::Status::Excluded)
            .map(|r| r.path.to_string())
            .collect();
        let readers = db
            .jobs
            .iter()
            .filter(|j| j.review.is_some() && c.events.contains_key(&j.parent))
            .map(|j| (j.id.clone(), j.event))
            .collect();
        (omissions, readers)
    };
    let publication = Publication(Arc::new(Details {
        candidate: c.clone(),
        step,
        target: target.clone(),
        destination: Destination {
            host: HOST.into(),
            account: ACCOUNT.into(),
            account_id,
            repository,
            repository_id,
            fetch,
            push,
        },
        base_oid: c.base.clone(),
        head: checkout.branch.clone(),
        head_oid: checkout.commit.clone(),
        draft: draft.clone(),
        patches: snapshot
            .files
            .into_iter()
            .map(|f| (f.path, f.patch))
            .collect(),
        omissions,
        readers,
        verification,
    }));
    super::publish::check_binding(&publication)?;
    Ok(publication)
}

pub fn verify(core: &Core, preview: &Publication, step: Step) -> Result<()> {
    verify_with(core, preview, step, &Installed, &AtomicBool::new(false))
}

pub(crate) fn verify_with(
    core: &Core,
    preview: &Publication,
    step: Step,
    transport: &dyn Transport,
    stop: &AtomicBool,
) -> Result<()> {
    verify_owned(core, preview, step, transport, stop, None)
}
pub(super) fn verify_owned(
    core: &Core,
    preview: &Publication,
    step: Step,
    transport: &dyn Transport,
    stop: &AtomicBool,
    owner: Option<&str>,
) -> Result<()> {
    if step != preview.step
        || &preview_owned(
            core,
            &preview.candidate,
            &preview.target,
            &preview.draft,
            step,
            transport,
            stop,
            owner,
        )? != preview
    {
        return Err("The publication preview changed. Review it again.".into());
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod integration_destination {
    use super::*;
    use crate::{
        git,
        integration::{
            capture::integration_capture::Fixture, findings::integration_findings::publishable,
        },
    };
    use serde_json::{json, Value};
    use std::cell::RefCell;

    pub const URL: &str = "https://github.com/vvoffsec/Prism.git";
    pub struct Fake {
        pub response: Value,
        pub calls: RefCell<Vec<Vec<String>>>,
    }
    impl Transport for Fake {
        fn gh(&self, args: &[&str], _: &AtomicBool) -> Result<Vec<u8>> {
            self.calls
                .borrow_mut()
                .push(args.iter().map(|a| a.to_string()).collect());
            if self.response.is_null() {
                return Err("Missing CLI. Private diagnostic marker".into());
            }
            Ok(self.response.to_string().into_bytes())
        }
    }
    pub fn fake(branch: &str, base: &str) -> Fake {
        let response = json!({"data":{
            "viewer":{"login":"vvoffsec","id":"account-1"},
            "repository":{"nameWithOwner":"vvoffsec/Prism","id":"repo-1",
                "url":"https://github.com/vvoffsec/Prism","viewerPermission":"WRITE","isFork":false,
                "base":{"name":branch,"prefix":"refs/heads/","target":{"__typename":"Commit","oid":base}},
                "head":null}
        }});
        Fake {
            response,
            calls: Default::default(),
        }
    }
    pub fn setup() -> Result<(Fixture, Candidate, Target, Fake)> {
        let (f, c) = publishable()?;
        git::run(&f.repo, &["remote", "add", "origin", URL])?;
        let branch = git::run(&f.original, &["symbolic-ref", "--short", "HEAD"])?;
        let gh = fake(&branch, &c.base);
        Ok((
            f,
            c,
            Target {
                remote: "origin".into(),
                branch,
            },
            gh,
        ))
    }
    static RUN: AtomicBool = AtomicBool::new(false);
    const STOP: &AtomicBool = &RUN;

    #[test]
    fn integration_destination_exact_preview_and_drift() -> Result<()> {
        let (f, c, t, mut fake) = setup()?;
        let original = f.base.clone();
        let draft = Draft {
            title: "Private edited title 4N".into(),
            body: "Keep this private draft text local until PR approval.".into(),
        };
        let run = |t: &Target, d: &Draft, gh: &Fake| {
            preview_with(&f.core, &c, t, d, Step::Push, gh, STOP)
        };
        for branch in ["", "main", "prism/other"] {
            let other = Target {
                branch: branch.into(),
                ..t.clone()
            };
            assert!(run(&other, &draft, &fake).is_err());
        }
        assert!(fake.calls.borrow().is_empty());
        let preview = run(&t, &draft, &fake)?;
        assert_eq!(preview.base_oid, original);
        assert_eq!(preview.destination.repository, "vvoffsec/Prism");
        assert_eq!(preview.destination.repository_id, "repo-1");
        assert_eq!(preview.destination.push, URL);
        assert_eq!(preview.destination.account, "vvoffsec");
        assert_eq!(preview.head_oid, c.checkout.as_ref().unwrap().commit);
        assert_eq!(preview.patches.len(), 2);
        assert!(preview
            .patches
            .iter()
            .all(|(_, p)| p.contains("+module.exports=true")));
        assert_eq!(preview.omissions, ["c.txt"]);
        assert!(preview.matches(&t, &draft));
        let mut edit = draft.clone();
        edit.body.push_str(" Updated.");
        assert!(!preview.matches(&t, &edit));
        assert!(verify_with(&f.core, &preview, Step::OpenDraft, &fake, STOP).is_err());
        verify_with(&f.core, &preview, Step::Push, &fake, STOP)?;
        {
            let calls = fake.calls.borrow();
            assert_eq!(calls.len(), 2);
            assert!(QUERY.starts_with("query=query "));
            for args in calls.iter() {
                assert_eq!(
                    args.as_slice(),
                    [
                        "api",
                        "graphql",
                        "--hostname",
                        "github.com",
                        "-f",
                        QUERY,
                        "-f",
                        "owner=vvoffsec",
                        "-f",
                        "name=Prism",
                        "-f",
                        &format!("base=refs/heads/{}", t.branch),
                        "-f",
                        &format!("head=refs/heads/{}", preview.head),
                    ]
                );
            }
        }
        fake.response["data"]["repository"]["id"] = json!("repo-2");
        assert!(verify_with(&f.core, &preview, Step::Push, &fake, STOP).is_err());
        fake.response["data"]["repository"]["id"] = json!("repo-1");
        fake.response["data"]["viewer"]["id"] = json!("account-2");
        assert!(verify_with(&f.core, &preview, Step::Push, &fake, STOP).is_err());
        fake.response["data"]["viewer"]["id"] = json!("account-1");

        let set_verified = |verified| {
            f.core.change(|db| {
                let current = db.candidates.get_mut(&c.id).unwrap();
                current.check.as_mut().unwrap().verified = verified;
                Ok(current.clone())
            })
        };
        let stale = set_verified(false)?;
        let before = fake.calls.borrow().len();
        let reason = preview_with(&f.core, &stale, &t, &draft, Step::Push, &fake, STOP)
            .err()
            .expect("Unverified tests must block a clean checkout");
        assert!(reason.contains("Passing tests"), "{reason}");
        assert_eq!(before, fake.calls.borrow().len());

        assert!(set_verified(true)? == c);
        f.write(0, "left.cjs", "module.exports=42\n");
        let reason = verify_with(&f.core, &preview, Step::Push, &fake, STOP).unwrap_err();
        assert!(reason.contains(&f.workers[0]), "{reason}");
        assert_eq!(before, fake.calls.borrow().len());
        Ok(())
    }

    #[test]
    fn integration_destination_requires_complete_authoritative_refs() -> Result<()> {
        let base = "a".repeat(40);
        let head = "c".repeat(40);
        let mut fake = fake("prism/original", &base);
        let valid = fake.response.clone();
        let query = |gh: &Fake, step| {
            check_remote(
                gh,
                STOP,
                "vvoffsec/Prism",
                "prism/original",
                &base,
                "prism/fixes",
                &head,
                step,
            )
        };
        for (pointer, bad) in [
            ("/data/viewer/login", json!("other")),
            ("/data/repository/viewerPermission", json!("READ")),
            ("/data/repository/isFork", json!(true)),
            ("/data/repository/nameWithOwner", json!("other/Prism")),
            (
                "/data/repository/url",
                json!("https://elsewhere.invalid/vvoffsec/Prism"),
            ),
            ("/data/repository/id", json!("")),
            ("/data/repository/base", Value::Null),
            ("/data/repository/base/name", json!("main")),
            ("/data/repository/base/prefix", json!("refs/tags/")),
            ("/data/repository/base/target/oid", json!("b".repeat(40))),
            ("/data/repository/base/target/__typename", json!("Tag")),
            (
                "/data/repository/head",
                valid["data"]["repository"]["base"].clone(),
            ),
        ] {
            fake.response = valid.clone();
            *fake.response.pointer_mut(pointer).unwrap() = bad;
            assert!(query(&fake, Step::Push).is_err(), "{pointer}");
        }
        fake.response = valid.clone();
        fake.response["data"]["repository"]
            .as_object_mut()
            .unwrap()
            .remove("head");
        assert!(query(&fake, Step::Push).is_err());
        fake.response = valid.clone();
        fake.response["errors"] = json!([{"message":"Private diagnostic marker"}]);
        assert!(query(&fake, Step::Push).is_err());
        fake.response = Value::Null;
        assert!(!query(&fake, Step::Push).err().unwrap().contains("Private"));
        fake.response = valid;
        assert!(query(&fake, Step::OpenDraft).is_err());
        fake.response["data"]["repository"]["head"] = json!({"name":"prism/fixes","prefix":"refs/heads/","target":{"__typename":"Commit","oid":head}});
        query(&fake, Step::OpenDraft)?;
        assert!(query(&fake, Step::Push).is_err());
        Ok(())
    }

    #[test]
    fn integration_destination_rejects_ambiguous_remote_and_unsafe_metadata() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        let run = |args: &[&str]| git::run(repo, args);
        run(&["init"])?;
        let resolve = |name| urls(Git::new(repo, STOP), name);
        run(&["remote", "add", "origin", URL])?;
        for name in ["", "missing", "--push", "origin\nother"] {
            assert!(resolve(name).is_err());
        }
        assert_eq!(resolve("origin")?.1, URL);
        for (key, value) in [
            (
                "remote.origin.pushurl",
                "https://github.com/other/Prism.git",
            ),
            (
                "remote.origin.pushurl",
                "https://private:marker@github.com/vvoffsec/Prism",
            ),
            (
                "remote.origin.pushurl",
                "https://github.com/vvoffsec/Prism?token=marker",
            ),
            ("remote.origin.pushurl", "git@github.com:vvoffsec/Prism"),
            ("remote.origin.url", URL),
            ("remote.origin.mirror", "true"),
            ("http.https://github.com/.followRedirects", "true"),
            (
                "url.https://github.com/other/.pushInsteadOf",
                "https://github.com/vvoffsec/",
            ),
            (
                "url.https://github.com/other/.insteadOf",
                "https://github.com/vvoffsec/",
            ),
        ] {
            run(&["config", "--add", key, value])?;
            assert!(!resolve("origin").err().unwrap().contains("marker"));
            run(&["config", "--unset-all", key])?;
            if key == "remote.origin.url" {
                run(&["config", key, URL])?;
            }
        }
        for _ in 0..2 {
            run(&["config", "--add", "remote.origin.pushurl", URL])?;
        }
        assert!(resolve("origin").is_err());
        run(&["config", "--replace-all", "remote.origin.pushurl", URL])?;
        assert_eq!(resolve("origin")?.1, URL);
        run(&[
            "config",
            "url.https://github.com/other/.pushInsteadOf",
            "https://github.com/vvoffsec/",
        ])?;
        assert!(resolve("origin").is_err());
        run(&[
            "config",
            "--unset-all",
            "url.https://github.com/other/.pushInsteadOf",
        ])?;
        run(&["config", "--unset-all", "remote.origin.pushurl"])?;
        run(&[
            "config",
            "remote.origin.url",
            "https://marker@github.com/vvoffsec/Prism",
        ])?;
        assert!(!resolve("origin").err().unwrap().contains("marker"));
        for (title, body) in [
            ("", "Body"),
            ("Title\nnext", "Body"),
            ("Title", "\0"),
            ("Title", "\u{202e}bad"),
            ("--flag", "Body"),
        ] {
            assert!(Draft {
                title: title.into(),
                body: body.into()
            }
            .validate()
            .is_err());
        }
        Ok(())
    }
}
