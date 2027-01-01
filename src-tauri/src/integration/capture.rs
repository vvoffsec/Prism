//! Consent applies to the final working files, including any conversion Git would make.
//! Only the small manifest and immutable object IDs survive a capture.
use super::{Author, Candidate, Frozen, Phase, RepairScope};
use crate::{core::Core, err, git::Git, review::diff, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::atomic::AtomicBool,
};

const PATCH_LIMIT: usize = 2 * 1024 * 1024;
const FILE_LIMIT: usize = diff::MAX_FILE as usize;

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub path: String,
    pub patch: String,
    // The staged patch is against HEAD. The final patch above is against the original.
    pub staged: String,
    pub converted: bool,
    pub needs_inclusion: bool,
    untracked: bool,
    target: Option<Entry>,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Input {
    pub worker: String,
    pub head: String,
    pub snapshot: String,
    pub files: Vec<Change>,
}

#[derive(Clone)]
pub struct Preview {
    pub id: String,
    pub revision: u64,
    pub author: Author,
    pub inputs: Vec<Input>,
    included: BTreeSet<(usize, String)>,
}

impl Preview {
    pub fn include(&mut self, n: usize, path: &str, yes: bool) -> Result<()> {
        if !self
            .inputs
            .get(n)
            .is_some_and(|i| i.files.iter().any(|f| f.path == path && f.needs_inclusion))
        {
            return Err("Choose a new file from this preview.".into());
        }
        let key = (n, path.to_owned());
        if yes {
            self.included.insert(key);
        } else {
            self.included.remove(&key);
        }
        Ok(())
    }

    pub fn ready(&self) -> bool {
        self.inputs.iter().enumerate().all(|(n, input)| {
            input
                .files
                .iter()
                .all(|f| !f.needs_inclusion || self.included.contains(&(n, f.path.clone())))
        })
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Entry {
    pub(crate) mode: String,
    pub(crate) blob: String,
}
pub(crate) type Tree = BTreeMap<String, Entry>;

pub(super) fn object_id(s: &str) -> Result<&str> {
    if !matches!(s.len(), 40 | 64) || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("Expected a full Git object ID.".into());
    }
    Ok(s)
}

fn entries(records: &str, index: bool) -> Result<Tree> {
    let mut out = Tree::new();
    for record in records.split_terminator('\0') {
        let (details, path) = record.split_once('\t').ok_or("Incomplete Git entry.")?;
        let fields = details.split(' ').collect::<Vec<_>>();
        let (mode, blob) = match (index, fields.as_slice()) {
            (true, ["H", mode, blob, "0"]) | (false, [mode, "blob", blob])
                if matches!(*mode, "100644" | "100755") =>
            {
                (*mode, *blob)
            }
            _ => {
                return Err(format!(
                    "Unsupported mode, hidden or unmerged entry at {path}."
                ))
            }
        };
        let entry = Entry {
            mode: mode.into(),
            blob: object_id(blob)?.into(),
        };
        if out.insert(path.into(), entry).is_some() {
            return Err("Duplicate Git path.".into());
        }
    }
    Ok(out)
}

pub(crate) fn tree(g: Git, id: &str) -> Result<Tree> {
    entries(&g.text(&["ls-tree", "-r", "-z", object_id(id)?])?, false)
}

pub(crate) fn check_names<'a>(paths: impl Iterator<Item = &'a String>) -> Result<()> {
    let mut seen = BTreeMap::new();
    for path in paths {
        if path.len() > 32_767
            || path
                .chars()
                .any(|c| c.is_control() || "\\:*?\"<>|".contains(c))
        {
            return Err("Unsupported Windows path.".into());
        }
        let mut prefix = String::new();
        for part in path.split('/') {
            let upper = part.to_uppercase();
            let stem = upper.split('.').next().unwrap().trim_end();
            if part.is_empty()
                || part.encode_utf16().count() > 255
                || part.ends_with(['.', ' '])
                || upper == ".GIT"
                || matches!(stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
                || stem
                    .strip_prefix("COM")
                    .or_else(|| stem.strip_prefix("LPT"))
                    .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
                || upper.starts_with("GIT~")
            {
                return Err(format!("Unsupported Windows path {path}."));
            }
            prefix.push('/');
            prefix.push_str(part);
            if seen
                .insert(prefix.to_uppercase(), prefix.clone())
                .is_some_and(|old| old != prefix)
            {
                return Err(format!("Case collision at {path}."));
            }
        }
    }
    Ok(())
}

pub(super) fn check_attrs(g: Git, paths: &BTreeSet<&String>, tree: Option<&str>) -> Result<()> {
    // check-attr prints these exact words for both absent attributes and
    // literal driver names. Resolve that ambiguity before any filtered read.
    match g.raw(
        &[
            "config",
            "--name-only",
            "--get-regexp",
            r"^filter\.(unset|unspecified)\.",
        ],
        &[],
        4096,
    )? {
        (1, data) if data.is_empty() => (),
        _ => return Err("Ambiguous Git filter configuration.".into()),
    }
    let mut input = Vec::new();
    for path in paths {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
    }
    let attrs = ["filter", "working-tree-encoding", "ident"];
    let source;
    let mut args = vec!["check-attr", "-z", "--stdin"];
    if let Some(tree) = tree {
        source = format!("--source={}", object_id(tree)?);
        args.push(&source);
    }
    args.extend(attrs);
    let data = g.bytes(&args, &input, 12 * 1024 * 1024)?;
    let data = std::str::from_utf8(&data).map_err(err)?;
    let mut records = data.split('\0');
    for path in paths {
        for attr in attrs {
            if records.next() != Some(path.as_str())
                || records.next() != Some(attr)
                || !matches!(records.next(), Some("unspecified" | "unset"))
            {
                return Err(format!("Unsupported Git conversion at {path}."));
            }
        }
    }
    if records.next() != Some("") || records.next().is_some() {
        return Err("Incomplete Git attributes.".into());
    }
    Ok(())
}

pub(super) fn regular(root: &Path, path: &str) -> Result<Option<fs::File>> {
    let mut cur = root.to_owned();
    for part in path.split('/') {
        cur.push(part);
        match fs::symlink_metadata(&cur) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(err(e)),
            Ok(m) if m.file_attributes() & 0x400 != 0 => {
                return Err(format!("Linked path {path}."))
            }
            Ok(_) => (),
        }
    }
    let file = fs::File::options()
        .read(true)
        .custom_flags(0x00200000)
        .open(&cur)
        .map_err(err)?;
    if !file.metadata().map_err(err)?.is_file()
        || winapi_util::file::information(&file)
            .map_err(err)?
            .number_of_links()
            != 1
        || dunce::canonicalize(&cur).map_err(err)? != cur
    {
        return Err(format!("Unsupported link or alias {path}."));
    }
    Ok(Some(file))
}

