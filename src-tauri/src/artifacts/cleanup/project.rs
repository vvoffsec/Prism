//! Per-file recovery. Moving a file and deleting its recovery copy require
//! separate decisions. Neither is authorized by a workspace delta alone.
use super::*;
use crate::{artifacts::Inventory, git, state::id};
use std::path::Component;
pub mod automatic;
pub mod expiry;
pub mod ownership;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Output {
    pub token: String,
    pub relative: PathBuf,
    pub bytes: u64,
    pub location: Location,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic: Option<automatic::Outcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<expiry::Receipt>,
    parents: Vec<(u64, u64)>,
    seal: String,
    #[serde(default)]
    approved: Option<String>,
    before: Option<String>,
    after: Option<String>,
}
impl Output {
    pub fn held(&self) -> bool {
        matches!(
            self.location,
            Location::Quarantined
                | Location::Moving
                | Location::Restoring
                | Location::Reclaiming
                | Location::Conflict
        )
    }
    pub fn kind(&self) -> &'static str {
        classify(&self.relative).unwrap_or("Protected file")
    }
}

// A deliberately small suggestion list. Never offer ordinary tests, dotfiles,
// dependency trees, deliverable executables or entire output directories.
fn classify(path: &Path) -> Option<&'static str> {
    let raw = path.to_str()?;
    if raw.len() > 200
        || path.components().any(|c| {
            let Component::Normal(segment) = c else {
                return true;
            };
            let s = segment.to_string_lossy();
            s.starts_with('.')
                || s.ends_with([' ', '.'])
                || s.eq_ignore_ascii_case("node_modules")
                || s.contains([':', '*', '?'])
                || s.chars().any(|c| {
                    c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
        })
    {
        return None;
    }
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if matches!(
        ext.as_str(),
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "rs" | "go"
    ) && ([
        ".tmp.test.",
        ".tmp.spec.",
        ".test.tmp.",
        ".spec.tmp.",
        "_tmp_test.",
    ]
    .iter()
    .any(|s| {
        name.strip_suffix(&ext)
            .is_some_and(|stem| stem.ends_with(s))
    }) || name.starts_with("test_tmp_") && ext == "py")
    {
        return Some("Temporary test");
    }
    if report_extension(path)
        && (crate::artifacts::output_path(path)
            || ext == "dll" && path.iter().any(|s| s.eq_ignore_ascii_case("bin")))
    {
        return Some("Build output");
    }
    if crate::artifacts::output_path(path)
        && matches!(
            ext.as_str(),
            "o" | "obj"
                | "rlib"
                | "rmeta"
                | "pdb"
                | "pyc"
                | "class"
                | "tsbuildinfo"
                | "tmp"
                | "d"
                | "map"
                | "log"
                | "bin"
                | "gcda"
                | "gcno"
        )
    {
        return Some("Build output");
    }
    None
}

// These may be source files or deliverables. Never offer incidental recovery.
fn report_only(path: &Path) -> bool {
    report_extension(path) && classify(path) == Some("Build output")
}
fn report_extension(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "js" | "cjs" | "mjs" | "dll" | "lib" | "a"
    )
}

fn parents(root: &Path, relative: &Path, git_root: bool) -> Result<Vec<File>> {
    if classify(relative).is_none() {
        return Err("Unsupported output path.".into());
    }
    pin_parents(root, relative, git_root)
}
fn pin_parents(root: &Path, relative: &Path, git_root: bool) -> Result<Vec<File>> {
    let mut dir = root.to_owned();
    let mut held = vec![pin(&dir)?];
    if !git_root && root.ancestors().any(|p| !absent(&p.join(".git"))) {
        return Err("Use an isolated worktree for files inside Git repositories.".into());
    }
    for component in relative.parent().ok_or("Missing parent")?.components() {
        dir.push(component);
        held.push(pin(&dir)?);
        if !absent(&dir.join(".git")) {
            return Err("Nested repository. Keep this file.".into());
        }
    }
    Ok(held)
}
fn identities(dirs: &[File]) -> Result<Vec<(u64, u64)>> {
    dirs.iter().map(key).collect()
}

