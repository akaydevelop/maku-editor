//! Mod: Assisted Roto-Matte engine commands (`roto.*`) and background optical-flow propagation.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use filmcraft_project::{ClipId, ItemId, Mask, ParamValue};
use filmcraft_render::roto::{
    CachedMatte, ROTO_MODEL_W, ROTO_WORK_W, RotoBrushKind, RotoKeyStrokes, RotoModel, RotoStroke, encode_strokes, get_cached_matte, invalidate_matte_cache,
    matte_from_grid_rgb, matte_to_mask_path, parse_strokes, propagate_step, put_cached_matte, ready_model, segment_from_strokes, strokes_for_time,
    strokes_hash, strokes_json, work_from_rgba8,
};
use filmcraft_time::Tick;
use serde_json::{Value, json};

use crate::commands::{CommandSpec, bad, bool_p, clip_p, f64_p, has_seq, str_p, time_p, u64_p};
use crate::{EngineError, Result, Session};

type Run = fn(&mut Session, &Value) -> Result<Value>;

fn spec(id: &'static str, label: &'static str, params: &'static str, run: Run) -> CommandSpec {
    CommandSpec { id, label, menu: &[], shortcut: None, params, enabled: has_seq, run, journal: true, named: crate::commands::NamedKeys::NONE }
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![
        spec(
            "roto.addStroke",
            "Paint Roto Stroke",
            r#"{"clip":id?,"effect":index|id?="roto_matte","kind":"fg"|"bg"|"refine","radius":f32?,"points":[[nx,ny]…]}"#,
            add_stroke,
        ),
        spec("roto.clearStrokes", "Clear Roto Strokes", r#"{"clip":id?,"effect":index|id?="roto_matte","all":bool?}"#, clear_strokes),
        spec(
            "roto.propagate",
            "Propagate Roto Matte",
            r#"{"clip":id?,"effect":index|id?="roto_matte","direction":"forward"|"backward"?,"frames":n?,"wait":bool?}"#,
            propagate,
        ),
        spec("roto.toMask", "Convert Roto Matte to Bézier Mask", r#"{"clip":id?,"effect":index|id?="roto_matte"}"#, to_mask),
    ]
}

/// A running optical-flow matte propagation job.
pub struct PendingRoto {
    pub job: u64,
    pub clip: ClipId,
    pub effect: usize,
    pub seq: ItemId,
    epoch: u64,
}

fn resolve_target(s: &Session, p: &Value) -> Result<(ItemId, ClipId, usize)> {
    let seq_id = s.state.active_sequence.ok_or(EngineError::NoSequence)?;
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let clip = clip_p(p, "clip")
        .or_else(|| s.state.selected_effect.as_ref().filter(|e| e.effect == "roto_matte").map(|e| e.clip))
        .or_else(|| s.state.selection.first().copied())
        .ok_or_else(|| bad("roto", "select a video clip or pass `clip`"))?;
    let (_, it) = seq.find_item(clip).ok_or_else(|| bad("roto", "no such clip"))?;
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
            .filter(|sel| sel.clip == clip && sel.effect == "roto_matte")
            .and_then(|sel| sel.index(&it.effects))
            .or_else(|| it.effects.iter().position(|e| e.effect == "roto_matte")),
    }
    .filter(|&i| it.effects.get(i).is_some_and(|e| e.effect == "roto_matte"))
    .ok_or_else(|| bad("roto", "no Roto Matte effect on clip"))?;
    Ok((seq_id, clip, ei))
}

fn add_stroke(s: &mut Session, p: &Value) -> Result<Value> {
    let (seq_id, clip, ei) = resolve_target(s, p)?;
    let kind = match str_p(p, "kind").unwrap_or("fg") {
        "fg" | "foreground" | "+" => RotoBrushKind::Fg,
        "bg" | "background" | "-" => RotoBrushKind::Bg,
        "refine" | "edge" => RotoBrushKind::Refine,
        other => return Err(bad("roto.addStroke", format!("unknown kind `{other}`: fg, bg, or refine"))),
    };
    let arr = p.get("points").and_then(Value::as_array).ok_or_else(|| bad("roto.addStroke", "`points` array required"))?;
    let mut pts: Vec<[f32; 2]> = Vec::with_capacity(arr.len());
    for item in arr {
        let pair = item.as_array().filter(|a| a.len() == 2).ok_or_else(|| bad("roto.addStroke", "each point must be [nx, ny]"))?;
        let x = pair[0].as_f64().unwrap_or(0.0) as f32;
        let y = pair[1].as_f64().unwrap_or(0.0) as f32;
        if x.is_finite() && y.is_finite() {
            pts.push([x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)]);
        }
    }
    if pts.is_empty() {
        return Err(bad("roto.addStroke", "at least one finite point required"));
    }
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let (_, it) = seq.find_item(clip).ok_or_else(|| bad("roto.addStroke", "no such clip"))?;
    let rate = s.project.item(it.item).map(|i| i.frame_rate()).unwrap_or(seq.settings.frame_rate);
    let half_frame = (rate.frame_duration().0 / 2).max(1);
    let size = filmcraft_render::source_size(&s.project, it.item).unwrap_or((seq.settings.width, seq.settings.height));
    let def_radius_px = it.effects[ei].param("brush_radius").and_then(|p| p.value.as_f64()).unwrap_or(18.0);
    let radius_norm = f64_p(p, "radius").map(|r| r as f32).unwrap_or_else(|| (def_radius_px as f32 / size.0.max(1) as f32).clamp(0.002, 0.25));
    let ph = time_p(s, p, "").unwrap_or(s.playhead());
    let mt = it.source_time_at(ph.clamp(it.start, it.end() - Tick(1)));
    let old_hash = strokes_hash(strokes_json(&it.effects[ei]));
    invalidate_matte_cache(old_hash);

    let stroke = RotoStroke { kind, radius: radius_norm, pts };
    let mut total_at_frame = 0usize;
    s.edit("Paint Roto Stroke", |pr, _| {
        let seq = pr.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let (_, it) = seq.find_item_mut(clip).ok_or(filmcraft_edit::EditError::NoItem(clip))?;
        let e = it.effects.get_mut(ei).ok_or_else(|| bad("roto.addStroke", "effect is gone"))?;
        let mut keys = parse_strokes(strokes_json(e));
        if let Some(bucket) = keys.iter_mut().find(|k| (k.time - mt.0).abs() <= half_frame) {
            bucket.strokes.push(stroke.clone());
            total_at_frame = bucket.strokes.len();
        } else {
            keys.push(RotoKeyStrokes { time: mt.0, strokes: vec![stroke.clone()] });
            keys.sort_by_key(|k| k.time);
            total_at_frame = 1;
        }
        let encoded = encode_strokes(&keys);
        if let Some(param) = e.params.get_mut("strokes") {
            param.value = ParamValue::Text(encoded);
        }
        Ok(())
    })?;
    Ok(json!({"clip": clip.0, "effect": ei, "strokesAtFrame": total_at_frame}))
}

