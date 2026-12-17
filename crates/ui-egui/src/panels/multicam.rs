//! Multi-camera monitor and Synchronize, Merge Clips and Create Multi-Camera dialogs.
//!
//! Automation keys: `program.multicam`, `.angle.<n>`, `.record`, `.pagePrev`, `.pageNext`;
//! `sync.*`, `merge.*`, `mcam.*`, and `editCameras.{enabled,thumb,name}.<angle>`.

use std::sync::{Arc, Mutex};

use craft::timeline::ui::{AngleCell, AngleGrid};
use craft::ui::contract::Bind;
use craft::ui::list::ThumbAspect;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, PagerStep, ParamDialog, ParamResult};
use craft::ui::runtime::env::Env;
use egui::vec2;
use filmcraft_project::ItemId;
use filmcraft_time::Tick;
use maku_ui_panels::multicam::{Thumbs, camera_rows, sync_params};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::frames::{FrameKey, Target};
use crate::panels::command_forms::{self, Accepted, ActionDone, FormOwner};

/// Menu and shortcut entry points for the dialogs and view toggles.
pub(crate) fn route(app: &mut FilmcraftApp, ctx: &egui::Context, id: &str, params: &Value) -> Option<Result<Value, String>> {
    match id {
        "multicam.toggleView" => {
            app.ui.program.multicam = params.get("enabled").and_then(Value::as_bool).unwrap_or(!app.ui.program.multicam);
            return Some(Ok(json!({"multicam": app.ui.program.multicam})));
        }
        "multicam.editCamerasDialog" => {
            let Some(src) = filmcraft_engine::multicam::multicam_clip_at(&app.session, app.session.playhead()).map(|c| c.1.item) else {
                return Some(Err("no multi-camera clip at the playhead".into()));
            };
            let Some(sequence) = app.session.project.sequence(src) else {
                return Some(Err("multi-camera sequence is unavailable".into()));
            };
            let cameras = sequence.cameras();
            let names: Vec<_> = cameras.cameras.iter().map(|c| c.name.clone()).collect();
            let enabled: Vec<_> = cameras.cameras.iter().map(|c| c.enabled).collect();
            let video: Vec<_> = (0..names.len()).map(|a| sequence.angle_video_track_index(a).is_some()).collect();
            let aspect = ThumbAspect::new(sequence.settings.width.min(u16::MAX as u32) as u16, sequence.settings.height.min(u16::MAX as u32) as u16);
            let thumbs = Arc::new(Mutex::new(vec![None; names.len()]));
            let mut fields = DialogFields::new();
            for (a, (name, on)) in names.iter().zip(&enabled).enumerate() {
                fields.set(format!("name.{a}"), name.clone());
                fields.set(format!("enabled.{a}"), *on);
            }
            let rows = camera_rows(&video, aspect, Arc::clone(&thumbs));
            let form = HostedParamDialog::new(ctx, "editCameras", fields, move |fields| {
                // Production accented OK after Cancel.
                ParamDialog::new("editCameras", tl!("Edit Cameras"), rows.clone()).values(Bind::bound(fields)).accent_ok(true)
            });
            let owner = EditCamerasOwner { src, count: names.len(), thumbs };
            return Some(command_forms::open(app, ctx, form, Box::new(owner)).map(|_| json!({"dialog": "editCameras", "sequence": src.0})));
        }
        "multicam.recordToggle" => {
            app.ui.multicam_record = params.get("enabled").and_then(Value::as_bool).unwrap_or(!app.ui.multicam_record);
            app.ui.status = if app.ui.multicam_record { tl!("Multi-Camera Record on") } else { tl!("Multi-Camera Record off") }.to_string();
            return Some(Ok(json!({"record": app.ui.multicam_record})));
        }
        _ => {}
    }
    if !params.as_object().is_none_or(|m| m.is_empty()) {
        return None;
    }
    let (kind, key, title) = match id {
        "clip.synchronize" => ("synchronize", "sync", tl!("Synchronize Clips")),
        "clip.mergeClips" => ("merge", "merge", tl!("Merge Clips")),
        "clip.createMulticam" => ("multicam", "mcam", tl!("Create Multi-Camera Source Sequence")),
        _ => return None,
    };
    if let Err(e) = filmcraft_engine::find_command(id).map_or(Ok(()), |c| (c.enabled)(&app.session)) {
        return Some(Err(e));
    }
    let selected = filmcraft_engine::multicam::selected_items(&app.session);
    let items: Vec<u64> = selected.iter().map(|i| i.0).collect();
    // Synchronize moves the timeline clips selected now, not those selected when OK is pressed.
    let clips: Vec<u64> = app.session.state.selection.iter().map(|c| c.0).collect();
    let names: Vec<String> = selected.iter().filter_map(|i| app.session.project.item(*i).map(|it| it.name.clone())).collect();
    let first = names.first().cloned().unwrap_or_default();
    let name = match kind {
        "merge" => tlf!("{first} - Merged", first),
        "multicam" => tlf!("{first} Multicam", first),
        _ => String::new(),
    };
    let rows = sync_params(kind, &name, &names, app.session.state.selection.len());
    let form = HostedParamDialog::new(ctx, key, DialogFields::new(), move |fields| {
        // Production accented OK after Cancel; its Create Multi-Camera window stood 438 px wide, the three Camera Names
        // options on one row.
        let form = ParamDialog::new(key, title, rows.clone()).values(Bind::bound(fields)).accent_ok(true);
        if kind == "multicam" { form.shaped(command_forms::width(craft::ui::contract::LeastWidth::Points(422))) } else { form }
    });
    // The reply names the dialog by its command's kind, as it did before the forms had keys.
    Some(command_forms::open(app, ctx, form, Box::new(SyncOwner { kind, items, clips })).map(|_| json!({"dialog": kind})))
}

