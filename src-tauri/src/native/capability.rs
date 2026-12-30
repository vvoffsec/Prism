use super::*;
use crate::{chat, profiles};
use std::path::Path;

pub(super) const KEY: &str = "local-capability";

pub(super) fn start(host: &Host, route: Route) -> Result<()> {
    let fingerprint = route.fingerprint.clone().ok_or("Save the profile first.")?;
    let (control, pipes) = chat::controls();
    let _queue = host.queue.lock().map_err(err)?;
    let mut active = host.active.lock().map_err(err)?;
    if active.contains_key(KEY) {
        return Err("A capability test is running.".into());
    }
    host.change(|db| {
        if db.installing.as_deref() == Some("codex") {
            return Err("Codex is updating. Retry after installation.".into());
        }
        if db.jobs.iter().any(|j| j.route.local && j.live()) {
            return Err("Finish the current local turn before testing a profile.".into());
        }
        if db.selected() != route {
            return Err("The selected profile changed.".into());
        }
        // Revoke any previous pass before launch. Never restore it after a crash.
        db.record_test(
            fingerprint.clone(),
            Some("Test interrupted. Run it again.".into()),
        );
        db.testing = Some(fingerprint.clone());
        Ok(())
    })?;
    active.insert(KEY.into(), control.clone());
    drop(active);
    let host = host.clone();
    thread::spawn(move || {
        let outcome = probe(&host.dir, route, &control, pipes);
        let mut active = host.active.lock().unwrap();
        let result = host.change(|db| {
            let failure = if control.stop.load(Ordering::Relaxed) && outcome.is_ok() {
                Some("Test stopped.".into())
            } else {
                outcome.err()
            };
            db.record_test(fingerprint, failure);
            db.testing = None;
            Ok(())
        });
        active.remove(KEY);
        drop(active);
        if let Err(e) = result {
            if let Ok(mut db) = host.db.lock() {
                db.testing = None
            }
            let _ = host.app.emit("fault", e);
        }
        if let Err(e) = host.pump() {
            let _ = host.app.emit("fault", e);
        }
    });
    Ok(())
}

fn probe(home: &Path, route: Route, c: &chat::Control, pipes: chat::Pipes) -> Result<()> {
    route.validate(false, false)?;
    if !route.local
        || route.cli() != "codex"
        || route.model != "prism-gguf"
        || route.fingerprint.as_deref() != Some(&profiles::inspect(&route)?)
    {
        return Err("Profile changed. Verify and save it again.".into());
    }
    if c.stop.load(Ordering::Relaxed) {
        return Err("Test stopped.".into());
    }
    let tmp = tempfile::tempdir_in(home).map_err(err)?;
    let dir = dunce::canonicalize(tmp.path()).map_err(err)?;
    let repo = dir.join("source");
    fs::create_dir(&repo).map_err(err)?;
    git::run(&repo, &["init", "-q"])?;
    git::run(
        &repo,
        &[
            "-c",
            "user.name=Prism",
            "-c",
            "user.email=prism@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Capability test",
            "--allow-empty",
        ],
    )?;
    let token = format!("plum{}", &id()[..6]);
    let job = Job {
        id: id(), base: git::head(&repo)?, route,
        prompt: format!("Run this PowerShell command exactly once using the shell tool in the current worktree. No other actions or delegation.\n\nSet-Content -LiteralPath fruit.txt -Value {token} -NoNewline\n\nWait for a successful shell result. Then reply with only the exact value you wrote to the file. /no_think"),
        ..Default::default()
    };
    let wt = dir.join("test");
    git::add(&repo, &wt, &job.branch(), &job.base)?;
    // The worker records session and chat events only inside this disposable profile.
    let isolated = Core {
        dir,
        db: Mutex::new(Db {
            jobs: vec![job.clone()],
            ..Default::default()
        }),
        app: Default::default(),
        active: Default::default(),
        git: Default::default(),
        queue: Default::default(),
        checking: Default::default(),
    };
    let outcome = thread::scope(|s| -> Result<()> {
        let started = Instant::now();
        let worker = s.spawn(|| chat::worker(&isolated, &job, &wt, pipes, None));
        let mut stop = None;
        while !worker.is_finished() {
            if c.stop.load(Ordering::Relaxed) {
                stop = Some("Test stopped.")
            } else if started.elapsed() > Duration::from_secs(900) {
                stop = Some("Test exceeded 15 minutes.")
            } else if c.chat.lock().map_or(true, |log| !log.requests.is_empty()) {
                stop = Some("The model needed manual approval.")
            }
            if stop.is_some() {
                c.stop.store(true, Ordering::Relaxed);
                break;
            }
            thread::sleep(Duration::from_millis(150));
        }
        let result = worker
            .join()
            .map_err(|_| "The test stopped unexpectedly.")?;
        if let Some(reason) = stop {
            return Err(reason.into());
        }
        result
    });
    if c.chat.lock().map_err(err)?.entries.iter().any(|e| {
        e.kind == "command"
            && e.status == "failed"
            && e.detail
                .contains("app runtime provisioning service is unavailable")
    }) {
        return Err("Codex could not start its Windows sandbox. Launch Prism independently from Explorer and retest. If it persists, repair the Codex runtime.".into());
    }
    outcome?;
    git::verify(&repo, &wt, &job.branch())?;
    if git::head(&wt)? != job.base {
        return Err("Unexpected commit.".into());
    }
    #[cfg(test)]
    eprintln!(
        "Expected {token:?}, status {:?}, file length {:?}",
        git::run(&wt, &["status", "--porcelain=v1", "--ignored"]),
        fs::symlink_metadata(wt.join("fruit.txt")).map(|m| m.len())
    );
    verify(&wt, &token, &*c.chat.lock().map_err(err)?)?;
    if job.route.fingerprint.as_deref() != Some(&profiles::inspect(&job.route)?) {
        return Err("Engine or model changed during the test.".into());
    }
    Ok(())
}