fn clear_strokes(s: &mut Session, p: &Value) -> Result<Value> {
    let (seq_id, clip, ei) = resolve_target(s, p)?;
    let all = bool_p(p, "all").unwrap_or(false);
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let (_, it) = seq.find_item(clip).ok_or_else(|| bad("roto.clearStrokes", "no such clip"))?;
    let rate = s.project.item(it.item).map(|i| i.frame_rate()).unwrap_or(seq.settings.frame_rate);
    let half_frame = (rate.frame_duration().0 / 2).max(1);
    let ph = time_p(s, p, "").unwrap_or(s.playhead());
    let mt = it.source_time_at(ph.clamp(it.start, it.end() - Tick(1)));
    let old_hash = strokes_hash(strokes_json(&it.effects[ei]));
    invalidate_matte_cache(old_hash);

    s.edit("Clear Roto Strokes", move |pr, _| {
        let seq = pr.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let (_, it) = seq.find_item_mut(clip).ok_or(filmcraft_edit::EditError::NoItem(clip))?;
        let e = it.effects.get_mut(ei).ok_or_else(|| bad("roto.clearStrokes", "effect is gone"))?;
        let mut keys = parse_strokes(strokes_json(e));
        if all {
            keys.clear();
        } else {
            keys.retain(|k| (k.time - mt.0).abs() > half_frame);
        }
        if let Some(param) = e.params.get_mut("strokes") {
            param.value = ParamValue::Text(encode_strokes(&keys));
        }
        Ok(())
    })?;
    Ok(json!({"clip": clip.0, "effect": ei, "all": all}))
}

