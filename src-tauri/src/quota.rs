use crate::{checks, err, git, state::*, Result};
use serde_json::Value;
use std::{io::Read, process::Stdio};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};

// Opt-in low-cost routes only in test binaries. A production build, even
// with all features enabled, keeps the user's original model choices.
#[cfg(all(test, feature = "economy-tests"))]
pub const CLAUDE: &str = "claude-haiku-5-5";
#[cfg(all(test, feature = "economy-tests"))]
pub const GEMINI: &str = "gemini-helium-low";
#[cfg(not(all(test, feature = "economy-tests")))]
pub const CLAUDE: &str = "claude-opus-5-6";
#[cfg(not(all(test, feature = "economy-tests")))]
pub const GEMINI: &str = "gemini-4-neon-medium";
pub const CAPPED: &str = "Provider reported a stopped turn at the usage limit.";

fn read(cli: &str, args: &[&str]) -> Result<String> {
    let tmp = tempfile::tempdir().map_err(err)?;
    let child = git::hidden(git::binary(cli)?)
        .current_dir(tmp.path())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(err)?;
    checks::bounded(child, 35, |input, out| {
        drop(input);
        let mut raw = String::new();
        out.take(2_000_000).read_to_string(&mut raw).map_err(err)?;
        Ok(raw)
    })
}
fn timestamp(s: &Value) -> Option<u64> {
    OffsetDateTime::parse(s.as_str()?, &Rfc3339)
        .ok()?
        .unix_timestamp()
        .try_into()
        .ok()
}
fn parse_agy(data: &Value, models: &str) -> Result<Capacity> {
    if data["status"] != "SUCCESS" || data["command"]["name"] != "usage" || data["num_turns"] != 0 {
        return Err("Run agy usage to check sign-in.".into());
    }
    let buckets = data
        .pointer("/command/data/groups")
        .and_then(Value::as_array)
        .and_then(|groups| groups.iter().find(|g| g["name"] == "Gemini Models"))
        .and_then(|g| g["buckets"].as_array())
        .ok_or("No Gemini allowance.")?;
    let mut windows = vec![];
    for bucket in buckets {
        let left = bucket["remaining_fraction"]
            .as_f64()
            .filter(|v| (0.0..=1.0).contains(v))
            .ok_or("Unreadable Gemini usage.")?;
        let duration = match bucket["window"].as_str() {
            Some("weekly") => Some(10080),
            Some("5h") => Some(300),
            _ => None,
        };
        windows.push((
            if left == 0. {
                100
            } else {
                (((1. - left) * 100.).round() as u64).min(99)
            },
            duration,
            timestamp(&bucket["reset_time"]),
        ));
    }
    if windows.is_empty() {
        return Err("No Gemini windows.".into());
    }
    Ok(Capacity {
        checked: now(),
        windows,
        models: models
            .split_whitespace()
            .filter(|&s| s == GEMINI)
            .map(String::from)
            .collect(),
    })
}
fn parse_claude(data: &str) -> Result<Capacity> {
    let mut windows = vec![];
    let mut ok = false;
    let mut model = false;
    for line in data.lines() {
        let v: Value = serde_json::from_str(line).map_err(|_| "Unreadable Claude usage.")?;
        if v["type"] == "system" && v["subtype"] == "init" {
            model = v["model"] == CLAUDE
        }
        if v["type"] == "result" {
            ok = v["is_error"] == false && v["num_turns"] == 0
        }
        if let Some(limits) = v
            .pointer("/usage_report/rate_limits/limits")
            .and_then(Value::as_array)
        {
            for limit in limits {
                let scope = limit
                    .pointer("/scope/model/display_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_lowercase();
                if !scope.is_empty()
                    && !scope.contains(if CLAUDE.contains("haiku") {
                        "haiku"
                    } else {
                        "opus"
                    })
                {
                    continue;
                }
                let kind = limit["kind"].as_str().unwrap_or("");
                let duration = if kind.contains("weekly") {
                    Some(10080)
                } else if kind.contains("session") || kind.contains("five_hour") {
                    Some(300)
                } else {
                    None
                };
                let used = limit["percent"]
                    .as_f64()
                    .filter(|x| *x >= 0.)
                    .ok_or("Unreadable Claude usage.")?;
                windows.push((
                    used.floor() as u64,
                    duration,
                    timestamp(&limit["resets_at"]),
                ));
            }
        }
    }
    if !ok || windows.is_empty() {
        return Err("No Claude allowance. Check /usage in Claude Code.".into());
    }
    Ok(Capacity {
        windows,
        models: if model { vec![CLAUDE.into()] } else { vec![] },
        checked: now(),
    })
}
pub fn usage(cli: &str) -> Result<Capacity> {
    match cli {
        "codex" => checks::usage(),
        "claude" => parse_claude(&read(
            cli,
            &[
                "-p",
                "/usage",
                "--model",
                CLAUDE,
                "--restricted",
                "--strict-mcp-config",
                "--no-session-persistence",
                "--prompt-suggestions",
                "false",
                "--output-format",
                "stream-json",
                "--verbose",
            ],
        )?),
        "agy" => parse_agy(
            &serde_json::from_str(&read(cli, &["usage", "--json"])?)
                .map_err(|_| "Check agy login.")?,
            &read(cli, &["models"])?,
        ),
        _ => Err("Unknown CLI".into()),
    }
}

impl Db {
    pub fn allowance(&self, cli: &str) -> Option<&Capacity> {
        if cli == "codex" {
            self.capacity.as_ref()
        } else {
            self.allowances.get(cli)
        }
    }
    pub fn schedule(
        &mut self,
        id: &str,
        cap: &Capacity,
        interrupted: bool,
        at: u64,
    ) -> Result<bool> {
        let j = self.job(id)?;
        if j.archived
            || j.removed
            || j.route.local
            || !self.auto_resume
            || !cap.models.contains(&j.route.model)
            || (interrupted
                && (j.planner || j.review.is_some() || j.state != "Running" || j.session.is_none()))
            || (!interrupted && j.state != "Checking")
        {
            return Ok(false);
        }
        let resets = cap
            .windows
            .iter()
            .filter(|w| w.0 >= 100)
            .map(|w| w.2)
            .collect::<Option<Vec<_>>>();
        let Some(reset) = resets.and_then(|v| v.into_iter().max()).filter(|t| *t > at) else {
            return Ok(false);
        };
        let j = self.update(id, "Waiting", "Recheck usage at reset")?;
        if interrupted {
            j.followup=Some("Continue the interrupted task in this same checkout. Inspect progress first and skip completed work. Stop and ask me if any operation is uncertain.".into())
        }
        j.reset = Some(reset);
        Ok(true)
    }
    pub fn due(&self, at: u64) -> bool {
        self.auto_resume
            && self.jobs.iter().any(|j| {
                j.state == "Waiting"
                    && !j.archived
                    && !j.removed
                    && j.reset.is_some_and(|r| r <= at)
            })
    }
    pub fn wake(&mut self, at: u64) {
        if !self.auto_resume {
            return;
        }
        for j in &mut self.jobs {
            if j.state == "Waiting" && !j.archived && !j.removed && j.reset.is_some_and(|r| r <= at)
            {
                j.reset = None;
                j.event = self.revision;
                j.state = "Queued".into();
                j.detail = "Reset due · verify allowance".into();
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Runs installed provider metadata commands only"]
    fn installed_allowances() {
        for cli in ["claude", "agy", "codex"] {
            let c = usage(cli).unwrap();
            println!(
                "{cli} windows {} models {} resets {}",
                c.windows.len(),
                c.models.len(),
                c.windows.iter().filter(|w| w.2.is_some()).count()
            );
            assert!(!c.windows.is_empty() && !c.models.is_empty());
        }
    }

    fn fixture(model: &str, interrupted: bool) -> (Db, Capacity) {
        let mut db = Db {
            auto_resume: true,
            version: 1,
            ..Default::default()
        };
        db.projects.push(Project {
            id: "repo".into(),
            limit: 2,
            ..Default::default()
        });
        db.jobs.push(Job {
            id: "one".into(),
            project: "repo".into(),
            state: if interrupted { "Running" } else { "Checking" }.into(),
            session: interrupted.then(id),
            prompt: "Original task".into(),
            route: Route {
                model: model.into(),
                ..Default::default()
            },
            ..Default::default()
        });
        let cap = Capacity {
            checked: 10,
            models: vec![model.into()],
            windows: vec![(100, Some(300), Some(20)), (100, Some(10080), Some(40))],
        };
        (db, cap)
    }
    #[test]
    fn each_cli_waits_for_all_windows_and_only_requeues_once() {
        for model in ["gpt-6-luna", GEMINI, CLAUDE] {
            for interrupted in [true, false] {
                let (mut db, mut cap) = fixture(model, interrupted);
                let job = db.jobs[0].clone();
                assert!(db.schedule("one", &cap, interrupted, 10).unwrap());
                assert!(!db.schedule("one", &cap, interrupted, 10).unwrap());
                assert_eq!(db.jobs[0].reset, Some(40));
                let tmp = tempfile::tempdir().unwrap();
                db.save(tmp.path()).unwrap();
                let mut db = Db::open(tmp.path()).unwrap();
                for at in [20, 8, 39] {
                    assert!(!db.due(at));
                    db.wake(at);
                    assert_eq!(db.next(), None)
                }
                assert!(db.due(45));
                db.wake(45);
                db.wake(45);
                assert_eq!(db.next().as_deref(), Some("one"));
                db.update("one", "Checking", "").unwrap();
                cap.windows = vec![(100, Some(300), Some(60))];
                assert!(cap.check(Some(model)).is_err());
                assert!(db.schedule("one", &cap, false, 45).unwrap());
                db.wake(60);
                assert_eq!(db.next().as_deref(), Some("one"));
                cap.windows = vec![(2, Some(300), Some(now() + 300))];
                cap.check(Some(model)).unwrap();
                let j = db.update("one", "Running", "").unwrap();
                assert_eq!(j.session, job.session);
                assert_eq!(j.route, job.route);
                assert_eq!(j.branch(), job.branch());
                assert_eq!(j.followup.is_some(), interrupted);
                if interrupted {
                    assert_ne!(j.followup.as_ref().unwrap(), &j.prompt)
                }
                db.save(tmp.path()).unwrap();
                let mut recovered = Db::open(tmp.path()).unwrap();
                recovered.wake(100);
                assert_eq!(recovered.jobs[0].state, "Interrupted");
                assert!(recovered.next().is_none());
            }
        }
    }
    #[test]
    fn reset_does_not_bypass_holds_dependencies_or_uncertain_session() {
        let (mut db, mut cap) = fixture(GEMINI, true);
        db.auto_resume = false;
        assert!(!db.schedule("one", &cap, true, 10).unwrap());
        db.auto_resume = true;
        db.jobs[0].state = "Approval".into();
        assert!(!db.schedule("one", &cap, true, 10).unwrap());
        db.jobs[0].state = "Running".into();
        db.jobs[0].session = None;
        assert!(!db.schedule("one", &cap, true, 10).unwrap());
        db.jobs[0].state = "Checking".into();
        cap.windows[0].2 = None;
        assert!(!db.schedule("one", &cap, false, 10).unwrap());
        cap.windows[0].2 = Some(30);
        assert!(db.schedule("one", &cap, false, 10).unwrap());
        db.queue_hold("one", true).unwrap();
        db.wake(50);
        assert_eq!(db.jobs[0].state, "Held");
        assert_eq!(db.next(), None);
        db.queue_hold("one", false).unwrap();
        db.jobs[0].after.push("unreviewed".into());
        assert_eq!(db.next(), None);
    }
    #[test]
    fn scoped_claude_exhaustion_is_bound_to_the_requested_family() {
        let (current, other) = if CLAUDE.contains("haiku") {
            ("Haiku", "Opus")
        } else {
            ("Opus", "Haiku")
        };
        let report = |model: &str, scope: &str| {
            let lines = [
                serde_json::json!({"type":"system","subtype":"init","model":model}),
                serde_json::json!({"usage_report":{"rate_limits":{"limits":[
                    {"kind":"weekly_all","percent":9},
                    {"scope":{"model":{"display_name":scope}},"percent":100}
                ]}}}),
                serde_json::json!({"type":"result","is_error":false,"num_turns":0}),
            ];
            parse_claude(&lines.map(|v| v.to_string()).join("\n")).unwrap()
        };
        assert!(report(CLAUDE, current).check(Some(CLAUDE)).is_err());
        assert!(report(CLAUDE, other).check(Some(CLAUDE)).is_ok());
        assert!(report("unexpected", other).check(Some(CLAUDE)).is_err());
    }
    #[test]
    fn unrelated_scopes_and_sign_in_failures_cannot_open_gates() {
        let report = format!(
            "{}\n{}\n{}",
            serde_json::json!({"type":"system","subtype":"init","model":CLAUDE}),
            serde_json::json!({"type":"assistant","usage_report":{"rate_limits":{"limits":[{"kind":"weekly_all","percent":29,"resets_at":"2036-02-01T10:00:00-08:00"},{"scope":{"model":{"display_name":"Fable"}},"percent":100}]}}}),
            serde_json::json!({"type":"result","is_error":false,"num_turns":0})
        );
        let cap = parse_claude(&report).unwrap();
        assert_eq!(cap.windows.len(), 1);
        assert_eq!(
            cap.windows[0].2,
            timestamp(&Value::from("2036-02-01T18:00:00Z"))
        );
        assert!(parse_claude(&report.replace("false", "true")).is_err());
        let data = serde_json::json!({"status":"SUCCESS","num_turns":0,"command":{"name":"usage","data":{"groups":[{"name":"Claude","buckets":[]},{"name":"Gemini Models","buckets":[{"remaining_fraction":0.0,"window":"5h","reset_time":"2036-02-01T18:00:00Z"},{"remaining_fraction":0.82,"window":"weekly"}]}]}}});
        let cap = parse_agy(&data, GEMINI).unwrap();
        assert!(!cap.available());
        assert_eq!(cap.windows[1].0, 18);
        assert!(parse_agy(&data, "claude").unwrap().models.is_empty());
        assert!(parse_agy(&Value::Null, GEMINI).is_err())
    }
}
