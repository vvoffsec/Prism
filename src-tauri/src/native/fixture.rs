//! Compiled only for the Luna-only desktop test profile.
use super::*;
use std::path::{Path, PathBuf};

pub fn offline() -> bool {
    std::env::args().any(|x| x == "--seed" || x == "--replay")
}
pub fn profile(local: &Path) -> Result<PathBuf> {
    let seed = std::env::args().any(|x| x == "--seed");
    let dir = local.join(if seed {
        "dev.prism.nativeseed"
    } else {
        "dev.prism.nativebatch"
    });
    if !offline()
        && !(std::env::args().any(|x| x == "--live") && std::env::args().any(|x| x == "--batch"))
    {
        return Err("Use the explicit fixture launcher.".into());
    }
    if fs::read(dir.join("fixture.marker")).map_err(err)? != b"Prism live test" {
        return Err("No test fixture".into());
    }
    let db = Db::open(&dir)?;
    let repo = local
        .join(if seed {
            "PrismNativeSeed"
        } else {
            "PrismNativeBatch"
        })
        .join("repos/Édition test");
    if db.projects.len() != 6
        || db.projects[0].root != repo
        || dunce::canonicalize(&repo).map_err(err)? != repo
        || (!offline() && !db.jobs.is_empty())
        || (seed && db.jobs.is_empty())
        || (offline()
            && !seed
            && (db.jobs.len() != 8
                || db.jobs.iter().any(|j| {
                    !matches!(j.state.as_str(), "Review" | "Dispatched")
                        || j.route.model != "gpt-6-luna"
                })))
    {
        return Err("Use the dedicated fixture directory and fresh test projects.".into());
    }
    Ok(dir)
}
#[derive(Default)]
pub struct Driver {
    seen: usize,
    step: usize,
    selected: usize,
    last: Option<Instant>,
    waiting: Option<u64>,
    done: bool,
}
impl Driver {
    pub fn seen(&mut self, _: &str) {
        self.seen += 1;
        // A Git preview can arrive after the navigation frame. Blood applies
        // scroll-follow after presenting it, so capture the settled frame.
        if offline() {
            self.last = Some(Instant::now());
        }
    }
    pub fn advance(
        &mut self,
        core: &Host,
        d: &Desk,
        f: &Frame,
        out: &mut impl Write,
    ) -> Result<()> {
        if self.done
            || self.seen == 0
            || self.waiting == Some(d.seq)
            || self
                .last
                .is_some_and(|at| at.elapsed() < Duration::from_millis(450))
        {
            return Ok(());
        }
        let db = core.db.lock().map_err(err)?.clone();
        if core.app.dirty.load(Ordering::Acquire) {
            return Ok(());
        }
        let p = &db.projects[0];
        let seed = std::env::args().any(|x| x == "--seed");
        let mut edits = vec![];
        let mut shot = "";
        let mut advance = true;
        let key = if offline() && !seed {
            match self.step {
                0 => format!("project:{}", p.id),
                1 => format!("thread:{}", db.jobs[1].id),
                2 if !f.buttons.contains("patch:1") => return Ok(()),
                2 => {
                    shot = "conversation";
                    "patch:1".into()
                }
                3 => {
                    shot = "file-preview";
                    "review-open".into()
                }
                4 => {
                    shot = "file-review";
                    "review-close".into()
                }
                5 => "theme".into(),
                6 if !f.buttons.contains("patch:1") => return Ok(()),
                6 => {
                    shot = "conversation-light";
                    "theme".into()
                }
                7 => f
                    .buttons
                    .iter()
                    .filter(|b| b.starts_with("expand:entry-"))
                    .max()
                    .ok_or("Missing transcript tools")?
                    .clone(),
                8 => {
                    shot = "tool";
                    "expand:checkout".into()
                }
                9 => {
                    shot = "checkout";
                    "home".into()
                }
                _ => {
                    self.done = true;
                    eprintln!("Replay passed, {} presentations", self.seen);
                    return Ok(());
                }
            }
        } else if seed {
            match self.step {
                0 => {
                    shot = "projects";
                    format!("project:{}", p.id)
                }
                1 => {
                    shot = "workspace";
                    format!("thread:{}", db.jobs[0].id)
                }
                2 => {
                    shot = "tasks";
                    "panel:rules".into()
                }
                3 => {
                    shot = "rules";
                    edits.push(("test".into(), "Run browser automation".into()));
                    "test".into()
                }
                4 => {
                    shot = "decision";
                    "panel:settings".into()
                }
                5 => {
                    shot = "settings";
                    edits.push((
                        format!("notes-{}", p.id),
                        "Private note α\nSecond line".into(),
                    ));
                    "settings".into()
                }
                6 => {
                    if p.notes != "Private note α\nSecond line" {
                        return Err("Failed settings edit".into());
                    }
                    "panel:usage".into()
                }
                7 => {
                    shot = "usage";
                    "panel:updates".into()
                }
                8 => {
                    shot = "updates";
                    "panel:local".into()
                }
                9 => {
                    shot = "local";
                    "panel:".into()
                }
                10 => "theme".into(),
                11 => {
                    shot = "light";
                    "panel:memory".into()
                }
                12 => {
                    shot = "memory";
                    "panel:".into()
                }
                13 => "theme".into(),
                14 => "home".into(),
                _ => {
                    self.done = true;
                    eprintln!("Native navigation passed, {} presentations", self.seen);
                    return Ok(());
                }
            }
        } else {
            if !d.message.is_empty()
                || db.jobs.iter().any(|j| {
                    !matches!(
                        j.state.as_str(),
                        "Proposed"
                            | "Dispatched"
                            | "Review"
                            | "Running"
                            | "Checking"
                            | "Starting"
                            | "Queued"
                    )
                })
            {
                self.done = true;
                eprintln!("Paused on error or decision: {}", d.message);
                return Ok(());
            }
            let active: Vec<_> = db.jobs.iter().filter(|j| j.live() && !j.planner).collect();
            if !core.active.lock().map_err(err)?.is_empty()
                || db.jobs.iter().any(|j| j.live() || j.state == "Queued")
            {
                if active.is_empty() {
                    return Ok(());
                }
                let job = active[self.selected % active.len()];
                self.selected += 1;
                if d.thread == job.id {
                    return Ok(());
                }
                advance = false;
                format!("thread:{}", job.id)
            } else {
                match self.step {
                    0 => format!("project:{}", p.id),

                    1 | 7 => {
                        let (n, values) = if self.step == 1 {
                            (2, "ocean, forest")
                        } else {
                            (4, "ember, birch, ridge, delta")
                        };
                        edits.push((format!("goal-{}",p.id),format!("Plan exactly {n} independent test task(s), one for each value {values}. Each tests a different isolated checkout by replacing value.txt with its assigned value and running node check.cjs VALUE. Intentional same relative path, no dependencies. Provide a one sentence reply. Do not run tools or edit anything.")));
                        "plan".into()
                    }
                    2 | 8 => {
                        let j = db.job(&d.thread)?;
                        let values: &[&str] = if self.step == 2 {
                            &["ocean", "forest"]
                        } else {
                            &["ember", "birch", "ridge", "delta"]
                        };
                        let plan = j.plan.as_ref().ok_or("Missing fixture plan")?;
                        if plan.tasks.len() != values.len()
                            || plan.tasks.iter().any(|t| !t.after.is_empty())
                        {
                            self.done = true;
                            eprintln!("Unexpected plan. No workers launched.");
                            return Ok(());
                        }
                        for (i, v) in values.iter().enumerate() {
                            edits.push((format!("title-{}-{i}", j.id), format!("Check {v}")));
                            edits.push((format!("task-{}-{i}",j.id),format!("In this disposable Git checkout only, replace the contents of value.txt with the single word {v} using the file edit tool. Then run node check.cjs {v} in this directory and report the result. Do not commit, install anything, inspect other directories or use subagents.")));
                        }
                        "preview".into()
                    }
                    3 | 9 => {
                        if f.decisions
                            .iter()
                            .any(|x| x.route.local || x.route.model != "gpt-6-luna")
                        {
                            return Err("Fixture model mismatch".into());
                        }
                        f.buttons
                            .iter()
                            .find(|k| k.starts_with("approve:"))
                            .cloned()
                            .ok_or("Fixture routing blocked")?
                    }
                    4 => format!("thread:{}", db.jobs[1].id),
                    5 => {
                        if db.job(&d.thread)?.title != "Check ocean" {
                            return Err("Follow-up target changed".into());
                        }
                        edits.push((format!("reply-{}",d.thread),"Write the single word \"received\" to steering.txt in this checkout. Exactly eight lowercase letters, no quotes. Do not commit or change other files.".into()));
                        "reply".into()
                    }
                    6 => "thread:".into(),
                    10 => format!("thread:{}", db.jobs.last().ok_or("No final worker")?.id),
                    _ => {
                        self.done = true;
                        eprintln!(
                            "Complete, {} presentations, {} worker samples",
                            self.seen, self.selected
                        );
                        return Ok(());
                    }
                }
            }
        };
        let key = if seed && !f.buttons.contains(&key) && !d.panel.is_empty() {
            advance = false;
            "panel:".to_string()
        } else if seed && key == "panel:local" && d.panel.is_empty() {
            advance = false;
            "panel:settings".to_string()
        } else {
            key
        };
        if !f.buttons.contains(&key) {
            return Ok(());
        }
        let mut wire = f.data.clone();
        if seed && matches!(self.step, 4 | 7 | 8) && d.panel.is_empty() {
            shot = "";
        }
        if seed && self.step == 8 && d.panel == "settings" {
            shot = "";
        }
        wire.push_str(&format!("drive\0{key}\0{shot}\0\0"));
        for (k, v) in edits {
            if !f.inputs.contains_key(&k) {
                return Err("Missing rendered input".into());
            }
            wire.push_str(&format!("edit\0\0{k}\0{v}\0"));
        }
        send(out, &wire)?;
        eprintln!("{} {key}", self.step);
        self.waiting = Some(d.seq);
        self.last = Some(Instant::now());
        if advance {
            self.step += 1
        }
        Ok(())
    }
}
