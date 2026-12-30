//! Ephemeral evidence for one worker invocation. No transcript replay,
//! command execution or extra permissions. Only the verdict survives.
use super::*;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

impl Declaration {
    pub(super) fn capture(&mut self, root: &Path, bytes: Option<&[u8]>, source: Status) {
        if self.edit.is_some() || self.status != Status::Pending || self.root != root {
            self.status = Status::Unverified;
            return;
        }
        let proof = (|| -> Result<String> {
            let held = parents(root, &self.relative, !absent(&root.join(".git")))?;
            if !identities(&held)?.starts_with(&self.parents) {
                return Err("Parent changed.".into());
            }
            let path = root.join(&self.relative);
            let size = fs::symlink_metadata(&path).map_err(err)?.len();
            if bytes.is_some_and(|b| b.len() as u64 != size) {
                return Err("Write size changed.".into());
            }
            let (_, seal) = inspect_file(
                &path,
                size,
                false,
                Instant::now() + Duration::from_millis(350),
                bytes,
            )?;
            Ok(seal)
        })();
        match proof {
            Ok(stamp) => self.edit = Some((stamp, source)),
            Err(_) => self.status = Status::Unverified,
        }
    }
}

#[derive(Default)]
pub(crate) struct Events {
    writes: HashMap<String, (usize, String)>,
    ids: HashSet<String>,
    command: Option<Build>,
    disabled: bool,
}
struct Build {
    id: String,
    text: String,
    cargo: bool,
    absent: Vec<usize>,
}
fn index(obs: &Observation, path: &str) -> Option<usize> {
    let path = Path::new(path);
    let relative = path.strip_prefix(&obs.root).unwrap_or(path);
    obs.report
        .declarations
        .iter()
        .position(|d| d.relative == relative)
}

impl Events {
    // The adapter has validated the session and the stream before this point.
    pub(crate) fn vendor(&mut self, obs: &mut Observation, cli: &str, session: &str, v: &Value) {
        if obs.report.declarations.is_empty() || session.is_empty() || self.disabled {
            return;
        }
        if cli == "claude" && v["session_id"] == session && v["parent_tool_use_id"].is_null() {
            self.claude(obs, v);
        } else if cli == "agy"
            && v["event"] == "step_update"
            && v["step_update"]["conversation_id"] == session
        {
            self.gemini(obs, &v["step_update"]);
        }
    }
    fn unique(&mut self, id: &str) -> bool {
        if id.is_empty() || id.len() > 256 || self.ids.len() >= 128 {
            self.disabled = true;
            return false;
        }
        self.ids.insert(id.into())
    }
    fn claude(&mut self, obs: &mut Observation, v: &Value) {
        for block in v["message"]["content"].as_array().into_iter().flatten() {
            if v["type"] == "assistant" && block["type"] == "tool_use" {
                if !matches!(block["name"].as_str(), Some("Write" | "Edit" | "MultiEdit")) {
                    continue;
                }
                let input = &block["input"];
                let Some(k) = input["file_path"].as_str().and_then(|p| index(obs, p)) else {
                    continue;
                };
                let d = &mut obs.report.declarations[k];
                let Some(id) = block["id"].as_str() else {
                    d.status = Status::Unverified;
                    continue;
                };
                let Some(text) = input["content"].as_str() else {
                    d.status = Status::Unverified;
                    continue;
                };
                if block["name"] != "Write"
                    || !self.unique(id)
                    || text.len() > 1024 * 1024
                    || self.writes.values().any(|(i, _)| *i == k)
                {
                    d.status = Status::Unverified;
                    if let Some((old, _)) = self.writes.remove(id) {
                        obs.report.declarations[old].status = Status::Unverified;
                    }
                    continue;
                }
                self.writes.insert(id.to_owned(), (k, text.to_owned()));
            } else if v["type"] == "user" && block["type"] == "tool_result" {
                let Some(id) = block["tool_use_id"].as_str() else {
                    continue;
                };
                let Some((k, text)) = self.writes.remove(id) else {
                    continue;
                };
                let result = &v["tool_use_result"];
                if block.get("is_error").is_some_and(|v| v != false)
                    || result["type"].as_str().is_some_and(|kind| kind != "create")
                    || result["filePath"]
                        .as_str()
                        .is_some_and(|p| index(obs, p) != Some(k))
                {
                    obs.report.declarations[k].status = Status::Unverified;
                    continue;
                }
                obs.report.declarations[k].capture(
                    &obs.root,
                    Some(text.as_bytes()),
                    Status::ClaudeWrite,
                );
            }
        }
    }
    fn gemini(&mut self, obs: &mut Observation, s: &Value) {
        if s["step_type"] != "tool" || s["state"] != "DONE" || !s["subagent_info"].is_null() {
            return;
        }
        let info = &s["tool_info"];
        let name = s["tool_name"].as_str().unwrap_or("");
        if !matches!(
            name,
            "write_file" | "write_to_file" | "replace_file_content" | "multi_replace_file_content"
        ) {
            return;
        }
        let p = &info["parameters"];
        let Some(k) = p["Path"]
            .as_str()
            .or_else(|| p["TargetFile"].as_str())
            .and_then(|p| index(obs, p))
        else {
            return;
        };
        let d = &mut obs.report.declarations[k];
        let Some(step) = s["step_index"].as_u64() else {
            d.status = Status::Unverified;
            return;
        };
        if !self.unique(&step.to_string())
            || info["name"] != name
            || s.get("is_error").is_some_and(|v| v != false)
            || !info["error"].is_null()
            || !matches!(name, "write_file" | "write_to_file")
        {
            d.status = Status::Unverified;
            return;
        }
        // Many agy versions intentionally expose only Path. Do not infer bytes
        // from the final answer, a step summary or a later read.
        let content = p.get("Content").or_else(|| p.get("CodeContent"));
        match content {
            Some(Value::String(text)) => {
                d.capture(&obs.root, Some(text.as_bytes()), Status::GeminiWrite)
            }
            None => d.capture(&obs.root, None, Status::GeminiPath),
            _ => d.status = Status::Unverified,
        }
    }