fn check_state(g: Git) -> Result<()> {
    let dir = g.text(&["rev-parse", "--absolute-git-dir"])?;
    for flag in [
        "index.lock",
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "REBASE_HEAD",
        "BISECT_LOG",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ] {
        if Path::new(&dir).join(flag).try_exists().map_err(err)? {
            return Err(format!("Finish the Git operation ({flag}) first."));
        }
    }
    match g.raw(
        &["config", "--bool", "--get", "core.sparseCheckout"],
        &[],
        32,
    )? {
        (1, v) if v.is_empty() => Ok(()),
        (0, v) if v == b"false\n" => Ok(()),
        _ => Err("Sparse checkouts are unsupported.".into()),
    }
}

struct Checkout {
    head: String,
    committed: Tree,
    index: Tree,
    disk: Tree,
    untracked: BTreeSet<String>,
}

// Hash tracked content independently of the index stat cache, including clean paths.
// Reject drivers before git diff or hash-object could invoke them.
fn checkout(
    g: Git,
    root: &Path,
    common: &Path,
    ancestor: &str,
    job: &str,
    base: &Tree,
) -> Result<Checkout> {
    g.verify(root, common, &format!("prism/{job}"))?;
    check_state(g)?;
    let head = g.text(&["rev-parse", "--verify", "HEAD^{commit}"])?;
    object_id(&head)?;
    g.text(&["merge-base", "--is-ancestor", object_id(ancestor)?, &head])?;
    let committed = if head == ancestor {
        base.clone()
    } else {
        tree(g, &head)?
    };
    let index = entries(&g.text(&["ls-files", "-v", "--stage", "-z"])?, true)?;
    let untracked = g
        .text(&["ls-files", "--others", "--exclude-standard", "-z"])?
        .split_terminator('\0')
        .map(String::from)
        .collect::<BTreeSet<_>>();
    if untracked.len() > 512 {
        return Err("More than 512 new files.".into());
    }
    let paths = base
        .keys()
        .chain(committed.keys())
        .chain(index.keys())
        .chain(&untracked)
        .collect::<BTreeSet<_>>();
    check_names(paths.iter().copied())?;
    check_attrs(g, &paths, None)?;
    let mut present = Vec::new();
    let mut names = String::new();
    for path in paths {
        if let Some(file) = regular(g.dir, path)? {
            if !index.contains_key(path) && !untracked.contains(path) {
                return Err(format!("Ignored recreation at {path} cannot be combined."));
            }
            if untracked.contains(path) && file.metadata().map_err(err)?.len() > diff::MAX_FILE {
                return Err(format!("New file exceeds 256 KiB at {path}."));
            }
            present.push(path);
            names.push_str(path);
            names.push('\n');
        }
    }
    let data = g.bytes(
        &["hash-object", "--stdin-paths", "--filters"],
        names.as_bytes(),
        2 * 1024 * 1024,
    )?;
    let mut ids = std::str::from_utf8(&data).map_err(err)?.split('\n');
    let mut disk = Tree::new();
    for path in present {
        let blob = object_id(ids.next().ok_or("Incomplete disk check.")?)?.to_owned();
        let mode = index.get(path).map_or("100644", |e| &e.mode).to_owned();
        disk.insert(path.clone(), Entry { mode, blob });
    }
    if ids.next() != Some("") || ids.next().is_some() {
        return Err("Incomplete disk check.".into());
    }
    Ok(Checkout {
        head,
        committed,
        index,
        disk,
        untracked,
    })
}

pub(super) fn clean(g: Git, c: &Candidate, job: &str, commit: &str) -> Result<()> {
    clean_checkout(g, &c.root, &c.common, &c.base, job, commit)
}

pub(crate) fn clean_checkout(
    g: Git,
    root: &Path,
    common: &Path,
    base: &str,
    job: &str,
    commit: &str,
) -> Result<()> {
    let expected = tree(g, object_id(commit)?)?;
    let actual = checkout(g, root, common, base, job, &expected)?;
    if actual.head != commit
        || expected != actual.index
        || expected != actual.disk
        || !actual.untracked.is_empty()
    {
        return Err("Expected a clean checkout at the recorded commit.".into());
    }
    Ok(())
}

pub(super) fn changed<'a>(a: &'a Tree, b: &'a Tree) -> BTreeSet<&'a String> {
    a.keys()
        .chain(b.keys())
        .filter(|p| a.get(*p) != b.get(*p))
        .collect()
}

pub(super) fn validate_text(bytes: &[u8]) -> Result<&str> {
    if bytes.len() > FILE_LIMIT || bytes.contains(&0) {
        return Err("Binary or over 256 KiB.".into());
    }
    std::str::from_utf8(bytes).map_err(err)
}

// Permit exactly the disk bytes or Git's CRLF -> LF conversion. Never run a
// conversion on the write path. The resulting raw blob must match the preview.
fn content(g: Git, path: &str, entry: &Entry) -> Result<(Vec<u8>, bool)> {
    let mut data = Vec::new();
    regular(g.dir, path)?
        .ok_or("Missing file.")?
        .take(diff::MAX_FILE + 1)
        .read_to_end(&mut data)
        .map_err(err)?;
    let text = validate_text(&data)?;
    let matches = |bytes| -> Result<bool> {
        let hash = g.bytes(&["hash-object", "--no-filters", "--stdin"], bytes, 80)?;
        Ok(hash.strip_suffix(b"\n") == Some(entry.blob.as_bytes()))
    };
    if matches(&data)? {
        return Ok((data, false));
    }
    let normalized = text.replace("\r\n", "\n");
    if normalized.contains('\r') || !matches(normalized.as_bytes())? {
        return Err(format!("Ambiguous conversion or change at {path}."));
    }
    Ok((normalized.into_bytes(), true))
}

