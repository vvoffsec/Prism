//! Merge only frozen siblings. Neither conflicts nor interrupted registrations
//! are retried. A checkout may be used only while its original identity holds.
use super::{
    capture::{self, object_id},
    operations::Operation,
    Candidate, Checkout, Conflict, Contribution, Phase,
};
use crate::{
    core::Core,
    err,
    git::{self, Git},
    review::diff::{self, Snapshot},
    state::Db,
    Result,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::atomic::AtomicBool,
};

static NEVER_STOP: AtomicBool = AtomicBool::new(false);

pub enum MergeOutcome {
    Clean(Snapshot),
    Conflict(Conflict),
}

// Conflict diagnostics can be localized or contain private text. Save only a
// bounded list of the stage paths. A directory conflict can have no stages.
fn parse_merge(status: i32, data: &[u8]) -> Result<std::result::Result<String, String>> {
    if status == 1 {
        let mut paths = BTreeSet::new();
        for entry in data
            .split(|b| *b == 0)
            .skip(1)
            .take_while(|v| !v.is_empty())
            .take(24)
        {
            if let Some((_, path)) = String::from_utf8_lossy(entry).split_once('\t') {
                paths.insert(
                    path.chars()
                        .filter(|c| !c.is_control())
                        .take(100)
                        .collect::<String>(),
                );
            }
        }
        let paths = paths.into_iter().collect::<Vec<_>>().join(", ");
        return Ok(Err(format!(
            "Git merge conflict. Correct the repairs and preview again. {paths}"
        )));
    }
    if status != 0 {
        return Err(format!("Git merge-tree failed (exit {status})."));
    }
    let tree = data
        .strip_suffix(&[0])
        .ok_or("Incomplete merge-tree result.")?;
    Ok(Ok(
        object_id(std::str::from_utf8(tree).map_err(err)?)?.to_owned()
    ))
}

fn drivers(g: Git, c: &Candidate) -> Result<()> {
    // A named driver can be selected through a macro or merge.default.
    // The built-in union driver also silently resolves competing edits.
    match g.raw(
        &[
            "config",
            "--name-only",
            "--get-regexp",
            r"^merge\.(default|.*\.driver)$",
        ],
        &[],
        4096,
    )? {
        (1, v) if v.is_empty() => (),
        _ => return Err("Custom Git merge drivers are unsupported.".into()),
    }
    let paths = c
        .scopes
        .iter()
        .flat_map(|s| &s.paths)
        .collect::<BTreeSet<_>>();
    let mut input = Vec::new();
    for path in &paths {
        input.extend_from_slice(path.as_bytes());
        input.push(0);
    }
    for source in [
        String::new(),
        "--cached".into(),
        format!("--source={}", c.base),
    ]
    .into_iter()
    .chain(c.frozen.iter().map(|f| format!("--source={}", f.commit)))
    {
        let mut args = vec!["check-attr", "-z", "--stdin", "merge"];
        if !source.is_empty() {
            args.insert(1, &source);
        }
        let data = g.bytes(&args, &input, 2 * 1024 * 1024)?;
        let mut fields = data.split(|v| *v == 0);
        for p in &paths {
            if fields.next() != Some(p.as_bytes())
                || fields.next() != Some(&b"merge"[..])
                || !matches!(
                    fields.next(),
                    Some(b"set" | b"unset" | b"unspecified" | b"text" | b"binary")
                )
            {
                return Err(format!("Unsupported Git merge driver at {p}."));
            }
        }
        if fields.next() != Some(&[][..]) || fields.next().is_some() {
            return Err("Incomplete merge attributes.".into());
        }
    }
    Ok(())
}

