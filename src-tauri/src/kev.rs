use crate::{
    checks,
    core::Core,
    err, git,
    routing::{Rules, LANES},
    state::*,
    Result,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
};
include!("../../kev/artifacts.rs");
static WORKER: Mutex<()> = Mutex::new(());
#[derive(Clone)]
pub struct Suggestion {
    pub mode: String,
    pub confidence: f32,
    pub risk: String,
    pub audit: bool,
}
fn worker() -> Result<PathBuf> {
    let p = std::env::current_exe()
        .map_err(err)?
        .with_file_name(if cfg!(test) { "../kev" } else { "kev" })
        .join("prism-kev.exe");
    if p.is_file() {
        Ok(p)
    } else {
        Err("Build the optional runtime with npm run kev first.".into())
    }
}
pub fn key(
    project: &str,
    parent: Option<&str>,
    item: &Item,
    rules: &Rules,
    revision: u64,
    restricted: bool,
) -> String {
    serde_json::to_string(&(project, parent, item, rules, revision, restricted)).unwrap()
}
fn infer(root: &Path, requests: Value) -> Result<Vec<Vec<Vec<f32>>>> {
    let mut cmd = git::hidden(worker()?);
    cmd.env_clear();
    for k in ["SystemRoot", "WINDIR", "TEMP", "TMP"] {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    let child = cmd
        .current_dir(worker()?.parent().unwrap())
        .arg(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(err)?;
    checks::bounded(child, 180, move |mut input, out| {
        writeln!(input, "{requests}").map_err(err)?;
        drop(input);
        serde_json::from_reader(out.take(65536)).map_err(|_|"Kev could not verify or load the model. Check memory and the five pinned files. Rules are still available.".into())
    })
}
pub fn install(core: &Core, download: bool) -> Result<()> {
    let _guard = WORKER.try_lock().map_err(|_| "Kev is already busy.")?;
    worker()?;
    let dir = if download {
        let tmp = tempfile::tempdir_in(&core.dir).map_err(err)?;
        for &(file, size, hash) in FILES {
            let prefix = if file == "tokenizer.json" {
                ""
            } else {
                "onnx/"
            };
            let url=format!("https://huggingface.co/onnx-community/kev-4b-ONNX/resolve/195bdf73096df2bca7150223c9279af7893163c4/{prefix}{file}");
            let curl = PathBuf::from(
                std::env::var_os("SystemRoot").ok_or("Windows directory unavailable")?,
            )
            .join("System32/curl.exe");
            let output = tmp.path().join(file);
            let status = git::hidden(curl)
                .current_dir(tmp.path())
                .args([
                    "-q",
                    "-fsSL",
                    "--proto",
                    "=https",
                    "--max-time",
                    "1800",
                    "--max-filesize",
                    &size.to_string(),
                    "-o",
                ])
                .arg(&output)
                .arg(url)
                .status()
                .map_err(err)?;
            if !status.success() {
                return Err(format!(
                    "Download failed for {file}. Check your network and free disk space."
                ));
            }
            let mut digest = Sha256::new();
            if std::io::copy(&mut std::fs::File::open(&output).map_err(err)?, &mut digest)
                .map_err(err)?
                != size
                || format!("{:x}", digest.finalize()) != hash
            {
                return Err("Kev checksum mismatch.".into());
            }
        }
        let path = core.dir.join(format!("kev-{}", id()));
        std::fs::rename(tmp.path(), &path).map_err(err)?;
        path
    } else {
        rfd::FileDialog::new()
            .set_title("Kev Q4 folder with tokenizer and ONNX files")
            .pick_folder()
            .ok_or("Selection cancelled.")?
    };
    let a=infer(&dir,json!([["I was charged twice for the same order and nobody answers my emails. I want my money back now.",[["Which team should handle this ticket?",["billing: Charges, refunds, invoices","technical support: Bugs, outages, login problems","sales","account management"]],["Is the customer asking for a refund?",["no","yes"]],["How positive is the sentiment of this message?",["very negative","negative","neutral","positive","very positive"]]]]]))?;
    let scores = a.first().ok_or("Kev returned no decisions.")?;
    if scores.len() != 3
        || best(&scores[0], 4)?.0 != 0
        || best(&scores[1], 2)?.0 != 1
        || best(&scores[2], 5)?.0 > 1
    {
        return Err("Kev did not pass the reference test.".into());
    }
    core.change(|db| {
        db.kev = Some(dir);
        db.suggestions.clear();
        Ok(())
    })
}
fn best(s: &[f32], n: usize) -> Result<(usize, f32)> {
    if s.len() != n
        || s.iter().any(|v| !(0.0..=1.).contains(v))
        || (s.iter().sum::<f32>() - 1.).abs() > 0.001
    {
        return Err("Invalid Kev scores.".into());
    }
    s.iter()
        .copied()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .ok_or("No eligible destination.".into())
}
fn decode(scores: &[Vec<f32>], modes: &[&str]) -> Result<Suggestion> {
    if scores.len() != 3 {
        return Err("Incomplete Kev response.".into());
    }
    let (i, confidence) = best(&scores[0], modes.len())?;
    let audit = best(&scores[1], 2)?.0 == 1;
    let risk = ["low", "medium", "high"][best(&scores[2], 3)?.0].to_owned();
    Ok(Suggestion {
        mode: modes[i].into(),
        confidence,
        audit,
        risk,
    })
}
fn question(i: &Item, options: &[&str]) -> Value {
    json!([
        format!("{}\n{}", i.title, i.prompt),
        [
            ["Which specialty best fits this development task?", options],
            ["Does this change require a security review?", ["no", "yes"]],
            [
                "What is the operational risk of the change?",
                ["low", "medium", "high"]
            ]
        ]
    ])
}

fn description(mode: &str) -> &'static str {
    match mode {
        "codex-astra" => "reasoning: proofs, algorithms, verification and mathematical logic",
        "codex-luna" => "general: small changes, tests, formatting and documentation",
        "antigravity" => "browser: web UI, browser tests, broad research",
        "claude-opus" => "engineering: architecture, complex coding and multi-file refactors",
        "local/gguf" => "local: private, offline or explicitly local development",
        _ => "engineering: software design, implementation and refactoring",
    }
}

// Evaluate each lane against the full batch to preserve shared AI restrictions,
// but keep only destinations that are eligible for this particular item.
fn candidates(
    db: &Db,
    project: &str,
    parent: Option<&str>,
    items: &[Item],
    rules: &Rules,
) -> Result<Vec<Vec<&'static str>>> {
    let base = db.preview(
        project,
        parent,
        items,
        &vec![None; items.len()],
        Some(rules),
    )?;
    let mut by_item = vec![vec![]; items.len()];
    if base
        .iter()
        .all(|d| matches!(d.source.as_str(), "rule" | "manual"))
    {
        return Ok(by_item);
    }
    for l in &LANES {
        if l.id == "coordinator"
            || l.unavailable.is_some()
            || (l.id == "local/gguf"
                && (rules.local_workers != crate::routing::LocalWorkers::Rules
                    || !db.qualified(&db.selected())))
        {
            continue;
        }
        let choices = vec![Some(l.id.to_owned()); items.len()];
        for (n, decision) in db
            .preview(project, parent, items, &choices, Some(rules))?
            .iter()
            .enumerate()
        {
            if decision.blocked.is_none() && !matches!(base[n].source.as_str(), "rule" | "manual") {
                by_item[n].push(l.id);
            }
        }
    }
    Ok(by_item)
}
pub fn ask(
    core: &Core,
    project: String,
    parent: Option<String>,
    items: Vec<Item>,
    draft: Option<Rules>,
) -> Result<()> {
    let _guard = WORKER.try_lock().map_err(|_| "Kev is already busy.")?;
    let db = core.db.lock().map_err(err)?.clone();
    let root = db.kev.as_ref().ok_or("Install Kev first.")?;
    let policy = &db.project(&project)?.routing;
    let rules = draft.as_ref().unwrap_or(&policy.current);
    let restricted = db.project(&project)?.name.eq_ignore_ascii_case("Prism")
        || parent
            .as_ref()
            .is_some_and(|p| db.job(p).is_ok_and(|j| is_ai(&j.prompt)))
        || items.iter().any(|i| is_ai(&i.title) || is_ai(&i.prompt));
    let candidates = candidates(&db, &project, parent.as_deref(), &items, rules)?;
    let eligible: Vec<_> = items
        .iter()
        .zip(&candidates)
        .filter(|(_, modes)| !modes.is_empty())
        .collect();
    if eligible.is_empty() {
        if db
            .preview(
                &project,
                parent.as_deref(),
                &items,
                &vec![None; items.len()],
                Some(rules),
            )?
            .iter()
            .all(|d| matches!(d.source.as_str(), "rule" | "manual"))
        {
            return Ok(());
        }
        return Err("No eligible worker. Check Usage or enable a local profile.".into());
    }
    let requests = eligible
        .iter()
        .map(|(item, modes)| {
            question(
                item,
                &modes.iter().map(|m| description(m)).collect::<Vec<_>>(),
            )
        })
        .collect();
    let answers = infer(root, Value::Array(requests))?;
    if answers.len() != eligible.len() {
        return Err("Incomplete batch.".into());
    }
    core.change(|d| {
        if d.project(&project)?.routing.revision != policy.revision
            || d.kev != db.kev
            || d.engine != db.engine
            || d.weights != db.weights
            || d.claude_enabled != db.claude_enabled
            || d.selected() != db.selected()
        {
            return Err("Settings changed during classification. Ask Kev again.".into());
        }
        if d.suggestions.len() > 56 {
            d.suggestions.clear();
        }
        for ((item, modes), scores) in eligible.into_iter().zip(answers) {
            d.suggestions.insert(
                key(
                    &project,
                    parent.as_deref(),
                    item,
                    rules,
                    policy.revision,
                    restricted,
                ),
                decode(&scores, modes)?,
            );
        }
        d.kev_generation += 1;
        Ok(())
    })
}
#[test]
fn malformed_confidence_is_never_actionable() {
    assert!(best(&[f32::NAN], 1).is_err());
    assert!(best(&[0.9], 2).is_err());
    assert!(best(&[0.9, 0.9], 2).is_err());
    assert!(decode(&[vec![1.]], &["local/gguf"]).is_err());
}
#[test]
#[ignore = "Uses PRISM_KEV_DIR and the staged CPU sidecar"]
fn labeled_batch() {
    let path = std::env::var_os("PRISM_KEV_DIR").unwrap();
    let items = [
        "Fix a typo in the README documentation",
        "Prove that the greedy algorithm always returns an optimal answer",
        "Use a web browser to click through the signup form and take screenshots",
        "Redesign the architecture and refactor the code across multiple files",
        "Run this privately with my offline local model only",
    ]
    .map(|prompt| Item {
        prompt: prompt.into(),
        ..Default::default()
    });
    let options = [
        "general: small changes, tests, formatting and documentation",
        "reasoning: proofs, algorithms, verification and mathematical logic",
        "browser: web UI, browser tests, broad research",
        "engineering: architecture, complex coding and multi-file refactors",
        "local: private, offline or explicitly local development",
    ];
    let actual = infer(
        Path::new(&path),
        Value::Array(items.iter().map(|i| question(i, &options)).collect()),
    )
    .unwrap();
    assert_eq!(actual.len(), items.len());
    let mut correct = 0;
    for (i, scores) in actual.iter().enumerate() {
        let prediction = decode(scores, &options).unwrap();
        println!("{} -> {} {:.3}", i, prediction.mode, prediction.confidence);
        correct += usize::from(prediction.mode == options[i]);
    }
    assert!(correct >= 4);
}

