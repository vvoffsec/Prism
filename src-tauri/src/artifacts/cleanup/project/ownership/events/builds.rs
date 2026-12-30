//! Read only the report format selected by the live command. Nothing in a
//! report is ever executed or used as a filesystem lookup for an output.
use super::*;
use std::io::Seek;

pub(super) enum Compiler {
    Rust {
        cargo: bool,
    },
    Esbuild(PathBuf),
    TypeScript,
    MsBuild,
    Ninja {
        directory: PathBuf,
        before: Option<LogPrefix>,
    },
}
pub(super) struct LogPrefix {
    id: (u64, u64),
    length: usize,
    digest: [u8; 32],
}
pub(super) struct Evidence {
    pub source: Status,
    pub files: HashMap<usize, Option<u64>>,
    pub success: bool,
}

impl Compiler {
    pub(super) fn start(root: &Path, raw: &str) -> Option<Self> {
        let text = literal(raw)?;
        let mut args = text.split_ascii_whitespace();
        let exe = args.next()?;
        let mut words: Vec<_> = args.collect();
        if words.contains(&"--") {
            return None;
        }
        let (exe, local) = match exe {
            "npx" | "npx.cmd" if words.first() == Some(&"--no-install") && words.len() > 1 => {
                words.remove(0);
                (words.remove(0), true)
            }
            "node" | "node.exe" if !words.is_empty() => (
                match words.remove(0) {
                    "node_modules/typescript/bin/tsc" => "tsc",
                    "node_modules/esbuild/bin/esbuild" => "esbuild",
                    _ => return None,
                },
                true,
            ),
            _ => (exe, false),
        };
        // Match the same project-local shims under PowerShell and npm.
        let normalized = exe.replace('\\', "/");
        let exe = normalized.as_str();
        let name = exe
            .strip_prefix("./node_modules/.bin/")
            .or_else(|| exe.strip_prefix("node_modules/.bin/"))
            .unwrap_or(exe);
        match name {
            "tsc" | "tsc.cmd" if words.contains(&"--listEmittedFiles") => {
                return Some(Self::TypeScript)
            }
            "esbuild" | "esbuild.cmd" | "esbuild.exe" => {
                let mut paths = words.iter().filter_map(|a| a.strip_prefix("--metafile="));
                let path = paths.next()?;
                if paths.next().is_some() || !path.ends_with(".json") {
                    return None;
                }
                let relative = safe_path(path)?;
                if !absent(&root.join(&relative)) {
                    return None;
                }
                return Some(Self::Esbuild(relative));
            }
            _ if local || name != exe => return None,
            _ => {}
        }
        match exe {
            "rustc" | "rustc.exe"
                if words.contains(&"--json=artifacts")
                    && words.contains(&"--error-format=json") =>
            {
                Some(Self::Rust { cargo: false })
            }
            "cargo" | "cargo.exe"
                if matches!(words.first(), Some(&"build" | &"check"))
                    && words.contains(&"--message-format=json") =>
            {
                Some(Self::Rust { cargo: true })
            }
            "dotnet" | "dotnet.exe"
                if matches!(words.first(), Some(&"build" | &"msbuild"))
                    && words
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case("-getTargetResult:Build")) =>
            {
                Some(Self::MsBuild)
            }
            "cmake" | "cmake.exe" if words.first() == Some(&"--build") => {
                let directory = safe_path(words.get(1)?)?;
                let (_, file) = read_report(root, &directory.join("build.ninja"))?;
                if !file.starts_with("# CMAKE generated file: DO NOT EDIT!") {
                    return None;
                }
                let path = directory.join(".ninja_log");
                let before = if absent(&root.join(&path)) {
                    None
                } else {
                    let (id, text) = read_report(root, &path)?;
                    if !text.ends_with('\n') {
                        return None;
                    }
                    Some(LogPrefix {
                        id,
                        length: text.len(),
                        digest: Sha256::digest(text.as_bytes()).into(),
                    })
                };
                Some(Self::Ninja { directory, before })
            }
            _ => None,
        }
    }
    pub(super) fn read(&self, obs: &Observation, output: &str) -> Option<Evidence> {
        let mut files = HashMap::new();
        let mut success = true;
        let source = match self {
            Self::Rust { cargo } => return rust(obs, output, *cargo),
            Self::TypeScript => {
                for line in output.lines().filter(|s| !s.trim().is_empty()) {
                    let path = line.strip_prefix("TSFILE: ")?;
                    if !Path::new(path).is_absolute() {
                        return None;
                    }
                    if let Some(k) = index(obs, path) {
                        if extension(obs, k, &["js", "cjs", "mjs", "map", "tsbuildinfo"]) {
                            files.insert(k, None);
                        }
                    }
                }
                Status::TypeScript
            }
            Self::MsBuild => {
                let json: Value = serde_json::from_str(output).ok()?;
                let build = &json["TargetResults"]["Build"];
                success = build["Result"] == "Success";
                for item in build["Items"].as_array()? {
                    let full = item["FullPath"].as_str()?;
                    if !Path::new(full).is_absolute()
                        || Path::new(item["Identity"].as_str()?) != Path::new(full)
                    {
                        return None;
                    }
                    if let Some(k) = index(obs, full) {
                        if extension(obs, k, &["dll"]) {
                            files.insert(k, None);
                        }
                    }
                }
                Status::MsBuild
            }
            Self::Esbuild(path) => {
                let (_, text) = read_report(&obs.root, path)?;
                let json: Value = serde_json::from_str(&text).ok()?;
                if json["inputs"].as_object()?.is_empty() {
                    return None;
                }
                for (name, record) in json["outputs"].as_object()? {
                    let Some(k) = index(obs, name) else { continue };
                    if !extension(obs, k, &["js", "mjs", "cjs", "map"]) {
                        continue;
                    }
                    record["inputs"].as_object()?;
                    if files.insert(k, Some(record["bytes"].as_u64()?)).is_some() {
                        return None;
                    }
                }
                Status::Esbuild
            }
            Self::Ninja { directory, before } => {
                let (id, text) = read_report(&obs.root, &directory.join(".ninja_log"))?;
                let (header, entries) = text.split_once('\n')?;
                if !matches!(
                    header.trim_end(),
                    "# ninja log v5" | "# ninja log v6" | "# ninja log v7"
                ) || !text.ends_with('\n')
                {
                    return None;
                }
                let added = if let Some(old) = before {
                    let prefix = text.get(..old.length)?;
                    if old.id != id
                        || <[u8; 32]>::from(Sha256::digest(prefix.as_bytes())) != old.digest
                    {
                        return None;
                    }
                    &text[old.length..]
                } else {
                    entries
                };
                for line in added.lines() {
                    let mut parts = line.split('\t');
                    let start = parts.next()?.parse::<u64>().ok()?;
                    let end = parts.next()?.parse::<u64>().ok()?;
                    let stamp = parts.next()?.parse::<u64>().ok()?;
                    let name = parts.next()?;
                    u64::from_str_radix(parts.next()?, 16).ok()?;
                    if end < start || stamp == 0 || parts.next().is_some() {
                        return None;
                    }
                    let base = obs.root.join(directory);
                    let output = base.join(name);
                    if !output.starts_with(&base) {
                        continue;
                    }
                    if let Some(k) = index(obs, output.to_str()?) {
                        if extension(obs, k, &["o", "obj", "a", "lib", "dll", "pdb", "bin"]) {
                            files.insert(k, None);
                        }
                    }
                }
                Status::CMake
            }
        };
        Some(Evidence {
            source,
            files,
            success,
        })
    }
}

