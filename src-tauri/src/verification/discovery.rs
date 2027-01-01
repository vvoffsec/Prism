//! Discovery only inspects immutable tracked objects. Script strings are never argv.
use super::*;
use crate::{
    git::Git,
    integration::capture::{self, Tree},
    Result,
};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::atomic::AtomicBool};

fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or((".", path))
}
fn join(dir: &str, file: &str) -> String {
    if dir == "." {
        file.into()
    } else {
        format!("{dir}/{file}")
    }
}

fn node_test(name: &str) -> bool {
    ["js", "cjs", "mjs"]
        .iter()
        .any(|ext| name.ends_with(&format!(".test.{ext}")))
}

fn framework_test(name: &str) -> bool {
    node_test(name)
        || name.contains(".spec.")
        || name.rsplit_once('.').is_some_and(|(stem, ext)| {
            stem.ends_with(".test") && matches!(ext, "jsx" | "ts" | "tsx" | "cts" | "mts")
        })
}

fn js_entry(path: &str) -> bool {
    let name = split(path).1;
    framework_test(name)
        || (matches!(
            name.rsplit('.').next(),
            Some("js" | "cjs" | "mjs" | "ts" | "cts" | "mts" | "jsx" | "tsx" | "json")
        ) && (runner_config(path).is_some()
            || name.to_lowercase().contains("setup")
            || name.to_lowercase().contains("teardown")
            || path.split('/').any(|s| s == "__tests__")))
}

fn uses_node_test(source: &str) -> bool {
    let compact = source
        .split_whitespace()
        .collect::<String>()
        .replace('"', "'");
    [
        "from'node:test'",
        "require('node:test')",
        "import('node:test')",
    ]
    .iter()
    .any(|s| compact.contains(s))
}

fn inspect(path: &str) -> bool {
    let name = split(path).1;
    matches!(
        name,
        "Cargo.toml"
            | "package.json"
            | "package.blood"
            | "sample.test.ps1"
            | "sample.ps1"
            | "build.ps1"
            | "prepare.ps1"
    ) || js_entry(path)
        || path.ends_with(".rs")
        || path.starts_with(".cargo/")
        || path.contains("/.cargo/")
}

fn metadata(g: Git, tree: &Tree) -> Result<BTreeMap<String, String>> {
    let files = tree
        .iter()
        .filter(|(path, _)| inspect(path))
        .collect::<Vec<_>>();
    if files.len() > 512 {
        return Err("Too many verification inputs.".into());
    }
    let mut request = String::new();
    for (_, entry) in &files {
        request.push_str(&entry.blob);
        request.push('\n');
    }
    let data = g.bytes(
        &["cat-file", "--batch"],
        request.as_bytes(),
        4 * 1024 * 1024,
    )?;
    let mut bytes = data.as_slice();
    let mut out = BTreeMap::new();
    for (path, entry) in files {
        let end = bytes
            .iter()
            .position(|b| *b == b'\n')
            .ok_or("Missing object.")?;
        let header = std::str::from_utf8(&bytes[..end]).map_err(|_| "Invalid object.")?;
        let len = header
            .strip_prefix(&format!("{} blob ", entry.blob))
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|n| *n <= 256 * 1024)
            .ok_or("Unsupported verification object or size.")?;
        bytes = &bytes[end + 1..];
        if bytes.get(len) != Some(&b'\n') {
            return Err("Incomplete verification object.".into());
        }
        out.insert(
            path.clone(),
            String::from_utf8_lossy(&bytes[..len]).into_owned(),
        );
        bytes = &bytes[len + 1..];
    }
    Ok(out)
}