#[test]
fn eligibility_varies_by_task_without_losing_batch_restrictions() {
    let mut db = Db {
        claude_enabled: true,
        ..Default::default()
    };
    db.projects.push(Project {
        id: "fruit".into(),
        ..Default::default()
    });
    let cap = |model: &str| Capacity {
        models: vec![model.into()],
        windows: vec![(4, Some(300), Some(now() + 600))],
        checked: now(),
    };
    db.capacity = Some(cap("gpt-6-luna"));
    db.allowances
        .insert("claude".into(), cap(crate::quota::CLAUDE));
    let mut gemini = cap(crate::quota::GEMINI);
    gemini.windows[0].0 = 100;
    db.allowances.insert("agy".into(), gemini);
    db.engine = Some("llama-server.exe".into());
    db.weights = Some("test.gguf".into());
    let mut route = db.selected();
    route.fingerprint = Some("verified".into());
    db.profiles.push(crate::profiles::Profile {
        name: "test".into(),
        route,
    });
    db.selected_profile = Some("test".into());
    let mut tasks = [
        "Fix a spelling error",
        "Local only, edit this text",
        "Browser automation",
    ]
    .map(|prompt| Item {
        prompt: prompt.into(),
        ..Default::default()
    });
    let mut rules = Rules::default();
    let choices = candidates(&db, "fruit", None, &tasks, &rules).unwrap();
    assert_eq!(choices[0], ["codex-luna", "claude-opus"]);
    assert!(choices[1].is_empty() && choices[2].is_empty());
    rules.local_workers = crate::routing::LocalWorkers::Rules;
    let choices = candidates(&db, "fruit", None, &tasks, &rules).unwrap();
    assert!(choices[1].is_empty() && !choices[0].contains(&"local/gguf"));
    db.record_test("verified".into(), None);
    let choices = candidates(&db, "fruit", None, &tasks, &rules).unwrap();
    assert_eq!(choices[0], ["codex-luna", "claude-opus", "local/gguf"]);
    assert_eq!(choices[1], ["local/gguf"]);
    assert!(choices[2].is_empty());
    tasks[1].prompt = "Local only AI task".into();
    let choices = candidates(&db, "fruit", None, &tasks, &rules).unwrap();
    assert_eq!(choices[0], ["codex-luna"]);
    assert!(choices[1].is_empty());
}
