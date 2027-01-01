//! The native window is a child of the Rust owner of the profile. No local
//! HTTP listener, provider credentials, shell commands or paths from widgets.
mod actions;
mod capability;
mod chat_patch;
#[cfg(feature = "live-fixtures")]
mod fixture;
mod integration;
mod markdown;
mod review_ui;
mod verification;
mod view;
use crate::{
    commands::{self, Action},
    core::{Core, Host},
    err, git,
    routing::*,
    state::*,
    Result,
};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Write},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use view::Frame;

/// Display only. Routes and window action keys always use the original ID.
pub(crate) fn model_name(id: &str) -> String {
    if matches!(id, "local/gguf" | "prism-gguf") {
        return "Local GGUF".into();
    }
    let (mut name, suffix) = match id.split_once('-') {
        Some(("gpt", suffix)) => (String::from("GPT-"), suffix),
        Some(("claude", suffix)) => (String::from("Claude "), suffix),
        Some(("gemini", suffix)) => (String::from("Gemini "), suffix),
        _ => return id.into(),
    };
    let mut parts = suffix.split('-').peekable();
    while let Some(part) = parts.next() {
        let mut chars = part.chars();
        let Some(first) = chars.next() else {
            return id.into();
        };
        name.push(first.to_ascii_uppercase());
        name.push_str(chars.as_str());
        // Claude also spells major and minor versions as separate fields.
        if id.starts_with("claude-") && part.parse::<u8>().is_ok() {
            if let Some(minor) = parts.next_if(|s| s.parse::<u8>().is_ok()) {
                name.push('.');
                name.push_str(minor);
            }
        }
        if parts.peek().is_some() {
            name.push(' ');
        }
    }
    name
}

#[derive(Default)]
pub struct AppHandle {
    dirty: AtomicBool,
    fault: Mutex<Option<String>>,
}
impl AppHandle {
    pub fn emit(&self, event: &str, value: impl serde::Serialize) -> Result<()> {
        if event == "fault" {
            *self.fault.lock().map_err(err)? = Some(serde_json::to_string(&value).map_err(err)?);
        }
        self.dirty.store(true, Ordering::Release);
        Ok(())
    }
}

#[derive(Default)]
struct Desk {
    back: Vec<(String, String)>,
    forward: Vec<(String, String)>,
    patch: chat_patch::Cache,
    changes: Option<review_ui::Changes>,
    integration: Option<integration::View>,
    combining: Option<integration::Pending>,
    added_project: bool,
    verification: verification::Review,
    verifying: Option<verification::Pending>,
    project: String,
    thread: String,
    panel: String,
    archive: bool,
    model: String,
    fields: HashMap<String, String>,
    choices: HashMap<String, String>,
    attachments: HashMap<usize, String>,
    attachment_plan: String,
    draft: Option<(String, u64, Rules)>,
    proposal: Option<Rules>,
    picker: String,
    expanded: HashSet<String>,
    confirm: String,
    message: String,
    trusted: bool,
    seq: u64,
    page: usize,
}
impl Desk {
    fn value(&self, key: &str, default: &str) -> String {
        self.fields
            .get(key)
            .map(String::as_str)
            .unwrap_or(default)
            .into()
    }
    fn open(&mut self, project: &str, id: &str) {
        if self.project != project || self.thread != id {
            Self::remember(&mut self.back, (&self.project, &self.thread));
            self.forward.clear();
        }
        self.navigate(project, id);
    }
    fn remember(stack: &mut Vec<(String, String)>, current: (&str, &str)) {
        if stack.len() >= 64 {
            stack.remove(0);
        }
        stack.push((current.0.into(), current.1.into()));
    }
    fn navigate(&mut self, project: &str, id: &str) {
        self.added_project = false;
        self.close_integration();
        self.patch = Default::default();
        self.clear_changes();
        self.attachments.clear();
        if self.project != project {
            self.archive = false;
            self.draft = None;
            self.proposal = None;
            self.fields.remove("test");
            self.fields.remove("request");
        }
        self.project = project.into();
        self.thread = id.into();
        self.panel.clear();
        self.picker.clear();
        self.expanded.clear();
        self.confirm.clear();
        self.page = 0;
    }
    fn toggle(&mut self, key: &str) {
        if !self.expanded.remove(key) {
            self.expanded.insert(key.into());
        }
    }
    fn items(&self, j: &Job) -> Result<(Vec<Item>, Vec<Option<String>>)> {
        let mut items = j.plan.as_ref().ok_or("Missing plan")?.tasks.clone();
        let mut choices = vec![];
        for (n, t) in items.iter_mut().enumerate() {
            let k = format!("{}-{n}", j.id);
            t.title = self.value(&format!("title-{k}"), &t.title);
            t.prompt = self.value(&format!("task-{k}"), &t.prompt);
            choices.push(self.choices.get(&k).cloned());
        }
        Ok((items, choices))
    }
}