pub(super) fn patch(g: Git, from: &str, to: Option<&str>, path: &str) -> Result<String> {
    let mut args = vec![
        "diff",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        "--no-renames",
        "--unified=3",
        from,
    ];
    if let Some(to) = to {
        args.push(to);
    }
    args.extend(["--", path]);
    let data = g.bytes(&args, &[], FILE_LIMIT)?;
    let text = validate_text(&data)?;
    if text.is_empty() || text.lines().any(|l| l.starts_with("Binary files ")) {
        return Err(format!("Incomplete patch at {path}."));
    }
    Ok(text.to_owned())
}

// An untracked path has no index entry for Git to compare with the original.
// Compute its actual hunks from the exact canonical bytes without writing a
// Git object. Replace scratch/pipe labels with the verified path and modes.
fn untracked_patch(g: Git, old: Option<&[u8]>, bytes: &[u8]) -> Result<String> {
    let scratch = if let Some(data) = old {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new().map_err(err)?;
        file.write_all(data).map_err(err)?;
        Some(file)
    } else {
        None
    };
    let from = match &scratch {
        Some(file) => crate::git::path(file.path())?,
        None => "/dev/null",
    };
    let (status, patch) = g.raw(
        &[
            "-c",
            "core.autocrlf=false",
            "diff",
            "--no-index",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--unified=3",
            "--",
            from,
            "-",
        ],
        bytes,
        FILE_LIMIT,
    )?;
    if status != 1 && !(status == 0 && old == Some(bytes)) {
        return Err("Could not compare the untracked file.".into());
    }
    let text = validate_text(&patch)?;
    if old.unwrap_or_default() != bytes && !text.contains("\n@@ ") {
        return Err("Incomplete untracked patch.".into());
    }
    Ok(text.into())
}

fn canonical_patch(path: &str, base: Option<&Entry>, target: &Entry, raw: &str) -> String {
    let mut body = format!("diff --git a/{path} b/{path}\n");
    match base {
        None => body.push_str(&format!("new file mode {}\n", target.mode)),
        Some(old) if old.mode != target.mode => body.push_str(&format!(
            "old mode {}\nnew mode {}\n",
            old.mode, target.mode
        )),
        _ => (),
    }
    if let Some(start) = raw.find("\n@@ ") {
        if base.is_some() {
            body.push_str(&format!("--- a/{path}\n"));
        } else {
            body.push_str("--- /dev/null\n");
        }
        body.push_str(&format!("+++ b/{path}"));
        body.push_str(&raw[start..]);
    }
    body
}

fn project(
    g: Git,
    c: &Candidate,
    scope: &RepairScope,
    base: &Tree,
    accepted: Option<&crate::completion::Evidence>,
    budget: &mut usize,
) -> Result<Input> {
    let wt = checkout(g, &c.root, &c.common, &c.base, &scope.worker, base)?;
    let staged = changed(&wt.committed, &wt.index);
    let final_paths = changed(base, &wt.disk);
    let all = changed(base, &wt.committed)
        .into_iter()
        .chain(staged.iter().copied())
        .chain(final_paths.iter().copied())
        .collect::<BTreeSet<_>>();
    if all.len() > 512 || final_paths.is_empty() {
        return Err("Expected 1–512 changed paths.".into());
    }
    for path in &all {
        if !scope.paths.contains(path) {
            return Err(format!("Outside the approved scope at {path}."));
        }
        if !final_paths.contains(path) {
            return Err(format!(
                "No final change at {path}. Resolve intermediate changes first."
            ));
        }
    }
    let snap = diff::checked_git(g, &c.base)?;
    if let Some(saved) = accepted {
        if !staged.is_empty()
            || wt.committed != wt.disk
            || saved.head != wt.head
            || saved.snapshot != snap.id
            || !saved.files.iter().eq(snap.files.iter().map(|f| &f.path))
        {
            return Err("Accepted checkout or evidence changed.".into());
        }
    }
    let mut tracked = BTreeMap::new();
    let mut additions = BTreeSet::new();
    for file in snap.files {
        let path = file.path;
        if !final_paths.contains(&path) || !file.omitted.is_empty() || file.patch.is_empty() {
            return Err(format!("Incomplete change at {path}. {}", file.omitted));
        }
        if let Some(old) = file.renamed_from {
            if !final_paths.contains(&old)
                || !scope.paths.contains(&old)
                || tracked.insert(old, true).is_some()
                || tracked.insert(path.clone(), false).is_some()
            {
                return Err(format!("Unapproved or ambiguous rename at {path}."));
            }
        } else {
            let unique = if file.new {
                additions.insert(path.clone())
            } else {
                let deleted = file
                    .patch
                    .lines()
                    .nth(1)
                    .is_some_and(|s| s.starts_with("deleted file mode "));
                tracked.insert(path.clone(), deleted).is_none()
            };
            if !unique {
                return Err(format!("Conflicting projections at {path}."));
            }
        }
    }
    let mut files = Vec::new();
    for path in final_paths {
        let new = wt.untracked.contains(path);
        if additions.contains(path) {
            // D + ? is one recreation. Use the staged deletion for disclosure
            // and show the actual modification relative to the original.
            if !new
                || wt.index.contains_key(path)
                || tracked.get(path).copied() != base.contains_key(path).then_some(true)
            {
                return Err(format!("Conflicting projections at {path}."));
            }
        } else if new || !tracked.contains_key(path) {
            return Err(format!("Missing final patch at {path}."));
        }
        let staged_patch = if staged.contains(path) {
            if let Some(e) = wt.index.get(path) {
                validate_text(&g.bytes(&["cat-file", "blob", &e.blob], &[], FILE_LIMIT)?)?;
            }
            patch(g, &wt.head, Some("--cached"), path)?
        } else {
            String::new()
        };
        let old = base
            .get(path)
            .map(|e| g.bytes(&["cat-file", "blob", &e.blob], &[], FILE_LIMIT))
            .transpose()?;
        if let Some(old) = &old {
            validate_text(old)?;
        }
        let target = wt.disk.get(path).cloned();
        let (bytes, converted) = match &target {
            Some(e) => content(g, path, e)?,
            None => (Vec::new(), false),
        };
        let body = if new {
            let target = target.as_ref().ok_or("Missing new file.")?;
            let raw = untracked_patch(g, old.as_deref(), &bytes)?;
            canonical_patch(path, base.get(path), target, &raw)
        } else {
            // Keep the existing checked snapshot/packet binding. Its display
            // helper trims CR/LF, so read raw bytes for the consent comparison.
            patch(g, &c.base, None, path)?
        };
        if body.len() > FILE_LIMIT || body.len() + staged_patch.len() > *budget {
            return Err("Patches exceed the display budget.".into());
        }
        *budget -= body.len() + staged_patch.len();
        files.push(Change {
            path: path.clone(),
            patch: body,
            staged: staged_patch,
            converted,
            needs_inclusion: new || !base.contains_key(path),
            untracked: new,
            target,
        });
    }
    Ok(Input {
        worker: scope.worker.clone(),
        head: wt.head,
        snapshot: snap.id,
        files,
    })
}

