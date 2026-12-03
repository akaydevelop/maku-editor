//! DownFlow panel: brings downloads from the DownFlow app on this computer into the project.
//! DownFlow queues each finished download in `%LOCALAPPDATA%\DownFlow\premiere_queue.json`
//! (`[{"id", "paths": [..], "bin"?, "insert_timeline"?}]`). While the panel is in the dock the
//! queue is read about once a second; the first entry's files that still exist are imported
//! (`file.import`) into a bin of the entry's name (default "DownFlow", made with `file.newBin`),
//! placed at the playhead on V1 when DownFlow asks for it (`timeline.place`, insert), and the
//! entry is taken off the queue, re-reading the file so entries DownFlow added meanwhile stay.
//!
//! Automation ids: `downflow.check` (Check Queue Now).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use egui::{Rect, vec2};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::dock::PanelKind;

const POLL: Duration = Duration::from_millis(900);
const RETRY: Duration = Duration::from_secs(5);
const LOG_LINES: usize = 200;

#[derive(Default)]
struct State {
    next: Option<Instant>,
    log: Vec<String>,
    status: String,
}

type Shared = Arc<Mutex<State>>;

fn shared(ctx: &egui::Context) -> Shared {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Shared>(egui::Id::unique("downflow-state")).clone())
}

/// `%LOCALAPPDATA%\DownFlow\premiere_queue.json`.
fn queue_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("DownFlow").join("premiere_queue.json"))
}

