//! Ephemeral evidence for one worker invocation. No transcript replay,
//! command execution or extra permissions. Only the verdict survives.
use super::*;
mod builds;
use builds::Compiler;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

impl Declaration {
    pub(in crate::artifacts::cleanup::project) fn has_build_report(&self) -> bool {
        self.edit
            .as_ref()
            .is_some_and(|(_, source)| source.build_report())
    }
    pub(super) fn capture(&mut self, root: &Path, bytes: Option<&[u8]>, source: Status) {
        self.capture_checked(root, bytes, source, None)
    }
    fn capture_checked(
        &mut self,
        root: &Path,
        bytes: Option<&[u8]>,
        source: Status,
        reported_size: Option<u64>,
    ) {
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
            if reported_size.is_some_and(|n| n != size)
                || bytes.is_some_and(|b| b.len() as u64 != size)
            {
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
    compiler: Option<Compiler>,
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
            let compiler = if cwd == Some(&obs.root)
                && obs.report.declarations.iter().any(Declaration::kind_build)
            {
                Compiler::start(&obs.root, text)
            } else {
                None
            };
            let absent = if compiler.is_some() {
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
                compiler,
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
        let Some(compiler) = build.compiler else {
            return;
        };
        let Some(report) = compiler.read(obs, output) else {
            return;
        };
        for k in build.absent {
            let Some(size) = report.files.get(&k) else {
                continue;
            };
            let d = &mut obs.report.declarations[k];
            if item["status"] == "completed" && item["exitCode"] == 0 && report.success {
                d.capture_checked(&obs.root, None, report.source, *size)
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
