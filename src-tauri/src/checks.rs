use crate::{
    err,
    git::{binary, hidden},
    state::{now, Capacity, Release},
    Result,
};
use semver::Version;
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub fn bounded<T: Send + 'static>(
    child: Child,
    timeout: u64,
    f: impl FnOnce(std::process::ChildStdin, std::process::ChildStdout) -> Result<T> + Send + 'static,
) -> Result<T> {
    let mut proc = Kill(child);
    let (tx, rx) = std::sync::mpsc::channel();
    let input = proc.0.stdin.take().ok_or("No input")?;
    let out = proc.0.stdout.take().ok_or("No output")?;
    thread::spawn(move || {
        let _ = tx.send(f(input, out));
    });
    rx.recv_timeout(Duration::from_secs(timeout))
        .map_err(|_| "CLI check timed out.")?
}
fn parse_usage(result: &Value) -> Result<Capacity> {
    let bucket = result
        .pointer("/rateLimitsByLimitId/codex")
        .or_else(|| {
            result
                .get("rateLimits")
                .filter(|b| b["limitId"].as_str() == Some("codex"))
        })
        .ok_or("No Codex bucket.")?;
    let mut windows = Vec::new();
    for key in ["primary", "secondary"] {
        let w = &bucket[key];
        if w.is_null() {
            continue;
        }
        let used = w["usedPercent"].as_u64().ok_or("Unreadable Codex usage.")?;
        windows.push((
            used,
            w["windowDurationMins"].as_u64(),
            w["resetsAt"].as_u64(),
        ));
    }
    if windows.is_empty() {
        return Err("No allowance windows reported.".into());
    }
    Ok(Capacity {
        windows,
        checked: now(),
        models: Vec::new(),
    })
}
pub fn usage() -> Result<Capacity> {
    let tmp = tempfile::tempdir().map_err(err)?;
    let child = hidden(binary("codex")?)
        .current_dir(tmp.path())
        .args(["app-server", "--stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(err)?;
    bounded(child, 18, |mut input, out| {
        writeln!(input,"{}",json!({"method":"initialize","id":1,"params":{"clientInfo":{"name":"prism_usage_check","title":"Prism usage check","version":env!("CARGO_PKG_VERSION")}}})).map_err(err)?;
        let mut expected = 1;
        let mut reading = None;
        for line in BufReader::new(out.take(4 * 1024 * 1024)).lines() {
            let v: Value = serde_json::from_str(&line.map_err(err)?).map_err(err)?;
            if v["id"].as_u64() != Some(expected) {
                continue;
            }
            if !v["error"].is_null() {
                return Err("Check your sign-in with Codex /status.".into());
            }
            if expected == 3 {
                let mut cap: Capacity = reading.ok_or("Missing Codex usage response.")?;
                cap.models = v["result"]["data"]
                    .as_array()
                    .ok_or("Codex did not list models.")?
                    .iter()
                    .filter_map(|entry| entry["model"].as_str())
                    .filter(|name| name.starts_with("gpt-") && name.len() <= 80)
                    .map(str::to_owned)
                    .collect();
                return Ok(cap);
            }
            if expected == 2 {
                reading = Some(parse_usage(&v["result"])?);
                expected = 3;
                writeln!(
                    input,
                    "{}",
                    json!({"method":"model/list","id":3,"params":{}})
                )
                .map_err(err)?;
                continue;
            }
            expected = 2;
            writeln!(
                input,
                "{}\n{}",
                json!({"method":"initialized"}),
                json!({"method":"account/rateLimits/read","id":2})
            )
            .map_err(err)?;
        }
        Err("Codex did not return an allowance.".into())
    })
}
fn version(s: &str) -> Option<Version> {
    s.split_whitespace()
        .find_map(|s| Version::parse(s.trim_start_matches("rust-v").trim_start_matches('v')).ok())
}
fn installed(name: &str) -> Result<Version> {
    let tmp = tempfile::tempdir().map_err(err)?;
    let child = hidden(binary(name)?)
        .arg("--version")
        .current_dir(tmp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(err)?;
    bounded(child, 6, |_, out| {
        let mut buf = String::new();
        out.take(4096).read_to_string(&mut buf).map_err(err)?;
        version(&buf).ok_or("Unknown version.".into())
    })
}
pub fn check(name: &str) -> Release {
    let mut info = Release {
        name: name.into(),
        status: "Couldn’t check".into(),
        ..Default::default()
    };
    if name != "Prism" && binary(name).is_err() {
        info.status = "Not installed".into();
        return info;
    }
    let installed_version = if name == "Prism" {
        Version::parse(env!("CARGO_PKG_VERSION")).map_err(err)
    } else {
        installed(name)
    };
    let Ok(ver) = installed_version else {
        return info;
    };
    info.installed = ver.to_string();
    let repo = match name {
        "Prism" => "vvoffsec/Prism",
        "codex" => "openai/codex",
        "claude" => "anthropics/claude-code",
        "agy" => "",
        _ => return info,
    };
    // Google's Windows installer reads this public manifest. Use only the version field.
    let endpoint = if name == "agy" {
        info.url = "https://antigravity.google/docs/changelog/?tab=cli".into();
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "amd64"
        };
        format!("https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/windows_{arch}.json")
    } else {
        info.url = format!("https://github.com/{repo}/releases");
        format!("https://api.github.com/repos/{repo}/releases/latest")
    };
    if !ver.pre.is_empty() {
        info.status = "Preview channel".into();
        return info;
    }
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(8)))
        .build();
    let agent: ureq::Agent = config.into();
    let response = agent
        .get(endpoint)
        .header("User-Agent", "Prism-desktop")
        .call();
    let mut response = match response {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(404)) if name == "Prism" => {
            info.status = "No public release found".into();
            info.checked = now();
            return info;
        }
        _ => return info,
    };
    let Ok(rel) = response
        .body_mut()
        .with_config()
        .limit(2_000_000)
        .read_json::<Value>()
    else {
        return info;
    };
    compare(info, &ver, &rel)
}
fn compare(mut info: Release, ver: &Version, rel: &Value) -> Release {
    if rel["draft"] == true || rel["prerelease"] == true {
        return info;
    }
    let name = info.name.as_str();
    let Some(tag) = rel[if name == "agy" { "version" } else { "tag_name" }].as_str() else {
        return info;
    };
    if name == "codex" && !tag.starts_with("rust-v") {
        return info;
    }
    if let Some(offered) = version(tag) {
        if offered.pre.is_empty() {
            info.checked = now();
            info.status = if &offered > ver {
                "New upstream release"
            } else {
                "Current or newer"
            }
            .into();
            info.offered = offered.to_string();
        }
    }
    info
}
pub fn wait(child: &mut Child, stop: &std::sync::atomic::AtomicBool, timeout: u64) -> Result<()> {
    let start = Instant::now();
    loop {
        if stop.load(std::sync::atomic::Ordering::Relaxed) || start.elapsed().as_secs() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Stopped or timed out.".into());
        }
        if let Some(e) = child.try_wait().map_err(err)? {
            return if e.success() {
                Ok(())
            } else {
                Err(format!(
                    "CLI exited with {e}. Check the model and sign-in in Codex."
                ))
            };
        }
        thread::sleep(Duration::from_millis(180))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capacity_gate() {
        assert!(parse_usage(&json!({})).is_err());
        let result = json!({"rateLimitsByLimitId":{"codex":{"primary":{"usedPercent":44},"secondary":{"usedPercent":100}}}});
        assert!(!parse_usage(&result).unwrap().available());
        assert!(parse_usage(
            &json!({"rateLimits":{"limitId":"codex","primary":{"usedPercent":44}}})
        )
        .unwrap()
        .available());
    }
    #[test]
    fn route_requires_current_model_and_window() {
        let mut cap = Capacity {
            checked: now(),
            windows: vec![(14, Some(300), None)],
            models: vec!["gpt-test".into()],
        };
        assert!(cap.check(Some("gpt-unavailable")).is_err());
        assert!(cap.check(Some("gpt-test")).is_ok());
        cap.windows.push((0, None, Some(now() - 1)));
        assert!(cap.check(None).is_err());
        cap.windows.clear();
        assert!(cap.check(None).is_err());
    }
    #[test]
    fn updates_are_advisory_and_scoped_to_stable_tags() {
        let ver = Version::parse("0.99.0").unwrap();
        let release = |tag: &str| {
            compare(
                Release {
                    name: "codex".into(),
                    ..Default::default()
                },
                &ver,
                &json!({"tag_name":tag}),
            )
        };
        assert_eq!(release("rust-v0.100.0").offered, "0.100.0");
        assert_eq!(release("rust-v0.99.0").status, "Current or newer");
        assert!(release("rust-v0.100.0-alpha.1").offered.is_empty());
        assert!(release("v1.0.0").offered.is_empty());
        let info = compare(
            Release {
                name: "agy".into(),
                ..Default::default()
            },
            &ver,
            &json!({"version":"1.6.5"}),
        );
        assert_eq!(info.offered, "1.6.5");
    }
    #[test]
    fn tags() {
        assert!(version("rust-v0.102.2") > version("codex-cli 0.98.3"));
        assert!(version("other-component-1.0.1").is_none())
    }
    #[test]
    #[ignore = "uses the installed CLI and its signed-in quota metadata"]
    fn real_usage() {
        let cap = usage().unwrap();
        assert!(!cap.windows.is_empty());
        assert!(!cap.models.is_empty());
    }
}