pub fn scan(repo: &Path, head: &str, stop: &AtomicBool) -> Result<Inventory> {
    let g = Git::new(repo, stop);
    let head = g.text(&[
        "rev-parse",
        "--verify",
        "--end-of-options",
        &format!("{head}^{{commit}}"),
    ])?;
    let tree = capture::tree(g, &head)?;
    if tree
        .keys()
        .any(|p| p.len() > 1024 || p.split('/').count() > 64)
    {
        return Err("Excessive verification path.".into());
    }
    capture::check_names(tree.keys())?;
    let files = metadata(g, &tree)?;
    let mut inv = Inventory {
        head,
        files: tree.keys().cloned().collect(),
        ..Default::default()
    };
    for path in files.keys() {
        let (root, name) = split(path);
        if matches!(name, "Cargo.toml" | "package.json" | "package.blood") {
            inv.roots.entry(root.into()).or_default();
        }
    }
    if inv.roots.len() > 128 {
        return Err("Too many project manifests.".into());
    }
    let mut cargo = BTreeMap::new();
    for (path, text) in &files {
        let (root, name) = split(path);
        match name {
            "Cargo.toml" => match text.parse::<toml::Table>() {
                Ok(table) if valid_manifest(&table) => {
                    cargo.insert(root.to_owned(), table);
                }
                _ => inv.invalid(root),
            },
            "package.json" => match serde_json::from_str::<serde_json::Value>(text) {
                Ok(pkg) if pkg.is_object() && pkg.get("scripts").is_none_or(|v| v.is_object()) => {
                    inv.node(root, &pkg, &tree, &files)
                }
                _ => inv.invalid(root),
            },
            "package.blood" if text.trim().starts_with("Package") && text.trim().ends_with('}') => {
                inv.blood(root, &tree)
            }
            "package.blood" => inv.invalid(root),
            _ => {}
        }
    }
    inv.cargo(&cargo, &tree)?;
    // Git supplied the exact bounded blobs, including unchanged entries.
    // Check each once, then attribute a rejection only to relevant adapters.
    let blocked = files
        .iter()
        .filter(|(path, source)| {
            let name = split(path).1;
            !matches!(name, "package.json" | "Cargo.toml" | "package.blood")
                && audit::unsafe_entry(path, source)
        })
        .map(|(path, _)| (path, inv.owner(path)))
        .collect::<Vec<_>>();
    for check in &mut inv.checks {
        if check.blocked.is_none() {
            let inputs = &inv.inputs[&check.key];
            if let Some((path, _)) = blocked.iter().find(|(path, owner)| {
                inputs.contains_key(*path)
                    || (check.kind == Kind::CargoTest
                        && path.ends_with(".rs")
                        && owner.is_some_and(|dir| check.scope.iter().any(|root| root == dir)))
            }) {
                check.blocked = Some(format!(
                    "Review focused, live, paid or download hooks in {path} before running."
                ));
            }
        }
        if check.blocked.is_some() {
            inv.suggested.remove(&check.key);
        }
    }
    inv.checks
        .sort_by_key(|c| (c.stage == Stage::Publication, c.kind == Kind::Node));
    if inv.checks.len() > 256 {
        return Err("Too many verification checks.".into());
    }
    // Bound the per-check setup identities saved with standing approval,
    // including repeated inputs shared by workspace checks.
    if inv
        .inputs
        .values()
        .flatten()
        .map(|(path, id)| path.len() + id.len())
        .sum::<usize>()
        > 512 * 1024
    {
        return Err("Too many setup files for verification.".into());
    }
    Ok(inv)
}

impl Inventory {
    fn invalid(&mut self, root: &str) {
        let info = self.roots.get_mut(root).unwrap();
        info.malformed = true;
        info.notes
            .push("Malformed project metadata. Review coverage manually.".into());
    }

    fn add(
        &mut self,
        root: &str,
        kind: Kind,
        argv: Vec<String>,
        scope: Vec<String>,
        suggest: bool,
        inputs: &[String],
        tree: &Tree,
    ) -> &mut Check {
        let mut hash = Sha256::new();
        let mut identities = BTreeMap::new();
        for path in inputs {
            let entry = &tree[path];
            let identity = format!("{} {}", entry.mode, entry.blob);
            hash.update(format!("{path}\0{identity}\n"));
            identities.insert(path.clone(), identity);
        }
        let key = format!("{root}:{kind:?}");
        if suggest {
            self.suggested.insert(key.clone());
        }
        self.inputs.insert(key.clone(), identities);
        self.checks.push(Check {
            key,
            version: 1,
            kind,
            argv,
            scope,
            cwd: match kind {
                Kind::Blood | Kind::Node | Kind::Jest | Kind::Vitest | Kind::Playwright => root,
                _ => ".",
            }
            .into(),
            stage: if matches!(kind, Kind::CargoTest | Kind::NativeBuild) {
                Stage::Publication
            } else {
                Stage::Baseline
            },
            preparation: Preparation::None,
            blocked: None,
            setup: format!("{:x}", hash.finalize()),
        });
        self.checks.last_mut().unwrap()
    }

    fn blood(&mut self, root: &str, tree: &Tree) {
        let mut scope = vec![root.into()];
        if root == "desktop" {
            scope.push("src-tauri/icons/icon.ico".into());
        }
        let inputs = tree
            .keys()
            .filter(|p| {
                contains(root, p)
                    && matches!(
                        split(p).1,
                        "package.blood" | "package.lock" | "prepare.ps1" | "build.ps1"
                    )
            })
            .cloned()
            .collect::<Vec<_>>();
        self.add(
            root,
            Kind::Blood,
            args("blood check --offline"),
            scope.clone(),
            false,
            &inputs,
            tree,
        );
        if root == "desktop" && tree.contains_key("desktop/build.ps1") {
            self.add(
                root,
                Kind::NativeBuild,
                args("pwsh -NoProfile -File desktop/build.ps1 -UIOnly -Offline"),
                scope,
                false,
                &inputs,
                tree,
            );
        } else {
            self.roots
                .get_mut(root)
                .unwrap()
                .notes
                .push("Separate Blood package. Outside desktop checks.".into());
        }
    }

