//! Mod: Planar Tracker engine commands (`planar.*`) and background tracking job.
//!
//! Tracks planar surfaces and all search/occluder masks on a `planar_tracker` effect using the
//! hybrid 4-point RANSAC normalized DLT + Pyramidal IC-LK solver in `filmcraft_render::planar`,
//! streaming keyframes into `surface_tl/tr/br/bl` and each mask's `path` in one merged undo step.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use filmcraft_geom::{Affine, Homography, Vec2};
use filmcraft_project::{ClipId, EffectInstance, ItemId, MaskPath, ParamValue, TrackMethod, find_effect, resolve_auto_points};
use filmcraft_time::Tick;
use serde_json::{Value, json};

use crate::commands::{CommandSpec, bad, bool_p, clip_p, has_seq, str_p, time_p, u64_p};
use crate::{EngineError, Result, Session};

type Run = fn(&mut Session, &Value) -> Result<Value>;

const TRACK_MAX_WIDTH: f64 = 640.0;
const SURFACE_IDS: [&str; 4] = ["surface_tl", "surface_tr", "surface_br", "surface_bl"];

fn spec(id: &'static str, label: &'static str, params: &'static str, run: Run) -> CommandSpec {
    CommandSpec { id, label, menu: &[], shortcut: None, params, enabled: has_seq, run, journal: true, named: crate::commands::NamedKeys::NONE }
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![
        spec(
            "planar.track",
            "Planar Track",
            r#"{"clip":id?,"effect":index|id?="planar_tracker","direction":"forward"|"backward"?,"frames":n?,"wait":bool?}"#,
            track,
        ),
        spec("planar.setSurface", "Set Planar Surface", r#"{"clip":id?,"effect":index|id?="planar_tracker","corners":[[x,y];4],"merge":string?}"#, set_surface),
        spec("planar.expandSurface", "Expand Planar Surface to Frame", r#"{"clip":id?,"effect":index|id?="planar_tracker"}"#, expand_surface),
        spec(
            "planar.bake",
            "Bake Planar Track",
            r#"{"clip":id?,"effect":index|id?="planar_tracker","target":"cornerPin"|"transform"|"motion","destClip":id?}"#,
            bake,
        ),
    ]
}

#[derive(Clone)]
struct PlanarKey {
    time: Tick,
    quad: [Vec2; 4],
    masks: Vec<MaskPath>,
}

/// A running planar-tracking job: surface corner and mask keyframes are written incrementally in
/// one merged undo step via [`poll`].
pub struct PendingPlanarTrack {
    pub job: u64,
    pub clip: ClipId,
    pub effect: usize,
    pub seq: ItemId,
    keys: Arc<Mutex<Vec<PlanarKey>>>,
    applied: usize,
    epoch: u64,
    /// Mod: when tracked keys were last written into the project; see [`APPLY_EVERY`].
    applied_at: Option<web_time::Instant>,
}

/// Mod: while a track runs its keys go into the project in batches (each write is an undoable
/// edit over every keyframe so far and repaints the monitors), so tracking does not slow down as
/// the keys pile up. Everything left is written when the track ends.
const APPLY_EVERY: std::time::Duration = std::time::Duration::from_millis(400);
/// Mod: a batch this large is written without waiting for [`APPLY_EVERY`].
const APPLY_BATCH: usize = 48;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn resolve_target(s: &Session, p: &Value) -> Result<(ItemId, ClipId, usize)> {
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let clip = clip_p(p, "clip")
        .or_else(|| s.state.selected_effect.as_ref().filter(|e| e.effect == "planar_tracker").map(|e| e.clip))
        .or_else(|| s.state.selected_mask.map(|m| m.clip))
        .or_else(|| s.state.selection.first().copied())
        .ok_or_else(|| bad("planar", "select a video clip or pass `clip`"))?;
    let (_, it) = seq.find_item(clip).ok_or_else(|| bad("planar", "no such clip"))?;
    let ei = match p.get("effect") {
        Some(v) if v.is_u64() => v.as_u64().map(|n| n as usize),
        Some(v) if v.is_string() => {
            let id = v.as_str().unwrap_or_default();
            it.effects.iter().position(|e| e.effect == id)
        }
        _ => s
            .state
            .selected_effect
            .as_ref()
            .filter(|sel| sel.clip == clip && sel.effect == "planar_tracker")
            .and_then(|sel| sel.index(&it.effects))
            .or_else(|| it.effects.iter().position(|e| e.effect == "planar_tracker")),
    }
    .filter(|&i| it.effects.get(i).is_some_and(|e| e.effect == "planar_tracker"))
    .ok_or_else(|| bad("planar", "no Planar Tracker effect on clip"))?;
    Ok((seq_id, clip, ei))
}

fn motion_model_from_effect(e: &EffectInstance) -> TrackMethod {
    let idx = match e.param("motion_model").map(|p| &p.value) {
        Some(ParamValue::Choice(c)) => *c,
        _ => 0,
    };
    match idx {
        0 => TrackMethod::Perspective,
        1 => TrackMethod::Affine,
        2 => TrackMethod::PositionScaleRotation,
        3 => TrackMethod::PositionRotation,
        _ => TrackMethod::Position,
    }
}

pub fn surface_quad_at(e: &EffectInstance, t: Tick, size: (u32, u32)) -> [Vec2; 4] {
    let (w, h) = (size.0.max(1) as f64, size.1.max(1) as f64);
    // Mod: auto-fit the default planar surface to the clip's full frame.
    let defaults = [Vec2::new(0.0, 0.0), Vec2::new(w, 0.0), Vec2::new(w, h), Vec2::new(0.0, h)];
    let mut out = defaults;
    for (i, id) in SURFACE_IDS.iter().enumerate() {
        if let Some(p) = e.param(id)
            && let Some(v) = p.value_at(t).as_vec2()
            && v.x.is_finite()
            && v.y.is_finite()
        {
            out[i] = v;
        }
    }
    out
}

fn set_point_param(e: &mut EffectInstance, id: &str, t: Tick, v: Vec2, force_keyframe: bool) {
    if let Some(param) = e.params.get_mut(id) {
        let pv = ParamValue::Vec2(v);
        if force_keyframe || param.is_animated() {
            param.put_keyframe(t, pv);
        } else {
            param.value = pv;
        }
    }
}

fn track(s: &mut Session, p: &Value) -> Result<Value> {
    let (seq_id, clip, ei) = resolve_target(s, p)?;
    if s.planar_jobs.iter().any(|j| j.clip == clip && j.effect == ei) {
        return Err(bad("planar.track", "this Planar Tracker is already tracking"));
    }
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let (_, it) = seq.find_item(clip).ok_or_else(|| bad("planar.track", "no such clip"))?;
    let it = it.clone();
    let eff = it.effects[ei].clone();
    let method = motion_model_from_effect(&eff);
    let backward = match str_p(p, "direction").unwrap_or("forward") {
        "forward" => false,
        "backward" => true,
        d => return Err(bad("planar.track", format!("direction `{d}`: forward or backward"))),
    };
    let rate = s.project.item(it.item).map(|i| i.frame_rate()).unwrap_or(seq.settings.frame_rate);
    let fd = rate.frame_duration();
    let ph = time_p(s, p, "").unwrap_or(s.playhead());
    let mt0 = it.source_time_at(ph.clamp(it.start, it.end() - Tick(1)));
    let (a, b) = (it.source_time_at(it.start), it.source_time_at(it.end() - Tick(1)));
    let (lo, hi) = (a.min(b), a.max(b));
    let room = if backward { (mt0 - lo).0 / fd.0.max(1) } else { (hi - mt0).0 / fd.0.max(1) };
    let steps = match u64_p(p, "frames") {
        Some(n) => (n as i64).min(room),
        None => room,
    }
    .max(0) as usize;
    if steps == 0 {
        return Err(bad("planar.track", if backward { "already at the clip's first frame" } else { "already at the clip's last frame" }));
    }
    // Mod: a decoder of its own (as exports and proxies take): the monitors' shared source seeks back to the
    // playhead on every repaint, and each step after it decoded forward again from the last keyframe, so the job
    // slowed down the further it got.
    let src = filmcraft_render::SourceProvider::source(
        &s.media.full_res_provider(s.project.clone(), s.services.clone()).own_sources(),
        it.item,
    )
    .or_else(|| s.source(it.item))
    .ok_or_else(|| EngineError::Other("the clip has no media to track".into()))?;
    let size = filmcraft_render::source_size(&s.project, it.item).ok_or_else(|| bad("planar.track", "the clip has no picture"))?;
    let scale = (TRACK_MAX_WIDTH / size.0.max(1) as f64).min(1.0) as f32;

    let id = s.jobs.iter().map(|j| j.id).max().unwrap_or(0) + 1;
    let label = format!("Planar Track ({})", if backward { "backward" } else { "forward" });
    let job = crate::Job { id, label, kind: Default::default(), progress: Default::default(), result: Default::default() };
    job.progress.total.store(steps as u64, std::sync::atomic::Ordering::Relaxed);
    let keys: Arc<Mutex<Vec<PlanarKey>>> = Arc::default();
    let (prog, res, out) = (job.progress.clone(), job.result.clone(), keys.clone());

    let start_quad = surface_quad_at(&eff, mt0, size);
    let start_masks: Vec<(MaskPath, filmcraft_project::MaskMode, bool)> = eff.masks.iter().map(|m| (m.path_at(mt0), m.mode, m.inverted)).collect();

    let run = move || {
        use std::sync::atomic::Ordering;
        let t0 = web_time::Instant::now();
        let gray = |t: Tick| -> Option<(filmcraft_render::track::Prepared, f64)> {
            let f = src.video_frame(filmcraft_media::FrameRequest { time: t, scale }).ok()?;
            let g = filmcraft_render::track::Gray::from_rgba8(f.width as usize, f.height as usize, &f.to_rgba8());
            Some((filmcraft_render::track::Prepared::new(g), f.width as f64 / size.0.max(1) as f64))
        };
        let mut quad = start_quad;
        let mut masks = start_masks;
        let mut err: Option<String> = None;
        let mut done = 0u64;
        match gray(mt0) {
            None => err = Some("can't decode the clip".into()),
            Some((mut prev, mut k_prev)) => {
                lock(&out).push(PlanarKey { time: mt0, quad, masks: masks.iter().map(|m| m.0.clone()).collect() });
                // Mod: decode backward tracks in ascending 24-frame chunks so long-GOP H.264/MKV
                // decoders run sequentially forward, then track each chunk in reverse order.
                const BACK_CHUNK: usize = 24;
                const MAX_LOST_STREAK: usize = 15;
                let mut lost_streak = 0usize;
                let mut step = 1usize;
                'track_loop: while step <= steps {
                    if prog.cancel.load(Ordering::Relaxed) {
                        err = Some("stopped".into());
                        break;
                    }
                    let batch: Vec<(usize, Tick, Option<(filmcraft_render::track::Prepared, f64)>)> = if backward {
                        let end_step = (step + BACK_CHUNK - 1).min(steps);
                        let mut decoded = Vec::with_capacity(end_step - step + 1);
                        for s_idx in (step..=end_step).rev() {
                            if prog.cancel.load(Ordering::Relaxed) {
                                err = Some("stopped".into());
                                break 'track_loop;
                            }
                            let t = mt0 - Tick(fd.0 * s_idx as i64);
                            decoded.push((s_idx, t, gray(t)));
                        }
                        decoded.reverse();
                        decoded
                    } else {
                        let t = mt0 + Tick(fd.0 * step as i64);
                        vec![(step, t, gray(t))]
                    };

                    for (s_idx, t, frame_opt) in batch {
                        if prog.cancel.load(Ordering::Relaxed) {
                            err = Some("stopped".into());
                            break 'track_loop;
                        }
                        let Some((next, k)) = frame_opt else {
                            err = Some(format!("can't decode frame {s_idx}"));
                            break 'track_loop;
                        };
                        let flat_masks: Vec<filmcraft_render::mask::FlatMask> = masks
                            .iter()
                            .map(|(mp, mode, inverted)| filmcraft_render::mask::FlatMask {
                                pts: mp.flatten(0.5).into_iter().map(|q| [(q.x * k_prev) as f32, (q.y * k_prev) as f32]).collect(),
                                feather: 0.0,
                                expansion: 0.0,
                                opacity: 1.0,
                                inverted: *inverted,
                                mode: *mode,
                            })
                            .collect();
                        let fallback: [Vec2; 4] = [quad[0] * k_prev, quad[1] * k_prev, quad[2] * k_prev, quad[3] * k_prev];
                        let fb_slice = if flat_masks.is_empty() { Some(&fallback[..]) } else { None };
                        let (h_clip, inliers) = match filmcraft_render::planar::track_planar_step(&prev, &next, &flat_masks, fb_slice, method) {
                            Some(st) => {
                                lost_streak = 0;
                                let hc = Homography::from_affine(&Affine::scale(1.0 / k, 1.0 / k))
                                    .then_apply(&st.homography)
                                    .then_apply(&Homography::from_affine(&Affine::scale(k_prev, k_prev)));
                                (hc, st.inliers)
                            }
                            None => {
                                // Momentary blink, motion blur or flat frame: hold position and keep going
                                // instead of aborting the whole clip after one weak frame.
                                lost_streak += 1;
                                if lost_streak > MAX_LOST_STREAK {
                                    err = Some(format!("lost planar track after {} frame(s): not enough texture in search region", s_idx - 1));
                                    break 'track_loop;
                                }
                                (Homography::IDENTITY, 0)
                            }
                        };
                        for corner in &mut quad {
                            if let Some(q) = h_clip.apply(*corner) {
                                *corner = q;
                            }
                        }
                        for (mp, _, _) in &mut masks {
                            *mp = mp.transformed_homography(&h_clip);
                        }
                        lock(&out).push(PlanarKey { time: t, quad, masks: masks.iter().map(|m| m.0.clone()).collect() });
                        done += 1;
                        prog.done.store(done, Ordering::Relaxed);
                        *lock(&prog.status) = format!("Frame {s_idx} of {steps} · {inliers} inliers");
                        prev = next;
                        k_prev = k;
                        step = s_idx + 1;
                    }
                }
            }
        }
        let secs = t0.elapsed().as_secs_f64();
        let r = match &err {
            Some(e) if e != "stopped" => Err(e.clone()),
            _ => Ok(filmcraft_export::Report {
                path: String::new(),
                frames: done,
                seconds: secs,
                bytes: 0,
                render_fps: done as f64 / secs.max(1e-6),
                ..Default::default()
            }),
        };
        *lock(&prog.status) = match &err {
            Some(e) => format!("{e} ({done} frame(s) tracked)"),
            None => format!("Planar tracked {done} frame(s) in {secs:.1}s"),
        };
        prog.finished.store(true, Ordering::Relaxed);
        *lock(&res) = Some(r);
    };

    let run = crate::export_tools::guard_job(job.progress.clone(), job.result.clone(), run);
    s.jobs.push(job);
    s.planar_jobs.push(PendingPlanarTrack { job: id, clip, effect: ei, seq: seq_id, keys, applied: 0, epoch: s.document_epoch, applied_at: None });
    let wait = bool_p(p, "wait").unwrap_or(false);
    if wait || cfg!(target_arch = "wasm32") {
        run();
        poll(s);
    } else {
        std::thread::Builder::new().name("filmcraft-planar-track".into()).spawn(run).map_err(|e| EngineError::Other(e.to_string()))?;
    }
    let st = s.jobs.iter().find(|j| j.id == id).map(crate::Job::to_json).unwrap_or(Value::Null);
    Ok(json!({"job": id, "frames": steps, "status": st}))
}

fn set_surface(s: &mut Session, p: &Value) -> Result<Value> {
    let (seq_id, clip, ei) = resolve_target(s, p)?;
    let arr =
        p.get("corners").and_then(Value::as_array).filter(|a| a.len() == 4).ok_or_else(|| bad("planar.setSurface", "`corners` must be 4 [x, y] pairs"))?;
    let mut quad = [Vec2::ZERO; 4];
    for (i, item) in arr.iter().enumerate() {
        let pair = item.as_array().filter(|a| a.len() == 2).ok_or_else(|| bad("planar.setSurface", "each corner must be [x, y]"))?;
        let (x, y) = (pair[0].as_f64().unwrap_or(0.0), pair[1].as_f64().unwrap_or(0.0));
        if !x.is_finite() || !y.is_finite() {
            return Err(bad("planar.setSurface", "corner coordinates must be finite"));
        }
        quad[i] = Vec2::new(x, y);
    }
    let ph = time_p(s, p, "").unwrap_or(s.playhead());
    let merge = str_p(p, "merge").map(str::to_string);
    let edit_fn = move |pr: &mut filmcraft_project::Project, _: &mut crate::EditorState| -> Result<()> {
        let seq = pr.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let (_, it) = seq.find_item_mut(clip).ok_or(filmcraft_edit::EditError::NoItem(clip))?;
        let mt = it.source_time_at(ph.clamp(it.start, it.end() - Tick(1)));
        let e = it.effects.get_mut(ei).ok_or_else(|| bad("planar.setSurface", "effect is gone"))?;
        for (i, id) in SURFACE_IDS.iter().enumerate() {
            set_point_param(e, id, mt, quad[i], false);
        }
        Ok(())
    };
    match merge {
        Some(key) => s.edit_merged("Set Planar Surface", &key, edit_fn)?,
        None => s.edit("Set Planar Surface", edit_fn)?,
    }
    Ok(json!({"clip": clip.0, "effect": ei}))
}

fn expand_surface(s: &mut Session, p: &Value) -> Result<Value> {
    let (seq_id, clip, ei) = resolve_target(s, p)?;
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let (_, it) = seq.find_item(clip).ok_or_else(|| bad("planar.expandSurface", "no such clip"))?;
    let size = filmcraft_render::source_size(&s.project, it.item).unwrap_or((seq.settings.width, seq.settings.height));
    let (w, h) = (size.0.max(1) as f64, size.1.max(1) as f64);
    let quad = [Vec2::new(0.0, 0.0), Vec2::new(w, 0.0), Vec2::new(w, h), Vec2::new(0.0, h)];
    let ph = time_p(s, p, "").unwrap_or(s.playhead());
    s.edit("Expand Planar Surface", move |pr, _| {
        let seq = pr.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let (_, it) = seq.find_item_mut(clip).ok_or(filmcraft_edit::EditError::NoItem(clip))?;
        let mt = it.source_time_at(ph.clamp(it.start, it.end() - Tick(1)));
        let e = it.effects.get_mut(ei).ok_or_else(|| bad("planar.expandSurface", "effect is gone"))?;
        for (i, id) in SURFACE_IDS.iter().enumerate() {
            set_point_param(e, id, mt, quad[i], false);
        }
        Ok(())
    })?;
    Ok(json!({"clip": clip.0, "effect": ei, "width": w, "height": h}))
}

fn bake(s: &mut Session, p: &Value) -> Result<Value> {
    let (seq_id, clip, ei) = resolve_target(s, p)?;
    let target = str_p(p, "target").unwrap_or("cornerPin");
    if target != "cornerPin" && target != "motion" && target != "transform" {
        return Err(bad("planar.bake", "`target` must be `cornerPin`, `transform` or `motion`"));
    }
    let dest_clip = clip_p(p, "destClip").unwrap_or(clip);
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let seq_size = (seq.settings.width, seq.settings.height);
    let (_, src_it) = seq.find_item(clip).ok_or_else(|| bad("planar.bake", "no such clip"))?;
    let (_, dest_it) = seq.find_item(dest_clip).ok_or_else(|| bad("planar.bake", "no such destination clip"))?;
    let src_size = filmcraft_render::source_size(&s.project, src_it.item).unwrap_or(seq_size);
    let dest_size = filmcraft_render::source_size(&s.project, dest_it.item).unwrap_or(seq_size);
    let eff = &src_it.effects[ei];

    // Gather all unique keyframe times across the 4 surface corners (or playhead if static).
    let mut times: BTreeSet<Tick> = BTreeSet::new();
    for id in SURFACE_IDS {
        if let Some(param) = eff.param(id) {
            for kf in &param.keyframes {
                times.insert(kf.time);
            }
        }
    }
    if times.is_empty() {
        let ph = s.playhead().clamp(src_it.start, src_it.end() - Tick(1));
        times.insert(src_it.source_time_at(ph));
    }

    // Collect (dest_media_time, quad_in_src_px, quad_in_dest_px)
    let sx = dest_size.0.max(1) as f64 / src_size.0.max(1) as f64;
    let sy = dest_size.1.max(1) as f64 / src_size.1.max(1) as f64;
    let samples: Vec<(Tick, [Vec2; 4], [Vec2; 4])> = times
        .into_iter()
        .map(|src_mt| {
            let q = surface_quad_at(eff, src_mt, src_size);
            let q_dest = [
                Vec2::new(q[0].x * sx, q[0].y * sy),
                Vec2::new(q[1].x * sx, q[1].y * sy),
                Vec2::new(q[2].x * sx, q[2].y * sy),
                Vec2::new(q[3].x * sx, q[3].y * sy),
            ];
            let dest_mt = if dest_clip == clip {
                src_mt
            } else {
                // Map source media time -> timeline time -> dest media time
                let tl = src_it.start + (src_mt - src_it.source_in);
                dest_it.source_time_at(tl.clamp(dest_it.start, dest_it.end() - Tick(1)))
            };
            (dest_mt, q, q_dest)
        })
        .collect();

    let count = samples.len();
    if target == "cornerPin" {
        s.edit("Bake Planar Track to Corner Pin", move |pr, _| {
            let seq = pr.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
            let (_, it) = seq.find_item_mut(dest_clip).ok_or(filmcraft_edit::EditError::NoItem(dest_clip))?;
            let ci = match it.effects.iter().position(|e| e.effect == "corner_pin") {
                Some(i) => i,
                None => {
                    let def = find_effect("corner_pin").ok_or_else(|| bad("planar.bake", "corner_pin effect missing"))?;
                    let mut inst = def.instance();
                    resolve_auto_points(&mut inst, dest_size, seq_size);
                    let pos = it.effects.iter().position(|e| e.effect == "motion").unwrap_or(it.effects.len());
                    it.effects.insert(pos, inst);
                    pos
                }
            };
            let cp = &mut it.effects[ci];
            for (t, _, q) in &samples {
                set_point_param(cp, "upper_left", *t, q[0], true);
                set_point_param(cp, "upper_right", *t, q[1], true);
                set_point_param(cp, "lower_right", *t, q[2], true);
                set_point_param(cp, "lower_left", *t, q[3], true);
            }
            Ok(())
        })?;
    } else {
        // Mod: bake planar track into a standard `Transform` effect (`transform`) rather than
        // intrinsic `Motion`, leaving `Motion` completely free to reposition/rescale the layer.
        let ref_q_src = samples.first().map(|s| s.1).unwrap_or([Vec2::ZERO; 4]);
        let ref_center_src = (ref_q_src[0] + ref_q_src[1] + ref_q_src[2] + ref_q_src[3]) * 0.25;
        let dest_cx = dest_size.0.max(1) as f64 * 0.5;
        let dest_cy = dest_size.1.max(1) as f64 * 0.5;
        let src_to_seq_x = seq_size.0.max(1) as f64 / src_size.0.max(1) as f64;
        let src_to_seq_y = seq_size.1.max(1) as f64 / src_size.1.max(1) as f64;

        let transform_keys: Vec<(Tick, Vec2, f64, f64)> = samples
            .iter()
            .map(|(t, q_src, _)| {
                let c = (q_src[0] + q_src[1] + q_src[2] + q_src[3]) * 0.25;
                let delta = c - ref_center_src;
                let pos = Vec2::new(dest_cx + delta.x * src_to_seq_x, dest_cy + delta.y * src_to_seq_y);
                let (scale_pct, rot_deg) = Homography::from_quads(ref_q_src, *q_src)
                    .and_then(|h| h.jacobian_at(ref_center_src))
                    .map(|j| {
                        let sx_l = j[0][0].hypot(j[1][0]);
                        let sy_l = j[0][1].hypot(j[1][1]);
                        let avg_s = ((sx_l + sy_l) * 0.5 * 100.0).clamp(1.0, 10000.0);
                        let ang = j[1][0].atan2(j[0][0]).to_degrees();
                        (avg_s, ang)
                    })
                    .unwrap_or((100.0, 0.0));
                (*t, pos, scale_pct, rot_deg)
            })
            .collect();

        s.edit("Bake Planar Track to Transform", move |pr, _| {
            let seq = pr.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
            let (_, it) = seq.find_item_mut(dest_clip).ok_or(filmcraft_edit::EditError::NoItem(dest_clip))?;
            let ti = match it.effects.iter().position(|e| e.effect == "transform") {
                Some(i) => i,
                None => {
                    let def = find_effect("transform").ok_or_else(|| bad("planar.bake", "transform effect missing"))?;
                    let mut inst = def.instance();
                    resolve_auto_points(&mut inst, dest_size, seq_size);
                    let pos = it.effects.iter().position(|e| e.effect == "motion").unwrap_or(it.effects.len());
                    it.effects.insert(pos, inst);
                    pos
                }
            };
            let tr = &mut it.effects[ti];
            if let Some(u) = tr.params.get_mut("uniform_scale") {
                u.value = ParamValue::Bool(true);
            }
            for &(t, pos, sc, rot) in &transform_keys {
                set_point_param(tr, "position", t, pos, true);
                if let Some(p) = tr.params.get_mut("scale_height") {
                    p.put_keyframe(t, ParamValue::Float(sc));
                }
                if let Some(p) = tr.params.get_mut("rotation") {
                    p.put_keyframe(t, ParamValue::Float(rot));
                }
            }
            Ok(())
        })?;
    }

    Ok(json!({"clip": dest_clip.0, "target": target, "keyframes": count}))
}

/// Cancel and drop every pending planar-tracking job (called on project replacement).
pub fn discard_jobs(s: &mut Session) {
    use std::sync::atomic::Ordering;
    for pj in std::mem::take(&mut s.planar_jobs) {
        if let Some(j) = s.jobs.iter().find(|j| j.id == pj.job) {
            j.progress.cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// Apply newly tracked planar surface corners and mask paths (one merged undo step per job).
pub fn poll(s: &mut Session) {
    use std::sync::atomic::Ordering;
    let mut i = 0;
    while i < s.planar_jobs.len() {
        if s.planar_jobs[i].epoch != s.document_epoch {
            s.error_toast("planar.track", "the project was replaced; planar tracking stopped");
            if let Some(j) = s.jobs.iter().find(|j| j.id == s.planar_jobs[i].job) {
                j.progress.cancel.store(true, Ordering::Relaxed);
            }
            s.planar_jobs.remove(i);
            continue;
        }
        let finished = s.jobs.iter().find(|j| j.id == s.planar_jobs[i].job).is_none_or(|j| j.progress.finished.load(Ordering::Relaxed));
        let due = {
            let pj = &s.planar_jobs[i];
            let waiting = lock(&pj.keys).len().saturating_sub(pj.applied);
            finished || waiting >= APPLY_BATCH || pj.applied_at.is_none_or(|at| at.elapsed() >= APPLY_EVERY)
        };
        let new: Vec<PlanarKey> = if due {
            let pj = &s.planar_jobs[i];
            lock(&pj.keys)[pj.applied..].to_vec()
        } else {
            Vec::new()
        };
        if !new.is_empty() {
            let n_new = new.len();
            let pj = &s.planar_jobs[i];
            let (clip, ei, seq_id, key) = (pj.clip, pj.effect, pj.seq, format!("planar-track-{}", pj.job));
            let r = s.edit_merged("Planar Track", &key, move |pr, _| {
                let q = pr.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
                let (_, it) = q.find_item_mut(clip).ok_or(filmcraft_edit::EditError::NoItem(clip))?;
                let e = it.effects.get_mut(ei).ok_or_else(|| bad("planar.track", "the Planar Tracker effect is gone"))?;
                for pk in new {
                    for (ci, id) in SURFACE_IDS.iter().enumerate() {
                        set_point_param(e, id, pk.time, pk.quad[ci], true);
                    }
                    for (mi, mp) in pk.masks.into_iter().enumerate() {
                        if let Some(m) = e.masks.get_mut(mi) {
                            m.path.put_keyframe(pk.time, ParamValue::Path(mp));
                        }
                    }
                }
                Ok(())
            });
            match r {
                Ok(()) => {
                    s.planar_jobs[i].applied += n_new;
                    s.planar_jobs[i].applied_at = Some(web_time::Instant::now());
                }
                Err(e) => {
                    s.error_toast("planar.track", e.to_string());
                    if let Some(j) = s.jobs.iter().find(|j| j.id == s.planar_jobs[i].job) {
                        j.progress.cancel.store(true, Ordering::Relaxed);
                    }
                    s.planar_jobs.remove(i);
                    continue;
                }
            }
        }
        let total = lock(&s.planar_jobs[i].keys).len();
        if finished && s.planar_jobs[i].applied >= total {
            s.planar_jobs.remove(i);
            continue;
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session_with_clip() -> (Session, ClipId) {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let cid = s.active_sequence().unwrap().video_tracks[0].items[0].id;
        s.state.selection = vec![cid];
        (s, cid)
    }

    #[test]
    fn planar_set_expand_and_bake_corner_pin_and_motion() {
        let (mut s, cid) = session_with_clip();
        s.execute("effects.apply", json!({"clip": cid.0, "effect": "planar_tracker"})).unwrap();
        s.execute("planar.setSurface", json!({"clip": cid.0, "corners": [[100.0, 100.0], [500.0, 120.0], [480.0, 420.0], [110.0, 400.0]]})).unwrap();
        s.execute("planar.bake", json!({"clip": cid.0, "target": "cornerPin"})).unwrap();
        s.execute("planar.bake", json!({"clip": cid.0, "target": "transform"})).unwrap();

        let seq = s.active_sequence().unwrap();
        let (_, it) = seq.find_item(cid).unwrap();
        let cp = it.effects.iter().find(|e| e.effect == "corner_pin").unwrap();
        let ul = cp.param("upper_left").unwrap().keyframes[0].value.as_vec2().unwrap();
        assert!((ul.x - 100.0).abs() < 1e-6 && (ul.y - 100.0).abs() < 1e-6);
        let tr = it.effects.iter().find(|e| e.effect == "transform").unwrap();
        assert!(!tr.param("position").unwrap().keyframes.is_empty());

        s.execute("planar.expandSurface", json!({"clip": cid.0})).unwrap();
        let seq = s.active_sequence().unwrap();
        let (_, it) = seq.find_item(cid).unwrap();
        let size = filmcraft_render::source_size(&s.project, it.item).unwrap_or((seq.settings.width, seq.settings.height));
        let pt = it.effects.iter().find(|e| e.effect == "planar_tracker").unwrap();
        let br = pt.param("surface_br").unwrap().value.as_vec2().unwrap();
        assert!((br.x - size.0 as f64).abs() < 1e-6 && (br.y - size.1 as f64).abs() < 1e-6);
    }
}