fn open_sealed(path: &Path, size: u64, for_move: bool, until: Instant) -> Result<(File, String)> {
    inspect_file(path, size, for_move, until, None)
}

fn inspect_file(
    path: &Path,
    size: u64,
    for_move: bool,
    until: Instant,
    expected: Option<&[u8]>,
) -> Result<(File, String)> {
    let mut options = File::options();
    options.read(true).share_mode(0).custom_flags(0x00200000);
    if for_move {
        options.access_mode(0x80000000 | 0x10000);
    }
    let mut file = options.open(path).map_err(err)?;
    let m = file.metadata().map_err(err)?;
    if !m.is_file()
        || m.file_attributes() & (REPARSE_POINT | 0x1 | 0x2 | 0x4 | 0x1000) != 0
        || m.len() != size
        || size > 16 * 1024 * 1024
        || information(&file).map_err(err)?.number_of_links() != 1
        || !prism_disposition::single_stream(&file).map_err(err)?
    {
        return Err("File is protected, changed, linked or in use.".into());
    }
    let (volume, index) = key(&file)?;
    let mut hash = Sha256::new();
    for part in [volume, index, size, m.creation_time(), m.last_write_time()] {
        hash.update(part.to_le_bytes())
    }
    let mut buf = [0; 16384];
    let mut read = 0;
    loop {
        if Instant::now() > until {
            return Err("Output verification timed out.".into());
        }
        let n = file.read(&mut buf).map_err(err)?;
        if n == 0 {
            break;
        }
        read += n as u64;
        if read > size {
            return Err("File grew during verification.".into());
        }
        if let Some(data) = expected {
            if data.get(read as usize - n..read as usize) != Some(&buf[..n]) {
                return Err("File differs from the reported edit.".into());
            }
        }
        hash.update(&buf[..n]);
    }
    if read != size {
        return Err("File changed during verification.".into());
    }
    Ok((file, format!("{:x}", hash.finalize())))
}

pub(in crate::artifacts) fn observe(
    root: &Path,
    before: &Inventory,
    after: &Inventory,
    declarations: &[ownership::Declaration],
) -> Vec<Output> {
    let mut items = Vec::new();
    // A rename can look like a new output. If an old path vanished we
    // cannot tell those events apart using the bounded inventory.
    if before.files.keys().any(|p| !after.files.contains_key(p)) {
        return items;
    }
    let until = Instant::now() + Duration::from_millis(350);
    let mut budget = 32 * 1024 * 1024u64;
    let git_root = !absent(&root.join(".git"));
    // The bounded preview must not let a large build crowd out explicit paths.
    let declared = declarations
        .iter()
        .filter_map(|d| after.files.get_key_value(&d.relative));
    let incidental = after
        .files
        .iter()
        .filter(|(path, _)| !declarations.iter().any(|d| &d.relative == *path));
    for (rel, &(size, _)) in declared.chain(incidental) {
        if items.len() >= 12 || Instant::now() > until {
            break;
        }
        if size > budget
            || report_only(rel)
                && !declarations
                    .iter()
                    .any(|d| d.relative == *rel && d.has_build_report())
            || size > 16 * 1024 * 1024
            || classify(rel).is_none()
            || before.files.contains_key(rel)
            || before
                .files
                .keys()
                .any(|p| p.as_os_str().eq_ignore_ascii_case(rel.as_os_str()))
        {
            continue;
        }
        let Ok(held) = parents(root, rel, git_root) else {
            continue;
        };
        let Ok(parents) = identities(&held) else {
            continue;
        };
        budget -= size;
        let Ok((_, seal)) = open_sealed(&root.join(rel), size, false, until) else {
            continue;
        };
        items.push(Output {
            token: id(),
            relative: rel.clone(),
            bytes: size,
            location: Location::Original,
            automatic: None,
            recovery: None,
            parents,
            seal,
            approved: None,
            before: None,
            after: None,
        });
    }
    items
}