// Window messages are length-prefixed UTF-8. NUL separates fields. Only a
// button and input keys in the current view can be submitted.
fn read_request(input: &mut impl Read) -> Result<String> {
    let mut n = [0; 4];
    input.read_exact(&mut n).map_err(err)?;
    let size = u32::from_le_bytes(n) as usize;
    if !(1..=512 * 1024).contains(&size) {
        return Err("Invalid window request length".into());
    }
    let mut b = vec![0; size];
    input.read_exact(&mut b).map_err(err)?;
    String::from_utf8(b).map_err(err)
}
fn send(out: &mut impl Write, data: &str) -> Result<()> {
    if data.len() > 4 * 1024 * 1024 {
        return Err("Window snapshot too large".into());
    }
    out.write_all(&(data.len() as u32).to_le_bytes())
        .and_then(|_| out.write_all(data.as_bytes()))
        .map_err(err)
}
fn handle(d: &mut Desk, f: &Frame, core: &Host, request: &str) -> Result<()> {
    let mut it = request.split_terminator('\0');
    let seq = it.next().and_then(|s| s.parse::<u64>().ok());
    let op = it.next().ok_or("Missing action")?;
    if seq != Some(d.seq) || !f.buttons.contains(op) {
        return Err("This view changed. Review before continuing.".into());
    }
    #[cfg(feature = "live-fixtures")]
    if fixture::offline()
        && !matches!(
            op.split(':').next(),
            Some(
                "home"
                    | "back"
                    | "forward"
                    | "panel"
                    | "project"
                    | "thread"
                    | "test"
                    | "settings"
                    | "theme"
                    | "expand"
                    | "patch"
                    | "review-open"
                    | "review-close"
                    | "dismiss"
            )
        )
    {
        return Err("Read-only test walkthrough".into());
    }
    let mut edits = HashMap::new();
    while let Some(k) = it.next() {
        let v = it.next().ok_or("Missing text")?;
        if !f.inputs.contains_key(k)
            || v.len() > 65536
            || edits.insert(k.to_owned(), v.to_owned()).is_some()
        {
            return Err("Invalid field".into());
        }
    }
    if edits.len() != f.inputs.len() {
        return Err("Incomplete form".into());
    }
    let changed = f.inputs != edits;
    d.fields.extend(edits);
    if changed && op == "combine-yes" {
        d.confirm.clear();
        return Err("The form changed. Preview again.".into());
    }
    if let Some((_, _, r)) = &mut d.draft {
        for (i, row) in r.rows.iter_mut().enumerate() {
            if let Some(s) = d.fields.remove(&format!("phrase-{i}")) {
                row.phrases = s;
            }
        }
    }
    if changed
        && (op.starts_with("approve:") || op.starts_with("risk:") || op.starts_with("attach:"))
    {
        d.confirm.clear();
        return Err("Updated routing below. Check each destination and approve again.".into());
    }
    if !f.batch_id.is_empty() && f.batch_id != d.attachment_plan {
        d.attachments.clear();
        d.attachment_plan.clone_from(&f.batch_id);
    }
    d.act(core, f, op)
}