struct SyncOwner {
    kind: &'static str,
    items: Vec<u64>,
    /// The timeline clips selected when the form opened, which Synchronize moves.
    clips: Vec<u64>,
}

impl FormOwner for SyncOwner {
    fn accept(&mut self, app: &mut FilmcraftApp, _: &egui::Context, result: &ParamResult) -> Accepted {
        let fields = &result.fields;
        let mut p = json!({"method": fields.text("method").unwrap_or("audio"), "offset": fields.int("offset").unwrap_or(0), "ignoreHours": fields.bool("ignoreHours").unwrap_or(false)});
        if let Some(marker) = fields.text("marker").filter(|s| !s.is_empty()) {
            p["marker"] = json!(marker);
        }
        let cmd = match self.kind {
            "merge" => {
                p["items"] = json!(self.items);
                p["removeVideoAudio"] = json!(fields.bool("removeVideoAudio").unwrap_or(false));
                if let Some(name) = fields.text("name").filter(|s| !s.is_empty()) {
                    p["name"] = json!(name);
                }
                "clip.mergeClips"
            }
            "multicam" => {
                p["items"] = json!(self.items);
                p["audio"] = json!(fields.text("audio").unwrap_or("camera1"));
                p["cameraNames"] = json!(fields.text("cameraNames").unwrap_or("clip"));
                p["processedBin"] = json!(fields.bool("processedBin").unwrap_or(true));
                if let Some(name) = fields.text("name").filter(|s| !s.is_empty()) {
                    p["name"] = json!(name);
                }
                "clip.createMulticam"
            }
            _ => {
                p["clips"] = json!(self.clips);
                if let Some(track) = fields.text("track").filter(|s| !s.is_empty()) {
                    p["track"] = json!(track);
                }
                "clip.synchronize"
            }
        };
        match app.session.execute(cmd, p) {
            Ok(v) => {
                app.ui.status = match self.kind {
                    "synchronize" => match v["skipped"].as_array().map_or(0, Vec::len) {
                        0 => tlf!("Synchronized {n} clip group(s)", n = v["moved"]),
                        skipped => {
                            tlf!("Synchronized {n} clip group(s). {skipped} clip(s) left in place because their audio did not match.", n = v["moved"], skipped)
                        }
                    },
                    "merge" => tl!("Merged clip created").into(),
                    _ => tlf!("Multi-camera source sequence with {n} camera(s)", n = v["cameras"].as_array().map_or(0, Vec::len)),
                };
                Accepted::Close
            }
            Err(e) => Accepted::Refused(e.to_string()),
        }
    }
}

struct EditCamerasOwner {
    src: ItemId,
    count: usize,
    thumbs: Thumbs,
}

impl FormOwner for EditCamerasOwner {
    fn each_pass(&mut self, app: &mut FilmcraftApp, ctx: &egui::Context, _: &mut HostedParamDialog) -> ActionDone {
        let Some(q) = app.session.project.sequence(self.src).cloned() else {
            return ActionDone::Close;
        };
        let rate = q.settings.frame_rate;
        let time = filmcraft_engine::multicam::inspect_at(&app.session, app.session.playhead())["sourceTime"].as_i64().unwrap_or(0);
        let frame = rate.frame_at(Tick(time));
        let rev = grid_revision(app, self.src);
        let thumb_width = Env::of_root(ctx).tokens.size.thumb.lg;
        let scale = crate::panels::monitor::quantize_scale((thumb_width * ctx.pixels_per_point() / q.settings.width.max(1) as f32).clamp(1.0 / 32.0, 1.0));
        let project = app.session.project.clone();
        let mut values = vec![None; self.count];
        for (a, slot) in values.iter_mut().enumerate() {
            // A camera that is off keeps its picture beside its empty check box, as production's did.
            if q.angle_video_track_index(a).is_none() {
                continue;
            }
            let key = FrameKey { target: Target::MulticamAngle(self.src, a as u32), frame, size: (scale * 1000.0) as u32, revision: rev, draft: false };
            app.frames.request(key, rate.tick_of(frame), scale, &project, 2);
            *slot = app.frames.get(&key).map(|img| {
                (app.texture_for(ctx, &format!("edit-cameras-{}-{a}", self.src.0), key, &img), vec2(q.settings.width as f32, q.settings.height as f32))
            });
        }
        if let Ok(mut thumbs) = self.thumbs.lock() {
            *thumbs = values;
        }
        ActionDone::Stay
    }