fn fold(g: Git, c: &Candidate) -> Result<std::result::Result<String, Conflict>> {
    drivers(g, c)?;
    let mut left = c.frozen[0].commit.clone();
    for (n, f) in c.frozen.iter().enumerate().skip(1) {
        let (status, data) = g.raw(
            &["merge-tree", "--write-tree", "-z", &left, &f.commit],
            &[],
            2 * 1024 * 1024,
        )?;
        let tree = match parse_merge(status, &data)? {
            Ok(tree) => tree,
            Err(detail) => {
                return Ok(Err(Conflict {
                    workers: c.frozen[..=n].iter().map(|i| i.worker.clone()).collect(),
                    detail,
                }))
            }
        };
        if n + 1 == c.frozen.len() {
            return Ok(Ok(tree));
        }
        let joined = g.text(&[
            "-c",
            "commit.gpgSign=false",
            "commit-tree",
            &tree,
            "-p",
            &left,
            "-p",
            &f.commit,
            "-m",
            "Local integration",
        ])?;
        if g.text(&["show", "-s", "--format=%T %P", object_id(&joined)?])?
            != format!("{tree} {left} {}", f.commit)
        {
            return Err("Ambiguous temporary merge parents.".into());
        }
        left = joined;
    }
    Err("Expected at least two frozen repairs.".into())
}

// Compare edits in original coordinates, including exact replacement bytes.
// Added line numbers can shift when a different worker edits an earlier line.
fn hunks(g: Git, base: &str, tree: &str, path: &str) -> Result<BTreeSet<(String, String)>> {
    let raw = g.bytes(
        &[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--no-indent-heuristic",
            "--unified=0",
            base,
            tree,
            "--",
            path,
        ],
        &[],
        diff::MAX_FILE as usize,
    )?;
    let mut changes = BTreeSet::new();
    let mut current = None;
    for line in capture::validate_text(&raw)?.split_inclusive('\n') {
        if let Some(header) = line.strip_prefix("@@ -") {
            if let Some(edit) = current.take() {
                changes.insert(edit);
            }
            let (old, _) = header.split_once(" +").ok_or("Incomplete hunk header.")?;
            current = Some((old.to_owned(), String::new()));
        } else if let Some((_, body)) = &mut current {
            body.push_str(line);
        }
    }
    if let Some(edit) = current {
        changes.insert(edit);
    }
    Ok(changes)
}

fn contributions(g: Git, c: &Candidate, tree: &str) -> Result<BTreeMap<String, Contribution>> {
    let base = capture::tree(g, &c.base)?;
    let result = capture::tree(g, tree)?;
    let changed = capture::changed(&base, &result);
    if changed.is_empty() || changed.len() > 512 {
        return Err("Expected 1–512 combined changes.".into());
    }
    let mut files = BTreeMap::<String, Contribution>::new();
    let mut divergent = BTreeSet::new();
    for f in &c.frozen {
        let input = capture::tree(g, &f.tree)?;
        for path in capture::changed(&base, &input) {
            if !changed.contains(path) {
                return Err(format!("Missing contribution from {} at {path}.", f.worker));
            }
            files
                .entry(path.clone())
                .or_default()
                .workers
                .push(f.worker.clone());
            if input.get(path) == result.get(path) {
                continue;
            }
            divergent.insert(path.clone());
            let (Some(old), Some(part), Some(all)) =
                (base.get(path), input.get(path), result.get(path))
            else {
                return Err(format!("Changed contribution from {} at {path}.", f.worker));
            };
            if part.mode != old.mode && all.mode != part.mode {
                return Err(format!("Lost mode change at {path}."));
            }
        }
    }
    for path in changed {
        let file = files
            .get_mut(path)
            .ok_or_else(|| format!("Unexpected combined path {path}."))?;
        if file.workers.len() == 1 {
            if divergent.contains(path) {
                return Err(format!("Changed isolated contribution at {path}."));
            }
            continue;
        }
        let mut edits = BTreeSet::new();
        for f in c.frozen.iter().filter(|f| file.workers.contains(&f.worker)) {
            let these = hunks(g, &c.base, &f.tree, path)?;
            if !these.is_disjoint(&edits) {
                return Err(format!("Competing contributions at {path}."));
            }
            edits.extend(these);
        }
        if hunks(g, &c.base, tree, path)? != edits {
            return Err(format!("Missing or unexpected combined hunks at {path}."));
        }
    }
    Ok(files)
}

