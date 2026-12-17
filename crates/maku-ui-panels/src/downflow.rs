//! DownFlow panel: brings downloads from the DownFlow app on this computer into the project.
//! DownFlow queues each finished download in `%LOCALAPPDATA%\DownFlow\premiere_queue.json`
//! (`[{"id", "paths": [..], "bin"?, "insert_timeline"?}]`). While the panel is in the dock the
//! queue is read about once a second; the first entry's files that still exist are imported
//! (`file.import`) into a bin of the entry's name (default "DownFlow", made with `file.newBin`),
//! placed at the playhead on V1 when DownFlow asks for it (`timeline.place`, insert), and the
//! entry is taken off the queue, re-reading the file so entries DownFlow added meanwhile stay.
//!
//! Automation ids: `downflow.check` (Check Queue Now).

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use egui::{Rect, pos2, vec2};
use serde_json::{Value, json};

use crate::MakuPanelHost;

const POLL: Duration = Duration::from_millis(900);
const RETRY: Duration = Duration::from_secs(5);
const LOG_LINES: usize = 200;

#[derive(Default)]
struct State {
    next: Option<Instant>,
    pending: Option<Receiver<Option<Value>>>,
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

fn read_queue(path: &Path) -> Vec<Value> {
    let Ok(raw) = std::fs::read_to_string(path) else { return Vec::new() };
    let raw = raw.trim().trim_start_matches('\u{feff}');
    if raw.is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Value>(raw).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

/// Takes `entry` off the queue, keeping whatever else is in the file now. Handles entries that omit
/// `"id"` (or have `"id": null`) without looping forever.
fn remove_from_queue(path: &Path, entry: &Value) {
    let mut removed_one = false;
    let id = entry.get("id").filter(|v| !v.is_null());
    let rest: Vec<Value> = read_queue(path)
        .into_iter()
        .filter(|it| {
            if let Some(id) = id {
                it.get("id") != Some(id)
            } else if !removed_one && it == entry {
                removed_one = true;
                false
            } else {
                true
            }
        })
        .collect();
    if let Ok(text) = serde_json::to_string_pretty(&rest) {
        let _ = filmcraft_format::atomic_write(path, text.as_bytes());
    }
}

fn is_audio_path(p: &str) -> bool {
    Path::new(p)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "wav" | "mp3" | "aac" | "aif" | "aiff" | "flac" | "m4a" | "ogg" | "opus" | "wma"))
}

/// Newest first.
fn log(st: &mut State, msg: String) {
    st.log.insert(0, msg);
    st.log.truncate(LOG_LINES);
}

/// The root bin called `name`, made when there is none.
fn find_or_make_bin(app: &mut impl MakuPanelHost, name: &str) -> Result<u64, String> {
    let found = app.session().project.root.children.iter().find_map(|e| match e {
        filmcraft_project::BinEntry::Bin(b) if b.name == name => Some(b.id.0),
        _ => None,
    });
    if let Some(id) = found {
        return Ok(id);
    }
    let r = app.session_mut().execute("file.newBin", json!({"name": name})).map_err(|e| e.to_string())?;
    r["bin"].as_u64().ok_or_else(|| "file.newBin gave no bin".to_string())
}