fn propagate(s: &mut Session, p: &Value) -> Result<Value> {
    let (seq_id, clip, ei) = resolve_target(s, p)?;
    if s.roto_jobs.iter().any(|j| j.clip == clip && j.effect == ei) {
        return Err(bad("roto.propagate", "this Roto Matte is already propagating"));
    }
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let (_, it) = seq.find_item(clip).ok_or_else(|| bad("roto.propagate", "no such clip"))?;
    let it = it.clone();
    let eff = it.effects[ei].clone();
    let raw_strokes = strokes_json(&eff).to_string();
    let keys = parse_strokes(&raw_strokes);
    if keys.is_empty() {
        return Err(bad("roto.propagate", "paint at least one Foreground stroke before propagating"));
    }
    let s_hash = strokes_hash(&raw_strokes);
    let backward = match str_p(p, "direction").unwrap_or("forward") {
        "forward" => false,
        "backward" => true,
        d => return Err(bad("roto.propagate", format!("direction `{d}`: forward or backward"))),
    };
    let rate = s.project.item(it.item).map(|i| i.frame_rate()).unwrap_or(seq.settings.frame_rate);
    let fd = rate.frame_duration();
    let half_frame = (fd.0 / 2).max(1);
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
        return Err(bad("roto.propagate", if backward { "already at the clip's first frame" } else { "already at the clip's last frame" }));
    }
    // Mod: a decoder of its own (as exports and proxies take): the monitors' shared source seeks back to the
    // playhead on every repaint, and each step after it decoded forward again from the last keyframe, so the job
    // slowed down the further it got.
    let src = filmcraft_render::SourceProvider::source(
        &s.media.full_res_provider(s.project.clone(), s.services.clone()).own_sources(),
        it.item,
    )
    .or_else(|| s.source(it.item))
    .ok_or_else(|| EngineError::Other("the clip has no media to propagate".into()))?;
    let size = filmcraft_render::source_size(&s.project, it.item).ok_or_else(|| bad("roto.propagate", "the clip has no picture"))?;
    let scale = (ROTO_WORK_W as f64 / size.0.max(1) as f64).min(1.0) as f32;
    let edge_r_px = eff.param("edge_radius").and_then(|p| p.value.as_f64()).unwrap_or(6.0) as f32;
    let edge_r_work = (edge_r_px * scale).round() as usize;

    let model = ready_model();
    let model_scale = (ROTO_MODEL_W as f64 / size.0.max(1) as f64).min(1.0) as f32;
    let id = s.jobs.iter().map(|j| j.id).max().unwrap_or(0) + 1;
    let label = format!("Roto Propagate ({})", if backward { "backward" } else { "forward" });
    let job = crate::Job { id, label, kind: Default::default(), progress: Default::default(), result: Default::default() };
    job.progress.total.store(steps as u64, Ordering::Relaxed);
    let (prog, res) = (job.progress.clone(), job.result.clone());

    let run = move || {
        let t0 = web_time::Instant::now();
        if let Some(model) = model {
            let plan = ModelPlan { mt0, fd, steps, backward, half_frame, s_hash, edge_r_px, scale: model_scale };
            let (done, err) = propagate_with_model(&*model, &src, &keys, &plan, &prog);
            finish_propagation(&prog, &res, done, err, t0);
            return;
        }
        let decode_work = |t: Tick| -> Option<(usize, usize, Vec<[f32; 3]>, filmcraft_render::track::Gray)> {
            let f = src.video_frame(filmcraft_media::FrameRequest { time: t, scale }).ok()?;
            Some(work_from_rgba8(f.width as usize, f.height as usize, &f.to_rgba8()))
        };
        let mut err: Option<String> = None;
        let mut done = 0u64;
        match decode_work(mt0) {
            None => err = Some("can't decode the base frame".into()),
            Some((ww, wh, ycc0, mut prev_gray)) => {
                let mut cur_alpha = if let Some(cached) = get_cached_matte(s_hash, mt0.0).filter(|c| c.w == ww && c.h == wh) {
                    cached.to_f32()
                } else if let Some(st) = strokes_for_time(&keys, mt0.0, half_frame)
                    && let Some(a) = segment_from_strokes(ww, wh, &ycc0, &prev_gray.px, st, edge_r_work)
                {
                    put_cached_matte(s_hash, mt0.0, Arc::new(CachedMatte::from_f32(ww, wh, &a)));
                    a
                } else {
                    err = Some("no foreground stroke on base frame".into());
                    Vec::new()
                };

                if err.is_none() {
                    for step in 1..=steps {
                        if prog.cancel.load(Ordering::Relaxed) {
                            err = Some("stopped".into());
                            break;
                        }
                        let t = if backward { mt0 - Tick(fd.0 * step as i64) } else { mt0 + Tick(fd.0 * step as i64) };
                        let Some((nw, nh, ycc_n, next_gray)) = decode_work(t) else {
                            err = Some(format!("can't decode frame {step}"));
                            break;
                        };
                        if nw != ww || nh != wh {
                            err = Some("frame dimensions changed during propagation".into());
                            break;
                        }
                        let extra_strokes = keys.iter().find(|k| (k.time - t.0).abs() <= half_frame).map(|k| k.strokes.as_slice()).unwrap_or(&[]);
                        let next_alpha = propagate_step(ww, wh, &prev_gray, &next_gray, &ycc_n, &cur_alpha, extra_strokes, edge_r_work);
                        put_cached_matte(s_hash, t.0, Arc::new(CachedMatte::from_f32(ww, wh, &next_alpha)));
                        cur_alpha = next_alpha;
                        prev_gray = next_gray;
                        done += 1;
                        prog.done.store(done, Ordering::Relaxed);
                        *prog.status.lock().unwrap_or_else(|e| e.into_inner()) = format!("Frame {step} of {steps}");
                    }
                }
            }
        }
        finish_propagation(&prog, &res, done, err, t0);
    };

    let run = crate::export_tools::guard_job(job.progress.clone(), job.result.clone(), run);
    s.jobs.push(job);
    s.roto_jobs.push(PendingRoto { job: id, clip, effect: ei, seq: seq_id, epoch: s.document_epoch });
    let wait = bool_p(p, "wait").unwrap_or(false);
    if wait || cfg!(target_arch = "wasm32") {
        run();
        poll(s);
    } else {
        std::thread::Builder::new().name("filmcraft-roto-propagate".into()).spawn(run).map_err(|e| EngineError::Other(e.to_string()))?;
    }
    let st = s.jobs.iter().find(|j| j.id == id).map(crate::Job::to_json).unwrap_or(Value::Null);
    Ok(json!({"job": id, "frames": steps, "status": st}))
}