fn snapshot(
    g: Git,
    c: &Candidate,
    tree: &str,
    files: &mut BTreeMap<String, Contribution>,
) -> Result<Snapshot> {
    let changes = capture::tree(g, tree)?;
    // A rule in one repair can apply to a path from another. Check the
    // merged attributes before worktree add can run a smudge filter.
    capture::check_attrs(g, &changes.keys().collect(), Some(tree))?;
    let mut hash = Sha256::new();
    hash.update(&c.base);
    hash.update(tree);
    let mut budget = 2 * 1024 * 1024;
    let mut snap = Snapshot::default();
    for (path, source) in files {
        let patch = capture::patch(g, &c.base, Some(tree), path)?;
        if patch.len() > budget {
            return Err("Combined patch exceeds 2 MiB.".into());
        }
        budget -= patch.len();
        if let Some(entry) = changes.get(path) {
            let raw = g.bytes(
                &["cat-file", "blob", &entry.blob],
                &[],
                diff::MAX_FILE as usize,
            )?;
            capture::validate_text(&raw)?;
            if path.to_ascii_lowercase().ends_with(".json")
                && serde_json::from_slice::<serde::de::IgnoredAny>(&raw).is_err()
            {
                return Err(format!("Invalid JSON at {path}."));
            }
        }
        let name = path.to_ascii_lowercase();
        source.tests = name.contains("test")
            || name.contains("spec.")
            || name.split('/').any(|part| part == "spec")
            || patch
                .lines()
                .any(|l| l.contains("#[test]") || l.contains("cfg(test)") || l.contains("test("));
        let label = if !changes.contains_key(path) {
            "Deleted"
        } else if patch
            .lines()
            .nth(1)
            .is_some_and(|l| l.starts_with("new file mode "))
        {
            "Added"
        } else {
            "Modified"
        };
        hash.update(Sha256::digest(path));
        hash.update(Sha256::digest(&patch));
        snap.files.push(diff::File {
            path: path.clone(),
            label: format!("{label} · {path}"),
            patch,
            ..Default::default()
        });
    }
    snap.id = format!("{:x}", hash.finalize());
    snap.content = snap.id.clone();
    Ok(snap)
}

fn validate(db: &Db, c: &Candidate, op: Option<Operation>) -> Result<()> {
    if db.closing || db.candidates.get(&c.id) != Some(c) || c.phase == Phase::Removed {
        return Err("Integration changed. Inspect the current attempt.".into());
    }
    if !c
        .scopes
        .iter()
        .map(|s| &s.worker)
        .eq(c.frozen.iter().map(|f| &f.worker))
    {
        return Err("Missing or reordered frozen repairs.".into());
    }
    if let Some(op) = op {
        let intent = c
            .intent
            .as_ref()
            .ok_or("Confirm this integration operation first.")?;
        if intent.op != op
            || intent.revision != c.revision
            || db.integrating.get(&c.id) != Some(&intent.id)
        {
            return Err("Integration reservation changed.".into());
        }
    }
    c.validate_sources(db)
}

fn directory(path: &Path) -> Result<(u64, u64, u64)> {
    let dir = fs::File::options()
        .read(true)
        .custom_flags(0x02000000 | 0x00200000)
        .open(path)
        .map_err(err)?;
    let meta = dir.metadata().map_err(err)?;
    let info = winapi_util::file::information(&dir).map_err(err)?;
    if !meta.is_dir()
        || meta.file_attributes() & 0x400 != 0
        || info.file_index() == 0
        || dunce::canonicalize(path).map_err(err)? != path
    {
        return Err("Checkout directory changed or linked.".into());
    }
    Ok((
        info.volume_serial_number(),
        info.file_index(),
        meta.creation_time(),
    ))
}

fn location(core: &Core, c: &Candidate, o: &Checkout) -> Result<()> {
    if core.wt(&c.id)? != o.path
        || o.branch != format!("prism/{}", c.id)
        || core
            .db
            .lock()
            .map_err(err)?
            .projects
            .iter()
            .any(|p| o.path.starts_with(&p.root) || p.root.starts_with(&o.path))
    {
        return Err("Expected a separate Prism checkout outside every project.".into());
    }
    directory(o.path.parent().ok_or("Missing checkout folder.")?)?;
    Ok(())
}