    fn accept(&mut self, app: &mut FilmcraftApp, _: &egui::Context, result: &ParamResult) -> Accepted {
        let fields = &result.fields;
        let cameras: Vec<Value> = (0..self.count).map(|a| json!({"angle": a, "name": fields.text(&format!("name.{a}")).unwrap_or(""), "enabled": fields.bool(&format!("enabled.{a}")).unwrap_or(true)})).collect();
        match app.session.execute("multicam.editCameras", json!({"sequence": self.src.0, "cameras": cameras})) {
            Ok(_) => Accepted::Close,
            Err(e) => Accepted::Refused(e.to_string()),
        }
    }
}

/// A revision that follows the source and its media, rather than live cuts.
fn grid_revision(app: &FilmcraftApp, src: ItemId) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    if let Some(q) = app.session.project.sequence(src) {
        serde_json::to_vec(q).unwrap_or_default().hash(&mut h);
        for t in &q.video_tracks {
            for it in &t.items {
                app.item_revision(it.item).hash(&mut h);
            }
        }
    }
    h.finish()
}

/// Show the multi-camera angle grid.
pub(crate) fn grid(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    let info = filmcraft_engine::multicam::inspect_at(&app.session, app.session.playhead());
    let Some(src) = info["source"].as_u64().map(ItemId) else {
        let room = ui.available_rect_before_wrap();
        crate::panels::monitor::empty_monitor(ui, room, tl!("No multi-camera clip at the playhead"));
        return;
    };
    let Some(q) = app.session.project.sequence(src) else { return };
    let cams = q.cameras();
    let shown = cams.shown_angles();
    let view = app.session.state.multicam_view.clone();
    let lay = view.page_layout(shown.len());
    let (cols, rows) = (lay.cols, lay.rows);
    let (sw, sh) = (q.settings.width as f32, q.settings.height as f32);
    let rate = q.settings.frame_rate;
    let area = ui.available_rect_before_wrap();
    let (w, h) = (sw * cols as f32, sh * rows as f32);
    let pic = crate::panels::monitor::fit(area, w, h);
    let scale = crate::panels::monitor::quantize_scale((pic.width() * ui.ctx().pixels_per_point() / w).clamp(1.0 / 32.0, 1.0));
    let frame = rate.frame_at(Tick(info["sourceTime"].as_i64().unwrap_or(0)));
    let key = FrameKey {
        target: Target::MulticamGrid(src, view.layout.unwrap_or(0) as u8, lay.page as u16),
        frame,
        size: (scale * 1000.0) as u32,
        revision: grid_revision(app, src),
        draft: false,
    };
    let project = app.session.project.clone();
    if app.playback.playing {
        app.frames.schedule_playback(key, rate, scale, &project, app.playback.speed, app.playback.preroll.is_some());
    } else {
        app.frames.request(key, rate.tick_of(frame), scale, &project, 0);
    }
    let ctx = ui.ctx().clone();
    let texture = match app.frames.get(&key) {
        Some(img) => Some(app.texture_for(&ctx, "monitor-multicam", key, &img)),
        None => match app.frames.nearest(key.target, frame, key.size, key.revision, 6) {
            Some(img) => Some(app.texture_for(&ctx, "monitor-multicam", FrameKey { frame: frame - 1, ..key }, &img)),
            None => app.texture_existing("monitor-multicam").map(|(id, _)| id),
        },
    };
    let cells: Vec<_> = shown
        .iter()
        .enumerate()
        .skip(lay.first)
        .take(lay.count)
        .map(|(k, &angle)| {
            let name = cams.cameras.get(angle).map(|c| c.name.as_str()).unwrap_or("");
            AngleCell::new(format!("{}  {name}", k + 1)).tooltip(tlf!("Camera {n} — {name}", n = k + 1, name))
        })
        .collect();
    let active = info["angle"].as_u64().and_then(|a| shown.iter().skip(lay.first).take(lay.count).position(|&angle| angle == a as usize));
    let recording = app.multicam_recording();
    let mut grid = AngleGrid::new(tl!("Multi-Camera"), &cells, cols, rows)
        .automation_key("program.multicam")
        .recording(recording)
        .record(Bind::bound(&mut app.ui.multicam_record));
    if let Some(id) = texture {
        grid = grid.picture((id, vec2(sw * cols as f32, sh * rows as f32)));
    }
    if let Some(active) = active {
        grid = grid.active(active);
    }
    if lay.pages > 1 {
        grid = grid.pager((lay.page, lay.pages));
    }
    let out = grid.show(ui);
    // Ctrl/⌘-click switches the video only. macOS delivers a Control-click as a secondary click with Control held, so
    // that one switches the video only too, as do the Menu key and the access tree's secondary action; an ordinary
    // right-click switches nothing.
    let secondary = out.secondary.filter(|s| !s.pointer || s.mods.ctrl || s.mods.cmd).map(|s| (s.cell, true));
    let cut = out.pressed.map(|(i, mods)| (i, mods.cmd || mods.ctrl)).or(secondary);
    if let Some((i, video_only)) = cut
        && let Err(e) = app.session.execute("multicam.cut", json!({"camera": lay.first + i + 1, "videoOnly": video_only}))
    {
        app.ui.status = e.to_string();
    }
    if let Some(page) = out.page {
        let cmd = match page {
            PagerStep::Back => "multicam.prevPage",
            PagerStep::Next => "multicam.nextPage",
        };
        if let Err(e) = app.session.execute(cmd, json!({})) {
            app.ui.status = e.to_string();
        }
    }
}

