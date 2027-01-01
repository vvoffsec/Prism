//! The only remote writes in this fixture go to bare.git in the QA profile.
use super::*;
use crate::{
    completion::{self, Suite},
    integration::{
        github::integration_destination::URL, publish::integration_publication::Offline, Candidate,
        Sharing,
    },
    review::panel,
    verification::{queue::State, state::Status, targets},
};
use std::time::{SystemTime, UNIX_EPOCH};

impl Window {
    fn drive(&mut self, action: &str, screenshot: &str) {
        let mut data = self.frame().data;
        data.push_str(&format!("drive\0{action}\0{screenshot}\0\0"));
        send(&mut self.input, &data).unwrap();
        assert_eq!(self.packet(), "@seen");
        if !screenshot.is_empty() {
            assert!(self.core.dir.join(format!("{screenshot}.png")).is_file());
        }
    }

    fn drain(&mut self) -> String {
        let deadline = Instant::now() + Duration::from_secs(300);
        while self.desk.combining.is_some() || self.desk.verifying.is_some() {
            assert!(Instant::now() < deadline, "Integration operation timed out");
            thread::sleep(Duration::from_millis(40));
            self.desk.receive_integration(&self.core);
            self.desk.receive_verification();
        }
        self.show();
        std::mem::take(&mut self.desk.message)
    }

    fn complete(&mut self, key: &str) -> Frame {
        println!("Driving {key}");
        self.click(key);
        let message = self.drain();
        assert!(message.is_empty(), "{key}: {message}");
        self.frame()
    }

    fn restart(self, lead: &str, fake: &Arc<Offline>) -> Result<Self> {
        let dir = self.core.dir.clone();
        assert!(self.desk.combining.is_none());
        drop(self);
        let lock = crate::profile_lock(&dir)?;
        let mut w = Self::start(dir.clone(), Db::open(&dir)?, lock);
        panel::recovery::restart(&w.core)?;
        w.click(&format!("thread:{lead}"));
        w.complete("combine-open");
        w.desk.integration.as_mut().unwrap().transport = Some(fake.clone());
        assert!(w.frame().buttons.contains("combine-check"));
        assert!(!w.frame().buttons.contains("combine-publication"));
        Ok(w)
    }
}

const PATHS: [&str; 4] = ["a.txt", "b.txt", "c.txt", "d.txt"];

fn prepare(w: &Window) -> Result<()> {
    let root = &w.source;
    // Publication deliberately uses the raw transport, unlike git::run.
    // A direct invocation must also fail before a hook could run on push.
    let hooks = git::transport(root)?
        .args(["config", "--get", "core.hooksPath"])
        .output()
        .map_err(err)?;
    if !hooks.status.success()
        || String::from_utf8_lossy(&hooks.stdout).trim() != "NUL"
        || std::env::var("GIT_CONFIG_GLOBAL").as_deref() != Ok("NUL")
        || std::env::var("GIT_CONFIG_NOSYSTEM").as_deref() != Ok("1")
        || std::env::var("GIT_TEMPLATE_DIR").as_deref() != Ok("")
    {
        return Err("Use tests/live/acceptance.ps1 to isolate Git hooks on both ends.".into());
    }
    for (key, value) in [
        ("user.name", "Fixture"),
        ("user.email", "fixture@example.invalid"),
        ("core.autocrlf", "false"),
        ("commit.gpgsign", "false"),
    ] {
        git::run(root, &["config", key, value])?;
    }
    for path in PATHS {
        fs::write(root.join(path), "original\n").map_err(err)?;
    }
    fs::write(
        root.join("contract.test.cjs"),
        r#"const read = path => require('node:fs').readFileSync(path, 'utf8')
require('node:test')('disjoint changes must still agree', () => {
  if (read('c.txt') !== 'original\n' && read('d.txt') !== 'original\n')
    throw Error('incompatible changes')
})
"#,
    )
    .map_err(err)?;
    // Commit only the synthetic original. Keep Window's staged and dirty files.
    git::run(
        root,
        &[
            "add",
            "a.txt",
            "b.txt",
            "c.txt",
            "d.txt",
            "contract.test.cjs",
        ],
    )?;
    git::run(
        root,
        &[
            "commit",
            "--only",
            "-m",
            "Original",
            "--",
            "a.txt",
            "b.txt",
            "c.txt",
            "d.txt",
            "contract.test.cjs",
        ],
    )?;
    git::run(root, &["remote", "add", "origin", URL])?;
    Ok(())
}

