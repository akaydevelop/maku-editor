//! Long file work (opening a project, importing a Premiere Pro project or a batch of media) runs on
//! a worker thread so the window keeps drawing and responding: the session moves to the worker for
//! the one command, a blank stand-in takes its place, and every pass draws a loading screen
//! (what is being opened, live stage and progress bar, the time so far) instead of the panels
//! until the session comes back. Nothing else reads or edits the stand-in: the logic pass waits too.
//!
//! For `file.open`, the worker also pre-indexes online file-backed media used in the active
//! sequence while reporting real byte-level progress (e.g. multi-GB Matroska recordings). The user
//! can click "Open now" to skip remaining pre-indexing and enter the editor immediately while
//! media loads asynchronously in the background.
//!
//! Only commands from the menus, dialogs, drops, Home and the launch take this path. The control
//! channel's `engine.execute` keeps running them in place, so an agent gets the command's own
//! result.
//!
//! Automation ids while loading: `loading` (the screen, its label says what is opening),
//! `loading.skip` (the "Open now" button when media pre-indexing is running).

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Align2, Color32, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_engine::Session;
use filmcraft_project::{ItemId, MediaRef};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::theme::Tokens;

type Done = Box<dyn FnOnce(&mut FilmcraftApp, &Result<Value, String>)>;

/// Live progress reported by the `filmcraft-open` worker thread and read by `heavy_screen`.
pub(crate) struct HeavyProgress {
    render: Option<filmcraft_export::Progress>,
    stage: Mutex<String>,
    done: AtomicU64,
    total: AtomicU64,
    /// Set by "Open now" or app shutdown to stop pre-indexing remaining media promptly.
    skip_media: Arc<AtomicBool>,
    ctx: Mutex<Option<egui::Context>>,
}

impl HeavyProgress {
    fn new(initial_stage: String) -> Self {
        Self {
            render: None,
            stage: Mutex::new(initial_stage),
            done: AtomicU64::new(0),
            total: AtomicU64::new(0),
            skip_media: Arc::new(AtomicBool::new(false)),
            ctx: Mutex::new(None),
        }
    }

    fn set_ctx(&self, ctx: &egui::Context) {
        let mut guard = self.ctx.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(ctx.clone());
        }
    }

    fn wake(&self) {
        let ctx = self.ctx.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        }
    }

    fn set_stage(&self, text: impl Into<String>) {
        *self.stage.lock().unwrap_or_else(|e| e.into_inner()) = text.into();
        self.wake();
    }

    fn stage(&self) -> String {
        self.stage.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_progress(&self, done: u64, total: u64) {
        self.total.store(total, Ordering::Relaxed);
        self.done.store(done.min(total), Ordering::Relaxed);
        self.wake();
    }

    /// `Some(0.0..=1.0)` when determinate progress is available, `None` when indeterminate.
    fn fraction(&self) -> Option<f32> {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 {
            return None;
        }
        let done = self.done.load(Ordering::Relaxed).min(total);
        Some((done as f64 / total as f64).clamp(0.0, 1.0) as f32)
    }
}

/// A command running on the worker with the session.
pub(crate) struct HeavyJob {
    /// What the screen says ("Opening project"), translated.
    title: String,
    /// The file name, or how many files.
    detail: String,
    /// Whether "Open now" can skip remaining media pre-indexing (`file.open`).
    can_skip_media: bool,
    started: Instant,
    progress: Arc<HeavyProgress>,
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
        RENDER_NEST => tl!("Render in Place").to_string(),
        "file.open" => tl!("Opening project").to_string(),
        "premiere.import" => tl!("Importing Premiere Pro project").to_string(),
        _ => tl!("Importing").to_string(),
    }
}

fn initial_stage_of(id: &str) -> String {
    match id {
        RENDER_NEST => tl!("Rendering nested sequence…").to_string(),
        "file.open" => tl!("Reading project…").to_string(),
        "premiere.import" => tl!("Reading Premiere Pro project…").to_string(),
        _ => tl!("Importing files…").to_string(),
    }
}