fn author(g: Git) -> Result<Author> {
    let ident = g.text(&["var", "GIT_AUTHOR_IDENT"])?;
    let (name, rest) = ident.rsplit_once(" <").ok_or("Missing Git author.")?;
    let (email, _) = rest.split_once("> ").ok_or("Missing Git email.")?;
    if [name, email]
        .iter()
        .any(|s| s.is_empty() || s.chars().any(char::is_control))
    {
        return Err("Invalid Git author.".into());
    }
    Ok(Author {
        name: name.into(),
        email: email.into(),
        message: "Apply reviewed fixes".into(),
    })
}

fn validate(core: &Core, c: &Candidate) -> Result<()> {
    let db = core.db.lock().map_err(err)?;
    let current = db.candidates.get(&c.id).ok_or("Missing integration.")?;
    if current.revision != c.revision || current.intent != c.intent || db.closing {
        return Err("Integration changed. Preview again.".into());
    }
    c.validate_sources(&db)
}

fn inspect(core: &Core, c: &Candidate, stop: &AtomicBool) -> Result<Preview> {
    validate(core, c)?;
    let repo = Git::new(&c.root, stop);
    let original = core.wt(&c.original)?;
    clean(Git::new(&original, stop), c, &c.original, &c.base)
        .map_err(|e| format!("Original task. {e}"))?;
    let author = author(repo)?;
    let base = tree(repo, &c.base)?;
    let mut inputs = Vec::new();
    let mut budget = PATCH_LIMIT;
    for scope in &c.scopes {
        let path = core.wt(&scope.worker)?;
        let g = Git::new(&path, stop);
        let accepted = {
            let db = core.db.lock().map_err(err)?;
            let j = db.job(&scope.worker)?;
            if j.accepted_revision.is_some() {
                let saved = j.evidence.as_ref().ok_or("Missing acceptance evidence.")?;
                saved.gate(&db, db.project(&c.project)?, j)?;
                Some(saved.clone())
            } else {
                None
            }
        };
        let input = project(g, c, scope, &base, accepted.as_ref(), &mut budget)
            .map_err(|e| format!("Repair {}. {e}", scope.worker))?;
        inputs.push(input);
    }
    if inputs.iter().map(|i| i.files.len()).sum::<usize>() > 512 {
        return Err("More than 512 changes.".into());
    }
    check_names(inputs.iter().flat_map(|i| i.files.iter().map(|f| &f.path)))?;
    validate(core, c)?;
    Ok(Preview {
        id: c.id.clone(),
        revision: c.revision,
        author,
        inputs,
        included: BTreeSet::new(),
    })
}

#[cfg(test)]
pub fn preview(core: &Core, id: &str) -> Result<Preview> {
    preview_with(core, id, &AtomicBool::new(false))
}

pub fn preview_with(core: &Core, id: &str, stop: &AtomicBool) -> Result<Preview> {
    let c = core
        .db
        .lock()
        .map_err(err)?
        .candidates
        .get(id)
        .ok_or("Missing integration.")?
        .clone();
    if c.phase != Phase::Selected || c.id != id {
        return Err("Select a fresh candidate before previewing.".into());
    }
    inspect(core, &c, stop)
}

fn pin(c: &Candidate, n: usize) -> String {
    format!("refs/prism/integration/{}/input/{n}", c.id)
}

fn stamp(input: &Input) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(input).map_err(err)?)
    ))
}

pub(super) fn commit(g: Git, tree: &str, parent: &str, author: &Author) -> Result<String> {
    let env = [
        ("GIT_AUTHOR_NAME", author.name.as_str()),
        ("GIT_AUTHOR_EMAIL", author.email.as_str()),
        ("GIT_COMMITTER_NAME", author.name.as_str()),
        ("GIT_COMMITTER_EMAIL", author.email.as_str()),
    ];
    let g = Git { env: &env, ..g };
    let id = g.text(&[
        "-c",
        "commit.gpgSign=false",
        "-c",
        "i18n.commitEncoding=UTF-8",
        "commit-tree",
        object_id(tree)?,
        "-p",
        object_id(parent)?,
        "-m",
        &author.message,
    ])?;
    let summary = g.text(&[
        "show",
        "-s",
        "--format=%T%n%P%n%an%n%ae%n%cn%n%ce%n%B",
        object_id(&id)?,
    ])?;
    if summary
        != format!(
            "{tree}\n{parent}\n{0}\n{1}\n{0}\n{1}\n{2}",
            author.name, author.email, author.message
        )
    {
        return Err("Commit identity, message or tree changed.".into());
    }
    Ok(id)
}