fn tick(core: &Host, at: u64) -> Result<()> {
    core.maintain()?;
    crate::review::panel::wake(core)?;
    if core.db.lock().map_err(err)?.due(at) {
        core.change(|db| {
            db.wake(at);
            Ok(())
        })?;
        core.pump()?;
    }
    Ok(())
}
fn serve(core: &Host, child: &mut std::process::Child) -> Result<()> {
    let mut input = child.stdout.take().ok_or("No window output")?;
    let mut out = child.stdin.take().ok_or("No window input")?;
    let (tx, rx) = mpsc::sync_channel(4);
    thread::spawn(move || {
        while let Ok(m) = read_request(&mut input) {
            if tx.send(m).is_err() {
                break;
            }
        }
    });
    let mut desk = Desk {
        model: if cfg!(feature = "live-fixtures") {
            "gpt-6-luna"
        } else {
            "gpt-6-sol"
        }
        .into(),
        ..Default::default()
    };
    let mut f = Frame::default();
    let mut refresh = true;
    let mut returning = None;
    let mut due = Instant::now();
    let mut expiry = Instant::now() + Duration::from_secs(60);
    #[cfg(feature = "live-fixtures")]
    let scheduler = !fixture::offline();
    #[cfg(not(feature = "live-fixtures"))]
    let scheduler = true;
    #[cfg(feature = "live-fixtures")]
    let mut driver = fixture::Driver::default();
    loop {
        if child.try_wait().map_err(err)?.is_some() {
            break;
        }
        if scheduler && due <= Instant::now() {
            due = Instant::now() + Duration::from_secs(5);
            tick(core, now())?;
            if expiry <= Instant::now()
                && desk.confirm.is_empty()
                && core.db.lock().map_err(err)?.integrating.is_empty()
            {
                expiry = Instant::now() + Duration::from_secs(60);
                if let Err(e) = crate::artifacts::cleanup::retention::maintain(core) {
                    let _ = core.app.emit("fault", e);
                }
            }
        }
        let dirty = core.app.dirty.swap(false, Ordering::AcqRel);
        if refresh || dirty {
            desk.receive_integration(core);
            desk.receive_verification();
            if let Some(s) = core.app.fault.lock().map_err(err)?.take() {
                desk.message = s
            }
            let db = core.db.lock().map_err(err)?.clone();
            let next = desk.view(core, &db)?;
            if next.data != f.data || refresh {
                send(&mut out, &next.data)?;
            }
            f = next;
            refresh = false;
        }
        match rx.recv_timeout(Duration::from_millis(80)) {
            Ok(msg) => {
                if msg == "@return" {
                    if scheduler {
                        returning
                            .get_or_insert_with(|| {
                                let core = core.clone();
                                verification::Returns::new(move |stop| {
                                    if let Err(e) =
                                        crate::verification::targets::on_return(&core, stop)
                                    {
                                        let _ = core.app.emit("fault", e);
                                    }
                                })
                            })
                            .dispatch();
                    }
                    continue;
                }
                #[cfg(feature = "live-fixtures")]
                if msg.starts_with("@seen") {
                    driver.seen(&msg);
                    continue;
                }
                desk.message.clear();
                if let Err(e) = handle(&mut desk, &f, core, &msg) {
                    desk.message = e
                }
                desk.seq += 1;
                refresh = true;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                #[cfg(feature = "live-fixtures")]
                driver.advance(core, &desk, &f, &mut out)?;
            }
            Err(_) => break,
        }
    }
    Ok(())
}
pub(crate) fn close(core: &Host) -> Result<()> {
    let saved = {
        let _guard = core.queue.lock().map_err(err)?;
        // The last exiting worker pumps again. Preserve eligible queued
        // reviews for restart, but do not let that pump spend allowance.
        let mut db = core.db.lock().map_err(err)?;
        db.closing = true;
        let queued = db.jobs.iter().any(|j| j.state == "Queued") || !db.batches.is_empty();
        drop(db);
        // A failed queue save must not leave work running on shutdown.
        let saved = if queued {
            core.change(|db| {
                crate::verification::queue::pause_queued(db);
                for j in &mut db.jobs {
                    if j.state == "Queued" && j.attempt.is_none() {
                        j.state = "Held".into();
                        j.detail = "Paused on close".into()
                    }
                }
                Ok(())
            })
        } else {
            Ok(())
        };
        for c in core.active.lock().map_err(err)?.values() {
            c.stop.store(true, Ordering::Release)
        }
        saved
    };
    while !core.active.lock().map_err(err)?.is_empty()
        || core.db.lock().map_err(err)?.installing.is_some()
    {
        thread::sleep(Duration::from_millis(50))
    }
    saved
}
pub fn run() -> Result<()> {
    let local = std::path::PathBuf::from(
        std::env::var_os("LOCALAPPDATA").ok_or("No local profile directory")?,
    );
    #[cfg(feature = "live-fixtures")]
    let dir = fixture::profile(&local)?;
    #[cfg(not(feature = "live-fixtures"))]
    let dir = local.join("dev.prism.workspace");
    let ui = std::env::current_exe()
        .map_err(err)?
        .with_file_name("Prism-UI.exe");
    if !ui.is_file() {
        return Err("Prism-UI.exe is missing. Build the Blood desktop alongside Prism.".into());
    }
    fs::create_dir_all(dir.join("wt")).map_err(err)?;
    let dir = dunce::canonicalize(dir).map_err(err)?;
    let _lock = crate::profile_lock(&dir)?;
    let db = Db::open(&dir)?;
    db.save(&dir)?;
    let core = Arc::new(Core {
        dir,
        db: Mutex::new(db),
        app: Default::default(),
        active: Default::default(),
        git: Default::default(),
        queue: Default::default(),
        checking: Default::default(),
    });
    #[cfg(not(feature = "live-fixtures"))]
    core.releases();
    if core
        .db
        .lock()
        .map_err(err)?
        .jobs
        .iter()
        .any(|j| j.candidate.is_some() && j.state == "Recovering")
    {
        // Combined source inspection can involve several linked checkouts.
        // Let the desktop open while those requests are still Recovering.
        let background = core.clone();
        thread::spawn(move || {
            if let Err(reason) = crate::review::panel::recovery::restart(&background) {
                let _ = background.app.emit("fault", reason);
            }
        });
    } else {
        crate::review::panel::recovery::restart(&core)?;
    }
    loop {
        let mut child = crate::runner::Managed(
            git::hidden(&ui)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .map_err(err)?,
        );
        let result = serve(&core, &mut child.0);
        if !core.active.lock().map_err(err)?.is_empty()
            && rfd::MessageDialog::new()
                .set_title("Quit Prism?")
                .set_description(
                    "Stop active tasks? Unsent approved reviews can resume next time. Other queued work will pause. Choose No to reopen the window.",
                )
                .set_buttons(rfd::MessageButtons::YesNo)
                .show()
                != rfd::MessageDialogResult::Yes
        {
            continue;
        }
        close(&core)?;
        #[cfg(not(feature = "live-fixtures"))]
        crate::updates::portable::on_close(&core)?;
        return result;
    }
}
#[cfg(all(test, not(feature = "live-fixtures")))]
mod acceptance;
#[cfg(test)]
mod tests;
