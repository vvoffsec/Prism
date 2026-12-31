//! The only remote writes in this fixture go to bare.git in the QA profile.
use super::*;
use crate::{
    completion::Suite,
    integration::{
        github::integration_destination::URL, publish::integration_publication::Offline, Candidate,
        Sharing,
    },
    review::panel,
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
        while self.desk.combining.is_some() {
            assert!(Instant::now() < deadline, "Integration operation timed out");
            thread::sleep(Duration::from_millis(40));
            self.desk.receive_integration(&self.core);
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
    if measure {
        let marker = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis();
        fs::write(w.core.dir.join("integration-idle.txt"), marker.to_string()).map_err(err)?;
        w.idle();
    }
    #[cfg(feature = "economy-tests")]
    assert!(panel::recovery::test_sends().is_empty());
    Ok(())
}
