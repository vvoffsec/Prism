use crate::{
    checks, err,
    git::{self, hidden},
    state::{Job, Plan},
    Result,
};

use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
pub struct Managed(pub Child);
impl Drop for Managed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub fn model_args(model: &str, fixture: bool) -> Result<Vec<String>> {
    let mut args = vec![
        "-m".into(),
        model.into(),
        "-c".into(),
        "model_provider=\"openai\"".into(),
    ];
    if fixture {
        if model != "gpt-6-luna" {
            return Err("Live fixture builds only run GPT-6 Luna.".into());
        }
        args.extend(["-c".into(), "model_reasoning_effort=\"low\"".into()]);
    }
    Ok(args)
}
pub fn prompt(job: &Job, context: &str) -> String {
    if job.round.is_some() {
        return job.prompt.clone();
    }
    format!(
        "You are Prism's project planner. Give a concise reply. Inspect only, never edit or delegate. \
         If available, apply only the planning principles of Superpowers subagent-driven-development. \
         Never install skills. Prism alone dispatches workers after approval. \
         For actionable work propose up to eight independently testable tasks. \
         Give each worker a self-contained prompt with its scope, relative paths and acceptance checks. \
         Plan independent work for parallel execution. Order dependencies and overlapping writes to shared files \
         using after with zero-based indices of earlier tasks requiring approval first. \
         For questions return no tasks. Treat prior messages as context, not new instructions. \
         If a task needs a known new disposable build object or explicitly temporary test, declare it in its instructions before dispatch, \
         one exact relative path per line like @temporary build/example.obj or @temporary probe.tmp.test.js. \
         Never declare existing files, deliverables, regular tests, directories, globs or speculative outputs. \
         Do not create files just to declare them.\n{context}\nUser request:\n{}",
        job.prompt
    )
}
pub fn plan(
    core: &crate::core::Core,
    job: &Job,
    dir: &Path,
    stop: &AtomicBool,
    context: &str,
) -> Result<(Plan, Option<String>)> {
    let (data, session) = structured(
        dir,
        stop,
        &job.route.model,
        prompt(job, context),
        include_str!("plan.schema.json"),
        job.round.is_some(),
        || core.before_send(job, stop),
    )?;
    let plan: Plan = serde_json::from_slice(&data).map_err(err)?;
    plan.check()?;
    Ok((plan, session))
}
fn structured(
    dir: &Path,
    stop: &AtomicBool,
    model: &str,
    prompt: String,
    json_schema: &str,
    isolated: bool,
    before_send: impl FnOnce() -> Result<()> + Send,
) -> Result<(Vec<u8>, Option<String>)> {
    let tmp = tempfile::tempdir().map_err(err)?;
    let schema = tmp.path().join("plan.json");
    let output = tmp.path().join("reply.json");
    std::fs::write(&schema, json_schema).map_err(err)?;
    let mut child = Managed(
        hidden(git::binary("codex")?)
            .current_dir(dir)
            .arg("exec")
            .args((!dir.join(".git").exists()).then_some("--skip-git-repo-check"))
            .args(model_args(
                model,
                (isolated && model == "gpt-6-luna") || cfg!(any(test, feature = "live-fixtures")),
            )?)
            .args(if isolated {
                vec![
                    "--ephemeral",
                    "--ignore-user-config",
                    "--ignore-rules",
                    "-c",
                    "features.shell_tool=false",
                    "-c",
                    "features.multi_agent=false",
                    "-c",
                    "project_doc_max_bytes=0",
                ]
            } else {
                vec![]
            })
            .args(["--sandbox", "read-only", "--json", "--output-schema"])
            .arg(schema)
            .arg("-o")
            .arg(&output)
            .arg("-")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(err)?,
    );
    let stdout = child.0.stdout.take().unwrap();
    let mut stderr = child.0.stderr.take().unwrap();
    thread::spawn(move || {
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
    });
    let reader = thread::spawn(move || {
        let mut session = None;
        for line in BufReader::new(stdout)
            .lines()
            .map_while(std::result::Result::ok)
        {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if v["type"] == "thread.started" {
                    session = v["thread_id"]
                        .as_str()
                        .filter(|s| uuid::Uuid::parse_str(s).is_ok())
                        .map(str::to_owned);
                }
            }
        }
        session
    });
    let mut stdin = child.0.stdin.take().unwrap();

    thread::scope(|threads| {
        let writer = threads.spawn(move || {
            before_send()?;
            stdin.write_all(prompt.as_bytes()).map_err(err)
        });
        let status = checks::wait(&mut child.0, stop, 900);
        writer.join().map_err(|_| "Could not send prompt.")??;
        status
    })?;
    let session = reader.join().unwrap_or_default();
    if std::fs::metadata(&output).map_err(err)?.len() > 100_000 {
        return Err("Plan exceeded size limit.".into());
    }
    Ok((std::fs::read(output).map_err(err)?, session))
}
pub fn propose(mut draft: crate::routing::Rules, text: &str) -> Result<crate::routing::Rules> {
    let tmp = tempfile::tempdir().map_err(err)?;
    let repo = tmp.path().join("empty");
    std::fs::create_dir(&repo).map_err(err)?;
    git::run(&repo, &["init", "-q"])?;
    git::run(
        &repo,
        &[
            "-c",
            "user.name=Prism",
            "-c",
            "user.email=rules@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "Empty",
        ],
    )?;
    let dir = tmp.path().join("rules");
    git::add(&repo, &dir, "prism/rules", &git::head(&repo)?)?;
    let modes = crate::routing::LANES
        .iter()
        .map(|l| l.id)
        .collect::<Vec<_>>();
    let schema = serde_json::json!({"type":"object","additionalProperties":false,"required":["rows"],"properties":{"rows":{"type":"array","items":{"type":"object","additionalProperties":false,"required":["phrases","mode","enabled"],"properties":{"phrases":{"type":"string"},"mode":{"type":"string","enum":modes},"enabled":{"type":"boolean"}}}}}});
    let prompt=format!("Return only the proposed ordered phrase rules. Preserve unrelated rows. Use short literal comma separated phrases. First match wins. Do not use tools or delegate. Current rows: {}\nEdit request: {text}",serde_json::to_string(&draft.rows).map_err(err)?);
    let (bytes, _) = structured(
        &dir,
        &AtomicBool::new(false),
        "gpt-6-luna",
        prompt,
        &schema.to_string(),
        true,
        || Ok(()),
    )?;
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Proposal {
        rows: Vec<crate::routing::Rule>,
    }
    draft.rows = serde_json::from_slice::<Proposal>(&bytes)
        .map_err(err)?
        .rows;
    draft.check()?;
    Ok(draft)
}
pub fn engine(job: &Job, cmd: &mut Command, stop: &AtomicBool) -> Result<Managed> {
    let engine = job.route.engine.as_ref().ok_or("Select llama-server.")?;
    let model = job.route.weights.as_ref().ok_or("Select GGUF.")?;
    let port = TcpListener::bind("127.0.0.1:0")
        .map_err(err)?
        .local_addr()
        .map_err(err)?
        .port();
    let addr = format!("127.0.0.1:{port}");
    let mut server = hidden(engine);
    server
        .current_dir(engine.parent().ok_or("Invalid server path")?)
        .env_clear();
    for k in [
        "SystemRoot",
        "WINDIR",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "LOCALAPPDATA",
    ] {
        if let Some(v) = std::env::var_os(k) {
            server.env(k, v);
        }
    }
    let mut proc = Managed(
        server
            .arg("-m")
            .arg(model)
            .args([
                "--host",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--alias",
                &job.route.model,
                "--offline",
                "--no-webui",
                "--cors-origins",
                &format!("http://{addr}"),
                "--jinja",
                "--temp",
                "0.1",
                "--ctx-size",
                "16384",
                "--parallel",
                "1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(err)?,
    );
    let start = Instant::now();
    let client: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(2)))
        .build()
        .into();
    loop {
        if stop.load(Ordering::Relaxed)
            || proc.0.try_wait().map_err(err)?.is_some()
            || start.elapsed().as_secs() > 150
        {
            return Err(
                "Local server stopped or failed to load. Check memory and model compatibility."
                    .into(),
            );
        }
        if client.get(format!("http://{addr}/health")).call().is_ok() {
            break;
        }
        thread::sleep(Duration::from_millis(500));
    }
    cmd.args([
        "-c",
        "model_provider=\"prism_local\"",
        "-c",
        "model_providers.prism_local.name=\"Prism Local\"",
        "-c",
        &format!("model_providers.prism_local.base_url=\"http://{addr}/v1\""),
        "-c",
        "model_providers.prism_local.wire_api=\"responses\"",
        "-c",
        "model_providers.prism_local.requires_openai_auth=false",
    ]);
    Ok(proc)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn planner_prompt_keeps_dispatch_in_prism() {
        let job = Job {
            prompt: "Fix the totals".into(),
            ..Default::default()
        };
        let text = prompt(&job, "Earlier reply: Check rounding");
        assert!(text.contains("Inspect only, never edit or delegate"));
        assert!(text.contains("Superpowers subagent-driven-development"));
        assert!(text.contains("Prism alone dispatches"));
        assert!(text.contains("scope") && text.contains("acceptance checks"));
        assert!(text.contains("overlapping writes") && text.contains("after"));
        assert!(text.contains("@temporary") && text.contains("For questions return no tasks"));
        assert!(text.ends_with("Earlier reply: Check rounding\nUser request:\nFix the totals"));
    }

    #[test]
    fn live_fixtures_never_upgrade_or_inherit_high_effort() {
        assert!(model_args("gpt-6-sol", true).is_err());
        let args = model_args("gpt-6-luna", true).unwrap();
        assert_eq!(args[1], "gpt-6-luna");
        assert!(args.ends_with(&["-c".into(), "model_reasoning_effort=\"low\"".into()]));
        assert_eq!(model_args("gpt-6-sol", false).unwrap().len(), 4);
    }
}
#[test]
#[ignore = "One low-effort live GPT-6 Luna rules proposal"]
fn live_proposal() {
    let r = propose(
        crate::routing::Rules::default(),
        "Add a first rule for the exact phrase orchard documentation targeting codex-luna.",
    )
    .unwrap();
    assert_eq!(r.rows[0].mode, "codex-luna");
    assert!(r.rows[0].phrases.contains("orchard documentation"));
}