/// Pre-index unique online file-backed media referenced by the active sequence on the worker
/// thread, updating `progress` smoothly (including byte-level Matroska indexing). Returns early
/// if `progress.skip_media` is set.
fn prewarm_active_media(session: &Session, progress: &Arc<HeavyProgress>) {
    let Some(seq) = session.active_sequence() else { return };
    let mut seen = HashSet::new();
    let mut items: Vec<(ItemId, String, u64)> = Vec::new();
    for track in seq.all_tracks() {
        for clip in &track.items {
            let Some((media_id, media, _)) = session.project.resolve_media(clip.item) else { continue };
            if !seen.insert(media_id) || media.offline {
                continue;
            }
            let MediaRef::File { path } = &media.media else { continue };
            let Ok(file) = session.media.follow(path) else { continue };
            let Ok(size) = session.services.file_size(&file) else { continue };
            let name = session
                .project
                .item(media_id)
                .map(|it| it.name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| std::path::Path::new(path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned()));
            items.push((media_id, name, size.max(1)));
        }
    }
    if items.is_empty() {
        return;
    }
    let media_bytes: u64 = items.iter().map(|(_, _, sz)| *sz).fold(0u64, u64::saturating_add);
    // Reserve ~5% for the project file read that already completed so the bar never starts at 0%.
    let base = (media_bytes / 20).max(1);
    let grand_total = base.saturating_add(media_bytes);
    let mut completed = base;
    let count = items.len();
    progress.set_progress(completed, grand_total);

    for (idx, (item_id, name, size)) in items.into_iter().enumerate() {
        if progress.skip_media.load(Ordering::Relaxed) {
            break;
        }
        let label =
            if count == 1 { tlf!("Indexing {name}", name = name) } else { tlf!("Indexing media {n}/{total}: {name}", n = idx + 1, total = count, name = name) };
        progress.set_stage(label);
        progress.set_progress(completed, grand_total);

        let prog = progress.clone();
        let start = completed;
        let cb = Arc::new(move |file_done: u64, file_total: u64| {
            let scaled = if file_total > 0 { ((u128::from(file_done.min(file_total)) * u128::from(size)) / u128::from(file_total)) as u64 } else { 0 };
            prog.set_progress(start.saturating_add(scaled), grand_total);
        });
        let _ = filmcraft_media::cancel::with_cancel(&progress.skip_media, || {
            filmcraft_media::open_progress::with_progress(cb, || session.media.source_for(&session.project, item_id, &*session.services))
        });
        completed = completed.saturating_add(size);
        progress.set_progress(completed, grand_total);
    }
    progress.set_stage(tl!("Opening editor…"));
}

pub(crate) const RENDER_NEST: &str = "clip.renderInPlace";
pub(crate) const RESTORE_NEST: &str = "clip.restoreNest";

// ProRes 4444 is variable rate. Estimate from raster size and duration before starting the encoder.
#[cfg(not(target_arch = "wasm32"))]
fn check_render_space(seq: &filmcraft_project::Sequence, directory: &std::path::Path) -> Result<(), String> {
    let Some(root) = directory.ancestors().find(|path| path.exists()) else { return Ok(()) };
    let Ok(root) = std::path::absolute(root) else { return Ok(()) };
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let Some(disk) = disks.iter().filter(|disk| root.starts_with(disk.mount_point())).max_by_key(|d| d.mount_point().as_os_str().len()) else {
        return Ok(());
    };
    let st = &seq.settings;
    let picture = seq.video_tracks.iter().any(|t| !t.items.is_empty()) || seq.caption_tracks.iter().any(|t| t.enabled && !t.captions.is_empty());
    let video = if picture { f64::from(st.width) * f64::from(st.height) * st.frame_rate.as_f64() * 0.7 } else { 0.0 };
    let audio = if seq.audio_tracks.iter().any(|t| !t.items.is_empty()) {
        f64::from(st.sample_rate) * filmcraft_render::audio::master_layout(seq).channels() as f64 * 3.0
    } else {
        0.0
    };
    let bytes = ((video + audio) * seq.duration().seconds()) as u64;
    if bytes.saturating_add(64 << 20) > disk.available_space() {
        return Err(tlf!("Estimated render size: {mb} MB. Choose a scratch disk with more space.", mb = bytes.div_ceil(1_000_000)));
    }
    Ok(())
}