// Completed ballots and worker edits are synthetic. There are no queued jobs,
// credentials, engines or providers in these rounds.
fn seed(w: &mut Window, count: usize) -> Result<String> {
    let (mut db, lead, mut workers) = panel::tests::integration_repairs(true);
    let base = git::head(&w.source)?;
    let original = db.job(&lead)?.parent.clone();
    let author = db.update(&original, "Review", "")?;
    author.base = git::run(&w.source, &["rev-parse", "HEAD^"])?;
    author.evidence.as_mut().unwrap().head = base.clone();
    let planner = db.update(&lead, "Proposed", "")?;
    planner.base = base.clone();
    let round = planner.round.as_mut().unwrap();
    for votes in round.ballots.values_mut() {
        votes.fill("keep".into());
        votes[..count].fill("fix:label".into());
        if count == 2 {
            votes[2] = "hold".into();
        }
    }
    let round = round.clone();
    if count == 4 {
        planner.plan.as_mut().unwrap().tasks.clear();
    }
    while workers.len() < count {
        let mut j = db.job(&workers[0])?.clone();
        j.id = id();
        workers.push(j.id.clone());
        db.jobs.push(j);
    }
    for j in &mut db.jobs {
        j.sharing = if count == 4 {
            Sharing::LocalOnly
        } else {
            Sharing::NeedsApproval
        };
    }
    git::add(
        &w.source,
        &w.core.wt(&original)?,
        &format!("prism/{original}"),
        &base,
    )?;
    for (n, key) in workers.iter().enumerate() {
        let path = PATHS[n];
        let j = db.update(key, "Review", "")?;
        j.base = base.clone();
        j.fix_paths = vec![path.into()];
        j.title = format!("Fix {path}");
        j.prompt = format!("Severity: low\nFile: {path}\n\nRemedies: fix:label\nFix the label.");
        if n == 0 {
            j.route = Route {
                model: "qwen3-4b".into(),
                local: true,
                fingerprint: Some("fixture:qwen".into()),
                ..Default::default()
            };
            j.decision.as_mut().unwrap().route = j.route.clone();
        }
        let mut scope = j.repair.take().unwrap();
        scope.worker = key.clone();
        scope.paths = j.fix_paths.clone();
        scope.base = base.clone();
        scope.approval = scope.stamp(&round, j)?;
        j.repair = Some(scope);
        let wt = w.core.wt(key)?;
        git::add(&w.source, &wt, &j.branch(), &base)?;
        if n == 0 {
            fs::write(wt.join(path), "index only\n").map_err(err)?;
            git::run(&wt, &["add", path])?;
        }
        let text = if count == 4 && n == 3 {
            "bounded patch line\n".repeat(12_000)
        } else {
            format!("fixed {path}\n")
        };
        fs::write(wt.join(path), text).map_err(err)?;
    }
    w.core.change(|state| {
        let p = &mut state.projects[0];
        p.id = db.projects[0].id.clone();
        p.reviews = db.projects[0].reviews.clone();
        p.head = base;
        p.suite = Suite::Node;
        state.revision = state.revision.max(db.revision);
        state.jobs.extend(db.jobs);
        Ok(())
    })?;
    w.desk.open("fruit", &lead);
    w.show();
    Ok(lead)
}

fn sources(w: &Window) -> Result<Vec<u8>> {
    let db = w.db();
    let mut roots = vec![w.source.clone()];
    for j in &db.jobs {
        if j.repair.is_some() || j.evidence.is_some() {
            let wt = w.core.wt(&j.id)?;
            git::verify(&w.source, &wt, &j.branch())?;
            roots.push(wt);
        }
    }
    let mut bytes = serde_json::to_vec(&db.jobs).map_err(err)?;
    for root in roots {
        for args in [
            &["symbolic-ref", "HEAD"][..],
            &["rev-parse", "HEAD"],
            &["ls-files", "--stage"],
        ] {
            bytes.extend(git::run(&root, args)?.as_bytes());
        }
        for path in PATHS.into_iter().chain(["list.txt", "contract.test.cjs"]) {
            bytes.extend(fs::read(root.join(path)).map_err(err)?);
        }
    }
    bytes.extend(fs::read(w.source.join("private.txt")).map_err(err)?);
    Ok(bytes)
}