fn extension(obs: &Observation, k: usize, types: &[&str]) -> bool {
    obs.report.declarations[k]
        .relative
        .extension()
        .is_some_and(|e| types.iter().any(|t| e.eq_ignore_ascii_case(t)))
}

// Reuse the declaration vocabulary for report locations, without granting
// recovery rights to the report itself.
fn safe_path(text: &str) -> Option<PathBuf> {
    let normalized = text.replace('\\', "/");
    (!invalid_relative(&normalized)
        && !normalized
            .split('/')
            .any(|p| p.eq_ignore_ascii_case("node_modules")))
    .then(|| PathBuf::from(normalized))
}

fn read_report(root: &Path, relative: &Path) -> Option<((u64, u64), String)> {
    let _pins = pin_parents(root, relative, !absent(&root.join(".git"))).ok()?;
    let path = root.join(relative);
    let size = fs::symlink_metadata(&path).ok()?.len();
    if size > 1024 * 1024 {
        return None;
    }
    let (mut f, _) = open_sealed(
        &path,
        size,
        false,
        Instant::now() + Duration::from_millis(350),
    )
    .ok()?;
    let id = key(&f).ok()?;
    f.rewind().ok()?;
    let mut text = String::new();
    f.take(size).read_to_string(&mut text).ok()?;
    Some((id, text))
}
// Recognize a single, literal compiler invocation, never execute it. Reject
// pipelines, shell substitution, chained commands and unrecognized wrappers.
fn literal(raw: &str) -> Option<&str> {
    if raw.len() > 4096 || raw.contains(['\r', '\n']) {
        return None;
    }
    let mut text = raw;
    if let Some((wrapper, command)) = raw.split_once(" -Command ") {
        // Codex sometimes disables PowerShell profile loading per command.
        let wrapper = wrapper.strip_suffix(" -NoProfile").unwrap_or(wrapper);
        let exe = wrapper.trim_matches('"').replace("\\\\", "\\");
        if !matches!(
            Path::new(&exe)
                .file_name()?
                .to_str()?
                .to_ascii_lowercase()
                .as_str(),
            "pwsh.exe" | "powershell.exe"
        ) || exe.contains(['"', ';', '|', '&'])
            || (!Path::new(&exe).is_absolute() && Path::new(&exe).components().count() != 1)
        {
            return None;
        }
        text = command
            .strip_prefix('\'')
            .and_then(|s| s.strip_suffix('\''))
            .or_else(|| command.strip_prefix('"').and_then(|s| s.strip_suffix('"')))?;
    }
    if !text
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b" ./_\\-=:".contains(&b))
    {
        return None;
    }
    Some(text)
}