fn build(
    g: Git,
    c: &Candidate,
    input: &Input,
    author: &Author,
    budget: &mut usize,
) -> Result<Frozen> {
    let private = tempfile::tempdir().map_err(err)?;
    let index = private.path().join("index");
    let alt = Git {
        index: Some(&index),
        ..g
    };
    alt.text(&["read-tree", &c.base])?;
    let mut expected = tree(g, &c.base)?;
    let mut originals = Tree::new();
    let mut records = Vec::new();
    for file in &input.files {
        let path = &file.path;
        let row = if let Some(e) = &file.target {
            let (bytes, converted) = content(g, path, e)?;
            let blob = g.bytes(
                &["hash-object", "-w", "--no-filters", "--stdin"],
                &bytes,
                80,
            )?;
            if converted != file.converted || blob.strip_suffix(b"\n") != Some(e.blob.as_bytes()) {
                return Err(format!("Changed content at {path}."));
            }
            if let Some(old) = expected.insert(path.clone(), e.clone()) {
                originals.insert(path.clone(), old);
            }
            format!("{} {}\t{path}\0", e.mode, e.blob)
        } else {
            expected.remove(path);
            format!("0 {}\t{path}\0", "0".repeat(c.base.len()))
        };
        records.extend_from_slice(row.as_bytes());
    }
    alt.bytes(&["update-index", "-z", "--index-info"], &records, 0)?;
    let id = alt.text(&["write-tree"])?;
    if tree(g, &id)? != expected {
        return Err("Frozen paths, file modes or content changed.".into());
    }
    for file in &input.files {
        let stored = patch(g, &c.base, Some(&id), &file.path)?;
        let size = stored.len();
        let canonical = if file.untracked {
            canonical_patch(
                &file.path,
                originals.get(&file.path),
                file.target.as_ref().ok_or("Missing new blob.")?,
                &stored,
            )
        } else {
            stored
        };
        if canonical != file.patch || size > *budget {
            return Err(format!("Frozen patch changed at {}.", file.path));
        }
        *budget -= size;
    }
    let commit = commit(g, &id, &c.base, author)?;
    Ok(Frozen {
        worker: input.worker.clone(),
        head: input.head.clone(),
        review_snapshot: input.snapshot.clone(),
        snapshot: stamp(input)?,
        tree: id,
        commit,
    })
}

fn compare(core: &Core, c: &Candidate, approved: &Preview, stop: &AtomicBool) -> Result<()> {
    let current = inspect(core, c, stop)?;
    if current.author != approved.author || current.inputs.len() != approved.inputs.len() {
        return Err("Commit author or selection changed. Preview again.".into());
    }
    for (now, was) in current.inputs.iter().zip(&approved.inputs) {
        if now != was {
            return Err(format!("Repair {} changed. Preview again.", now.worker));
        }
    }
    Ok(())
}

pub fn freeze(core: &Core, p: &Preview, stop: &AtomicBool) -> Result<Vec<Frozen>> {
    let c = core
        .db
        .lock()
        .map_err(err)?
        .candidates
        .get(&p.id)
        .ok_or("Missing integration.")?
        .clone();
    let intent = c.intent.as_ref().ok_or("First confirm Combine locally.")?;
    if c.phase != Phase::Capturing
        || c.id != p.id
        || !c.frozen.is_empty()
        || c.revision != intent.revision
        || intent.selected != p.revision
        || !p.ready()
    {
        return Err("Confirm this preview and include every new file.".into());
    }
    core.wt(&c.id)?;
    compare(core, &c, p, stop)?;
    let mut frozen = Vec::new();
    let mut budget = PATCH_LIMIT;
    for input in &p.inputs {
        let wt = core.wt(&input.worker)?;
        frozen.push(build(
            Git::new(&wt, stop),
            &c,
            input,
            &p.author,
            &mut budget,
        )?);
    }
    compare(core, &c, p, stop)?;
    // Journal every intended object before the create-only ref transaction.
    // Keep the reservation revision unchanged until operations::finish.
    core.change(|db| {
        c.validate_sources(db)?;
        let current = db.candidates.get_mut(&p.id).ok_or("Missing integration.")?;
        if db.closing
            || db.integrating.get(&p.id) != Some(&intent.id)
            || current.intent != c.intent
            || current.revision != c.revision
            || !current.frozen.is_empty()
        {
            return Err("Capture reservation changed.".into());
        }
        current.frozen = frozen.clone();
        current.author = Some(p.author.clone());
        Ok(())
    })?;
    let mut commands = String::new();
    for (n, input) in frozen.iter().enumerate() {
        commands.push_str(&format!("create {} {}\n", pin(&c, n), input.commit));
    }
    let repo = Git::new(&c.root, stop);
    repo.bytes(
        &["update-ref", "--no-deref", "--stdin"],
        commands.as_bytes(),
        0,
    )?;
    verify_pins(repo, &c, &frozen)?;
    validate(core, &c)?;
    Ok(frozen)
}

pub(super) fn verify_pins(g: Git, c: &Candidate, frozen: &[Frozen]) -> Result<()> {
    for (n, input) in frozen.iter().enumerate() {
        let id = g.text(&["rev-parse", "--verify", &pin(c, n)])?;
        if id != input.commit
            || g.text(&["show", "-s", "--format=%T %P", object_id(&id)?])?
                != format!("{} {}", input.tree, c.base)
        {
            return Err(format!("Missing or changed frozen input {}.", input.worker));
        }
        // Reading the commit header alone does not prove that Git can still
        // reach every newly introduced subtree and blob.
        g.text(&[
            "rev-list",
            "--objects",
            "--no-object-names",
            "--missing=error",
            &id,
            &format!("^{}", c.base),
        ])?;
    }
    Ok(())
}

pub fn recheck(core: &Core, c: &Candidate) -> Result<()> {
    recheck_with(core, c, &AtomicBool::new(false))
}

pub fn recheck_with(core: &Core, c: &Candidate, stop: &AtomicBool) -> Result<()> {
    let p = inspect(core, c, stop)?;
    if c.author.as_ref() != Some(&p.author) || c.frozen.len() != p.inputs.len() {
        return Err("Author or input selection changed. Preview again.".into());
    }
    for (now, saved) in p.inputs.iter().zip(&c.frozen) {
        if now.worker != saved.worker
            || now.head != saved.head
            || now.snapshot != saved.review_snapshot
            || stamp(now)? != saved.snapshot
        {
            return Err(format!("Repair {} changed. Preview again.", now.worker));
        }
    }
    verify_pins(Git::new(&c.root, stop), c, &c.frozen)
}