    fn node(
        &mut self,
        root: &str,
        pkg: &serde_json::Value,
        tree: &Tree,
        files: &BTreeMap<String, String>,
    ) {
        let scripts = &pkg["scripts"];
        if scripts.is_object() {
            let note = if scripts["test"]
                .as_str()
                .is_some_and(|s| s.starts_with("cargo test"))
            {
                "npm test delegates to Cargo. Scripts are informational only."
            } else {
                "Package scripts and lifecycle hooks are not run."
            };
            self.roots.get_mut(root).unwrap().notes.push(note.into());
        }
        let mut tests = vec![];
        let mut inputs = vec![];
        let mut excluded = Vec::new();
        for path in tree.keys().filter(|p| self.owner(p) == Some(root)) {
            let name = split(path).1;
            if node_test(name) {
                if files.get(path).is_some_and(|s| uses_node_test(s)) {
                    tests.push(path.clone());
                } else {
                    excluded.push(path.as_str());
                }
            }
            if js_entry(path)
                || name == "package.json"
                || matches!(
                    name,
                    ".npmrc"
                        | "package-lock.json"
                        | "npm-shrinkwrap.json"
                        | "yarn.lock"
                        | "pnpm-lock.yaml"
                        | "tsconfig.json"
                        | ".nvmrc"
                        | ".node-version"
                )
                || name.to_lowercase().contains("setup")
            {
                inputs.push(path.clone());
            }
        }
        if !excluded.is_empty() {
            self.roots.get_mut(root).unwrap().notes.push(format!("No node:test import · Excluded from node --test. Review framework coverage for {}.",excluded.join(", ")));
        }
        if !tests.is_empty() {
            let mut argv = args("node --test");
            for path in &tests {
                let relative = if root == "." {
                    path.as_str()
                } else {
                    &path[root.len() + 1..]
                };
                argv.push(if relative.starts_with('-') {
                    format!("./{relative}")
                } else {
                    relative.into()
                });
            }
            let scope = if tests == ["tests/live/report.test.mjs"] {
                vec![
                    "tests/live/report.test.mjs".into(),
                    "tests/live/report.mjs".into(),
                ]
            } else if !excluded.is_empty() {
                tests.clone()
            } else {
                vec![root.into()]
            };
            let node_inputs = inputs
                .iter()
                .filter(|path| {
                    let name = split(path).1;
                    tests.contains(path)
                        || matches!(
                            name,
                            "package.json"
                                | "package-lock.json"
                                | "npm-shrinkwrap.json"
                                | ".npmrc"
                                | ".nvmrc"
                                | ".node-version"
                                | "node.config.json"
                        )
                        || name.to_lowercase().contains("setup")
                })
                .cloned()
                .collect::<Vec<_>>();
            self.add(
                root,
                Kind::Node,
                argv,
                scope,
                root == ".",
                &node_inputs,
                tree,
            );
        }
        for (dep, kind, cmd) in [
            (
                "jest",
                Kind::Jest,
                "node node_modules/jest/bin/jest.js --runInBand --json",
            ),
            (
                "vitest",
                Kind::Vitest,
                "node node_modules/vitest/vitest.mjs run --reporter=json",
            ),
            (
                "@playwright/test",
                Kind::Playwright,
                "node node_modules/@playwright/test/cli.js test --reporter=json",
            ),
        ] {
            if ["dependencies", "devDependencies"]
                .iter()
                .any(|d| pkg[*d][dep].is_string())
            {
                let lock = tree.contains_key(&join(root, "package-lock.json"));
                let runner_inputs = inputs
                    .iter()
                    .filter(|path| runner_config(path).is_none_or(|owner| owner == kind))
                    .cloned()
                    .collect::<Vec<_>>();
                let check = self.add(
                    root,
                    kind,
                    args(cmd),
                    vec![root.into()],
                    false,
                    &runner_inputs,
                    tree,
                );
                check.preparation = if lock {
                    Preparation::NpmOffline
                } else {
                    Preparation::Manual
                };
                if !lock {
                    check.blocked = Some(
                        "Track package-lock.json in this package for offline preparation.".into(),
                    );
                } else if kind == Kind::Jest
                    && audit::unsafe_entry("package.json", &pkg["jest"].to_string())
                {
                    check.blocked =
                        Some("Review focused or unsafe Jest setup in package.json.".into());
                }
            }
        }
        if root == "." && tree.contains_key("tests/live/sample.test.ps1") {
            let scope: Vec<String> = vec![
                "tests/live/sample.test.ps1".into(),
                "tests/live/sample.ps1".into(),
            ];
            let inputs = scope
                .iter()
                .filter(|p| tree.contains_key(*p))
                .cloned()
                .collect::<Vec<_>>();
            self.add(
                root,
                Kind::Sampler,
                args("pwsh -NoProfile -File tests/live/sample.test.ps1"),
                scope,
                false,
                &inputs,
                tree,
            );
        }
    }
}