type JobResult = std::sync::Mutex<Option<std::result::Result<filmcraft_export::Report, String>>>;

fn finish_propagation(prog: &filmcraft_export::Progress, res: &JobResult, done: u64, err: Option<String>, t0: web_time::Instant) {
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
    *prog.status.lock().unwrap_or_else(|e| e.into_inner()) = match &err {
        Some(e) => format!("{e} ({done} frame(s) propagated)"),
        None => format!("Propagated {done} frame(s) in {secs:.1}s"),
    };
    prog.finished.store(true, Ordering::Relaxed);
    *res.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
}

/// What a model propagation walks over.
struct ModelPlan {
    mt0: Tick,
    fd: Tick,
    steps: usize,
    backward: bool,
    half_frame: i64,
    s_hash: u64,
    edge_r_px: f32,
    scale: f32,
}

/// Carry the matte frame by frame with the segmentation model: each frame is segmented from the
/// previous frame's matte plus any strokes painted on it. Returns frames done and the error.
fn propagate_with_model(
    model: &dyn RotoModel,
    src: &filmcraft_media::SharedSource,
    keys: &[RotoKeyStrokes],
    plan: &ModelPlan,
    prog: &filmcraft_export::Progress,
) -> (u64, Option<String>) {
    let decode = |t: Tick| -> Option<(usize, usize, Vec<u8>)> {
        let f = src.video_frame(filmcraft_media::FrameRequest { time: t, scale: plan.scale }).ok()?;
        Some((f.width as usize, f.height as usize, f.to_rgba8()))
    };
    let segment = |w: usize, h: usize, rgba: &[u8], strokes: &[RotoStroke], prev: Option<(usize, usize, &[f32])>| -> Option<Vec<f32>> {
        let (side, grid) = model.segment(w, h, rgba, strokes, prev)?;
        let r = (plan.edge_r_px * plan.scale).round() as usize;
        Some(matte_from_grid_rgb(side, &grid, w, h, rgba, strokes, r))
    };
    let Some((w, h, rgba0)) = decode(plan.mt0) else { return (0, Some("can't decode the base frame".into())) };
    let base_strokes = strokes_for_time(keys, plan.mt0.0, plan.half_frame).unwrap_or(&[]);
    let mut cur = match get_cached_matte(plan.s_hash, plan.mt0.0).filter(|c| c.w == w && c.h == h) {
        Some(c) => c.to_f32(),
        None => match segment(w, h, &rgba0, base_strokes, None) {
            Some(a) => {
                put_cached_matte(plan.s_hash, plan.mt0.0, Arc::new(CachedMatte::from_f32(w, h, &a)));
                a
            }
            None => return (0, Some("no foreground stroke on base frame".into())),
        },
    };
    let mut done = 0u64;
    // Decode backward propagation in ascending chunks so long-GOP H.264/MKV decoders run
    // sequentially forward, then segment each chunk in reverse order.
    const BACK_CHUNK: usize = 16;
    let mut step = 1usize;
    while step <= plan.steps {
        if prog.cancel.load(Ordering::Relaxed) {
            return (done, Some("stopped".into()));
        }
        let batch: Vec<(usize, Tick, Option<(usize, usize, Vec<u8>)>)> = if plan.backward {
            let end_step = (step + BACK_CHUNK - 1).min(plan.steps);
            let mut decoded = Vec::with_capacity(end_step - step + 1);
            for s_idx in (step..=end_step).rev() {
                if prog.cancel.load(Ordering::Relaxed) {
                    return (done, Some("stopped".into()));
                }
                let t = plan.mt0 - Tick(plan.fd.0 * s_idx as i64);
                decoded.push((s_idx, t, decode(t)));
            }
            decoded.reverse();
            decoded
        } else {
            let t = plan.mt0 + Tick(plan.fd.0 * step as i64);
            vec![(step, t, decode(t))]
        };
        for (s_idx, t, frame_opt) in batch {
            if prog.cancel.load(Ordering::Relaxed) {
                return (done, Some("stopped".into()));
            }
            let Some((nw, nh, rgba)) = frame_opt else { return (done, Some(format!("can't decode frame {s_idx}"))) };
            if (nw, nh) != (w, h) {
                return (done, Some("frame dimensions changed during propagation".into()));
            }
            let extra = keys.iter().find(|k| (k.time - t.0).abs() <= plan.half_frame).map(|k| k.strokes.as_slice()).unwrap_or(&[]);
            let Some(next) = segment(w, h, &rgba, extra, Some((w, h, &cur))) else {
                return (done, Some(format!("the model could not segment frame {s_idx}")));
            };
            put_cached_matte(plan.s_hash, t.0, Arc::new(CachedMatte::from_f32(w, h, &next)));
            cur = next;
            done += 1;
            prog.done.store(done, Ordering::Relaxed);
            *prog.status.lock().unwrap_or_else(|e| e.into_inner()) = format!("Frame {s_idx} of {}", plan.steps);
        }
        step += if plan.backward { BACK_CHUNK } else { 1 };
    }
    (done, None)
}