fn rust(obs: &Observation, output: &str, cargo: bool) -> Option<Evidence> {
    let mut matched = HashSet::new();
    let mut finished = false;
    for line in output.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return None;
        };
        if finished {
            return None;
        }
        if cargo {
            match v["reason"].as_str() {
                Some("build-finished") if v["success"] == true => finished = true,
                Some("build-finished") => break,
                Some("compiler-artifact")
                    if v["fresh"] == false
                        && v["target"].is_object()
                        && v["package_id"].is_string() =>
                {
                    for file in v["filenames"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        if let Some(k) = index(obs, file) {
                            matched.insert(k);
                        }
                    }
                }
                Some("compiler-artifact" | "compiler-message" | "build-script-executed") => {}
                _ => return None,
            }
        } else if v["$message_type"] == "artifact"
            && matches!(
                v["emit"].as_str(),
                Some("obj" | "metadata" | "dep-info" | "link")
            )
        {
            if let Some(k) = v["artifact"].as_str().and_then(|p| index(obs, p)) {
                matched.insert(k);
            }
        } else if v["$message_type"] != "diagnostic" {
            return None;
        }
    }

    Some(Evidence {
        files: matched.into_iter().map(|k| (k, None)).collect(),
        source: Status::CompilerOutput,
        success: !cargo || finished,
    })
}