fn exercise(w: &mut Window, lead: &str, count: usize) -> Result<Candidate> {
    if count == 2 {
        let task = format!("task-{lead}-0");
        w.submit("expand:reviewers", &task, "Unfinished instructions");
        w.drive("@wide", "");
        w.drive("@scroll", "");
        w.click("combine-open");
        w.submit("combine-close", "", "@escape");
        assert_eq!(w.frame().inputs[&task], "Unfinished instructions");
        w.drive("@restored", "");
    }
    w.submit("combine-open", "", "@activate");
    assert!(w.frame().data.contains(&format!("{count} selected")));
    if count == 2 {
        assert!(w.frame().data.contains("On hold"));
        w.drive("@normal", "");
        w.drive("", "integration-chooser");
    } else {
        w.drive("@narrow", "");
        w.click("theme");
        w.drive("", "integration-four");
    }
    w.submit("combine-preview", "", "@activate");
    let message = w.drain();
    assert!(message.is_empty(), "{message}");
    w.click("combine-file:0:0");
    let patch = w.frame();
    assert!(patch.data.contains("index only") && patch.data.contains("fixed a.txt"));
    if count == 4 {
        w.click("combine-file:3:0");
        w.click("combine-page:1");
        let page = w.frame();
        assert!(page.data.contains("bounded patch line") && page.data.len() < 32 * 1024);
    }
    w.submit("combine-local", "", "@activate");
    w.submit("combine-cancel", "", "@activate");
    assert!(w
        .db()
        .candidates
        .values()
        .all(|c| c.lead != lead || c.checkout.is_none()));
    w.submit("combine-local", "", "@activate");
    let result = w.complete("combine-yes");
    assert!(
        result.data.contains("Built-in checks passed"),
        "{}",
        result.data
    );
    assert!(!result.buttons.contains("combine-publication"));
    let permission = w.complete("combine-tests");
    assert!(permission.data.contains("node --test --test-reporter=tap"));
    let tested = w.complete("combine-yes");
    let db = w.db();
    let c = db
        .candidates
        .values()
        .find(|c| c.lead == lead)
        .unwrap()
        .clone();
    let checkout = c.checkout.as_ref().unwrap();
    assert_eq!(checkout.files.len(), count);
    assert_eq!(
        git::run(&checkout.path, &["show", "-s", "--format=%P", "HEAD"])?,
        c.base
    );
    assert_eq!(git::head(&checkout.path)?, checkout.commit);
    assert_eq!(
        fs::read(checkout.path.join("a.txt")).map_err(err)?,
        b"fixed a.txt\n"
    );
    let check = c.check.as_ref().unwrap();
    if count == 4 {
        assert_eq!(c.sharing, Sharing::LocalOnly);
        assert_eq!(check.exit, Some(1));
        assert!(crate::integration::checks::passed(&c, &db.projects[0]).is_err());
        assert!(!tested.buttons.contains("combine-publication"));
        assert!(tested.data.contains("No current passing result"));
        w.drive("", "integration-failed");
    } else {
        assert_eq!(c.sharing, Sharing::NeedsApproval);
        crate::integration::checks::passed(&c, &db.projects[0])?;
        assert_eq!(check.count, 1);
        assert!(tested.data.contains("Optional review"));
        for (n, path) in ["0", "1", "held-2"].iter().enumerate() {
            w.click(&format!("combine-file:{path}"));
            w.click(&format!("combine-decide:{n}"));
            w.complete("combine-yes");
        }
        assert!(w.frame().data.contains("Partial result"));
        assert!(w.frame().buttons.contains("combine-publication"));
        // Hold the exact same passing evidence constant. The publication
        // action must disappear if the original explicitly forbids sharing.
        let mut private = w.db();
        private.candidates.get_mut(&c.id).unwrap().sharing = Sharing::LocalOnly;
        private
            .jobs
            .iter_mut()
            .find(|j| j.id == c.original)
            .unwrap()
            .sharing = Sharing::LocalOnly;
        private.candidates[&c.id].validate_sources(&private)?;
        assert!(!w
            .desk
            .view(&w.core, &private)?
            .buttons
            .contains("combine-publication"));
        w.drive("", "integration-partial");
    }
    Ok(c)
}