#[cfg(test)]
pub(crate) mod integration_capture {
    use super::*;
    use crate::{
        core::Host,
        git,
        integration::operations::{self, Operation},
        state::Db,
    };
    use std::{fs, path::PathBuf, sync::Arc};

    pub struct Fixture {
        _home: tempfile::TempDir,
        pub core: Host,
        pub repo: PathBuf,
        pub original: PathBuf,
        pub base: String,
        pub workers: Vec<String>,
        pub lead: String,
    }

    impl Fixture {
        pub fn new(scopes: &[&[&str]]) -> Result<Self> {
            Self::with_files(scopes, &[])
        }

        pub fn with_files(scopes: &[&[&str]], files: &[(&str, &str)]) -> Result<Self> {
            let home = tempfile::tempdir().map_err(err)?;
            let dir = dunce::canonicalize(home.path())
                .map_err(err)?
                .join("Prism résumé");
            let repo = dir.join("user checkout");
            fs::create_dir_all(&repo).map_err(err)?;
            let run = |args: &[&str]| git::run(&repo, args);
            run(&["init", "-b", "main"])?;
            for (key, value) in [
                ("user.name", "Example Author"),
                ("user.email", "author@example.invalid"),
                ("core.autocrlf", "false"),
                ("commit.gpgsign", "false"),
            ] {
                run(&["config", key, value])?;
            }
            fs::write(repo.join(".gitignore"), "ignored\n").map_err(err)?;
            fs::write(repo.join(".gitattributes"), "*.txt text eol=lf\n").map_err(err)?;
            run(&["add", "."])?;
            run(&["commit", "-m", "Before"])?;
            let before = git::head(&repo)?;
            for name in ["a", "b", "c", "d"] {
                fs::write(
                    repo.join(format!("{name}.txt")),
                    format!("original {name}\n"),
                )
                .map_err(err)?;
            }
            for (name, body) in files {
                let path = repo.join(name);
                fs::create_dir_all(path.parent().unwrap()).map_err(err)?;
                fs::write(path, body).map_err(err)?;
            }
            run(&["add", "."])?;
            run(&["commit", "-m", "Original"])?;
            let base = git::head(&repo)?;
            fs::write(repo.join("a.txt"), "dirty user checkout\n").map_err(err)?;

            let (mut db, lead, mut workers) =
                crate::review::panel::tests::integration_repairs(true);
            db.version = 1;
            (db.projects[0].root, db.projects[0].common) = git::identity(&repo)?;
            let original = db.job(&lead)?.parent.clone();
            let source = db.update(&original, "Review", "")?;
            source.base = before;
            source.evidence.as_mut().unwrap().head = base.clone();
            db.update(&lead, "Proposed", "")?.base = base.clone();
            let round = db.job(&lead)?.round.clone().unwrap();
            while workers.len() < scopes.len() {
                let mut j = db.job(&workers[0])?.clone();
                j.id = crate::state::id();
                workers.push(j.id.clone());
                db.jobs.push(j);
            }
            for (id, paths) in workers.iter().zip(scopes) {
                let j = db.update(id, "Review", "")?;
                j.base = base.clone();
                j.fix_paths = paths.iter().map(|s| s.to_string()).collect();
                let mut s = j.repair.take().unwrap();
                s.worker = id.clone();
                s.paths = j.fix_paths.clone();
                s.base = base.clone();
                s.approval = s.stamp(&round, j)?;
                j.repair = Some(s);
            }
            let core = Arc::new(Core {
                dir,
                db: db.into(),
                app: Default::default(),
                active: Default::default(),
                git: Default::default(),
                queue: Default::default(),
                checking: Default::default(),
            });
            for id in std::iter::once(&original).chain(&workers) {
                git::add(&repo, &core.wt(id)?, &format!("prism/{id}"), &base)?;
            }
            Ok(Self {
                _home: home,
                original: core.wt(&original)?,
                core,
                repo,
                base,
                workers,
                lead,
            })
        }

        pub fn pair() -> Result<Self> {
            let f = Self::new(&[&["a.txt"], &["b.txt"]])?;
            f.write(0, "a.txt", "first\n");
            f.write(1, "b.txt", "second\n");
            Ok(f)
        }

        pub fn wt(&self, n: usize) -> PathBuf {
            self.core.wt(&self.workers[n]).unwrap()
        }
        pub fn write(&self, n: usize, path: &str, body: &str) {
            fs::write(self.wt(n).join(path), body).unwrap();
        }
        pub fn preview(&self) -> Result<Preview> {
            let id = operations::select(&self.core, &self.lead, &self.workers)?;
            preview(&self.core, &id)
        }
        pub fn capture(&self, p: &Preview) -> Result<Candidate> {
            operations::start(&self.core, &p.id, p.revision, Operation::Capture)?;
            let intent = self.core.db.lock().unwrap().candidates[&p.id]
                .intent
                .clone()
                .unwrap();
            let stop = self.core.active.lock().unwrap()[&p.id].stop.clone();
            let result = freeze(&self.core, p, &stop);
            operations::finish(&self.core, &p.id, &intent, result.map(|_| ()))?;
            Ok(self.core.db.lock().unwrap().candidates[&p.id].clone())
        }
    }

