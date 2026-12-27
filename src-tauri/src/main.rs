#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod engine;

use std::{fs, path::{Path, PathBuf}, process::Command, sync::{atomic::{AtomicBool, Ordering}, mpsc, Arc}};
use tauri::{Manager, State, WebviewWindow};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use wf_core::Slot;

struct App { tx: mpsc::Sender<engine::Job>, stop: Arc<AtomicBool>, models: PathBuf }

const SLOTS: [Slot; 3] = [Slot::Orchestrator, Slot::Coder, Slot::Backup];

fn walk(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            if depth > 0 { walk(&p, depth - 1, out); }
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("gguf")) {
            out.push(p);
        }
    }
}

/// Every .gguf in the app folder first, then the usual places people download models to.
fn all_files(app: &App) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk(&app.models, 3, &mut out);
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        for sub in ["Downloads", "Documents", "models", ".lmstudio/models", ".cache/lm-studio/models"] {
            walk(&home.join(sub), 3, &mut out);
        }
    }
    out
}

fn saved(app: &App, slot: Slot) -> PathBuf {
    app.models.with_file_name(format!("{slot:?}.path"))
}

/// A file the user chose wins, whatever its name; otherwise guess from the filename.
fn find(app: &App, slot: Slot, files: &[PathBuf]) -> Option<PathBuf> {
    if let Ok(text) = fs::read_to_string(saved(app, slot)) {
        let p = PathBuf::from(text.trim());
        if wf_core::valid_gguf(&p) { return Some(p); }
    }
    files.iter().find(|p| {
        p.file_name().and_then(|n| n.to_str()).and_then(wf_core::detect) == Some(slot) && wf_core::valid_gguf(p)
    }).cloned()
}

/// Runs the bundled Windows helper for the file picker and UI Automation actions.
fn helper(app: &App, op: &str, arg: &str) -> Result<String, String> {
    let script = app.models.with_file_name("act.ps1");
    fs::write(&script, include_str!("act.ps1")).map_err(|e| e.to_string())?;
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File"]).arg(script)
        .env("WF_OP", op).env("WF_ARG", arg);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).chars().take(300).collect())
    }
}

#[tauri::command(async)]
fn scan(app: State<App>) -> Result<(String, Vec<(Slot, Option<String>)>, Vec<String>), String> {
    let files = all_files(&app);
    let slots = SLOTS.into_iter()
        .map(|s| (s, find(&app, s, &files).map(|p| p.display().to_string())))
        .collect();
    let rejected = files.iter().filter_map(|p| {
        let name = p.file_name()?.to_str()?;
        if !wf_core::valid_gguf(p) { Some(format!("{}: broken or unfinished file", p.display())) }
        else if wf_core::detect(name).is_none() { Some(format!("{}: name not recognised, use Choose file", p.display())) }
        else { None }
    }).take(10).collect();
    Ok((app.models.display().to_string(), slots, rejected))
}

#[tauri::command(async)]
fn choose(app: State<App>, slot: String) -> Result<(), String> {
    let slot = slot_of(&slot);
    let path = helper(&app, "pick", "")?;
    if path.is_empty() { return Ok(()); }
    if !wf_core::valid_gguf(Path::new(&path)) { return Err("That file is not a GGUF model".into()); }
    fs::write(saved(&app, slot), path).map_err(|e| e.to_string())
}

#[tauri::command(async)]
fn act(app: State<App>, window: WebviewWindow, op: String, arg: String) -> Result<String, String> {
    if op == "pick" { return Err("Unknown command".into()); }
    // Get out of the way so the target window has focus.
    let _ = window.minimize();
    std::thread::sleep(std::time::Duration::from_millis(600));
    let result = helper(&app, &op, &arg);
    let _ = window.unminimize();
    result
}

fn slot_of(name: &str) -> Slot {
    match name { "coder" => Slot::Coder, "backup" => Slot::Backup, _ => Slot::Orchestrator }
}

// Async so that copying a multi-gigabyte file does not freeze the window.
#[tauri::command(async)]
fn import_model(app: State<App>, path: PathBuf) -> Result<(), String> {
    let name = path.file_name().ok_or("Not a file")?;
    if !wf_core::valid_gguf(&path) { return Err("Not a valid GGUF file".into()); }
    let target = app.models.join(name);
    if target.exists() { return Err("A model with this name is already imported".into()); }
    let part = target.with_extension("part");
    fs::copy(&path, &part).and_then(|_| fs::rename(&part, &target)).map_err(|e| {
        let _ = fs::remove_file(&part);
        format!("Import failed: {e}")
    })
}

#[tauri::command]
fn parse_command(text: String) -> Option<Slot> { wf_core::command(&text) }

#[tauri::command(async)]
fn send(app: State<App>, mode: String, messages: Vec<engine::Msg>) -> Result<(), String> {
    let slot = slot_of(&mode);
    let path = find(&app, slot, &all_files(&app)).ok_or(format!("No valid {slot:?} model in {}", app.models.display()))?;
    app.stop.store(false, Ordering::SeqCst);
    app.tx.send(engine::Job { slot, path, messages }).map_err(|_| "Engine is not running. Restart the app.".into())
}

#[tauri::command]
fn stop(app: State<App>) { app.stop.store(true, Ordering::SeqCst); }

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().with_handler(|app, _, event| {
            if event.state() == ShortcutState::Pressed {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.unminimize();
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
        }).build())
        .setup(|app| {
            let models = app.path().data_dir()?.join("WaterFlow").join("models");
            fs::create_dir_all(&models)?;
            let (tx, rx) = mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let (handle, flag) = (app.handle().clone(), stop.clone());
            std::thread::spawn(move || engine::run(rx, handle, flag));
            app.manage(App { tx, stop, models });
            // Another program may own the hotkey; the app still works without it.
            if let Err(e) = app.global_shortcut().register("ctrl+alt+space") { eprintln!("hotkey: {e}"); }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![scan, choose, act, import_model, parse_command, send, stop])
        .run(tauri::generate_context!())
        .expect("failed to run Water Flow");
}
