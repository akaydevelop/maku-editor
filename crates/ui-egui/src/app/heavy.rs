//! Long file work (opening a project, importing a Premiere Pro project or a batch of media) runs on
//! a worker thread so the window keeps drawing and responding: the session moves to the worker for
//! the one command, a blank stand-in takes its place, and every pass draws a loading screen
//! (what is being opened, a moving bar, the time so far) instead of the panels until the session
//! comes back. Nothing else reads or edits the stand-in: the logic pass waits too.
//!
//! Only commands from the menus, dialogs, drops, Home and the launch take this path. The control
//! channel's `engine.execute` keeps running them in place, so an agent gets the command's own
//! result.
//!
//! Automation ids while loading: `loading` (the screen, its label says what is opening).

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use egui::{Align2, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_engine::Session;
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::theme::Tokens;

type Done = Box<dyn FnOnce(&mut FilmcraftApp, &Result<Value, String>)>;

/// A command running on the worker with the session.
pub(crate) struct HeavyJob {
    /// What the screen says ("Opening project"), translated.
    title: String,
    /// The file name, or how many files.
    detail: String,
    started: Instant,
    rx: Receiver<(Session, Result<Value, String>)>,
    then: Option<Done>,
}

/// The file names in `params` (`path`, or `paths`), for the loading screen.
fn files_of(params: &Value) -> Vec<String> {
    let name = |p: &str| std::path::Path::new(p).file_name().map_or_else(|| p.to_string(), |n| n.to_string_lossy().into_owned());
    paths_of(params).into_iter().map(name).collect()
}

/// Imports of more files than this at once go to the worker.
const MANY_FILES: usize = 12;
/// Files whose import reads a whole other project (and probes all its media).
const PROJECT_EXTENSIONS: [&str; 7] = ["prproj", "aaf", "omf", "xml", "fcpxml", "otio", "edl"];

fn paths_of(params: &Value) -> Vec<&str> {
    match (params.get("path").and_then(Value::as_str), params.get("paths").and_then(Value::as_array)) {
        (Some(p), _) => vec![p],
        (None, Some(a)) => a.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    }
}

/// Whether the menu command `id` with `params` goes to the worker: opening a project, and the
/// imports that take long (another editor's project or timeline, or many files). Importing a
/// few media files is quick and stays in place, its result answered at once.
pub(crate) fn is_heavy(id: &str, params: &Value) -> bool {
    let paths = paths_of(params);
    match id {
        "file.open" | "premiere.import" => !paths.is_empty(),
        "file.import" => {
            paths.len() > MANY_FILES
                || paths.iter().any(|p| std::path::Path::new(p).extension().is_some_and(|e| PROJECT_EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x))))
        }
        _ => false,
    }
}

fn title_of(id: &str) -> String {
    match id {
        "file.open" => tl!("Opening project").to_string(),
        "premiere.import" => tl!("Importing Premiere Pro project").to_string(),
        _ => tl!("Importing").to_string(),
    }
}

/// What a finished job tells the status bar: the error, or what an import brought in.
pub(crate) fn report(app: &mut FilmcraftApp, id: &str, r: &Result<Value, String>) {
    match (id, r) {
        (_, Err(e)) => app.ui.status = e.clone(),
        // a project opened from Home (or at launch) shows in Edit
        ("file.open", Ok(_)) if app.ui.mode == crate::state::Mode::Import => app.ui.mode = crate::state::Mode::Edit,
        ("file.import", Ok(v)) => super::files::show_import_result(app, v),
        ("premiere.import", Ok(v)) => super::files::show_import_result(app, &json!({"documents": [v]})),
        _ => {}
    }
}