fn publish(mut w: Window, c: &Candidate) -> Result<Window> {
    let branch = format!("prism/{}", c.original);
    let fake = Arc::new(Offline::new(
        &w.source,
        w.core.dir.join("bare.git"),
        &branch,
        &c.base,
    )?);
    w.desk.integration.as_mut().unwrap().transport = Some(fake.clone());
    w.click("combine-publication");
    w.complete("combine-stop-publication");
    assert!(!w.frame().buttons.contains("combine-push"));
    let preview = w.complete("combine-publication");
    let checkout = c.checkout.as_ref().unwrap();
    for value in [&branch, &c.base, &checkout.commit, &checkout.branch] {
        assert!(preview.data.contains(value));
    }
    assert!(!preview.buttons.contains("combine-draft"));
    w.drive("", "integration-push");
    assert_eq!(*fake.pushes.lock().unwrap(), 0);
    let backup = w.core.dir.join("state.previous.json");
    *fake.fail_save.lock().unwrap() = Some(backup.clone());
    w.click("combine-push");
    assert!(!w.drain().is_empty());
    assert_eq!(
        git::run(&fake.bare, &["rev-parse", &checkout.branch])?,
        checkout.commit
    );
    fs::remove_dir(backup).map_err(err)?;
    w = w.restart(&c.lead, &fake)?;
    let moved = "d".repeat(40);
    let target = |oid: &str| {
        fake.response.lock().unwrap()["data"]["repository"]["base"]["target"]["oid"] = oid.into();
    };
    target(&moved);
    let drift = w.complete("combine-check");
    assert!(drift.data.contains("Branch shared") && drift.data.contains(&moved));
    assert!(!drift.buttons.contains("combine-publication"));
    target(&c.base);
    let shared = w.complete("combine-check");
    assert!(!shared.buttons.contains("combine-draft"));
    let draft = w.complete("combine-publication");
    assert!(draft.buttons.contains("combine-draft"));
    assert!(!draft.buttons.contains("combine-push"));
    assert!(fake.creates.lock().unwrap().is_empty());
    w.drive("", "integration-draft");
    fake.cancel_create.store(true, Ordering::Release);
    w.click("combine-draft");
    assert!(!w.drain().is_empty());
    w = w.restart(&c.lead, &fake)?;
    for _ in 0..2 {
        let verified = w.complete("combine-check");
        assert!(verified
            .data
            .contains("copy\0\0https://github.com/vvoffsec/Prism/pull/17\0"));
        assert!(!verified.buttons.contains("combine-publication"));
    }
    w.drive("", "integration-receipt");
    assert_eq!(*fake.pushes.lock().unwrap(), 1);
    assert_eq!(fake.creates.lock().unwrap().len(), 1);
    Ok(w)
}

