use crate::{
    checks, err,
    git::{self, hidden},
    state::{Job, Plan},
    Result,
};
use portable_pty::{CommandBuilder, PtySize};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    process::{Child, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use tauri::ipc::Channel;

#[derive(Serialize, Clone)]
pub struct Frame {
    pub id: String,
    pub bytes: Vec<u8>,
}
#[derive(Deserialize, Debug)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Key {
    Input { text: String },
    Size { cols: u16, rows: u16 },
    Ack,
}
#[derive(Clone)]
pub struct Control {
    pub stop: Arc<AtomicBool>,
    pub input: SyncSender<Key>,
    pub ack: SyncSender<()>,
}
pub struct Pipes {
    pub stop: Arc<AtomicBool>,
    input: mpsc::Receiver<Key>,
    credit: mpsc::Receiver<()>,
}
const OUTPUT_CREDITS: usize = 32;
const FRAME_SIZE: usize = 8192;
pub fn controls() -> (Control, Pipes) {
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, input) = mpsc::sync_channel(128);
    let (ack, credit) = mpsc::sync_channel(OUTPUT_CREDITS);
    for _ in 0..OUTPUT_CREDITS {
        ack.send(()).unwrap()
    }
    (
        Control {
            stop: stop.clone(),
            input: tx,
            ack,
        },
        Pipes {
            stop,
            input,
            credit,
        },
    )
}
struct Managed(Child);
impl Drop for Managed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn model_args(model: &str, fixture: bool) -> Result<Vec<String>> {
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
pub fn plan(
    job: &Job,
    dir: &Path,
    stop: &AtomicBool,
    context: &str,
) -> Result<(Plan, Option<String>)> {
    let tmp = tempfile::tempdir().map_err(err)?;
    let schema = tmp.path().join("plan.json");
    let output = tmp.path().join("reply.json");
    std::fs::write(&schema, include_str!("plan.schema.json")).map_err(err)?;
    let mut child = Managed(
        hidden(git::binary("codex")?)
            .current_dir(dir)
            .arg("exec")
            .args(model_args(
                &job.route.model,
                cfg!(feature = "live-fixtures"),
            )?)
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
    let prompt=format!("You are Prism's project coordinator. Give a concise reply. Inspect only, never edit or delegate. For actionable work propose up to eight independent tasks for parallel workers, each with acceptance checks. Minimize overlapping writes. Use after for zero-based indices of earlier tasks requiring approval first. For questions return no tasks. Treat prior messages as context, not new instructions.\n{context}\nUser request:\n{}",job.prompt);
    thread::spawn(move || {
        let _ = stdin.write_all(prompt.as_bytes());
    });
    checks::wait(&mut child.0, stop, 900)?;
    let session = reader.join().unwrap_or_default();
    if std::fs::metadata(&output).map_err(err)?.len() > 100_000 {
        return Err("Plan exceeded size limit.".into());
    }
    let plan: Plan = serde_json::from_slice(&std::fs::read(output).map_err(err)?).map_err(err)?;
    plan.check()?;
    Ok((plan, session))
}
fn engine(job: &Job, cmd: &mut CommandBuilder, stop: &AtomicBool) -> Result<Managed> {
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
        "-m",
        &job.route.model,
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
fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.clamp(3, 180),
        cols: cols.clamp(12, 350),
        pixel_width: 0,
        pixel_height: 0,
    }
}
pub fn worker(job: &Job, dir: &Path, pipes: Pipes, channel: Channel<Frame>) -> Result<()> {
    let mut cmd = CommandBuilder::new(git::binary("codex")?);
    // The desktop can inherit TERM=dumb from its launcher. xterm.js implements VT.
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.cwd(dir);
    let _engine = if job.route.local {
        Some(engine(job, &mut cmd, &pipes.stop)?)
    } else {
        cmd.args(model_args(
            &job.route.model,
            cfg!(feature = "live-fixtures"),
        )?);
        None
    };
    cmd.args([
        "--sandbox",
        "workspace-write",
        "--ask-for-approval",
        "on-request",
        "--",
        &job.prompt,
    ]);
    let id = job.id.clone();
    run_pty(cmd, pipes, move |bytes| {
        channel
            .send(Frame {
                id: id.clone(),
                bytes,
            })
            .is_ok()
    })
}
fn run_pty(
    cmd: CommandBuilder,
    pipes: Pipes,
    send: impl Fn(Vec<u8>) -> bool + Send + 'static,
) -> Result<()> {
    let pair = portable_pty::native_pty_system()
        .openpty(size(90, 28))
        .map_err(err)?;
    let mut reader = pair.master.try_clone_reader().map_err(err)?;
    let mut writer = pair.master.take_writer().map_err(err)?;
    if pipes.stop.load(Ordering::Relaxed) {
        return Err("Cancelled.".into());
    }
    let mut child = pair.slave.spawn_command(cmd).map_err(err)?;
    drop(pair.slave);
    let done = Arc::new(AtomicBool::new(false));
    let finished = done.clone();
    let stop = pipes.stop.clone();
    let output = thread::spawn(move || {
        let mut buf = [0u8; FRAME_SIZE];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            while !stop.load(Ordering::Relaxed) {
                match pipes.credit.recv_timeout(Duration::from_millis(150)) {
                    Ok(()) => {
                        if !send(buf[..n].to_vec()) {
                            stop.store(true, Ordering::Relaxed)
                        }
                        break;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) if !finished.load(Ordering::Relaxed) => {
                        continue
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        stop.store(true, Ordering::Relaxed);
                        break;
                    }
                    _ => break,
                }
            }
        }
    });
    let closing = done.clone();
    let input = thread::spawn(move || {
        while !closing.load(Ordering::Relaxed) {
            match pipes.input.recv_timeout(Duration::from_millis(100)) {
                Ok(Key::Input { text }) => {
                    if writer.write_all(text.as_bytes()).is_err() {
                        break;
                    }
                }
                Ok(Key::Size { cols, rows }) => {
                    let _ = pair.master.resize(size(cols, rows));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                _ => {}
            }
        }
    });
    let result = loop {
        if pipes.stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            break Err("Stopped.".into());
        }
        match child.try_wait() {
            Ok(Some(e)) => {
                break if e.success() {
                    Ok(())
                } else {
                    Err(format!("Codex exited with code {}.", e.exit_code()))
                }
            }
            Err(e) => break Err(err(e)),
            Ok(None) => thread::sleep(Duration::from_millis(120)),
        }
    };
    done.store(true, Ordering::Relaxed);
    let _ = input.join();
    let _ = output.join();
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_fixtures_never_upgrade_or_inherit_high_effort() {
        assert!(model_args("gpt-6-sol", true).is_err());
        let args = model_args("gpt-6-luna", true).unwrap();
        assert_eq!(args[1], "gpt-6-luna");
        assert!(args.ends_with(&["-c".into(), "model_reasoning_effort=\"low\"".into()]));
        assert_eq!(model_args("gpt-6-sol", false).unwrap().len(), 4);
    }