fn prepare(core: &Core, c: &Candidate, g: Git, tree: &str) -> Result<Checkout> {
    let mut files = contributions(g, c, tree)?;
    let snap = snapshot(g, c, tree, &mut files)?;
    let commit = capture::commit(
        g,
        tree,
        &c.base,
        c.author.as_ref().ok_or("Missing author.")?,
    )?;
    let mut o = Checkout {
        path: core.wt(&c.id)?,
        branch: format!("prism/{}", c.id),
        directory: None,
        commit,
        tree: tree.into(),
        snapshot: snap.id,
        files,
    };
    location(core, c, &o)?;
    if o.path.try_exists().map_err(err)?
        || !g
            .text(&[
                "for-each-ref",
                "--format=%(refname)",
                &format!("refs/heads/{}", o.branch),
            ])?
            .is_empty()
    {
        return Err("The candidate branch or folder is already in use.".into());
    }
    // Journal before making a directory or ref. An interruption with no
    // directory identity is deliberately ambiguous, never removable.
    let mut current = c.clone();
    let mut journal = |o: &Checkout| {
        core.change(|db| {
            validate(db, &current, Some(Operation::Build))?;
            current.checkout = Some(o.clone());
            db.candidates.insert(c.id.clone(), current.clone());
            Ok(())
        })
    };
    journal(&o)?;
    fs::create_dir(&o.path).map_err(err)?;
    o.directory = Some(directory(&o.path)?);
    journal(&o)?;
    Ok(o)
}

fn create_branch(g: Git, o: &Checkout) -> Result<()> {
    let create = format!("create refs/heads/{} {}\n", o.branch, o.commit);
    g.bytes(
        &["update-ref", "--no-deref", "--stdin"],
        create.as_bytes(),
        0,
    )?;
    Ok(())
}

fn register(g: Git, o: &Checkout) -> Result<()> {
    if Some(directory(&o.path)?) != o.directory
        || g.text(&["rev-parse", "--verify", &format!("refs/heads/{}", o.branch)])? != o.commit
    {
        return Err("Candidate branch or directory changed before registration.".into());
    }
    g.text(&[
        "worktree",
        "add",
        "--no-guess-remote",
        git::path(&o.path)?,
        &o.branch,
    ])?;
    Ok(())
}

pub fn build(core: &Core, c: &Candidate, stop: &AtomicBool) -> Result<MergeOutcome> {
    validate(&*core.db.lock().map_err(err)?, c, Some(Operation::Build))?;
    if c.checkout.is_some() || c.conflict.is_some() || c.phase != Phase::Combining {
        return Err("Inspect this existing attempt. Preview again for new work.".into());
    }
    capture::recheck_with(core, c, stop)?;
    let g = Git::new(&c.root, stop);
    let tree = match fold(g, c)? {
        Ok(tree) => tree,
        Err(conflict) => {
            core.change(|db| {
                validate(db, c, Some(Operation::Build))?;
                db.candidates.get_mut(&c.id).unwrap().conflict = Some(conflict.clone());
                Ok(())
            })?;
            return Ok(MergeOutcome::Conflict(conflict));
        }
    };
    let o = prepare(core, c, g, &tree)?;
    create_branch(g, &o)?;
    register(g, &o)?;
    let mut recorded = c.clone();
    recorded.checkout = Some(o);
    Ok(MergeOutcome::Clean(inspect_with(core, &recorded, stop)?))
}

pub fn inspect(core: &Core, c: &Candidate) -> Result<Snapshot> {
    inspect_with(core, c, &NEVER_STOP)
}