fn args(cmd: &str) -> Vec<String> {
    cmd.split_ascii_whitespace().map(str::to_owned).collect()
}

fn resolve(root: &str, path: &str) -> Result<String> {
    if path.starts_with('/') || path.contains(['\\', ':']) {
        return Err("Unsafe Cargo path.".into());
    }
    let mut dir = root.to_owned();
    for part in path.split('/') {
        match part {
            ".." if dir == "." => return Err("Cargo path leaves the repository.".into()),
            ".." => dir = split(&dir).0.into(),
            "." | "" => {}
            _ => dir = join(&dir, part),
        }
    }
    Ok(dir)
}

// Invalid metadata excludes only its own manifest. Path resolution below
// still rejects entries that would escape the repository.
fn valid_manifest(table: &toml::Table) -> bool {
    if let Some(ws) = table.get("workspace") {
        return ws.is_table()
            && ["members", "exclude"].iter().all(|key| {
                ws.get(*key).is_none_or(|value| {
                    value
                        .as_array()
                        .is_some_and(|items| items.iter().all(|item| item.is_str()))
                })
            });
    }
    table
        .get("package")
        .and_then(|p| p.get("name"))
        .is_some_and(|v| v.is_str())
}

fn members(
    root: &str,
    list: Option<&toml::Value>,
    cargo: &BTreeMap<String, toml::Table>,
) -> Result<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    if let Some(list) = list {
        for item in list.as_array().ok_or("Invalid workspace membership.")? {
            let path = resolve(root, item.as_str().ok_or("Invalid member.")?)?;
            for dir in cargo.keys() {
                if path.split('/').count() == dir.split('/').count()
                    && path
                        .split('/')
                        .zip(dir.split('/'))
                        .all(|(p, d)| p == "*" || p == d)
                {
                    found.insert(dir.clone());
                }
            }
        }
    }
    Ok(found)
}