fn to_mask(s: &mut Session, p: &Value) -> Result<Value> {
    let (seq_id, clip, ei) = resolve_target(s, p)?;
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let (_, it) = seq.find_item(clip).ok_or_else(|| bad("roto.toMask", "no such clip"))?;
    let eff = &it.effects[ei];
    let raw = strokes_json(eff);
    let keys = parse_strokes(raw);
    if keys.is_empty() {
        return Err(bad("roto.toMask", "paint Foreground strokes before converting to a mask"));
    }
    let s_hash = strokes_hash(raw);
    let ph = time_p(s, p, "").unwrap_or(s.playhead());
    let mt = it.source_time_at(ph.clamp(it.start, it.end() - Tick(1)));
    let size = filmcraft_render::source_size(&s.project, it.item).unwrap_or((seq.settings.width, seq.settings.height));

    let (mw, mh, alpha) = if let Some(cached) = get_cached_matte(s_hash, mt.0) {
        (cached.w, cached.h, cached.to_f32())
    } else {
        let src = s.source(it.item).ok_or_else(|| EngineError::Other("the clip has no media".into()))?;
        let scale = (ROTO_WORK_W as f64 / size.0.max(1) as f64).min(1.0) as f32;
        let f = src.video_frame(filmcraft_media::FrameRequest { time: mt, scale }).map_err(|e| EngineError::Other(e.to_string()))?;
        let (ww, wh, ycc, gray) = work_from_rgba8(f.width as usize, f.height as usize, &f.to_rgba8());
        let st = strokes_for_time(&keys, mt.0, 2000).ok_or_else(|| bad("roto.toMask", "no strokes found"))?;
        let edge_r_px = eff.param("edge_radius").and_then(|p| p.value.as_f64()).unwrap_or(6.0) as f32;
        let edge_r_work = (edge_r_px * scale).round() as usize;
        let a = segment_from_strokes(ww, wh, &ycc, &gray.px, st, edge_r_work).ok_or_else(|| bad("roto.toMask", "couldn't segment foreground"))?;
        put_cached_matte(s_hash, mt.0, Arc::new(CachedMatte::from_f32(ww, wh, &a)));
        (ww, wh, a)
    };

    let path = matte_to_mask_path(mw, mh, &alpha, size.0.max(1) as f64, size.1.max(1) as f64)
        .ok_or_else(|| bad("roto.toMask", "matte is empty; nothing to convert to a mask"))?;
    let verts = path.vertices.len();
    let mut mask_index = 0usize;
    let mut opacity_ei = 0usize;

    s.edit("Convert Roto Matte to Bézier Mask", |pr, st| {
        let seq = pr.sequence_mut(seq_id).ok_or(EngineError::NoSequence)?;
        let (_, it) = seq.find_item_mut(clip).ok_or(filmcraft_edit::EditError::NoItem(clip))?;
        let oi = it.effects.iter().position(|e| e.effect == "opacity").ok_or_else(|| bad("roto.toMask", "clip has no Opacity effect"))?;
        opacity_ei = oi;
        let name = format!("Roto Mask {}", it.effects[oi].masks.len() + 1);
        it.effects[oi].masks.push(Mask::new(name, path.clone()));
        mask_index = it.effects[oi].masks.len() - 1;
        st.selected_effect = None;
        st.selected_mask = Some(crate::masks::MaskSel { clip, effect: oi, mask: mask_index });
        Ok(())
    })?;

    Ok(json!({"clip": clip.0, "effect": opacity_ei, "mask": mask_index, "vertices": verts}))
}