// The failed four-fix candidate must keep its legacy suite. Use a second
// project rather than clearing that failure to allow a profile change.
fn orchard(core: &Host) -> Result<(Project, Job)> {
    let root = core.dir.join("Orchard");
    fs::create_dir(&root).map_err(err)?;
    git::run(&root, &["init", "-q"])?;
    for (key, value) in [
        ("user.name", "Fixture"),
        ("user.email", "fixture@example.invalid"),
        ("core.autocrlf", "false"),
        ("commit.gpgsign", "false"),
    ] {
        git::run(&root, &["config", key, value])?;
    }
    // An explicit external condition lets a real full retry pass on the same
    // commit. Only the harness writes the flag, inside the disposable profile.
    let flag = serde_json::to_string(&core.dir.join("ready.txt")).map_err(err)?;
    let test = format!(
        r#"const fs = require('node:fs')
require('node:test')('orchard labels', () => {{
  require('node:assert')(fs.existsSync({flag}), 'fixture not ready')
  require('node:assert').equal(fs.readFileSync('label.txt','utf8').trim(), 'plum')
}})
"#
    );
    fs::write(root.join("package.json"), "{}").map_err(err)?;
    fs::write(root.join("label.test.cjs"), test).map_err(err)?;
    fs::write(root.join("label.txt"), "pear\n").map_err(err)?;
    git::run(
        &root,
        &["add", "package.json", "label.test.cjs", "label.txt"],
    )?;
    git::run(&root, &["commit", "-qm", "Orchard"])?;
    let (root, common) = git::identity(&root)?;
    let p = Project {
        id: id(),
        name: "Orchard".into(),
        head: git::head(&root)?,
        root,
        common,
        limit: 1,
        suite: Suite::Node,
        ..Default::default()
    };
    let mut worker = Job {
        id: id(),
        project: p.id.clone(),
        base: p.head.clone(),
        title: "Update orchard labels".into(),
        state: "Review".into(),
        route: Route {
            model: "gpt-6-luna".into(),
            ..Default::default()
        },
        session: Some(id()),
        sharing: Sharing::NeedsApproval,
        ..Default::default()
    };
    let accepted = Job {
        id: id(),
        title: "Original orchard".into(),
        state: "Accepted".into(),
        accepted_revision: Some(p.head.clone()),
        session: None,
        ..worker.clone()
    };
    for job in [&worker, &accepted] {
        git::add(&p.root, &core.wt(&job.id)?, &job.branch(), &p.head)?;
    }
    let wt = core.wt(&worker.id)?;
    fs::write(wt.join("label.txt"), "plum\n").map_err(err)?;
    git::run(&wt, &["commit", "-qam", "Update label"])?;
    worker.evidence = Some(completion::inspect(&p, &worker, &wt)?);
    fs::write(p.root.join("label.txt"), "staged\n").map_err(err)?;
    git::run(&p.root, &["add", "label.txt"])?;
    fs::write(p.root.join("label.txt"), "private\n").map_err(err)?;
    core.change(|db| {
        db.projects.push(p.clone());
        db.jobs.extend([accepted, worker.clone()]);
        Ok(())
    })?;
    Ok((p, worker))
}

fn orchard_sources(core: &Host, p: &Project) -> Result<Vec<Vec<u8>>> {
    let db = core.db.lock().unwrap().clone();
    let mut bytes = vec![serde_json::to_vec(&db.jobs).map_err(err)?];
    let mut roots = vec![p.root.clone()];
    for j in db.jobs.iter().filter(|j| j.project == p.id) {
        let wt = core.wt(&j.id)?;
        git::verify(&p.root, &wt, &j.branch())?;
        roots.push(wt);
    }
    for root in roots {
        for args in [
            &["symbolic-ref", "HEAD"][..],
            &["rev-parse", "HEAD"],
            &["ls-files", "--stage", "-v"],
            &["status", "--porcelain", "--untracked-files=all"],
        ] {
            bytes.push(git::run(&root, args)?.into_bytes());
        }
        for path in ["label.txt", "label.test.cjs", "package.json"] {
            bytes.push(fs::read(root.join(path)).map_err(err)?);
        }
    }
    Ok(bytes)
}

fn settled(core: &Host) {
    let deadline = Instant::now() + Duration::from_secs(300);
    while !core.active.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "Verification timed out");
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(*core.app.fault.lock().unwrap(), None);
    let db = core.db.lock().unwrap();
    assert!(db.verifying.is_empty() && db.batches.is_empty());
}

fn baseline(core: &Host, job: &Job) {
    let trigger = targets::Trigger::worker(&core.db.lock().unwrap(), &job.id).unwrap();
    trigger.dispatch(core, &AtomicBool::new(false));
    settled(core);
}

fn check_retry(db: &Db, job: &Job) {
    let runs = &db.verification[&job.project].records[&job.id].history;
    assert_eq!(runs.len(), 2);
    assert!(runs[0].manual && !runs[1].manual);
    assert_eq!(runs[0].revision, runs[1].revision);
    assert_eq!(runs[1].results[0].outcome.status, Status::Failed);
    assert_eq!(runs[0].results[0].outcome.status, Status::Passed);
    assert_eq!(runs[0].results[0].outcome.passed, 1);
}