fn read_queue(path: &PathBuf) -> Vec<Value> {
    let Ok(raw) = std::fs::read_to_string(path) else { return Vec::new() };
    let raw = raw.trim().trim_start_matches('\u{feff}');
    if raw.is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Value>(raw).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

/// Takes entry `id` off the queue, keeping whatever else is in the file now.
fn remove_from_queue(path: &PathBuf, id: &Value) {
    let rest: Vec<Value> = read_queue(path).into_iter().filter(|it| it.get("id") != Some(id)).collect();
    if let Ok(text) = serde_json::to_string_pretty(&rest) {
        let _ = std::fs::write(path, text);
    }
}

/// Newest first.
fn log(st: &mut State, msg: String) {
    st.log.insert(0, msg);
    st.log.truncate(LOG_LINES);
}

/// The root bin called `name`, made when there is none.
fn find_or_make_bin(app: &mut FilmcraftApp, name: &str) -> Result<u64, String> {
    let found = app.session.project.root.children.iter().find_map(|e| match e {
        filmcraft_project::BinEntry::Bin(b) if b.name == name => Some(b.id.0),
        _ => None,
    });
    if let Some(id) = found {
        return Ok(id);
    }
    let r = app.session.execute("file.newBin", json!({"name": name})).map_err(|e| e.to_string())?;
    r["bin"].as_u64().ok_or_else(|| "file.newBin gave no bin".to_string())
}

/// Imports the queue's first entry. `Err` keeps it queued and retries later.
fn import_entry(app: &mut FilmcraftApp, entry: &Value) -> Result<String, String> {
    let paths: Vec<String> = entry["paths"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let existing: Vec<String> = paths.iter().filter(|p| std::path::Path::new(p).exists()).cloned().collect();
    let missing = paths.len() - existing.len();
    if existing.is_empty() {
        return Ok(tlf!("Skipped {n} missing file(s)", n = missing));
    }
    let bin_name = entry["bin"].as_str().filter(|b| !b.trim().is_empty()).unwrap_or("DownFlow").to_string();
    let bin = find_or_make_bin(app, &bin_name)?;
    let r = app.session.execute("file.import", json!({"paths": existing, "bin": bin})).map_err(|e| e.to_string())?;
    let items: Vec<u64> = r["items"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
    let mut msg = tlf!("Imported {n} file(s) into {bin}", n = items.len(), bin = bin_name);
    if missing > 0 {
        msg.push_str(&tlf!(" ({n} missing skipped)", n = missing));
    }
    if entry["insert_timeline"].as_bool().unwrap_or(false) && app.session.active_sequence().is_some() && !items.is_empty() {
        match app.session.execute("timeline.place", json!({"items": items, "track": "V1", "insert": true})) {
            Ok(_) => msg.push_str(tl!(", inserted at the playhead")),
            Err(e) => msg.push_str(&tlf!(", not inserted: {e}", e = e)),
        }
    }
    Ok(msg)
}

/// Runs the queue while the panel is in the dock (shown or not), as DownFlow's own bridge did.
pub fn poll(app: &mut FilmcraftApp, ctx: &egui::Context) {
    if !app.ui.dock.contains(&PanelKind::DownFlow) {
        return;
    }
    let st = shared(ctx);
    let due = st.lock().unwrap_or_else(PoisonError::into_inner).next.is_none_or(|n| Instant::now() >= n);
    if due {
        check(app, &st);
    }
    ctx.request_repaint_after(POLL);
}

fn check(app: &mut FilmcraftApp, st: &Shared) {
    let mut next = POLL;
    let Some(path) = queue_path() else {
        let mut s = st.lock().unwrap_or_else(PoisonError::into_inner);
        s.status = tl!("No LOCALAPPDATA folder").to_string();
        s.next = Some(Instant::now() + RETRY);
        return;
    };
    if let Some(entry) = read_queue(&path).into_iter().next() {
        let id = entry.get("id").cloned().unwrap_or(Value::Null);
        let result = import_entry(app, &entry);
        let mut s = st.lock().unwrap_or_else(PoisonError::into_inner);
        match result {
            Ok(msg) => {
                remove_from_queue(&path, &id);
                log(&mut s, msg);
                s.status = tl!("Listening").to_string();
            }
            Err(e) => {
                log(&mut s, tlf!("Waiting: {e}", e = e));
                s.status = tl!("Waiting to import").to_string();
                next = RETRY;
            }
        }
    } else {
        let mut s = st.lock().unwrap_or_else(PoisonError::into_inner);
        if s.status.is_empty() {
            s.status = tl!("Listening").to_string();
        }
    }
    st.lock().unwrap_or_else(PoisonError::into_inner).next = Some(Instant::now() + next);
}

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    let st = shared(ui.ctx());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(10.0, 8.0))).id_salt("downflow-panel"));
    let ui = &mut child;
    let (status, lines) = {
        let s = st.lock().unwrap_or_else(PoisonError::into_inner);
        (s.status.clone(), s.log.clone())
    };
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("DownFlow").strong().color(t.text));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(egui::RichText::new(if status.is_empty() { tl!("Starting…").to_string() } else { status }).color(t.accent).size(11.0));
        });
    });
    ui.label(
        egui::RichText::new(match queue_path() {
            Some(p) => tlf!("Watching {path}", path = p.display()),
            None => tl!("No LOCALAPPDATA folder").to_string(),
        })
        .color(t.text_faint)
        .size(10.0),
    );
    ui.add_space(6.0);
    let check_h = 26.0;
    let log_h = (ui.available_height() - check_h - 10.0).max(40.0);
    egui::Frame::new().fill(t.control_well).stroke(egui::Stroke::new(1.0, t.separator)).corner_radius(6.0).inner_margin(6.0).show(ui, |ui| {
        ui.set_min_height(log_h);
        egui::ScrollArea::vertical().id_salt("downflow-log").max_height(log_h).auto_shrink([false, false]).show(ui, |ui| {
            if lines.is_empty() {
                ui.label(egui::RichText::new(tl!("Waiting for downloads from DownFlow…")).color(t.text_dim).monospace().size(11.0));
            }
            for l in &lines {
                ui.label(egui::RichText::new(l).color(t.text_dim).monospace().size(11.0));
            }
        });
    });
    ui.add_space(6.0);
    let r = ui.add_sized([ui.available_width(), check_h], egui::Button::new(tl!("Check Queue Now")));
    app.auto.add("downflow.check", r.rect, tl!("Check Queue Now"));
    if r.clicked() {
        check(app, &st);
    }
}