fn ready(db: &Db, j: &Job, r: &Report, root: &Path, restore: bool) -> Result<()> {
    if j.removed
        || j.live()
        || matches!(j.state.as_str(), "Queued" | "Held" | "Waiting")
        || !unique(db, &r.attempt)
    {
        return Err("Wait for this task or check its ownership.".into());
    }
    if !restore {
        verified(db, j, r)?;
    }
    for other in db.jobs.iter().filter(|o| {
        o.id != j.id && (o.live() || matches!(o.state.as_str(), "Queued" | "Held" | "Waiting"))
    }) {
        let p = db.project(&other.project)?;
        if p.direct && (p.root.starts_with(root) || root.starts_with(&p.root)) {
            return Err("Another task needs this folder.".into());
        }
    }
    Ok(())
}

fn check_git(p: &Project, j: &Job, root: &Path, relative: &Path, restore: bool) -> Result<()> {
    if git::identity(&p.root)?.1 != p.common {
        return Err("Repository changed.".into());
    }
    git::verify(&p.root, root, &j.branch())?;
    let name = untracked(root, relative)?;
    if !restore {
        let listed = git::run(
            root,
            &[
                "--literal-pathspecs",
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "-z",
                "--",
                &name,
            ],
        )?;
        if listed != format!("{name}\0") {
            return Err("Only ignored, untracked outputs may move.".into());
        }
        let current = crate::completion::inspect(p, j, root)?;
        if !j.evidence.as_ref().is_some_and(|e| e.same(&current)) {
            return Err("The approved revision changed.".into());
        }
    }
    Ok(())
}

fn untracked(root: &Path, relative: &Path) -> Result<String> {
    let name = git::path(relative)?.replace('\\', "/");
    if !git::run(
        root,
        &[
            "--literal-pathspecs",
            "ls-files",
            "--cached",
            "-z",
            "--",
            &name,
        ],
    )?
    .is_empty()
        || !git::run(
            root,
            &["--literal-pathspecs", "ls-tree", "-z", "HEAD", "--", &name],
        )?
        .is_empty()
    {
        return Err("Tracked files stay in place.".into());
    }
    Ok(name)
}

fn item_mut<'a>(d: &'a mut Db, job: &str, attempt: &str, token: &str) -> Result<&'a mut Output> {
    report_mut(d, job, attempt)?
        .outputs
        .iter_mut()
        .find(|x| x.token == token)
        .ok_or("Missing file record.".into())
}