#[test]
fn orchard_clean_completion_blocks_until_manual_retry() -> Result<()> {
    use crate::verification::state::{Reason, Target};
    let temp = tempfile::tempdir().map_err(err)?;
    let dir = dunce::canonicalize(temp.path()).map_err(err)?;
    fs::create_dir(dir.join("wt")).map_err(err)?;
    let core = Window::host(dir.clone(), Db::open(&dir)?);
    let (p, job) = orchard(&core)?;
    let before = orchard_sources(&core, &p)?;
    let stop = AtomicBool::new(false);
    let scan = targets::Settings::scan(&core, &p.id, None, &stop)?;
    scan.save(
        &core,
        &[".:Node"],
        Default::default(),
        &Default::default(),
        &stop,
    )?;
    baseline(&core, &job);
    let inspect = || targets::inspect(&core, Target::Worker, &job.id, &stop);
    let failed = inspect()?;
    assert!(
        failed.reasons.contains(&Reason::Failed(".:Node".into())),
        "{:?}",
        failed.reasons
    );
    fs::write(dir.join("ready.txt"), "ready").map_err(err)?;
    targets::request(
        &core,
        &failed,
        vec![".:Node".into()],
        false,
        Default::default(),
        &stop,
    )?;
    settled(&core);
    let passed = inspect()?;
    assert!(passed.reasons.is_empty(), "{:?}", passed.reasons);
    passed.requirements?;
    check_retry(&core.db.lock().unwrap(), &job);
    assert!(before == orchard_sources(&core, &p)?);
    Ok(())
}

fn verify_project(mut w: Window) -> Result<Window> {
    let (p, job) = orchard(&w.core)?;
    let before = orchard_sources(&w.core, &p)?;
    let project = format!("project:{}", p.id);
    let thread = format!("thread:{}", job.id);
    w.click(&project);
    w.click(&thread);
    w.click("panel:settings");
    let scan = w.complete("verify-scan");
    assert!(scan.data.contains("node --test label.test.cjs"));
    w.click("verify-group:new");
    w.send_action(
        "verify-update",
        "verify-update",
        &[
            ("verify-name", "Orchard labels"),
            ("verify-paths", "label.txt"),
            ("verify-keys", ".:Node"),
        ],
    );
    let preview = w.complete("verify-preview");
    assert!(preview.data.contains("Replaces the previous suite"));
    assert!(preview.data.contains("Windows permissions") && preview.data.contains("network"));
    assert!(preview.data.contains(&job.id));
    w.drive("", "verification-trust");
    w.complete("verify-save");
    settled(&w.core);
    assert!(w.db().verification[&p.id].records.is_empty());

    // A clean completion arrives while a command preview is visible. Neither
    // the old frame nor a refresh may confirm the new result implicitly.
    w.complete("verify-inspect");
    let preview = w.complete("verify-baseline");
    assert!(preview.buttons.contains("verify-run-now"));
    baseline(&w.core, &job);
    w.show();
    let stale = w.frame();
    assert!(stale.data.contains("Verification changed"));
    assert!(!stale.buttons.contains("verify-run-now"));
    w.submit("panel:", "", "@escape");
    let failed = w.complete("verify-inspect");
    assert!(failed.data.contains("Exit 1") && !failed.buttons.contains("verify-accept"));
    let excerpt = w.db().verification[&p.id].records[&job.id].diagnostics[".:Node"].clone();
    assert!(!excerpt.is_empty() && failed.data.contains(&excerpt));
    w.drive("@narrow", "");
    w.drive("@top", "");
    w.drive("", "verification-failed-light");
    assert_eq!(w.db().theme, "light");
    w.click("theme");
    assert_eq!(w.db().theme, "dark");
    w.drive("", "verification-failed-dark");
    w.submit("verify-recent", "", "@activate");
    assert!(w.complete("verify-history:0").data.contains("1 failed"));
    w.submit("panel:", "", "@escape");
    w.click("verify-follow:0");
    assert!(!w.frame().inputs.contains_key("verify-message"));
    w.click("verify-worker:0");
    assert!(w.frame().inputs["verify-message"].contains("label.txt"));
    w.submit("panel:", "verify-message", "Investigate the label");
    w.click("verify-follow:0");
    assert_eq!(w.frame().inputs["verify-message"], "Investigate the label");
    w.drive("", "verification-unsent");
    w.submit("panel:", "", "@escape");

    // Block admission deterministically. The queued rerun must pause across
    // restart and remain cancellable without a second attempt or a send.
    w.core.change(|db| {
        db.projects.iter_mut().find(|v| v.id == p.id).unwrap().limit = 0;
        Ok(())
    })?;
    w.click("verify-run:0");
    w.complete("verify-run-now");
    let batch = w.db().batches[0].clone();
    assert_eq!(batch.state, State::Queued);
    let dir = w.core.dir.clone();
    drop(w);
    let lock = crate::profile_lock(&dir)?;
    w = Window::start(dir.clone(), Db::open(&dir)?, lock);
    w.click(&project);
    w.click(&thread);
    assert_eq!(w.db().batches[0].state, State::Paused);
    w.click(&format!("verify-resume:{}", batch.id));
    w.submit("panel:", "", "@escape");
    w.complete(&format!("verify-stop:{}", batch.id));
    settled(&w.core);
    w.core.change(|db| {
        db.projects.iter_mut().find(|v| v.id == p.id).unwrap().limit = p.limit;
        Ok(())
    })?;
    let expired = w.complete("verify-inspect");
    assert!(expired.data.contains("session excerpt expired"));
    assert!(!w.db().verification[&p.id].records[&job.id]
        .diagnostics
        .contains_key(".:Node"));
    assert_eq!(w.db().verification[&p.id].records[&job.id].history.len(), 1);
    fs::write(dir.join("ready.txt"), "ready").map_err(err)?;
    w.click("verify-run:0");
    w.complete("verify-run-now");
    settled(&w.core);
    let retry = w.complete("verify-inspect");
    assert!(retry.data.contains("Passed on retry") && !retry.buttons.contains("verify-accept"));
    let review = w.complete("verify-review:0");
    assert!(review.data.contains("\0plum\0"));
    assert!(review.data.contains("Executed on this revision"));
    w.drive("", "verification-decision");
    let approved = w.complete("verify-confirm");
    assert!(approved.data.contains("Matches your review"));
    assert!(approved.buttons.contains("verify-accept"));
    w.drive("@top", "");
    w.drive("", "verification-passed");
    w.click("verify-recent");
    let history = w.complete("verify-history:1");
    assert!(history.data.contains("Exit 1") && !history.buttons.contains("verify-accept"));
    w.drive("", "verification-recent");
    w.submit("panel:", "", "@escape");
    assert!(w.frame().buttons.contains("verify-accept"));
    check_retry(&w.db(), &job);
    assert!(
        before == orchard_sources(&w.core, &p)?,
        "Changed a job, checkout or index"
    );
    Ok(w)
}

