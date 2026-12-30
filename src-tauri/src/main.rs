#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod artifacts;
mod chat;
mod checks;
mod git;
mod kev;
mod profiles;
mod quota;
mod review;
mod routing;
mod runner;
mod state;
mod updates;
type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
mod commands;
mod core;
#[cfg(feature = "webview")]
mod webview;
#[cfg(feature = "webview")]
use tauri::AppHandle;
#[cfg(not(feature = "webview"))]
mod native;
#[cfg(not(feature = "webview"))]
use native::AppHandle;

fn profile_lock(dir: &std::path::Path) -> Result<std::fs::File> {
    let f = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(dir.join("desktop.lock"))
        .map_err(err)?;
    f.try_lock().map_err(|_| {
        "This Prism profile is already open. Close the other window before reopening it."
            .to_string()
    })?;
    Ok(f)
}

fn main() {
    #[cfg(not(feature = "webview"))]
    if std::env::args().nth(1).as_deref() == Some("--finish-upgrade") {
        if let Err(e) = updates::portable::finish(&std::env::args().nth(2).unwrap_or_default()) {
            rfd::MessageDialog::new()
                .set_title("Prism update")
                .set_description(e)
                .show();
        }
        return;
    }
    #[cfg(feature = "webview")]
    webview::run();
    #[cfg(not(feature = "webview"))]
    if let Err(e) = native::run() {
        eprintln!("{e}");
        rfd::MessageDialog::new()
            .set_title("Prism")
            .set_description(e)
            .show();
    }
}