/// Start a recording pass when playback starts in the Multi-Camera view.
pub fn on_play(app: &mut FilmcraftApp) {
    if app.ui.program.multicam && app.ui.multicam_record && !app.session.mcrec.active() && (app.playback.speed - 1.0).abs() < 1e-9 {
        let t = app.session.playhead();
        if filmcraft_engine::multicam::multicam_clip_at(&app.session, t).is_some() {
            let _ = app.session.execute("multicam.recordStart", json!({"time": t.0}));
        }
    }
}

/// Frames a held pass waits at most for automation input that never settles.
const HELD_PASS_MAX_FRAMES: u64 = 60;

/// End the recording pass when playback stops. When playback stopped by itself (its end or a stop
/// point), the pass is held open for the camera keys pressed before the stop showed (a slow frame
/// can carry the clock to the end first); [`after_input`] ends it once they ran.
pub fn on_stop(app: &mut FilmcraftApp) {
    if !app.session.mcrec.active() {
        return;
    }
    if let Some(frame) = app.playback.stopping_by_itself
        && !app.session.mcrec.held()
    {
        // A stop resting on the end of its range (a postroll's) holds the pass on the last frame played, so a late
        // camera key cuts that frame rather than the first one past the range; the pass still ends at the range's end.
        let end = app.playback.stop_end;
        let t = match end {
            Some(end) => (end - app.session.sequence_rate().frame_duration()).max(Tick::ZERO),
            None => app.session.playhead(),
        };
        if app.session.execute("multicam.recordStop", json!({"time": t.0, "hold": true})).is_ok() {
            app.playback.held_since = Some(frame);
            app.playback.held_end = end;
            return;
        }
    }
    end_pass(app);
}

/// After the fired commands ran: end a held pass once the input that arrived before its stop has
/// run. The stopping frame's own keys fire in its UI pass and run in a later frame's first logic
/// pass; keys automation injected wait until no injected step is queued or awaits its pass (they
/// fired in that pass, and ran just now).
pub fn after_input(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let Some(since) = app.playback.held_since else { return };
    if !app.session.mcrec.held() {
        app.playback.held_since = None;
        return;
    }
    let frame = ctx.cumulative_frame_nr();
    let idle = craft::ui::runtime::windows::WindowHost::of(ctx).injected_idle();
    if (frame > since && idle) || frame >= since + HELD_PASS_MAX_FRAMES {
        end_pass(app);
    }
}

/// End a pass held open at a stop now (playback starts again).
pub fn end_held_pass(app: &mut FilmcraftApp) {
    if app.session.mcrec.held() {
        end_pass(app);
    }
}

fn end_pass(app: &mut FilmcraftApp) {
    app.playback.held_since = None;
    let held_end = app.playback.held_end.take();
    // a held pass ends at the time it was held at, or at the end of the range it was held in
    let params = match held_end {
        _ if !app.session.mcrec.held() => json!({"time": app.session.playhead().0}),
        Some(end) => json!({"time": end.0}),
        None => json!({}),
    };
    match app.session.execute("multicam.recordStop", params) {
        Ok(v) if v["cuts"].as_u64().unwrap_or(0) > 0 => app.ui.status = tlf!("Recorded {n} multi-camera cut(s)", n = v["cuts"]),
        Ok(_) => {}
        Err(e) => app.ui.status = e.to_string(),
    }
}