pub(super) fn run(measure: bool) -> Result<()> {
    #[cfg(feature = "economy-tests")]
    panel::recovery::test_budget(0);
    let mut w = Window::new();
    prepare(&w)?;
    for count in [2, 4] {
        let lead = seed(&mut w, count)?;
        let before = sources(&w)?;
        let c = exercise(&mut w, &lead, count)?;
        if count == 2 {
            w = publish(w, &c)?;
        }
        w.submit("combine-close", "", "@escape");
        assert!(w.desk.integration.is_none() && w.desk.combining.is_none());
        assert!(!w.frame().data.contains("bounded patch line"));
        assert!(
            before == sources(&w)?,
            "Changed source checkout, job or provider attempt"
        );
        assert!(w.core.active.lock().unwrap().is_empty());
    }
    w = verify_project(w)?;
    assert!(w.db().batches.is_empty());
    assert!(w.db().verifying.is_empty());
    assert!(w.core.active.lock().unwrap().is_empty());
    if measure {
        let marker = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis();
        fs::write(w.core.dir.join("integration-idle.txt"), marker.to_string()).map_err(err)?;
        w.idle();
        // Keep the window alive until the sampler has saved a post-hold snapshot.
        fs::write(w.core.dir.join("integration-end.txt"), "").map_err(err)?;
        let sampled = w.core.dir.join("integration-sampled.txt");
        let deadline = Instant::now() + Duration::from_secs(15);
        while !sampled.is_file() {
            assert!(Instant::now() < deadline, "Idle sampler timed out");
            thread::sleep(Duration::from_millis(100));
        }
        assert!(w._child.0.try_wait().map_err(err)?.is_none(), "UI exited");
    }
    #[cfg(feature = "economy-tests")]
    assert!(panel::recovery::test_sends().is_empty());
    Ok(())
}