impl FilmcraftApp {
    /// Runs the command `id` on the worker with the session; `then` runs on the UI thread with its
    /// result once the session is back. Refused while another one runs.
    pub(crate) fn run_heavy(
        &mut self,
        id: &str,
        params: Value,
        then: impl FnOnce(&mut FilmcraftApp, &Result<Value, String>) + 'static,
    ) -> Result<Value, String> {
        if self.heavy.is_some() {
            return Err(tl!("Another file is still opening; try again when it has finished.").to_string());
        }
        if self.playback.playing {
            self.stop();
        }
        let files = files_of(&params);
        let detail = match files.as_slice() {
            [one] => one.clone(),
            many => tlf!("{n} files", n = many.len()),
        };
        let mut session = std::mem::take(&mut self.session);
        let (tx, rx) = channel();
        let id_owned = id.to_string();
        let spawned = std::thread::Builder::new().name("filmcraft-open".into()).spawn(move || {
            // a panic in the command keeps the session (as the UI pass's own guard does)
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| session.execute(&id_owned, params)));
            let r = match r {
                Ok(r) => r.map_err(|e| e.to_string()),
                Err(_) => Err(crate::crash::take_last().unwrap_or_else(|| "the command stopped with an internal error".into())),
            };
            let _ = tx.send((session, r));
        });
        if let Err(e) = spawned {
            // no thread: the session never left (the closure and its session came back in the error)
            log::warn!("could not start the open worker: {e}");
            return Err(e.to_string());
        }
        self.heavy = Some(HeavyJob { title: title_of(id), detail, started: Instant::now(), rx, then: Some(Box::new(then)) });
        Ok(json!({"background": true}))
    }

    /// Opens the project at `path` on the worker (launch, Open Recent, Home).
    pub fn open_project_in_background(&mut self, path: &str) {
        let r = self.run_heavy("file.open", json!({"path": path}), |app, r| {
            if let Err(e) = r {
                log::error!("{e}");
            }
            report(app, "file.open", r);
        });
        if let Err(e) = r {
            self.ui.status = e;
        }
    }

    /// Opens the project at `path` on the worker, then imports `media` into it (a launch with a
    /// project and media files).
    pub fn open_project_in_background_then_import(&mut self, path: &str, media: Vec<String>) {
        let r = self.run_heavy("file.open", json!({"path": path}), move |app, r| {
            report(app, "file.open", r);
            if !media.is_empty() {
                app.import_in_background(media);
            }
        });
        if let Err(e) = r {
            self.ui.status = e;
        }
    }

    /// Imports `paths` on the worker (a launch with media files).
    pub fn import_in_background(&mut self, paths: Vec<String>) {
        if let Err(e) = self.run_heavy("file.import", json!({"paths": paths}), |app, r| report(app, "file.import", r)) {
            self.ui.status = e;
        }
    }

    /// Takes the session back when the worker is done and runs the job's follow-up. `true` while
    /// it still runs.
    pub(crate) fn poll_heavy(&mut self) -> bool {
        let Some(job) = self.heavy.as_mut() else { return false };
        match job.rx.try_recv() {
            Err(TryRecvError::Empty) => true,
            Ok((session, r)) => {
                self.session = session;
                let then = self.heavy.take().and_then(|mut j| j.then.take());
                if let Some(then) = then {
                    then(self, &r);
                }
                false
            }
            Err(TryRecvError::Disconnected) => {
                // the worker ended without handing the session back (it cannot unwind past the
                // guard, so this is a killed thread): keep going with the stand-in, and say so
                self.heavy = None;
                self.ui.status = tl!("Opening stopped unexpectedly; the project was not opened.").to_string();
                false
            }
        }
    }

    /// Whether a project opening or import runs on the worker.
    pub fn busy(&self) -> bool {
        self.heavy.is_some()
    }

    /// Waits for the worker's command (if one runs), takes the session back and runs its
    /// follow-up (tests and scripted runs that need the result before going on).
    pub fn wait_for_background(&mut self) {
        let Some(job) = self.heavy.as_mut() else { return };
        match job.rx.recv() {
            Ok((session, r)) => {
                self.session = session;
                let then = self.heavy.take().and_then(|mut j| j.then.take());
                if let Some(then) = then {
                    then(self, &r);
                }
            }
            Err(_) => {
                self.heavy = None;
            }
        }
    }

    /// Before the app exits: wait for the worker so the session (and its recovery journal) is
    /// shut down, not the stand-in.
    pub(crate) fn finish_heavy_blocking(&mut self) {
        if let Some(job) = self.heavy.take()
            && let Ok((session, _)) = job.rx.recv()
        {
            self.session = session;
        }
    }

    /// The loading screen over the whole window.
    pub(crate) fn heavy_screen(&mut self, ui: &mut egui::Ui) {
        let Some(job) = self.heavy.as_ref() else { return };
        let t = self.tokens;
        let rect = ui.max_rect();
        let p = ui.painter();
        p.rect_filled(rect, 0.0, t.app_bg);
        let card = Rect::from_center_size(rect.center(), vec2(440.0_f32.min(rect.width() - 32.0).max(200.0), 168.0));
        p.rect(card, 10.0, t.panel_bg, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
        let time = ui.input(|i| i.time);
        // spinner: an arc turning
        let c = pos2(card.left() + 40.0, card.top() + 44.0);
        let start = (time * 4.0) as f32;
        let pts: Vec<_> = (0..=24).map(|i| start + i as f32 / 24.0 * 4.4).map(|a| c + 13.0 * vec2(a.cos(), a.sin())).collect();
        p.circle_stroke(c, 13.0, Stroke::new(3.0, t.control_well));
        p.add(egui::Shape::line(pts, Stroke::new(3.0, t.accent)));
        let text_x = card.left() + 70.0;
        p.text(pos2(text_x, card.top() + 34.0), Align2::LEFT_CENTER, &job.title, Tokens::semibold(16.0), t.text);
        let detail = p.layout(job.detail.clone(), Tokens::ui(12.5), t.text_dim, card.right() - text_x - 20.0);
        let detail_h = detail.size().y.min(34.0);
        p.with_clip_rect(Rect::from_min_size(pos2(text_x, card.top() + 48.0), vec2(card.right() - text_x - 20.0, detail_h))).galley(
            pos2(text_x, card.top() + 48.0),
            detail,
            t.text_dim,
        );
        // indeterminate bar
        let bar = Rect::from_min_size(pos2(card.left() + 24.0, card.bottom() - 62.0), vec2(card.width() - 48.0, 6.0));
        p.rect_filled(bar, 3.0, t.control_well);
        let w = bar.width() * 0.3;
        let u = ((time * 0.7) % 1.0) as f32;
        let x0 = bar.left() - w + u * (bar.width() + w);
        let seg = Rect::from_min_max(pos2(x0.max(bar.left()), bar.top()), pos2((x0 + w).min(bar.right()), bar.bottom()));
        if seg.width() > 0.0 {
            p.rect_filled(seg, 3.0, t.accent);
        }
        let secs = job.started.elapsed().as_secs();
        let note = if secs < 2 {
            tl!("FilmCraft keeps responding while it works.").to_string()
        } else {
            tlf!("{s} s — FilmCraft keeps responding while it works.", s = secs)
        };
        p.text(pos2(card.left() + 24.0, card.bottom() - 32.0), Align2::LEFT_CENTER, note, Tokens::ui(11.5), t.text_faint);
        let label = format!("{} — {}", job.title, job.detail);
        let r = ui.interact(card, egui::Id::unique("heavy-loading"), Sense::hover());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, false, label.clone()));
        self.auto.add("loading", card, &label);
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    }
}