pub fn discard_jobs(s: &mut Session) {
    for pj in std::mem::take(&mut s.roto_jobs) {
        if let Some(j) = s.jobs.iter().find(|j| j.id == pj.job) {
            j.progress.cancel.store(true, Ordering::Relaxed);
        }
    }
}

pub fn poll(s: &mut Session) {
    let mut i = 0;
    while i < s.roto_jobs.len() {
        if s.roto_jobs[i].epoch != s.document_epoch {
            if let Some(j) = s.jobs.iter().find(|j| j.id == s.roto_jobs[i].job) {
                j.progress.cancel.store(true, Ordering::Relaxed);
            }
            s.roto_jobs.remove(i);
            continue;
        }
        let finished = s.jobs.iter().find(|j| j.id == s.roto_jobs[i].job).is_none_or(|j| j.progress.finished.load(Ordering::Relaxed));
        if finished {
            s.roto_jobs.remove(i);
            continue;
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roto_add_clear_and_undo_strokes() {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let cid = s.active_sequence().unwrap().video_tracks[0].items[0].id;
        s.state.selection = vec![cid];
        s.execute("effects.apply", json!({"clip": cid.0, "effect": "roto_matte"})).unwrap();

        let r = s.execute("roto.addStroke", json!({"clip": cid.0, "kind": "fg", "radius": 0.03, "points": [[0.4, 0.4], [0.6, 0.6]]})).unwrap();
        assert_eq!(r["strokesAtFrame"], 1);

        s.execute("roto.clearStrokes", json!({"clip": cid.0})).unwrap();
        let seq = s.active_sequence().unwrap();
        let (_, it) = seq.find_item(cid).unwrap();
        let eff = it.effects.iter().find(|e| e.effect == "roto_matte").unwrap();
        assert!(parse_strokes(strokes_json(eff)).is_empty());

        // Undo restores the painted stroke cleanly
        s.execute("edit.undo", json!({})).unwrap();
        let seq = s.active_sequence().unwrap();
        let (_, it) = seq.find_item(cid).unwrap();
        let eff = it.effects.iter().find(|e| e.effect == "roto_matte").unwrap();
        assert_eq!(parse_strokes(strokes_json(eff))[0].strokes.len(), 1);
    }
}