// Mod: render the inner sequence once. The outer clip still owns its trim, speed and effects.
fn render_nest(session: &mut Session, params: &Value, progress: &HeavyProgress) -> Result<Value, String> {
    let outer = session.state.active_sequence.ok_or("No active sequence")?;
    let clip = filmcraft_project::ClipId(params["clip"].as_u64().ok_or("No target clip")?);
    let nested = session.render_nest_source(outer, clip).ok_or_else(|| tl!("Select an unlocked nested sequence.").to_string())?;
    let directory = filmcraft_engine::project_tools::render_directory(session).ok_or_else(|| tl!("No directory available for rendered media").to_string())?;
    #[cfg(not(target_arch = "wasm32"))]
    check_render_space(session.project.sequence(nested).ok_or("Missing sequence")?, &directory)?;
    let provider = session.media.full_res_provider(session.project.clone(), session.services.clone()).own_sources().recording();
    let state = progress.render.as_ref().ok_or("Missing render job")?;
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(1).clamp(1, 6)) as u32;
    let path = filmcraft_export::render_in_place_with_progress(&session.project, nested, &directory, &provider, threads, state, |fraction| {
        progress.set_progress((fraction * 1000.0) as u64, 1000);
    })
    .map_err(|err| if state.cancel.load(Ordering::Relaxed) { tl!("Render cancelled").to_string() } else { err.to_string() })?;
    let result = if state.cancel.load(Ordering::Relaxed) {
        Err(tl!("Render cancelled").to_string())
    } else if provider.offline_used().is_empty() {
        session.replace_rendered_nest(outer, clip, &path).map_err(|err| err.to_string())
    } else {
        Err(tl!("Some media is offline. The nested sequence was kept.").to_string())
    };
    if let Err(err) = result {
        if let Err(e) = std::fs::remove_file(&path) {
            log::warn!("Could not remove failed render {}: {e}", path.display());
        }
        return Err(err);
    }
    Ok(json!({"path": path}))
}

/// What a finished job tells the status bar: the error, or what an import brought in.
pub(crate) fn report(app: &mut FilmcraftApp, id: &str, r: &Result<Value, String>) {
    match (id, r) {
        (_, Err(e)) => app.ui.status = e.clone(),
        // a project opened from Home (or at launch) shows in Edit
        // Mod: Maku shows its one start page for both Home and Import, so a project opened from either shows in Edit.
        ("file.open", Ok(_)) if matches!(app.ui.mode, crate::state::Mode::Import | crate::state::Mode::Home) => app.ui.mode = crate::state::Mode::Edit,
        ("file.import", Ok(v)) => super::files::show_import_result(app, v),
        ("premiere.import", Ok(v)) => super::files::show_import_result(app, &json!({"documents": [v]})),
        _ => {}
    }
}