    #[test]
    fn integration_capture_exact_crlf_patches_and_blobs() -> Result<()> {
        let f = Fixture::new(&[&["a.txt", "c.txt", "new.txt", "lf.txt"], &["b.txt"]])?;
        fs::write(
            f.repo.join(".git/info/attributes"),
            "a.txt -text\nc.txt -text\nnew.txt -text\n",
        )
        .unwrap();
        let wt = f.wt(0);
        git::run(&wt, &["rm", "c.txt"])?;
        for path in ["a.txt", "c.txt", "new.txt", "lf.txt"] {
            f.write(0, path, "first\r\nlast\r\n");
        }
        f.write(1, "b.txt", "other\n");
        let mut p = f.preview()?;
        for file in &p.inputs[0].files {
            let lf = file.path == "lf.txt";
            assert_eq!(file.converted, lf);
            assert!(
                file.patch.ends_with(if lf {
                    "+first\n+last\n"
                } else {
                    "+first\r\n+last\r\n"
                }),
                "{}: {:?}",
                file.path,
                file.patch
            );
            if file.path == "c.txt" {
                assert!(file.staged.contains("deleted file mode"));
                assert!(!file.patch.contains("deleted file mode"));
            }
        }
        for path in ["c.txt", "new.txt", "lf.txt"] {
            p.include(0, path, true)?;
        }
        let c = f.capture(&p)?;
        let mut saved = serde_json::to_value(&c).unwrap();
        assert_eq!(saved["frozen"][0]["review_snapshot"], p.inputs[0].snapshot);
        saved["frozen"][0]["review_snapshot"] = "older".into();
        let stale: Candidate = serde_json::from_value(saved).unwrap();
        assert!(recheck(&f.core, &stale).is_err());
        let stop = AtomicBool::new(false);
        let g = Git::new(&f.repo, &stop);
        for file in &p.inputs[0].files {
            let bytes = g.bytes(
                &[
                    "cat-file",
                    "blob",
                    &format!("{}:{}", c.frozen[0].commit, file.path),
                ],
                &[],
                FILE_LIMIT,
            )?;
            assert_eq!(
                bytes,
                if file.converted {
                    "first\nlast\n"
                } else {
                    "first\r\nlast\r\n"
                }
                .as_bytes()
            );
        }
        // The blob IDs and modes still match. The canonical hunk comparison
        // must independently catch a different displayed addition.
        let changed = p.inputs[0]
            .files
            .iter_mut()
            .find(|f| f.path == "new.txt")
            .unwrap();
        changed.patch = changed.patch.replace("\r\n", "\n");
        let mut budget = PATCH_LIMIT;
        assert!(build(
            Git::new(&wt, &stop),
            &c,
            &p.inputs[0],
            &p.author,
            &mut budget
        )
        .unwrap_err()
        .contains("new.txt"));
        Ok(())
    }

    #[test]
    fn integration_capture_ambiguous_filter_names_are_not_ignored() -> Result<()> {
        let f = Fixture::pair()?;
        let stop = AtomicBool::new(false);
        let g = Git::new(&f.repo, &stop);
        let path = "a.txt".to_string();
        for name in ["unset", "unspecified"] {
            fs::write(
                f.repo.join(".git/info/attributes"),
                format!("a.txt filter={name}\n"),
            )
            .unwrap();
            git::run(&f.repo, &["config", &format!("filter.{name}.clean"), "cat"])?;
            assert!(
                check_attrs(g, &BTreeSet::from([&path]), None).is_err(),
                "{name}"
            );
            git::run(
                &f.repo,
                &["config", "--unset", &format!("filter.{name}.clean")],
            )?;
        }
        Ok(())
    }

    #[test]
    fn integration_capture_final_bytes_and_consent_preserve_all_checkouts() -> Result<()> {
        let f = Fixture::new(&[&["a.txt", "c.txt", "résumé [1].txt"], &["b.txt", "d.txt"]])?;
        let a = f.wt(0);
        let b = f.wt(1);
        f.write(0, "a.txt", "staged A\n");
        f.write(0, "résumé [1].txt", "added A\n");
        git::run(&a, &["add", "."])?;
        git::run(&a, &["rm", "c.txt"])?;
        let working_b = "working B";
        f.write(0, "a.txt", working_b);
        f.write(0, "c.txt", "recreated\n");
        f.write(0, "résumé [1].txt", "added B\r\n");
        f.write(0, "ignored", "leave alone");
        f.write(1, "b.txt", "committed\n");
        git::run(&b, &["commit", "-am", "worker"])?;
        fs::remove_file(b.join("d.txt")).unwrap();
        let sources = [&f.repo, &f.original, &a, &b];
        let tips = || sources.map(|p| git::head(p).unwrap());
        let indexes = || {
            sources.map(|p| {
                let dir = git::run(p, &["rev-parse", "--absolute-git-dir"]).unwrap();
                fs::read(Path::new(&dir).join("index")).unwrap()
            })
        };
        let contents = || {
            sources.map(|p| {
                [
                    "a.txt",
                    "b.txt",
                    "c.txt",
                    "d.txt",
                    "résumé [1].txt",
                    "ignored",
                ]
                .map(|name| fs::read(p.join(name)).ok())
            })
        };
        let (source_tips_before, index_before, disk_before) = (tips(), indexes(), contents());
        let mut p = f.preview()?;
        assert_eq!(p.author.name, "Example Author");
        assert_eq!(p.author.email, "author@example.invalid");
        assert_eq!(p.inputs[0].files.len(), 3);
        let row = |path: &str| p.inputs[0].files.iter().find(|x| x.path == path).unwrap();
        assert!(row("a.txt").staged.contains("+staged A"));
        assert!(row("a.txt").patch.contains("+working B"));
        assert!(row("c.txt").staged.contains("deleted file"));
        assert!(row("c.txt").patch.contains("+recreated"));
        assert!(row("résumé [1].txt").staged.contains("+added A"));
        assert!(row("résumé [1].txt").converted);
        assert!(git::run(&a, &["for-each-ref", "refs/prism/integration"])
            .unwrap()
            .is_empty());
        p.include(0, "résumé [1].txt", true)?;
        assert!(f.capture(&p).is_err(), "recreation needs a separate opt-in");
        let mut p = f.preview()?;
        p.include(0, "résumé [1].txt", true)?;
        p.include(0, "c.txt", true)?;
        let c = f.capture(&p)?;
        let commit = &c.frozen[0].commit;
        let stop = AtomicBool::new(false);
        let show = |name: &str| {
            Git::new(&f.repo, &stop).bytes(
                &["cat-file", "blob", &format!("{commit}:{name}")],
                &[],
                FILE_LIMIT,
            )
        };
        let captured_bytes = show("a.txt")?;
        assert_eq!(captured_bytes, working_b.as_bytes());
        assert_eq!(show("c.txt")?, b"recreated\n");
        assert_eq!(show("résumé [1].txt")?, b"added B\n");
        assert!(show("ignored").is_err());
        assert!(git::run(&f.repo, &["show", &format!("{}:d.txt", c.frozen[1].commit)]).is_err());
        for (i, input) in c.frozen.iter().enumerate() {
            assert_eq!(
                git::run(&a, &["show", "-s", "--format=%P", &input.commit])?,
                f.base
            );
            assert_eq!(
                git::run(
                    &a,
                    &[
                        "rev-parse",
                        &format!("refs/prism/integration/{}/input/{i}", c.id)
                    ]
                )?,
                input.commit
            );
        }
        let (source_tips_after, index_after) = (tips(), indexes());
        assert_eq!(index_after, index_before);
        assert_eq!(source_tips_after, source_tips_before);
        assert_eq!(contents(), disk_before);
        assert!(recheck_with(&f.core, &c, &AtomicBool::new(true)).is_err());
        recheck(&f.core, &c)?;
        f.write(1, "b.txt", "later\n");
        assert!(recheck(&f.core, &c).is_err());
        Ok(())
    }