// Only opaque IDs cross the UI boundary. Recovery is outside the scratch
// expiry namespace. Every move is journaled before the Windows rename.
fn valid_token(token: &str) -> bool {
    token.len() == 32
        && token
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
fn unique_token(db: &Db, token: &str) -> bool {
    db.jobs
        .iter()
        .flat_map(|j| &j.observations)
        .flat_map(|r| &r.outputs)
        .filter(|x| x.token.eq_ignore_ascii_case(token))
        .count()
        == 1
}
pub fn transfer_one(core: &Host, job: &str, token: &str, restore: bool) -> Result<()> {
    transfer_checked(core, job, token, restore, None)
}
fn transfer_checked(
    core: &Host,
    job: &str,
    token: &str,
    restore: bool,
    request: Option<&automatic::Request>,
) -> Result<()> {
    let _queue = core.queue.lock().map_err(err)?;
    let _git = core.git.lock().map_err(err)?;
    if !valid_token(token) || core.active.lock().map_err(err)?.contains_key(job) {
        return Err("Invalid file selection or active task.".into());
    }
    let (p, j, attempt, item, root) = {
        let db = core.db.lock().map_err(err)?;
        db.ensure_source_free(job)?;
        let j = db.job(job)?;
        let p = db.project(&j.project)?;
        let root = if p.direct {
            p.verify_folder()?;
            p.root.clone()
        } else {
            core.wt(job)?
        };
        if !unique_token(&db, token) {
            return Err("Ambiguous file owner.".into());
        }
        let (r, x) = j
            .observations
            .iter()
            .find_map(|r| r.outputs.iter().find(|x| x.token == token).map(|x| (r, x)))
            .ok_or("File belongs to another task.")?;
        ready(&db, j, r, &root, restore)?;
        if let Some(request) = request {
            request.check(p, j, r, x)?;
        }
        if !restore {
            ownership::verify_binding(r, j, x, &root)?;
        }
        if !(restore && x.location == Location::Quarantined
            || !restore && matches!(x.location, Location::Original | Location::Restored))
        {
            return Err("File already moved or awaiting inspection.".into());
        }
        (p.clone(), j.clone(), r.attempt.clone(), x.clone(), root)
    };
    if p.direct && (root.starts_with(&core.dir) || core.dir.starts_with(&root)) {
        return Err("Project overlaps the Prism profile.".into());
    }
    let _home = pin(&core.dir)?;
    let dirs = parents(&root, &item.relative, !p.direct)?;
    if identities(&dirs)? != item.parents {
        return Err("Project or output folder was replaced.".into());
    }
    let path = root.join(&item.relative);
    let bin = core.dir.join("project-recovery");
    if !restore && absent(&bin) {
        fs::create_dir(&bin).map_err(err)?;
    }
    let _bin = pin(&bin)?;
    let saved = bin.join(token);
    let (src, dst) = if restore {
        (&saved, &path)
    } else {
        (&path, &saved)
    };
    if !absent(dst) {
        return Err("Destination occupied. Both files kept.".into());
    }
    let mut next = j.folder_check.clone();
    let other_held = j
        .observations
        .iter()
        .flat_map(|r| &r.outputs)
        .find(|x| x.token != token && x.held());
    if !p.direct {
        check_git(&p, &j, &root, &item.relative, restore)?;
    } else if restore {
        // Out-of-order returns may not have an intermediate fingerprint.
        // Hold further cleanup until the original set has been restored.
        // Never bless a fresh scan as a substitute for the user's approval.
        let previously_deleted = j
            .observations
            .iter()
            .flat_map(|r| &r.outputs)
            .any(|x| x.location == Location::Reclaimed);
        next = if other_held.is_none() && !previously_deleted {
            item.approved.clone()
        } else if j.folder_check == item.after {
            item.before.clone()
        } else {
            None
        };
    } else {
        let (stamp, _, expected) = scan(&root, None, false, Some(path.clone()))?;
        if Some(stamp) != j.folder_check || expected.is_none() {
            return Err("Folder changed after approval.".into());
        }
        next = expected;
    }
    let (file, stamp) = open_sealed(
        src,
        item.bytes,
        true,
        Instant::now() + Duration::from_secs(3),
    )?;
    if stamp != item.seal {
        return Err("File changed since this task. Both locations left intact.".into());
    }
    core.change(|d| {
        let current = d.job(job)?;
        let r = current
            .observations
            .iter()
            .find(|r| r.attempt == attempt)
            .ok_or("Missing turn.")?;
        if current.event != j.event || current.folder_check != j.folder_check || !absent(dst) {
            return Err("Task or destination changed.".into());
        }
        ready(d, current, r, &root, restore)?;
        if let Some(request) = request {
            request.check(d.project(&current.project)?, current, r, &item)?;
        }
        if !restore {
            ownership::verify_binding(r, current, &item, &root)?;
        }
        let x = item_mut(d, job, &attempt, token)?;
        if *x != item {
            return Err("Selection changed.".into());
        }
        x.location = if restore {
            Location::Restoring
        } else {
            Location::Moving
        };
        Ok(())
    })?;
    let result = prism_disposition::rename_new(&file, dst)
        .map_err(|e| format!("Move refused. Keep both locations on one volume. {e}"));
    core.change(|d| {
        let x = item_mut(d, job, &attempt, token)?;
        if result.is_err() {
            x.location = item.location;
            return Ok(());
        }
        x.location = if restore {
            Location::Restored
        } else {
            Location::Quarantined
        };
        if !restore {
            x.automatic = request.map(|_| automatic::Outcome::Moved);
            x.recovery = Some(expiry::Receipt::new(&p, &j, &attempt, x));
        } else {
            x.recovery = None;
        }
        if p.direct {
            if !restore {
                x.approved = match other_held {
                    Some(previous) => previous.approved.clone(),
                    None => j.folder_check.clone(),
                };
                x.before = j.folder_check.clone();
                x.after = next.clone();
            }
            let task = d
                .jobs
                .iter_mut()
                .find(|a| a.id == job)
                .ok_or("Missing task.")?;
            if task.folder_check == j.folder_check {
                task.folder_check = next
            }
        }
        Ok(())
    })?;
    result
}
