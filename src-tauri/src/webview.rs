use super::*;
use crate::commands::{act, conversation, snapshot};
use crate::core::{Core, Host};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tauri::Manager;

fn setup(app: &mut tauri::App) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let dir = app.path().app_local_data_dir()?;
    std::fs::create_dir_all(dir.join("wt"))?;
    let dir = dunce::canonicalize(dir)?;
    app.manage(crate::profile_lock(&dir).map_err(std::io::Error::other)?);
    let db = state::Db::open(&dir).map_err(std::io::Error::other)?;
    db.save(&dir).map_err(std::io::Error::other)?;
    let core = Arc::new(Core {
        dir,
        app: app.handle().clone(),
        db: Mutex::new(db),
        active: Mutex::new(HashMap::new()),
        git: Mutex::new(()),
        queue: Mutex::new(()),
        checking: Mutex::new(()),
    });
    app.manage(core.clone());
    core.releases();
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(5));
        let _ = core.maintain();
        let at = state::now();
        if core.db.lock().is_ok_and(|db| db.due(at)) {
            if let Err(e) = core
                .change(|db| {
                    db.wake(at);
                    Ok(())
                })
                .and_then(|_| core.pump())
            {
                use tauri::Emitter;
                let _ = core.app.emit("fault", e);
            }
        }
    });
    Ok(())
}
fn close(window: &tauri::Window, event: &tauri::WindowEvent) {
    let tauri::WindowEvent::CloseRequested { api, .. } = event else {
        return;
    };
    let core = window.state::<Host>().inner().clone();
    if core.active.lock().unwrap().is_empty() {
        return;
    }
    api.prevent_close();
    let decision = rfd::MessageDialog::new()
        .set_title("Quit Prism?")
        .set_description("Stop running tasks and keep their worktrees? Queued work will be paused.")
        .set_buttons(rfd::MessageButtons::YesNo)
        .show();
    if decision != rfd::MessageDialogResult::Yes {
        return;
    }
    std::thread::spawn(move || {
        let _guard = core.queue.lock().unwrap();
        let _ = core.change(|d| {
            for j in &mut d.jobs {
                if j.state == "Queued" {
                    j.state = "Held".into();
                    j.detail = "Paused on close".into();
                }
            }
            Ok(())
        });
        for c in core.active.lock().unwrap().values() {
            c.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        while !core.active.lock().unwrap().is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        core.app.exit(0);
    });
}
#[tauri::command]
async fn memory_hint(window: tauri::WebviewWindow, idle: bool) -> Result<()> {
    #[cfg(windows)]
    {
        let (tx, mut rx) = tauri::async_runtime::channel(1);
        window
            .with_webview(move |view| {
                let result = prism_webview_memory::set_idle(&view.controller(), idle);
                let _ = tx.try_send(result.map_err(err));
            })
            .map_err(err)?;
        rx.recv().await.ok_or("WebView closed")??;
    }
    #[cfg(not(windows))]
    let _ = (window, idle);
    Ok(())
}

pub fn run() {
    let single = tauri_plugin_single_instance::init(|app, _, _| {
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.unminimize();
            let _ = w.set_focus();
        }
    });
    tauri::Builder::default()
        .plugin(single)
        .setup(setup)
        .on_window_event(close)
        .invoke_handler(tauri::generate_handler![
            act,
            snapshot,
            conversation,
            commands::preview,
            memory_hint
        ])
        .run(tauri::generate_context!())
        .expect("Unable to open Prism");
}