impl FilmcraftApp {
    /// Mod: opens the files another start handed over ([`HostHooks::open_requests`]): the first
    /// project in the background, then the rest imported into it, and brings the window forward.
    pub(crate) fn take_open_requests(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.hooks.open_requests.as_ref() else { return };
        let lists: Vec<Vec<String>> = rx.try_iter().collect();
        for files in lists {
            let is_project = |f: &str| std::path::Path::new(f).extension().is_some_and(|e| e.eq_ignore_ascii_case("fcproj"));
            let project = files.iter().find(|f| is_project(f)).cloned();
            let media: Vec<String> = files.iter().filter(|f| !is_project(f)).cloned().collect();
            match project {
                Some(p) => self.open_project_in_background_then_import(&p, media),
                None if !media.is_empty() => self.import_in_background(media),
                None => {}
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
    }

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
            _ if id == RENDER_NEST => params["name"].as_str().unwrap_or_default().to_owned(),
            [one] => one.clone(),
            many => tlf!("{n} files", n = many.len()),
        };
        let session_slot = Arc::new(std::sync::Mutex::new(Some(std::mem::take(&mut self.session))));
        let worker_slot = session_slot.clone();
        let (tx, rx) = channel();
        let id_owned = id.to_string();
        let mut progress = HeavyProgress::new(initial_stage_of(id));
        if id == RENDER_NEST {
            progress.render = Some(Default::default());
        }
        let progress = Arc::new(progress);
        let worker_progress = progress.clone();
        let can_skip_media = id == "file.open";
        let lang = crate::i18n::lang();
        let spawned = std::thread::Builder::new().name("filmcraft-open".into()).spawn(move || {
            crate::i18n::set_thread_lang(lang);
            let Some(mut session) = worker_slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() else {
                return;
            };
            // a panic in the command keeps the session (as the UI pass's own guard does)
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if id_owned == RENDER_NEST {
                    return render_nest(&mut session, &params, &worker_progress);
                }
                let res = session.execute(&id_owned, params).map_err(|e| e.to_string());
                if res.is_ok() && id_owned == "file.open" {
                    prewarm_active_media(&session, &worker_progress);
                }
                res
            }));
            let r = match r {
                Ok(r) => r.map_err(|e| e.to_string()),
                Err(_) => Err(craft::platform::logs::crash::take_last().unwrap_or_else(|| "the command stopped with an internal error".into())),
            };
            let _ = tx.send((session, r));
            worker_progress.wake();
        });
        if let Err(e) = spawned {
            if let Some(session) = session_slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
                self.session = session;
            }
            log::warn!("could not start the open worker: {e}");
            return Err(e.to_string());
        }
        self.heavy = Some(HeavyJob { title: title_of(id), detail, can_skip_media, started: Instant::now(), progress, rx, then: Some(Box::new(then)) });
        Ok(json!({"background": true}))
    }

    /// Mod: imports `media` into the project the worker is opening, once it has opened (an OS request that names a
    /// project and media): the stand-in session that holds its place meanwhile would lose them. Nothing is imported
    /// when the project does not open. Does nothing when no job runs.
    pub(crate) fn import_after_open(&mut self, ctx: &egui::Context, media: Vec<String>) {
        let Some(job) = self.heavy.as_mut().filter(|_| !media.is_empty()) else { return };
        let (ctx, before) = (ctx.clone(), job.then.take());
        job.then = Some(Box::new(move |app, r| {
            if let Some(before) = before {
                before(app, r);
            }
            if r.is_ok() {
                app.import_paths(&ctx, media);
            }
        }));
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

    /// Opens the project at `path` on the worker, switches to Edit, enables proxies, and starts
    /// generating ProRes 422 Proxy (½ size) files for any unproxied movie clips.
    pub fn open_project_in_background_and_proxy(&mut self, path: &str) {
        let r = self.run_heavy("file.open", json!({"path": path}), |app, r| {
            if let Err(e) = r {
                log::error!("{e}");
            }
            report(app, "file.open", r);
            if r.is_err() {
                return;
            }
            app.ui.mode = crate::state::Mode::Edit;
            if !app.session.prefs.media.enable_proxies {
                let _ = app.session.execute("media.toggleProxies", json!({"enabled": true}));
            }
            let unproxied: Vec<u64> = app
                .session
                .project
                .items
                .values()
                .filter_map(|it| {
                    let m = it.as_media()?;
                    if m.offline || m.proxy.is_some() || m.info.kind != filmcraft_media::MediaKind::Movie {
                        return None;
                    }
                    matches!(m.media, MediaRef::File { .. }).then_some(it.id.0)
                })
                .collect();
            if unproxied.is_empty() {
                app.ui.status = tl!("Proxies enabled.").to_string();
                return;
            }
            match app.session.execute("media.createProxies", json!({"items": unproxied, "preset": "prores_proxy_half"})) {
                Ok(_) => {
                    app.ui.status = tlf!("Generating ProRes 422 Proxy files for {n} clip(s) in the background…", n = unproxied.len());
                }
                Err(e) => {
                    app.ui.status = e.to_string();
                }
            }
        });
        if let Err(e) = r {
            self.ui.status = e;
        }
    }

    /// Opens the project at `path` on the worker, then imports `media` into it (a launch with a
    /// project and media files).
    pub fn open_project_in_background_then_import(&mut self, path: &str, media: Vec<String>) {
        let r = self.run_heavy("file.open", json!({"path": path}), move |app, r| {
            let ok = r.is_ok();
            report(app, "file.open", r);
            if ok && !media.is_empty() {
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
    pub(crate) fn poll_heavy(&mut self, ctx: &egui::Context) -> bool {
        let Some(job) = self.heavy.as_mut() else { return false };
        job.progress.set_ctx(ctx);
        match job.rx.try_recv() {
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(33));
                true
            }
            Ok((session, r)) => {
                self.session = session;
                let then = self.heavy.take().and_then(|mut j| j.then.take());
                if let Some(then) = then {
                    then(self, &r);
                }
                ctx.request_repaint();
                false
            }
            Err(TryRecvError::Disconnected) => {
                // the worker ended without handing the session back (it cannot unwind past the
                // guard, so this is a killed thread): keep going with the stand-in, and say so
                self.heavy = None;
                self.ui.status = tl!("Opening stopped unexpectedly; the project was not opened.").to_string();
                ctx.request_repaint();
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

    /// Before the app exits: cancel any media pre-indexing and wait for the worker so the real
    /// session (and its recovery journal) is shut down, not the stand-in.
    pub(crate) fn finish_heavy_blocking(&mut self) {
        if let Some(job) = self.heavy.take() {
            job.progress.skip_media.store(true, Ordering::Relaxed);
            if let Some(state) = &job.progress.render {
                state.cancel.store(true, Ordering::Relaxed);
            }
            if let Ok((session, _)) = job.rx.recv() {
                self.session = session;
            }
        }
    }

    /// The loading screen over the whole window.
    pub(crate) fn heavy_screen(&mut self, ui: &mut egui::Ui) {
        let Some(job) = self.heavy.as_ref() else { return };
        job.progress.set_ctx(ui.ctx());
        let t = self.tokens;
        let rect = ui.max_rect();
        let p = ui.painter();
        p.rect_filled(rect, 0.0, t.app_bg);
        let card = Rect::from_center_size(rect.center(), vec2(460.0_f32.min(rect.width() - 32.0).max(220.0), 192.0));
        p.rect(card, 10.0, t.panel_bg, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
        let time = ui.input(|i| i.time);
        // spinner: an arc turning continuously so the user always sees the UI is alive
        let c = pos2(card.left() + 40.0, card.top() + 42.0);
        let start = (time * 4.0) as f32;
        let pts: Vec<_> = (0..=24).map(|i| start + i as f32 / 24.0 * 4.4).map(|a| c + 13.0 * vec2(a.cos(), a.sin())).collect();
        p.circle_stroke(c, 13.0, Stroke::new(3.0, t.control_well));
        p.add(egui::Shape::line(pts, Stroke::new(3.0, t.accent)));
        let text_x = card.left() + 70.0;
        p.text(pos2(text_x, card.top() + 32.0), Align2::LEFT_CENTER, &job.title, Tokens::semibold(16.0), t.text);
        let detail = p.layout(job.detail.clone(), Tokens::ui(12.5), t.text_dim, card.right() - text_x - 20.0);
        let detail_h = detail.size().y.min(34.0);
        p.with_clip_rect(Rect::from_min_size(pos2(text_x, card.top() + 46.0), vec2(card.right() - text_x - 20.0, detail_h))).galley(
            pos2(text_x, card.top() + 46.0),
            detail,
            t.text_dim,
        );

        let frac = job.progress.fraction();
        let stage = job.progress.stage();
        let bar = Rect::from_min_size(pos2(card.left() + 24.0, card.bottom() - 68.0), vec2(card.width() - 48.0, 8.0));

        // Stage text (left) and percentage (right, when determinate) right above the bar.
        let pct_w = if let Some(f) = frac {
            let pct = format!("{:.0}%", (f * 100.0).clamp(0.0, 100.0));
            let r = p.text(pos2(bar.right(), bar.top() - 12.0), Align2::RIGHT_CENTER, pct, Tokens::mono(11.5), t.text_dim);
            r.width() + 10.0
        } else {
            0.0
        };
        let stage_w = (bar.width() - pct_w).max(40.0);
        let stage_rect = Rect::from_min_size(pos2(bar.left(), bar.top() - 20.0), vec2(stage_w, 16.0));
        let stage_galley = p.layout_no_wrap(stage, Tokens::ui(11.5), t.text_dim);
        p.with_clip_rect(stage_rect).galley(pos2(stage_rect.left(), stage_rect.center().y - stage_galley.size().y / 2.0), stage_galley, t.text_dim);

        // Progress bar: determinate fill with a live shimmer sweep, or smooth indeterminate pulse.
        p.rect_filled(bar, 4.0, t.control_well);
        if let Some(f) = frac {
            let fill_w = (bar.width() * f).max(if f > 0.0 { 6.0 } else { 0.0 });
            let fill = Rect::from_min_size(bar.min, vec2(fill_w, bar.height()));
            if fill.width() > 0.0 {
                p.rect_filled(fill, 4.0, t.accent);
                // A subtle moving highlight across the filled segment confirms active work between chunks.
                if f < 0.999 {
                    let sheen_w = (bar.width() * 0.22).min(fill.width());
                    let u = ((time * 0.85) % 1.0) as f32;
                    let sx0 = fill.left() - sheen_w + u * (fill.width() + sheen_w);
                    let sheen = Rect::from_min_max(pos2(sx0.max(fill.left()), fill.top()), pos2((sx0 + sheen_w).min(fill.right()), fill.bottom()));
                    if sheen.width() > 1.0 {
                        p.rect_filled(sheen, 4.0, Color32::from_white_alpha(48));
                    }
                }
            }
        } else {
            let w = bar.width() * 0.3;
            let u = ((time * 0.7) % 1.0) as f32;
            let x0 = bar.left() - w + u * (bar.width() + w);
            let seg = Rect::from_min_max(pos2(x0.max(bar.left()), bar.top()), pos2((x0 + w).min(bar.right()), bar.bottom()));
            if seg.width() > 0.0 {
                p.rect_filled(seg, 4.0, t.accent);
            }
        }

        let secs = job.started.elapsed().as_secs();
        let skipping = job.progress.skip_media.load(Ordering::Relaxed);
        let cancel = job.progress.render.as_ref().filter(|state| !state.cancel.load(Ordering::Relaxed));
        let show_skip = cancel.is_some() || job.can_skip_media && frac.is_some() && secs >= 2 && !skipping;
        let footer_y = card.bottom() - 30.0;
        let note = if secs < 2 {
            tl!("Maku Editor keeps responding while it works.").to_string()
        } else {
            tlf!("{s} s — Maku Editor keeps responding while it works.", s = secs)
        };
        let note_max_w = if show_skip { (bar.width() - 96.0).max(80.0) } else { bar.width() };
        let note_rect = Rect::from_min_size(pos2(bar.left(), footer_y - 9.0), vec2(note_max_w, 18.0));
        let note_g = p.layout_no_wrap(note, Tokens::ui(11.5), t.text_faint);
        p.with_clip_rect(note_rect).galley(pos2(note_rect.left(), footer_y - note_g.size().y / 2.0), note_g, t.text_faint);

        let label = format!("{} — {}", job.title, job.detail);
        let r = ui.interact(card, egui::Id::unique("heavy-loading"), Sense::hover());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, false, label.clone()));
        self.auto.add("loading", card, &label);

        if show_skip {
            let skip_label = if cancel.is_some() { tl!("Cancel") } else { tl!("Open now") };
            let g = p.layout_no_wrap(skip_label.to_string(), Tokens::ui(11.5), t.text);
            let btn = Rect::from_min_size(pos2(bar.right() - (g.size().x + 18.0), footer_y - 12.0), vec2(g.size().x + 18.0, 24.0));
            let resp = ui.interact(btn, egui::Id::unique("heavy-loading-skip"), Sense::click()).on_hover_text(if cancel.is_some() {
                tl!("Cancel render")
            } else {
                tl!("Enter the editor now and finish loading media in the background.")
            });
            let bg = if resp.hovered() { t.hover } else { t.control_well };
            ui.painter().rect(btn, 5.0, bg, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
            ui.painter().galley(pos2(btn.center().x - g.size().x / 2.0, btn.center().y - g.size().y / 2.0), g, t.text);
            self.auto.add(if cancel.is_some() { "loading.cancelRender" } else { "loading.skip" }, btn, skip_label);
            if let Some(state) = cancel {
                if resp.clicked() {
                    state.cancel.store(true, Ordering::Relaxed);
                    job.progress.set_stage(tl!("Cancelling render…"));
                }
            } else if resp.clicked() {
                job.progress.skip_media.store(true, Ordering::Relaxed);
                job.progress.set_stage(tl!("Opening editor…"));
            }
        }
        ui.ctx().request_repaint_after(Duration::from_millis(33));
    }
}