pub fn inspect_with(core: &Core, c: &Candidate, stop: &AtomicBool) -> Result<Snapshot> {
    validate(&*core.db.lock().map_err(err)?, c, None)?;
    let o = c
        .checkout
        .as_ref()
        .ok_or("No checkout was recorded. Start a new preview.")?;
    location(core, c, o)?;
    if Some(directory(&o.path)?) != o.directory {
        return Err("Missing or replaced candidate checkout.".into());
    }
    let g = Git::new(&o.path, stop);
    g.verify(&c.root, &c.common, &o.branch)?;
    let author = c.author.as_ref().ok_or("Missing combined commit author.")?;
    if g.text(&["cat-file", "-t", object_id(&o.commit)?])? != "commit"
        || g.text(&[
            "show",
            "-s",
            "--format=%T%n%P%n%an%n%ae%n%cn%n%ce%n%B",
            &o.commit,
        ])? != format!(
            "{}\n{}\n{2}\n{3}\n{2}\n{3}\n{4}",
            o.tree, c.base, author.name, author.email, author.message
        )
    {
        return Err("Combined commit identity, metadata, parent or tree changed.".into());
    }
    capture::verify_pins(g, c, &c.frozen)?;
    let mut files = contributions(g, c, &o.tree)?;
    let snap = snapshot(g, c, &o.tree, &mut files)?;
    // Read the actual disk at the end. Building a bounded patch can still
    // take seconds, during which an external editor may change files.
    capture::clean(g, c, &c.id, &o.commit)?;
    if snap.id != o.snapshot
        || files != o.files
        || !g
            .text(&[
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ])?
            .is_empty()
        || g.text(&["rev-parse", "--verify", "HEAD"])? != o.commit
        || g.text(&["symbolic-ref", "HEAD"])? != format!("refs/heads/{}", o.branch)
        || Some(directory(&o.path)?) != o.directory
    {
        return Err("Combined checkout or patch changed.".into());
    }
    validate(&*core.db.lock().map_err(err)?, c, None)?;
    Ok(snap)
}

pub fn remove_checkout(core: &Core, c: &Candidate) -> Result<()> {
    validate(&*core.db.lock().map_err(err)?, c, Some(Operation::Remove))?;
    let stop = core
        .active
        .lock()
        .map_err(err)?
        .get(&c.id)
        .ok_or("No active removal.")?
        .stop
        .clone();
    inspect_with(core, c, &stop)?;
    remove_inspected(c, &stop)
}

fn remove_inspected(c: &Candidate, stop: &AtomicBool) -> Result<()> {
    let o = c.checkout.as_ref().ok_or("Missing candidate checkout.")?;
    let g = Git::new(&o.path, stop);
    g.remove_clean(&c.root, || {
        if Some(directory(&o.path)?) != o.directory
            || g.text(&["rev-parse", "--verify", "HEAD"])? != o.commit
        {
            return Err("Candidate checkout changed before removal.".into());
        }
        g.verify(&c.root, &c.common, &o.branch)
    })
}

#[cfg(test)]
pub(crate) mod integration_merge {
    use super::*;
    use crate::{
        core::Host,
        integration::{capture::integration_capture::Fixture, operations, Phase},
        state::Db,
    };
    use std::fs;

    fn current(core: &Core, c: &Candidate) -> Candidate {
        core.db.lock().unwrap().candidates[&c.id].clone()
    }

    pub fn start(core: &Host, c: &Candidate, op: Operation) -> Result<Candidate> {
        operations::start(core, &c.id, c.revision, op)?;
        Ok(current(core, c))
    }

    pub fn combine(f: &Fixture, c: &Candidate) -> Result<Candidate> {
        let c = start(&f.core, c, Operation::Build)?;
        let stop = f.core.active.lock().unwrap()[&c.id].stop.clone();
        let result = build(&f.core, &c, &stop);
        operations::finish(
            &f.core,
            &c.id,
            c.intent.as_ref().unwrap(),
            result.as_ref().map(drop).map_err(Clone::clone),
        )?;
        let saved = current(&f.core, &c);
        match result? {
            MergeOutcome::Clean(snap) => {
                assert_eq!(snap.id, saved.checkout.as_ref().unwrap().snapshot)
            }
            MergeOutcome::Conflict(conflict) => assert_eq!(Some(conflict), saved.conflict),
        }
        Ok(saved)
    }

    pub fn pair() -> Result<(Fixture, Candidate)> {
        let f = Fixture::pair()?;
        let c = combine(&f, &f.capture(&f.preview()?)?)?;
        Ok((f, c))
    }