    pub(crate) fn command(&mut self, obs: &mut Observation, item: &Value, start: bool) {
        if self.disabled || obs.report.declarations.is_empty() || item["type"] != "commandExecution"
        {
            return;
        }
        let id = item["id"].as_str().unwrap_or("");
        let text = item["command"].as_str().unwrap_or("");
        let cwd = item["cwd"].as_str().map(Path::new);
        if start {
            // With overlapping command lifetimes there is no unambiguous owner.
            if self.command.is_some() || !self.unique(id) {
                self.command = None;
                self.disabled = true;
                return;
            }
            let cargo = compiler(text);
            let absent = if cargo.is_some() && cwd == Some(&obs.root) {
                obs.report
                    .declarations
                    .iter()
                    .enumerate()
                    .filter_map(|(k, d)| {
                        (d.kind_build() && absent(&obs.root.join(&d.relative))).then_some(k)
                    })
                    .collect()
            } else {
                Vec::new()
            };
            self.command = Some(Build {
                id: id.to_owned(),
                text: if absent.is_empty() {
                    String::new()
                } else {
                    text.into()
                },
                cargo: cargo.unwrap_or(false),
                absent,
            });
            return;
        }
        let Some(build) = self.command.take() else {
            return;
        };
        if build.id != id {
            self.disabled = true;
            return;
        }
        if build.absent.is_empty() || build.text != text || cwd != Some(&obs.root) {
            return;
        }
        let Some(output) = item["aggregatedOutput"]
            .as_str()
            .filter(|s| s.len() <= 1024 * 1024)
        else {
            return;
        };
        let mut matched = HashSet::new();
        let mut finished = false;
        for line in output.lines().filter(|l| !l.trim().is_empty()) {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                return;
            };
            if finished {
                return;
            }
            if build.cargo {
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
                    _ => return,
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
                return;
            }
        }
        for k in build.absent.into_iter().filter(|k| matched.contains(k)) {
            let d = &mut obs.report.declarations[k];
            if item["status"] == "completed" && item["exitCode"] == 0 && (!build.cargo || finished)
            {
                d.capture(&obs.root, None, Status::CompilerOutput)
            } else {
                d.status = Status::Unverified
            }
        }
    }
}
impl Declaration {
    fn kind_build(&self) -> bool {
        classify(&self.relative) == Some("Build output")
    }
}

// Recognize a single, literal compiler invocation, never execute it. Reject
// pipelines, shell substitution, chained commands and unrecognized wrappers.
fn compiler(raw: &str) -> Option<bool> {
    if raw.len() > 4096 || raw.contains(['\r', '\n']) {
        return None;
    }
    let mut text = raw;
    if let Some((wrapper, command)) = raw.split_once(" -Command ") {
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
    let mut words = text.split_ascii_whitespace();
    match words.next()? {
        "rustc" | "rustc.exe"
            if words.clone().any(|w| w == "--json=artifacts")
                && words.any(|w| w == "--error-format=json") =>
        {
            Some(false)
        }
        "cargo" | "cargo.exe"
            if matches!(words.next(), Some("build" | "check"))
                && words.any(|w| w == "--message-format=json") =>
        {
            Some(true)
        }
        _ => None,
    }
}