    #[test]
    fn integration_capture_drift_identity_and_ref_collision() -> Result<()> {
        let f = Fixture::pair()?;
        let p = f.preview()?;
        git::run(&f.repo, &["config", "user.name", "Changed"])?;
        assert!(f.capture(&p).is_err());
        let p = f.preview()?;
        // Edit the first worker after its object was written and while the
        // second input is being captured. No ref may be created.
        let blob = git::run(&f.wt(0), &["hash-object", "a.txt"])?;
        let object = f
            .repo
            .join(".git/objects")
            .join(&blob[..2])
            .join(&blob[2..]);
        assert!(!object.exists());
        std::thread::scope(|scope| {
            let attempt = scope.spawn(|| f.capture(&p));
            while !object.exists() && !attempt.is_finished() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(object.exists());
            f.write(0, "a.txt", "different");
            assert!(attempt.join().unwrap().is_err());
        });
        assert!(git::run(&f.repo, &["for-each-ref", "refs/prism/integration"])?.is_empty());
        let p = f.preview()?;
        let pin = format!("refs/prism/integration/{}/input/0", p.id);
        git::run(&f.repo, &["update-ref", &pin, &f.base])?;
        assert!(f.capture(&p).is_err());
        assert_eq!(git::run(&f.repo, &["rev-parse", &pin])?, f.base);
        assert_eq!(Db::open(&f.core.dir)?.candidates[&p.id].frozen.len(), 2);
        Ok(())
    }

    #[test]
    fn integration_capture_bad_states_links_scope_and_overflow() -> Result<()> {
        let f = Fixture::pair()?;
        let a = f.wt(0);
        let original = &f.original;
        let stop = AtomicBool::new(false);
        let g = Git::new(&a, &stop);
        assert!(g.raw(&["rev-parse", "HEAD"], &[], 3).is_err());
        assert_eq!(g.raw(&["diff", "--quiet"], &[], 0)?.0, 1);
        let attrs = f.repo.join(".git/info/attributes");
        fs::write(&attrs, "a.txt filter=external\n").unwrap();
        assert!(f.preview().is_err());
        fs::remove_file(attrs).unwrap();
        git::run(original, &["update-index", "--assume-unchanged", "a.txt"])?;
        assert!(f.preview().is_err());
        git::run(
            original,
            &["update-index", "--no-assume-unchanged", "a.txt"],
        )?;
        fs::write(original.join("b.txt"), "changed").unwrap();
        assert!(f.preview().is_err());
        git::run(original, &["restore", "b.txt"])?;
        git::run(&a, &["update-index", "--skip-worktree", "b.txt"])?;
        assert!(f.preview().is_err());
        git::run(&a, &["update-index", "--no-skip-worktree", "b.txt"])?;
        let pending =
            PathBuf::from(git::run(&a, &["rev-parse", "--absolute-git-dir"])?).join("MERGE_HEAD");
        fs::write(&pending, &f.base).unwrap();
        assert!(f.preview().is_err());
        fs::remove_file(pending).unwrap();
        f.write(0, "a.txt", &"x\n".repeat(100_000));
        assert!(f.preview().is_err());
        fs::remove_file(a.join("a.txt")).unwrap();
        fs::hard_link(a.join("b.txt"), a.join("a.txt")).unwrap();
        assert!(f.preview().is_err());
        fs::remove_file(a.join("a.txt")).unwrap();
        git::run(&a, &["mv", "c.txt", "a.txt"])?;
        assert!(f.preview().is_err());
        Ok(())
    }

    #[test]
    fn integration_capture_rejects_aliases_and_stale_acceptance() -> Result<()> {
        let f = Fixture::pair()?;
        let a = f.wt(0);
        git::run(&a, &["config", "core.ignorecase", "false"])?;
        let blob = git::run(&a, &["rev-parse", "HEAD:a.txt"])?;
        git::run(
            &a,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("100644,{blob},A.txt"),
            ],
        )?;
        assert!(f.preview().is_err());
        git::run(&a, &["update-index", "--force-remove", "A.txt"])?;
        git::run(&a, &["commit", "-am", "done"])?;
        {
            let mut db = f.core.db.lock().unwrap();
            let evidence = crate::completion::inspect(&db.projects[0], db.job(&f.workers[0])?, &a)?;
            let j = db.update(&f.workers[0], "Accepted", "")?;
            j.accepted_revision = Some(evidence.head.clone());
            j.evidence = Some(evidence);
        }
        f.preview()?;
        f.write(0, "a.txt", "staged after acceptance\n");
        git::run(&a, &["add", "a.txt"])?;
        f.write(0, "a.txt", "first\n");
        assert!(f.preview().is_err());
        git::run(&a, &["restore", "--staged", "a.txt"])?;
        f.core
            .db
            .lock()
            .unwrap()
            .update(&f.workers[0], "Accepted", "")?
            .evidence
            .as_mut()
            .unwrap()
            .snapshot = "old".into();
        assert!(f.preview().is_err());
        Ok(())
    }
}