    fn remove(f: &Fixture, c: &Candidate) -> Result<()> {
        let c = start(&f.core, &current(&f.core, c), Operation::Remove)?;
        let result = remove_checkout(&f.core, &c);
        operations::finish(&f.core, &c.id, c.intent.as_ref().unwrap(), result)
    }

    #[test]
    fn integration_merge_cross_worker_conversion_stops_before_checkout() -> Result<()> {
        let f = Fixture::new(&[&[".gitattributes"], &["new.txt"]])?;
        git::run(
            &f.repo,
            &[
                "config",
                "filter.cross.smudge",
                "echo invoked > smudged; cat",
            ],
        )?;
        f.write(
            0,
            ".gitattributes",
            "*.txt text eol=lf\nnew.txt filter=cross\n",
        );
        f.write(1, "new.txt", "new\n");
        let mut p = f.preview()?;
        p.include(1, "new.txt", true)?;
        let c = f.capture(&p)?;
        let result = combine(&f, &c);
        let wt = f.core.wt(&c.id)?;
        assert!(
            !wt.join("smudged").exists(),
            "Git invoked the smudge filter"
        );
        assert!(!wt.exists(), "checkout was materialized");
        assert!(result
            .err()
            .unwrap()
            .contains("Unsupported Git conversion at new.txt"));
        Ok(())
    }

    #[test]
    fn integration_merge_same_commit_switch_after_inspection_blocks_removal() -> Result<()> {
        let (f, c) = pair()?;
        let c = start(&f.core, &c, Operation::Remove)?;
        let o = c.checkout.as_ref().unwrap();
        inspect(&f.core, &c)?;
        git::run(&o.path, &["switch", "-c", "foreign"])?;
        assert_eq!(git::head(&o.path)?, o.commit);
        let result = remove_inspected(&c, &NEVER_STOP);
        let saved = operations::finish(&f.core, &c.id, c.intent.as_ref().unwrap(), result);
        assert!(saved.is_err());
        assert_eq!(
            git::run(&o.path, &["symbolic-ref", "--short", "HEAD"])?,
            "foreign"
        );
        assert_eq!(fs::read(o.path.join("a.txt")).unwrap(), b"first\n");
        Ok(())
    }

    #[test]
    fn integration_merge_two_refuses_hidden_edits_and_unsafe_removal() -> Result<()> {
        let (f, c) = pair()?;
        let o = c.checkout.as_ref().unwrap();
        let run = |args: &[&str]| git::run(&o.path, args);
        assert_eq!(c.phase, Phase::Inspectable);
        assert_eq!(run(&["show", "-s", "--format=%P", "HEAD"])?, f.base);
        assert_eq!(fs::read(o.path.join("a.txt")).unwrap(), b"first\n");
        assert_eq!(fs::read(o.path.join("b.txt")).unwrap(), b"second\n");
        assert_eq!(inspect(&f.core, &c)?.files.len(), 2);
        for flag in ["assume-unchanged", "skip-worktree"] {
            run(&["update-index", &format!("--{flag}"), "a.txt"])?;
            fs::write(o.path.join("a.txt"), "hidden").unwrap();
            assert!(run(&["status", "--porcelain"])?.is_empty());
            assert!(inspect(&f.core, &current(&f.core, &c)).is_err());
            assert!(remove(&f, &c).is_err());
            assert_eq!(fs::read(o.path.join("a.txt")).unwrap(), b"hidden");
            run(&["update-index", &format!("--no-{flag}"), "a.txt"])?;
        }
        assert!(remove(&f, &c).is_err());
        fs::write(o.path.join("a.txt"), "first\n").unwrap();
        for file in ["other", "ignored"] {
            fs::write(o.path.join(file), "mine").unwrap();
            assert!(remove(&f, &c).is_err());
            assert_eq!(fs::read(o.path.join(file)).unwrap(), b"mine");
            fs::remove_file(o.path.join(file)).unwrap();
        }
        let path = git::path(&o.path)?;
        git::run(&f.repo, &["worktree", "lock", path])?;
        assert!(remove(&f, &c).is_err());
        git::run(&f.repo, &["worktree", "unlock", path])?;
        run(&["switch", "-c", "foreign"])?;
        assert!(remove(&f, &c).is_err());
        run(&["switch", &o.branch])?;
        let moved = f.core.dir.join("moved");
        git::run(&f.repo, &["worktree", "move", path, git::path(&moved)?])?;
        assert!(remove(&f, &c).is_err());
        git::run(&f.repo, &["worktree", "move", git::path(&moved)?, path])?;
        remove(&f, &c)?;
        assert!(!o.path.exists());
        assert_eq!(git::run(&f.repo, &["rev-parse", &o.branch])?, o.commit);
        assert_eq!(
            git::run(
                &f.repo,
                &[
                    "rev-parse",
                    &format!("refs/prism/integration/{}/input/0", c.id)
                ]
            )?,
            c.frozen[0].commit
        );
        Ok(())
    }