/// Imports the queue's first entry in one undo step. `Err` keeps it queued and retries later.
fn import_entry(app: &mut impl MakuPanelHost, entry: &Value) -> Result<String, String> {
    let paths: Vec<String> = entry["paths"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let existing: Vec<String> = paths.iter().filter(|p| Path::new(p).exists()).cloned().collect();
    let missing = paths.len() - existing.len();
    if existing.is_empty() {
        return Ok(tlf!("Skipped {n} missing file(s)", n = missing));
    }
    let audio_only = existing.iter().all(|p| is_audio_path(p));
    let bin_name = entry["bin"].as_str().filter(|b| !b.trim().is_empty()).unwrap_or("DownFlow").to_string();
    app.session_mut().begin_undo_group(Some("DownFlow Import".into()));
    let outcome = (|| -> Result<String, String> {
        let bin = find_or_make_bin(app, &bin_name)?;
        let r = app.session_mut().execute("file.import", json!({"paths": existing, "bin": bin})).map_err(|e| e.to_string())?;
        let items: Vec<u64> = r["items"].as_array().map(|a| a.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
        let mut msg = tlf!("Imported {n} file(s) into {bin}", n = items.len(), bin = bin_name);
        if missing > 0 {
            msg.push_str(&tlf!(" ({n} missing skipped)", n = missing));
        }
        if entry["insert_timeline"].as_bool().unwrap_or(false) && app.session().active_sequence().is_some() && !items.is_empty() {
            let track = if audio_only { "A1" } else { "V1" };
            match app.session_mut().execute("timeline.place", json!({"items": items, "track": track, "insert": true})) {
                Ok(_) => msg.push_str(tl!(", inserted at the playhead")),
                Err(e) => msg.push_str(&tlf!(", not inserted: {e}", e = e)),
            }
        }
        Ok(msg)
    })();
    let _ = app.session_mut().end_undo_group(outcome.is_err());
    outcome
}

/// Runs the queue while the panel is in the dock (shown or not), as DownFlow's own bridge did.
pub fn poll(app: &mut impl MakuPanelHost, ctx: &egui::Context) {
    let st = shared(ctx);
    let ready_entry = {
        let mut s = st.lock().unwrap_or_else(PoisonError::into_inner);
        match s.pending.as_ref().map(Receiver::try_recv) {
            Some(Err(TryRecvError::Empty)) => {
                ctx.request_repaint_after(Duration::from_millis(150));
                return;
            }
            Some(Err(TryRecvError::Disconnected)) => {
                s.pending = None;
                s.next = Some(Instant::now() + RETRY);
                None
            }
            Some(Ok(entry)) => {
                s.pending = None;
                Some(entry)
            }
            None => None,
        }
    };
    if let Some(entry_opt) = ready_entry {
        finish_check(app, &st, entry_opt);
        ctx.request_repaint_after(POLL);
        return;
    }
    let due = {
        let s = st.lock().unwrap_or_else(PoisonError::into_inner);
        s.pending.is_none() && s.next.is_none_or(|n| Instant::now() >= n)
    };
    if due {
        start_check(&st, ctx);
    }
    ctx.request_repaint_after(POLL);
}

fn start_check(st: &Shared, ctx: &egui::Context) {
    let Some(path) = queue_path() else {
        let mut s = st.lock().unwrap_or_else(PoisonError::into_inner);
        s.status = tl!("No LOCALAPPDATA folder").to_string();
        s.next = Some(Instant::now() + RETRY);
        return;
    };
    let (tx, rx) = channel();
    let ctx2 = ctx.clone();
    #[cfg(not(target_arch = "wasm32"))]
    let spawned = std::thread::Builder::new().name("downflow-poll".into()).spawn(move || {
        let entry = read_queue(&path).into_iter().next();
        let _ = tx.send(entry);
        ctx2.request_repaint();
    });
    #[cfg(target_arch = "wasm32")]
    let spawned: Result<(), std::io::Error> = {
        let _ = tx.send(None);
        Ok(())
    };
    let mut s = st.lock().unwrap_or_else(PoisonError::into_inner);
    if spawned.is_ok() {
        s.pending = Some(rx);
    } else {
        s.next = Some(Instant::now() + RETRY);
    }
}

fn finish_check(app: &mut impl MakuPanelHost, st: &Shared, entry: Option<Value>) {
    let mut next = POLL;
    if let Some(entry) = entry {
        let result = import_entry(app, &entry);
        let mut s = st.lock().unwrap_or_else(PoisonError::into_inner);
        match result {
            Ok(msg) => {
                if let Some(path) = queue_path() {
                    remove_from_queue(&path, &entry);
                }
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

fn check(app: &mut impl MakuPanelHost, st: &Shared) {
    let Some(path) = queue_path() else {
        let mut s = st.lock().unwrap_or_else(PoisonError::into_inner);
        s.status = tl!("No LOCALAPPDATA folder").to_string();
        s.next = Some(Instant::now() + RETRY);
        return;
    };
    let entry = read_queue(&path).into_iter().next();
    finish_check(app, st, entry);
}

pub fn show(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens();
    let st = shared(ui.ctx());
    let inner = rect.shrink2(vec2(10.0, 8.0));
    let inner = Rect::from_min_size(inner.min, inner.size().max(vec2(0.0, 0.0)));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner).id_salt("downflow-panel"));
    let ui = &mut child;
    let (status, lines) = {
        let s = st.lock().unwrap_or_else(PoisonError::into_inner);
        (s.status.clone(), s.log.clone())
    };
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("DownFlow").strong().color(t.text));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let text = if status.is_empty() { tl!("Starting…").to_string() } else { status };
            ui.add(egui::Label::new(egui::RichText::new(text).color(t.accent).size(11.0)).truncate());
        });
    });
    let (watch_text, full_path) = match queue_path() {
        Some(p) => {
            let full = p.display().to_string();
            (tlf!("Watching {path}", path = full), Some(full))
        }
        None => (tl!("No LOCALAPPDATA folder").to_string(), None),
    };
    let watch_resp = ui.add(egui::Label::new(egui::RichText::new(watch_text).color(t.text_faint).size(10.0)).truncate());
    if let Some(full) = full_path {
        watch_resp.on_hover_text(full);
    }
    ui.add_space(6.0);
    let avail = ui.available_rect_before_wrap();
    let avail = Rect::from_min_size(avail.min, avail.size().max(vec2(0.0, 0.0)));
    let check_h = 26.0;
    let gap = 6.0;
    let btn_top = (avail.bottom() - check_h).max(avail.top());
    let button_rect = Rect::from_min_max(pos2(avail.left(), btn_top), pos2(avail.right(), avail.bottom().max(btn_top)));
    let log_bottom = (button_rect.top() - gap).max(avail.top());
    let log_rect = Rect::from_min_max(avail.min, pos2(avail.right(), log_bottom));
    if log_rect.width() >= 20.0 && log_rect.height() >= 20.0 {
        let mut log_ui = ui.new_child(egui::UiBuilder::new().max_rect(log_rect).id_salt("downflow-log-box"));
        egui::Frame::new().fill(t.control_well).stroke(egui::Stroke::new(1.0, t.separator)).corner_radius(8.0).inner_margin(6.0).show(&mut log_ui, |ui| {
            let inner_h = ui.available_height().max(1.0);
            ui.set_min_size(vec2(ui.available_width().max(1.0), inner_h));
            egui::ScrollArea::vertical().id_salt("downflow-log").max_height(inner_h).auto_shrink([false, false]).show(ui, |ui| {
                if lines.is_empty() {
                    ui.label(egui::RichText::new(tl!("Waiting for downloads from DownFlow…")).color(t.text_dim).monospace().size(11.0));
                }
                for l in &lines {
                    ui.label(egui::RichText::new(l).color(t.text_dim).monospace().size(11.0));
                }
            });
        });
    }
    if button_rect.width() >= 1.0 && button_rect.height() >= 1.0 {
        let mut btn_ui = ui.new_child(egui::UiBuilder::new().max_rect(button_rect).id_salt("downflow-btn-box"));
        let r = btn_ui.add_sized([button_rect.width(), button_rect.height()], egui::Button::new(tl!("Check Queue Now")));
        app.auto_mut().add("downflow.check", r.rect, tl!("Check Queue Now"));
        if r.clicked() {
            check(app, &st);
        }
    }
}