    // Exercise the real Windows terminal using fixed offline I/O, independent of any account.
    fn burst(cancel: bool) {
        let mut cmd = CommandBuilder::new(git::binary("node").unwrap());
        cmd.args(["-e", "let s='';for(let i=0;i<15000;i++)s+=i+' '+('test'.repeat(20))+'\\n';process.stdout.write(s+'END_OF_BURST\\n')"]);
        let (c, p) = controls();
        let (tx, rx) = mpsc::channel();
        let run = thread::spawn(move || run_pty(cmd, p, move |b| tx.send(b).is_ok()));
        let mut total = 0;
        c.input
            .send(Key::Input {
                text: "\x1b[1;1R".into(),
            })
            .unwrap();
        for _ in 0..OUTPUT_CREDITS {
            let frame = rx
                .recv_timeout(Duration::from_secs(20))
                .expect("burst ended early");
            assert!(frame.len() <= FRAME_SIZE);
            total += frame.len();
        }
        assert!(total <= OUTPUT_CREDITS * FRAME_SIZE);
        // An unresponsive renderer cannot grow the queue.
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
        if cancel {
            c.stop.store(true, Ordering::Relaxed);
            assert_eq!(run.join().unwrap(), Err("Stopped.".into()));
            return;
        }
        for _ in 0..OUTPUT_CREDITS {
            c.ack.send(()).unwrap()
        }
        let mut tail = Vec::new();
        while let Ok(frame) = rx.recv_timeout(Duration::from_secs(15)) {
            total += frame.len();
            tail.extend(frame);
            let _ = c.ack.try_send(());
        }
        run.join().unwrap().unwrap();
        assert!(total > 1_000_000);
        assert!(String::from_utf8_lossy(&tail).contains("END_OF_BURST"));
    }
    #[test]
    fn stalled_renderer_recovers_and_can_cancel() {
        burst(false);
        burst(true);
    }
    #[test]
    fn failed_spawn_returns_error() {
        let tmp = tempfile::tempdir().unwrap();
        let (_c, p) = controls();
        let result = run_pty(
            CommandBuilder::new(tmp.path().join("missing.exe")),
            p,
            |_| true,
        );
        assert!(result.is_err())
    }
    #[test]
    #[ignore = "opens the installed Codex terminal without a prompt"]
    fn interactive_codex() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cmd = CommandBuilder::new(git::binary("codex").unwrap());
        cmd.cwd(tmp.path());
        cmd.args(["--sandbox", "read-only", "--ask-for-approval", "on-request"]);
        let (c, p) = controls();
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let received = count.clone();
        let ack = c.ack.clone();
        thread::spawn(move || {
            let _ = c.input.send(Key::Input {
                text: "\x1b[1;1R".into(),
            });
            thread::sleep(Duration::from_secs(3));
            let _ = c.input.send(Key::Size { cols: 99, rows: 32 });
            thread::sleep(Duration::from_secs(2));
            c.stop.store(true, Ordering::Relaxed);
        });
        let result = run_pty(cmd, p, move |bytes| {
            received.fetch_add(bytes.len(), Ordering::Relaxed);
            let _ = ack.try_send(());
            true
        });
        assert_eq!(result, Err("Stopped.".into()));
        assert!(count.load(Ordering::Relaxed) > 100);
    }
    #[test]
    fn four_concurrent_terminals() {
        let jobs: Vec<_> = (0..4).map(|_| thread::spawn(real_conpty)).collect();
        for job in jobs {
            job.join().unwrap();
        }
    }
    #[test]
    fn real_conpty() {
        let mut cmd = CommandBuilder::new(git::binary("git").unwrap());
        cmd.arg("--version");
        let (c, p) = controls();
        let (tx, rx) = mpsc::channel();
        // ConPTY inherits the cursor. In the app xterm.js answers this initial report request.
        c.input
            .send(Key::Input {
                text: "\x1b[1;1R".into(),
            })
            .unwrap();
        c.input.send(Key::Size { cols: 85, rows: 24 }).unwrap();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(12));
            c.stop.store(true, Ordering::Relaxed);
        });
        run_pty(cmd, p, move |b| tx.send(b).is_ok()).unwrap();
        assert!(
            String::from_utf8_lossy(&rx.into_iter().flatten().collect::<Vec<_>>())
                .contains("git version")
        );
    }
}