    #[test]
    fn integration_merge_four_surviving_hunks_and_exact_patch() -> Result<()> {
        let spec = "packages/foo/spec/parser.js";
        let f = Fixture::with_files(
            &[&["a.txt"], &["a.txt"], &["c.txt", spec], &["api.test.js"]],
            &[(spec, "it('parses', check)\n")],
        )?;
        f.write(0, "a.txt", "left\noriginal a\n");
        f.write(1, "a.txt", "original a\nright\n");
        f.write(2, "c.txt", "third\n");
        f.write(2, spec, "it('parses more', check)\n");
        f.write(3, "api.test.js", "test()\r\n");
        let mut p = f.preview()?;
        p.include(3, "api.test.js", true)?;
        let c = combine(&f, &f.capture(&p)?)?;
        let o = c.checkout.as_ref().unwrap();
        let parents = git::run(&o.path, &["show", "-s", "--format=%P", "HEAD"])?;
        assert_eq!(
            parents.split_whitespace().collect::<Vec<_>>(),
            vec![f.base.as_str()]
        );
        let actual_tree = git::run(&o.path, &["rev-parse", "HEAD^{tree}"])?;
        let expected = f.wt(0);
        f.write(0, "a.txt", "left\noriginal a\nright\n");
        f.write(0, "c.txt", "third\n");
        f.write(0, spec, "it('parses more', check)\n");
        f.write(0, "api.test.js", "test()\r\n");
        git::run(&expected, &["add", "a.txt", "c.txt", spec, "api.test.js"])?;
        let expected_tree = git::run(&expected, &["write-tree"])?;
        assert_eq!(actual_tree, expected_tree);
        assert_eq!(o.files["a.txt"].workers, f.workers[..2]);
        assert!(o.files["api.test.js"].tests);
        assert!(o.files[spec].tests);
        let snap = inspect(&f.core, &c)?;
        assert!(snap
            .files
            .iter()
            .any(|file| file.patch.ends_with("+test()\r\n")));
        let g = Git::new(&f.repo, &NEVER_STOP);
        f.write(0, "d.txt", "outside scope\n");
        git::run(&expected, &["add", "d.txt"])?;
        let extra = git::run(&expected, &["write-tree"])?;
        assert!(contributions(g, &c, &extra)
            .unwrap_err()
            .contains("Unexpected combined path"));
        f.write(0, "a.txt", "left\noriginal a\n");
        f.write(0, "d.txt", "original d\n");
        git::run(&expected, &["add", "a.txt", "d.txt"])?;
        let lost = git::run(&expected, &["write-tree"])?;
        assert!(contributions(g, &c, &lost)
            .unwrap_err()
            .contains("combined hunks"));
        assert!(contributions(g, &c, &c.frozen[0].tree).is_err());
        assert!(contributions(g, &c, &c.base).is_err());
        Ok(())
    }