impl Inventory {
    fn cargo(&mut self, cargo: &BTreeMap<String, toml::Table>, tree: &Tree) -> Result<()> {
        let mut edges = BTreeMap::new();
        let mut owned = BTreeSet::new();
        let mut optional = BTreeSet::new();
        for (root, pkg) in cargo {
            let mut deps = BTreeSet::new();
            if let Some(ws) = pkg.get("workspace") {
                deps = members(root, ws.get("members"), cargo)?;
                for excluded in members(root, ws.get("exclude"), cargo)? {
                    deps.remove(&excluded);
                }
            }
            let targets = pkg
                .get("target")
                .and_then(|v| v.as_table())
                .into_iter()
                .flat_map(|t| t.values())
                .filter_map(|v| v.as_table());
            for table in std::iter::once(pkg).chain(targets) {
                for section in ["dependencies", "dev-dependencies", "build-dependencies"] {
                    let Some(group) = table.get(section).and_then(|v| v.as_table()) else {
                        continue;
                    };
                    for dep in group.values() {
                        let Some(path) = dep.get("path").and_then(|v| v.as_str()) else {
                            continue;
                        };
                        let dir = resolve(root, path)?;
                        if !cargo.contains_key(&dir) {
                            self.invalid(root);
                            continue;
                        }
                        if dep
                            .get("optional")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false)
                        {
                            optional.insert(dir);
                        } else {
                            deps.insert(dir);
                        }
                    }
                }
            }
            for dir in &deps {
                owned.insert(dir.clone());
                self.roots.get_mut(dir).unwrap().notes.push(format!(
                    "Included by {root}. Dependency tests may need a separate run."
                ));
            }
            edges.insert(root.clone(), deps);
        }
        for (root, pkg) in cargo {
            if optional.contains(root) {
                self.roots
                    .get_mut(root)
                    .unwrap()
                    .notes
                    .push("Optional dependency outside default coverage.".into());
            }
            if !tree.contains_key(&join(root, "Cargo.lock")) {
                if !owned.contains(root) {
                    self.roots
                        .get_mut(root)
                        .unwrap()
                        .notes
                        .push("No independent tracked Cargo.lock.".into());
                }
                continue;
            }
            let mut scope = BTreeSet::new();
            let mut todo = vec![root];
            while let Some(dir) = todo.pop() {
                if scope.insert(dir.clone()) {
                    todo.extend(&edges[dir]);
                }
            }
            let mut builds = BTreeSet::new();
            for dir in &scope {
                if let Some(script) = cargo[dir]
                    .get("package")
                    .and_then(|pkg| pkg.get("build"))
                    .and_then(|v| v.as_str())
                {
                    builds.insert(resolve(dir, script)?);
                }
            }
            let inputs = tree
                .keys()
                .filter(|path| {
                    let name = split(path).1;
                    let local = self.owner(path).is_some_and(|dir| scope.contains(dir));
                    let global = matches!(
                        path.as_str(),
                        ".cargo/config"
                            | ".cargo/config.toml"
                            | "rust-toolchain"
                            | "rust-toolchain.toml"
                            | "rustfmt.toml"
                            | ".rustfmt.toml"
                    );
                    global
                        || builds.contains(*path)
                        || local
                            && (matches!(
                                name,
                                "Cargo.toml"
                                    | "Cargo.lock"
                                    | "build.rs"
                                    | "rust-toolchain"
                                    | "rust-toolchain.toml"
                                    | "rustfmt.toml"
                                    | ".rustfmt.toml"
                                    | "tauri.conf.json"
                            ) || path.contains("/.cargo/"))
                })
                .cloned()
                .collect::<Vec<_>>();
            let primary = root == "." || root == "src-tauri";
            let scope = scope.into_iter().collect::<Vec<_>>();
            let manifest = join(root, "Cargo.toml");
            for (kind, cmd) in [
                (Kind::CargoFmt, "cargo fmt"),
                (Kind::CargoCheck, "cargo check --tests --locked --offline"),
                (Kind::CargoTest, "cargo test --locked --offline"),
            ] {
                let mut argv = args(cmd);
                if pkg.contains_key("workspace") {
                    argv.push(
                        if kind == Kind::CargoFmt {
                            "--all"
                        } else {
                            "--workspace"
                        }
                        .into(),
                    );
                }
                argv.extend(["--manifest-path".into(), manifest.clone()]);
                if kind == Kind::CargoFmt {
                    argv.push("--check".into());
                }
                self.add(root, kind, argv, scope.clone(), primary, &inputs, tree);
            }
            self.roots.get_mut(root).unwrap().notes.push(format!(
                "Uses {}. Cargo check compiles tests without running them.",
                join(root, "Cargo.lock")
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod nested_discovery {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn write(repo: &Path, path: &str, content: &str) {
        let file = repo.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    }

    fn commit(repo: &Path) {
        crate::git::run(repo, &["add", "-A"]).unwrap();
        crate::git::run(
            repo,
            &[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=test@example.org",
                "commit",
                "-m",
                "test",
            ],
        )
        .unwrap();
    }

    #[test]
    fn closure_prism_offline_fixtures_are_not_active_hooks() {
        for (path, code) in [
            (
                "src-tauri/src/verification/audit.rs",
                include_str!("audit.rs"),
            ),
            (
                "src-tauri/src/verification/run/verification_run.rs",
                include_str!("run/verification_run.rs"),
            ),
            (
                "src-tauri/src/verification/discovery.rs",
                include_str!("discovery.rs"),
            ),
            (
                "tests/live/report.test.mjs",
                include_str!("../../../tests/live/report.test.mjs"),
            ),
        ] {
            assert!(!audit::unsafe_entry(path, code), "{path}");
        }
    }

    #[test]
    fn sampler_and_playwright_changes_leave_node_unchanged() {
        let dir = fixture();
        let repo = dir.path();
        let old = read(repo);
        write(repo, "tests/live/sample.ps1", "new");
        write(repo, "tests/workspace.spec.ts", "test.only('x', () => {})");
        commit(repo);
        let new = read(repo);
        for c in &new.checks {
            let before = old.checks.iter().find(|old| old.key == c.key).unwrap();
            match c.kind {
                Kind::Sampler => assert_ne!(before.setup, c.setup),
                Kind::Node => assert_eq!(c, before),
                Kind::Playwright => assert!(c.blocked.is_some()),
                _ => {}
            }
        }
    }

    fn fixture() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        crate::git::run(repo, &["init"]).unwrap();
        let manifest = "[package]\nname='demo'\nversion='1.0.0'";
        for (path, data) in [
            ("package.json", r#"{"scripts":{"test":"cargo test --manifest-path src-tauri/Cargo.toml","pretest":"echo hit > sentinel","extra":"npx playwright install"},"devDependencies":{"@playwright/test":"1"}}"#),
            ("package-lock.json", "{}"),
            ("tests/live/report.test.mjs", "import test from 'node:test'; test()"),
            ("tests/live/sample.test.ps1", ""),
            ("src-tauri/Cargo.toml", "[package]\nname='prism'\nversion='1.0.0'\n[target.'cfg(windows)'.dependencies]\na={path='disposition'}\nb={path='webview-memory',optional=true}"),
            ("src-tauri/Cargo.lock", ""),
            ("src-tauri/src/main.rs", ""),
            ("src-tauri/disposition/Cargo.toml",manifest),
            ("src-tauri/webview-memory/Cargo.toml",manifest),
            ("kev/Cargo.toml",manifest),
            ("kev/Cargo.lock",""),
            ("ws/Cargo.toml","[workspace]\nmembers=['crates/*']"),
            ("ws/crates/member/Cargo.toml",manifest),
            ("ws/Cargo.lock",""),
            ("desktop/package.blood","Package { name: \"test\" }"),
            ("desktop/build.ps1",""),
            ("desktop/prepare.ps1",""),
            ("desktop/package.lock",""),
            ("experiments/blood/package.blood","Package { name: \"demo\" }"),
            ("bad/package.json","{"),
            ("nested/package.json",r#"{"devDependencies":{"vitest":"1","jest":"1"},"scripts":{"test":"vitest run"}}"#),
            ("nested/package-lock.json","{}"),
            ("nested/index.js",""),
        ] {write(repo, path, data);}
        commit(repo);
        write(repo, "decoy/package.json", "{}");
        dir
    }

    fn read(repo: &Path) -> Inventory {
        scan(repo, "HEAD", &AtomicBool::new(false)).unwrap()
    }

    #[test]
    fn closure_framework_files_and_missing_lock_are_explained() {
        let dir = fixture();
        let repo = dir.path();
        write(
            repo,
            "package.json",
            r#"{"devDependencies":{"jest":"1","vitest":"1","@playwright/test":"1"}}"#,
        );
        write(
            repo,
            "tests/live/report.test.mjs",
            "import test from 'node:test'; test('ok',()=>{})",
        );
        write(
            repo,
            "jest.test.js",
            "test('jest',()=>expect(true).toBe(true))",
        );
        write(repo, "v.test.js", "import { test } from 'vitest';");
        write(
            repo,
            "p.test.js",
            "const {test}=require('@playwright/test')",
        );
        fs::remove_file(repo.join("package-lock.json")).unwrap();
        commit(repo);
        let inv = read(repo);
        let node = inv.runnable(".:Node").unwrap();
        assert!(inv.suggested.contains(&node.key));
        assert_eq!(node.argv, ["node", "--test", "tests/live/report.test.mjs"]);
        assert!(inv.roots["."].notes.iter().any(|n| n.contains("node:test")));
        for key in [".:Playwright", ".:Jest", ".:Vitest"] {
            let c = inv.checks.iter().find(|c| c.key == key).unwrap();
            assert!(!inv.suggested.contains(key) && inv.runnable(key).is_none());
            assert!(c.blocked.as_deref().unwrap().contains("package-lock.json"));
        }
    }

    #[test]
    fn residual_preexisting_semicolon_free_fit_blocks_the_suite() {
        let dir = fixture();
        let repo = dir.path();
        write(
            repo,
            "nested/page.test.js",
            "const x=1\n fit ('one',()=>{})\nit('two',()=>{})",
        );
        commit(repo);
        let inv = read(repo);
        assert!(inv.runnable("nested:Jest").is_none());
    }

    #[test]
    fn residual_declared_suites_keep_distinct_runner_configuration() {
        let dir = fixture();
        let repo = dir.path();
        write(
            repo,
            "nested/package.json",
            r#"{"devDependencies":{"jest":"1","vitest":"1","@playwright/test":"1"}}"#,
        );
        write(
            repo,
            "nested/jest.config.js",
            "module.exports={testRegex:'unit/.*'}",
        );
        write(
            repo,
            "nested/playwright.config.ts",
            "export default {testMatch:['smoke/*.spec.ts']}",
        );
        write(repo,"nested/vitest.config.ts","export default {plugins:[plugin({include:'src/**'})], test:{include:['unit/**'],exclude:['slow/**']}}");
        write(
            repo,
            "nested/eslint.config.js",
            "export default {include:['src/**']}",
        );
        commit(repo);
        let before = read(repo);
        for key in ["nested:Jest", "nested:Vitest", "nested:Playwright"] {
            assert!(before.runnable(key).is_some(), "{key}");
        }
        write(
            repo,
            "nested/eslint.config.js",
            "export default {include:['elsewhere/**']}",
        );
        write(
            repo,
            "nested/vitest.config.ts",
            "export default {test:{testNamePattern:'one'}}",
        );
        commit(repo);
        let focused = read(repo);
        assert!(focused.runnable("nested:Vitest").is_none());
        for key in ["nested:Jest", "nested:Playwright"] {
            assert_eq!(focused.runnable(key), before.runnable(key), "{key}");
        }
        write(
            repo,
            "nested/vitest.config.ts",
            "export default {test:{include:['other/**']}}",
        );
        write(
            repo,
            "nested/playwright.config.ts",
            "export default {grep:/demo/}",
        );
        commit(repo);
        let edited = read(repo);
        assert!(edited.runnable("nested:Playwright").is_none());
        assert_ne!(
            before.runnable("nested:Vitest").unwrap().setup,
            edited.runnable("nested:Vitest").unwrap().setup
        );
        assert_eq!(
            edited.runnable("nested:Jest"),
            before.runnable("nested:Jest")
        );
    }

    #[test]
    fn closure_filters_and_config_hooks_block_frameworks() {
        let dir = fixture();
        let repo = dir.path();
        for code in [
            "export default {grep:/narrow/}",
            "export default {grepInvert:/skip/}",
            "export default {test:{testNamePattern:'one'}}",
            "fetch('https://invalid.invalid')",
            "process.env.PRISM_PAID = '1'",
        ] {
            write(repo, "nested/vitest.config.ts", code);
            commit(repo);
            let inv = read(repo);
            assert!(inv.runnable("nested:Vitest").is_none(), "{code}");
            assert!(inv.runnable(".:Node").is_some());
        }
    }

    #[test]
    fn closure_rust_entry_points_keep_fixtures_and_guarded_reads() {
        let dir = fixture();
        let repo = dir.path();
        let path = "kev/tests/entry.rs";
        write(
            repo,
            path,
            r#"#[test] fn safe() { let _ = std::env::var("PRISM_PANEL_LIVE"); let fixture="fetch(url)"; }"#,
        );
        commit(repo);
        assert!(read(repo).runnable("kev:CargoTest").is_some());
        write(
            repo,
            path,
            r#"#[test] fn live() {std::env::set_var("PRISM_PANEL_LIVE", "1");}"#,
        );
        commit(repo);
        assert!(read(repo).runnable("kev:CargoTest").is_none());
        write(
            repo,
            "kev/build.rs",
            r#"fn main(){ std::process::Command::new("curl").arg("https://invalid.invalid").output(); }"#,
        );
        commit(repo);
        assert!(read(repo).runnable("kev:CargoCheck").is_none());
    }

    #[test]
    fn focused_jsx_affects_only_its_framework_checks() {
        let dir = fixture();
        let repo = dir.path();
        let path = "nested/Button.test.jsx";
        write(repo, path, "test('button', () => {})");
        commit(repo);
        let old = read(repo);
        write(repo, path, "test.only('button', () => {})");
        commit(repo);
        let new = read(repo);
        for kind in [Kind::Jest, Kind::Vitest] {
            let before = old.checks.iter().find(|c| c.kind == kind).unwrap();
            let after = new.checks.iter().find(|c| c.key == before.key).unwrap();
            assert!(before.blocked.is_none());
            assert!(after.blocked.is_some());
            assert_ne!(before.setup, after.setup);
        }
        for other in old
            .checks
            .iter()
            .filter(|c| !matches!(c.kind, Kind::Jest | Kind::Vitest))
        {
            assert!(new.checks.contains(other));
        }
    }

    #[test]
    fn malformed_workspace_is_a_local_gap_but_escape_is_rejected() {
        let dir = fixture();
        let repo = dir.path();
        let old = read(repo);
        let path = "ws/Cargo.toml";
        write(repo, path, "[workspace]\nmembers='bad'");
        commit(repo);
        let new = read(repo);
        assert!(new.roots["ws"].malformed);
        assert_eq!(new.suggested.len(), 4);
        assert_eq!(new.suggested, old.suggested);
        assert_eq!(old.gaps(&new, &[path], &new.checks), ["ws"]);
        assert!(!new
            .checks
            .iter()
            .any(|c| c.scope.contains(&"ws".to_owned())));
        write(repo, path, "[workspace]\nmembers=['../../outside']");
        commit(repo);
        assert!(scan(repo, "HEAD", &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn tracked_suggestions_are_fixed_and_scoped() {
        let dir = fixture();
        let inv = read(dir.path());
        let defaults = inv
            .checks
            .iter()
            .filter(|c| inv.suggested.contains(&c.key))
            .map(|c| (c.cwd.as_str(), c.stage, c.argv.join(" ")))
            .collect::<Vec<_>>();
        assert_eq!(
            defaults,
            [
                (
                    ".",
                    Stage::Baseline,
                    "cargo fmt --manifest-path src-tauri/Cargo.toml --check".into()
                ),
                (
                    ".",
                    Stage::Baseline,
                    "cargo check --tests --locked --offline --manifest-path src-tauri/Cargo.toml"
                        .into()
                ),
                (
                    ".",
                    Stage::Baseline,
                    "node --test tests/live/report.test.mjs".into()
                ),
                (
                    ".",
                    Stage::Publication,
                    "cargo test --locked --offline --manifest-path src-tauri/Cargo.toml".into()
                ),
            ]
        );
        assert!(!dir.path().join("sentinel").exists());
        assert!(!inv.roots.contains_key("decoy"));
        assert!(!inv.roots["bad"].notes.is_empty());
        assert!(!inv.roots["."].notes.is_empty());
        assert!(inv.roots.contains_key("experiments/blood"));
        let cargo = inv
            .checks
            .iter()
            .find(|c| c.kind == Kind::CargoTest && inv.suggested.contains(&c.key))
            .unwrap();
        assert!(cargo.scope.iter().any(|p| p == "src-tauri/disposition"));
        assert!(!cargo.scope.iter().any(|p| p == "src-tauri/webview-memory"));
        assert!(inv
            .checks
            .iter()
            .any(|c| c.scope.iter().any(|p| p == "ws/crates/member")
                && c.argv.iter().any(|p| p == "--workspace")));
        assert!(inv.checks.iter().any(|c| c.cwd == "desktop"
            && c.argv == ["blood", "check", "--offline"]
            && c.applies("src-tauri/icons/icon.ico")));
        for kind in [
            Kind::Jest,
            Kind::Vitest,
            Kind::Playwright,
            Kind::Sampler,
            Kind::NativeBuild,
        ] {
            assert!(inv
                .checks
                .iter()
                .any(|c| c.kind == kind && !inv.suggested.contains(&c.key)));
        }
    }

    #[test]
    fn stamps_and_gaps_follow_both_sides() {
        let dir = fixture();
        let repo = dir.path();
        let old = read(repo);
        write(repo, "src-tauri/src/main.rs", "fn main() {}");
        commit(repo);
        let source = read(repo);
        assert_eq!(old.checks, source.checks);
        write(repo, "kev/Cargo.lock", "changed");
        write(repo, "src-tauri/disposition/build.rs", "fn main() {}");
        fs::rename(repo.join("nested"), repo.join("moved")).unwrap();
        fs::remove_file(repo.join("bad/package.json")).unwrap();
        commit(repo);
        let new = read(repo);
        for c in old
            .checks
            .iter()
            .filter(|c| old.suggested.contains(&c.key) || c.scope.contains(&"kev".into()))
        {
            let now = new.checks.iter().find(|n| n.key == c.key).unwrap();
            assert_eq!(now.setup == c.setup, c.kind == Kind::Node);
        }
        let chosen = new
            .checks
            .iter()
            .filter(|c| new.suggested.contains(&c.key))
            .cloned()
            .collect::<Vec<_>>();
        let gaps = old.gaps(
            &new,
            &[
                "nested/index.js",
                "moved/index.js",
                "bad/package.json",
                "src-tauri/disposition/Cargo.toml",
                "src-tauri/webview-memory/Cargo.toml",
            ],
            &chosen,
        );
        assert_eq!(gaps, ["bad", "moved", "nested", "src-tauri/webview-memory"]);
    }

    #[test]
    fn rejects_excessive_metadata() {
        let dir = fixture();
        let repo = dir.path();
        write(repo, "big/package.json", &" ".repeat(512 * 1024));
        commit(repo);
        assert!(scan(repo, "HEAD", &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn rejects_links() {
        let dir = fixture();
        let repo = dir.path();
        let id = crate::git::run(repo, &["rev-parse", "HEAD:package.json"]).unwrap();
        crate::git::run(
            repo,
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("120000,{id},link"),
            ],
        )
        .unwrap();
        crate::git::run(
            repo,
            &[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=test@example.org",
                "commit",
                "-m",
                "link",
            ],
        )
        .unwrap();
        assert!(scan(repo, "HEAD", &AtomicBool::new(false))
            .err()
            .unwrap()
            .contains("Unsupported mode"));
    }

    #[test]
    fn test_entry_and_build_setup_are_scoped() {
        let dir = fixture();
        let repo = dir.path();
        write(
            repo,
            "kev/Cargo.toml",
            "[package]\nname='kev'\nversion='1.0.0'\nbuild='make.rs'",
        );
        write(repo, "kev/make.rs", "fn main(){}");
        commit(repo);
        let old = read(repo);
        write(repo, "kev/make.rs", "fn main(){println!();}");
        write(
            repo,
            "tests/live/report.test.mjs",
            "import test from 'node:test'; test.only('x', () => {})",
        );
        commit(repo);
        let new = read(repo);
        for c in &new.checks {
            let before = old.checks.iter().find(|old| old.key == c.key).unwrap();
            if c.kind == Kind::Node {
                assert!(c.blocked.is_some());
            }
            if c.scope.contains(&"kev".to_owned()) || c.kind == Kind::Node {
                assert_ne!(before.setup, c.setup);
            }
            if c.kind == Kind::CargoTest && c.scope.contains(&"src-tauri".to_owned()) {
                assert_eq!(before.setup, c.setup);
            }
        }
    }
}