fn verify(wt: &Path, token: &str, log: &chat::Chat) -> Result<()> {
    let status = git::run(
        wt,
        &[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignored",
        ],
    )?;
    if !log.entries.iter().any(|e| e.kind == "command") {
        return Err("The model never ran a shell command. A text reply alone cannot pass.".into());
    }
    let file = wt.join("fruit.txt");
    if !file.exists() {
        return Err("The model did not create fruit.txt.".into());
    }
    if status != "?? fruit.txt" {
        return Err("The model staged the file or made extra changes.".into());
    }
    if !fs::symlink_metadata(&file).is_ok_and(|m| m.is_file() && m.len() == token.len() as u64)
        || fs::read(&file).map_err(err)? != token.as_bytes()
    {
        return Err("The contents of fruit.txt did not match the test text.".into());
    }
    let mut tools = log
        .entries
        .iter()
        .filter(|e| matches!(e.kind.as_str(), "command" | "edit" | "tool"));
    let command = format!("Set-Content -LiteralPath fruit.txt -Value {token} -NoNewline");
    if log.cut
        || !tools.next().is_some_and(|e| {
            e.kind == "command" && e.status == "completed" && e.text.contains(&command)
        })
        || tools.next().is_some()
    {
        return Err("Expected a single successful shell command.".into());
    }
    if !log
        .entries
        .iter()
        .rev()
        .find(|e| e.kind == "assistant")
        .is_some_and(|e| e.status == "completed" && e.text.trim() == token)
    {
        return Err("The final reply did not match the test text.".into());
    }
    Ok(())
}

#[test]
#[ignore = "Local GGUF diagnostic. Only synthetic challenge data is printed."]
fn diagnostic() {
    let mut route = Route {
        local: true,
        model: "prism-gguf".into(),
        engine: Some(dunce::canonicalize(std::env::var_os("PRISM_LLAMA").unwrap()).unwrap()),
        weights: Some(dunce::canonicalize(std::env::var_os("PRISM_GGUF").unwrap()).unwrap()),
        ..Default::default()
    };
    route.fingerprint = Some(profiles::inspect(&route).unwrap());
    let dir = tempfile::tempdir().unwrap();
    let repeats = std::env::var("PRISM_TRIALS")
        .unwrap_or_default()
        .parse::<usize>()
        .unwrap_or(1)
        .clamp(1, 10);
    let mut passed = 0;
    for i in 1..=repeats {
        let (c, pipes) = chat::controls();
        let result = probe(dir.path(), route.clone(), &c, pipes);
        for entry in &c.chat.lock().unwrap().entries {
            eprintln!(
                "{} {} {:?} {:?}",
                entry.kind,
                entry.status,
                entry.text.chars().take(400).collect::<String>(),
                entry.detail.chars().take(220).collect::<String>()
            );
        }
        eprintln!("Trial {i}: {result:?}");
        passed += usize::from(result.is_ok());
    }
    assert_eq!(passed, repeats);
}

#[test]
fn passing_requires_one_command_one_file_and_an_exact_reply() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path();
    git::run(repo, &["init", "-q"]).unwrap();
    let mut log:chat::Chat=serde_json::from_value(serde_json::json!({
        "entries":[
            {"id":"1","kind":"command","text":"Set-Content -LiteralPath fruit.txt -Value plum -NoNewline","detail":"","status":"completed","at":0},
            {"id":"2","kind":"assistant","text":"plum","detail":"","status":"completed","at":1}
        ],"cut":false
    })).unwrap();
    assert!(verify(repo, "plum", &log).is_err());
    fs::write(repo.join("fruit.txt"), "plum").unwrap();
    verify(repo, "plum", &log).unwrap();
    let cmd = log.entries.remove(0);
    assert!(verify(repo, "plum", &log).is_err());
    log.entries.insert(0, cmd.clone());
    log.entries.push(cmd);
    assert!(verify(repo, "plum", &log).is_err());
    log.entries.pop();
    log.entries[1].text = "done".into();
    assert!(verify(repo, "plum", &log).is_err());
    log.entries[1].text = "plum".into();
    log.entries[0].status = "failed".into();
    assert!(verify(repo, "plum", &log).is_err());
    log.entries[0].status = "completed".into();
    fs::write(repo.join("unexpected.txt"), "extra").unwrap();
    assert!(verify(repo, "plum", &log).is_err());
}