    #[test]
    fn integration_merge_third_conflict_and_driver_guard() -> Result<()> {
        let f = Fixture::new(&[&["a.txt"], &["b.txt"], &["a.txt"]])?;
        f.write(0, "a.txt", "one\n");
        f.write(1, "b.txt", "two\n");
        f.write(2, "a.txt", "three\n");
        let c = f.capture(&f.preview()?)?;
        fs::write(f.repo.join(".git/info/attributes"), "a.txt merge=union\n").unwrap();
        assert!(drivers(Git::new(&f.repo, &NEVER_STOP), &c).is_err());
        fs::remove_file(f.repo.join(".git/info/attributes")).unwrap();
        git::run(&f.repo, &["config", "merge.custom.driver", "false"])?;
        assert!(drivers(Git::new(&f.repo, &NEVER_STOP), &c).is_err());
        git::run(&f.repo, &["config", "--unset", "merge.custom.driver"])?;
        let c = combine(&f, &c)?;
        assert_eq!(c.phase, Phase::Conflict);
        assert_eq!(c.conflict.unwrap().workers, f.workers);
        assert!(!f.core.wt(&c.id)?.exists());
        Ok(())
    }

    #[test]
    fn integration_merge_rename_delete_never_materializes() -> Result<()> {
        let f = Fixture::new(&[&["a.txt", "new.txt"], &["a.txt"]])?;
        git::run(&f.wt(0), &["mv", "a.txt", "new.txt"])?;
        fs::remove_file(f.wt(1).join("a.txt")).unwrap();
        let mut p = f.preview()?;
        p.include(0, "new.txt", true)?;
        let c = combine(&f, &f.capture(&p)?)?;
        assert_eq!(c.phase, Phase::Conflict);
        assert!(!f.core.wt(&c.id)?.exists());
        Ok(())
    }

    #[test]
    fn integration_merge_status_wins_without_paths() {
        let output = format!("{}\0\0", "a".repeat(40));
        assert!(matches!(parse_merge(1, output.as_bytes()), Ok(Err(_))));
        assert!(parse_merge(128, output.as_bytes()).is_err());
        assert!(parse_merge(0, b"short\0").is_err());
        assert!(parse_merge(0, b"").is_err());
    }

    #[test]
    fn integration_merge_restart_never_replays_incomplete_work() -> Result<()> {
        let f = Fixture::pair()?;
        let c = f.capture(&f.preview()?)?;
        let restart = || -> Result<_> {
            let db = Db::open(&f.core.dir)?;
            let saved = db.candidates[&c.id].clone();
            Ok((
                Core {
                    dir: f.core.dir.clone(),
                    db: db.into(),
                    app: Default::default(),
                    active: Default::default(),
                    git: Default::default(),
                    queue: Default::default(),
                    checking: Default::default(),
                },
                saved,
            ))
        };
        assert_eq!(restart()?.1.phase, Phase::Interrupted);
        let running = start(&f.core, &c, Operation::Build)?;
        assert!(remove(&f, &running).is_err());
        let g = Git::new(&f.repo, &NEVER_STOP);
        let tree = fold(g, &running)?.unwrap();
        let o = prepare(&f.core, &running, g, &tree)?;
        for stage in 0..2 {
            let (core, saved) = restart()?;
            assert_eq!(saved.phase, Phase::Interrupted);
            assert!(inspect(&core, &saved).is_err());
            assert!(!o.path.join(".git").exists());
            if stage == 0 {
                create_branch(g, &o)?;
                assert!(create_branch(g, &o).is_err());
            }
        }
        register(g, &o)?;
        let (core, saved) = restart()?;
        assert_eq!(saved.phase, Phase::Interrupted);
        assert_eq!(inspect(&core, &saved)?.id, o.snapshot);
        operations::finish(
            &f.core,
            &running.id,
            running.intent.as_ref().unwrap(),
            Ok(()),
        )?;
        let (core, saved) = restart()?;
        assert_eq!(saved.phase, Phase::Inspectable);
        assert_eq!(inspect(&core, &saved)?.id, o.snapshot);
        assert!(start(&f.core, &saved, Operation::Build).is_err());
        git::run(&f.repo, &["worktree", "remove", git::path(&o.path)?])?;
        git::run(
            &f.repo,
            &["worktree", "add", git::path(&o.path)?, &o.branch],
        )?;
        assert!(remove(&f, &saved).is_err());
        assert!(o.path.exists());
        Ok(())
    }
}
