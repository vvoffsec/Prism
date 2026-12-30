#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod checks;
mod git;
mod runner;
mod state;
type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
mod commands;
mod core;
use commands::{act, connect, snapshot, terminal};
use core::{Core, Host};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tauri::Manager;
fn main() {
    tauri::Builder::default()
 .plugin(tauri_plugin_single_instance::init(|app,_,_|{if let Some(w)=app.get_webview_window("main"){let _=w.unminimize();let _=w.set_focus();}}))
 .setup(|app|{
   let dir=app.path().app_local_data_dir()?;
   std::fs::create_dir_all(dir.join("wt"))?;
   let dir=dunce::canonicalize(dir)?;
   let db=state::Db::open(&dir).map_err(std::io::Error::other)?;
   db.save(&dir).map_err(std::io::Error::other)?;
   let core=Arc::new(Core{dir,app:app.handle().clone(),db:Mutex::new(db),active:Mutex::new(HashMap::new()),stream:Mutex::new(None),git:Mutex::new(()),queue:Mutex::new(()),checking:Mutex::new(())});
   app.manage(core.clone());
   core.releases();
   Ok(())
 })
 .on_window_event(|window,event|{
    if let tauri::WindowEvent::CloseRequested{api,..}=event{
      let host=window.state::<Host>();
      if !host.active.lock().unwrap().is_empty(){
        api.prevent_close();
        if rfd::MessageDialog::new().set_title("Quit Prism?").set_description("Stop all live threads and keep their worktrees? Queued work will be paused.").set_buttons(rfd::MessageButtons::YesNo).show()==rfd::MessageDialogResult::Yes{
          let core=host.inner().clone();
          let _=core.change(|d|{for j in &mut d.jobs{if j.state=="Queued"{j.state="Held".into();j.detail="Paused on close".into();}}Ok(())});
          for c in core.active.lock().unwrap().values(){c.stop.store(true,std::sync::atomic::Ordering::Relaxed);}
          std::thread::spawn(move||{while !core.active.lock().unwrap().is_empty(){std::thread::sleep(std::time::Duration::from_millis(100))}core.app.exit(0);});
        }
      }
    }
 })
 .invoke_handler(tauri::generate_handler![act,snapshot,connect,terminal])
 .run(tauri::generate_context!()).expect("Unable to open Prism");
}
