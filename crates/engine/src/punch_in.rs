//! `motion.punchIn`: a camera-style push-in on clips, written as a handful of eased keys.
//!
//! One call replaces the dense every-few-frames keying an agent would otherwise write: Motion
//! Scale gets keys at the start and end of the move (and of the move back out), and Motion
//! Position gets matching keys so the chosen point of the picture stays at the same place in the
//! frame while it grows. Every segment of a move carries the same cubic-bezier easing, so the
//! point holds still at every instant, not only at the key times. All clips change in one undo
//! step.

use filmcraft_geom::Vec2;
use filmcraft_project::{ClipId, Param, ParamValue, Sequence, TrackItem, ease_segment};
use filmcraft_time::{TICKS_PER_SECOND, Tick};
use serde_json::{Value, json};

use crate::commands::{CommandSpec, NamedKeys, bad, bool_p, clips_p, f64_p, has_seq};
use crate::{Result, Session};

const ID: &str = "motion.punchIn";
const DEFAULT_DURATION: f64 = 0.4;
const EASE_IN_OUT: [f64; 4] = [0.42, 0.0, 0.58, 1.0];

/// A named easing, or an explicit `[x1, y1, x2, y2]` / `{"x1":..}` cubic-bezier (CSS order).
fn easing(p: &Value, key: &str) -> Result<[f64; 4]> {
    let Some(v) = p.get(key).filter(|v| !v.is_null()) else { return Ok(EASE_IN_OUT) };
    let curve = match v {
        Value::String(name) => match name.to_ascii_lowercase().replace(['-', '_', ' '], "").as_str() {
            "linear" => [0.0, 0.0, 1.0, 1.0],
            "easein" => [0.42, 0.0, 1.0, 1.0],
            "easeout" => [0.0, 0.0, 0.58, 1.0],
            "easeinout" | "ease" | "smooth" => EASE_IN_OUT,
            _ => return Err(bad(ID, format!("`{key}`: unknown easing `{name}` (linear, easeIn, easeOut, easeInOut, or a cubic-bezier)"))),
        },
        Value::Array(a) => {
            let n: Vec<f64> = a.iter().filter_map(Value::as_f64).collect();
            <[f64; 4]>::try_from(n).map_err(|_| bad(ID, format!("`{key}`: a bezier needs four numbers [x1, y1, x2, y2]")))?
        }
        Value::Object(_) => {
            let g = |k: &str| v.get(k).and_then(Value::as_f64);
            match (g("x1"), g("y1"), g("x2"), g("y2")) {
                (Some(a), Some(b), Some(c), Some(d)) => [a, b, c, d],
                _ => return Err(bad(ID, format!("`{key}`: a bezier object needs x1, y1, x2 and y2"))),
            }
        }
        _ => return Err(bad(ID, format!("`{key}` must be an easing name or a bezier"))),
    };
    let [x1, y1, x2, y2] = curve;
    if !curve.iter().all(|v| v.is_finite()) || !(0.0..=1.0).contains(&x1) || !(0.0..=1.0).contains(&x2) || y1.abs() > 4.0 || (y2 - 1.0).abs() > 4.0 {
        return Err(bad(ID, format!("`{key}`: x1 and x2 must be within 0..1, y1 and y2 within -3..4")));
    }
    Ok(curve)
}

fn seconds(p: &Value, key: &str, default: Option<f64>) -> Result<Option<f64>> {
    match p.get(key).filter(|v| !v.is_null()) {
        None => Ok(default),
        Some(v) => match v.as_f64() {
            Some(x) if x.is_finite() && (0.0..=86_400.0).contains(&x) => Ok(Some(x)),
            _ => Err(bad(ID, format!("`{key}` must be a number of seconds from 0 to 86400"))),
        },
    }
}

fn ticks(seconds: f64) -> Tick {
    Tick((seconds * TICKS_PER_SECOND as f64).round() as i64)
}

/// Where one clip's move starts from, measured before any key is written.
struct Plan {
    clip: ClipId,
    /// Media times of the keys: move starts, ends, back-out starts, back-out ends.
    times: [Tick; 4],
    out: bool,
    scale0: f64,
    scale_width0: f64,
    uniform: bool,
    /// Position and the point, in sequence pixels.
    position0: Vec2,
    point: Vec2,
}

/// The timeline times (start, end, out start, out end) of a move, kept inside the clip.
fn timeline_times(it: &TrackItem, at: f64, duration: f64, hold: Option<f64>, out: Option<f64>) -> std::result::Result<[Tick; 4], String> {
    let (start, end) = (it.start, it.end());
    let t0 = start + ticks(at);
    let t1 = (t0 + ticks(duration)).min(end);
    if t0 >= end || t1 <= t0 {
        return Err("the move starts after the clip ends".into());
    }
    let Some(out_duration) = out else { return Ok([t0, t1, t1, t1]) };
    let (t2, t3) = match hold {
        Some(h) => {
            let t2 = t1 + ticks(h);
            (t2, (t2 + ticks(out_duration)).min(end))
        }
        None => (end - ticks(out_duration), end),
    };
    let t2 = t2.max(t1);
    if t3 <= t2 || t2 >= end {
        return Err("the clip is too short for the move in and the move out".into());
    }
    Ok([t0, t1, t2, t3])
}

fn plan_clip(s: &Session, seq: &Sequence, clip: ClipId, point: (f64, f64), spec: &Spec) -> std::result::Result<Plan, String> {
    let (track, it) = seq.find_item(clip).ok_or("no such clip")?;
    if !seq.video_tracks.iter().any(|t| t.id == track) {
        return Err("not a video clip".into());
    }
    if it.reverse {
        return Err("reversed clips are not supported".into());
    }
    let times = timeline_times(it, spec.at, spec.duration, spec.hold, spec.out)?;
    let t0 = times[0];
    let mt = it.effect_time_at(t0);
    let size = filmcraft_render::source_size(&s.project, it.item).unwrap_or((seq.settings.width, seq.settings.height));
    let m = filmcraft_render::motion_matrix(seq, it, size, filmcraft_render::source_par(&s.project, it.item), mt);
    let motion = it.effect("motion").filter(|e| e.enabled);
    let anchor = motion
        .map(|e| e.vec2_at("anchor", mt))
        .filter(|a| a.x.is_finite() && a.y.is_finite())
        .unwrap_or(Vec2::new(f64::from(size.0) / 2.0, f64::from(size.1) / 2.0));
    let position0 = m.apply(anchor);
    let at_key = |t: Tick| it.effect_time_at(t);
    Ok(Plan {
        clip,
        times: times.map(at_key),
        out: spec.out.is_some(),
        scale0: motion.map_or(100.0, |e| e.f64_at("scale", mt)),
        scale_width0: motion.map_or(100.0, |e| e.f64_at("scale_width", mt)),
        uniform: motion.and_then(|e| e.param("uniform_scale")).and_then(|p| p.value.as_bool()).unwrap_or(true),
        position0,
        point: Vec2::new(f64::from(seq.settings.width) * point.0, f64::from(seq.settings.height) * point.1),
    })
}

struct Spec {
    at: f64,
    duration: f64,
    hold: Option<f64>,
    /// Duration of the move back out, when there is one.
    out: Option<f64>,
    factor: f64,
    ease_in: [f64; 4],
    ease_out: [f64; 4],
}

/// Write `keys` (time, value) into `prm`, replacing every key inside their time span, and ease
/// the segments of the moves: `(index of the first key, curve)`.
fn write_keys(prm: &mut Param, keys: &[(Tick, ParamValue)], moves: &[(usize, [f64; 4])]) {
    let (first, last) = (keys[0].0, keys[keys.len() - 1].0);
    prm.keyframes.retain(|k| k.time < first || k.time > last);
    for (t, v) in keys {
        prm.put_keyframe(*t, v.clone());
    }
    for (i, curve) in moves {
        let (ta, tb) = (keys[*i].0, keys[*i + 1].0);
        let Ok(a) = prm.keyframes.binary_search_by_key(&ta, |k| k.time) else { continue };
        let (lo, hi) = prm.keyframes.split_at_mut(a + 1);
        ease_segment(&mut lo[a], &mut hi[0], *curve);
        debug_assert_eq!(hi[0].time, tb);
    }
    // a still stretch between two moves holds its value
    if keys.len() == 4
        && let Some(k) = prm.keyframes.iter_mut().find(|k| k.time == keys[1].0)
    {
        k.interp = filmcraft_project::Interpolation::Hold;
    }
}

fn ensure_param<'a>(it: &'a mut TrackItem, id: &str) -> Option<&'a mut Param> {
    if it.effect("motion").is_none() {
        it.effects.push(filmcraft_project::find_effect("motion")?.instance());
    }
    let e = it.effect_mut("motion")?;
    e.enabled = true;
    if !e.params.contains_key(id) {
        let d = e.def()?.param(id)?;
        e.params.insert(id.to_string(), Param::new(d.default.clone()));
    }
    e.param_mut(id)
}

fn apply(it: &mut TrackItem, plan: &Plan, spec: &Spec) {
    let [t0, t1, t2, t3] = plan.times;
    let k = spec.factor;
    // Scale and Position are linear in each other, so equal easing on both keeps the point still.
    let keys_of = |v0: f64| -> Vec<(Tick, f64)> {
        let mut v = vec![(t0, v0), (t1, v0 * k)];
        if plan.out {
            v.extend([(t2, v0 * k), (t3, v0)]);
        }
        v
    };
    let moves: Vec<(usize, [f64; 4])> = if plan.out { vec![(0, spec.ease_in), (2, spec.ease_out)] } else { vec![(0, spec.ease_in)] };
    let floats = |v0: f64| keys_of(v0).into_iter().map(|(t, v)| (t, ParamValue::Float(v))).collect::<Vec<_>>();
    let mut scaled = vec![("scale", plan.scale0)];
    if !plan.uniform {
        scaled.push(("scale_width", plan.scale_width0));
    }
    for (id, v0) in scaled {
        if let Some(prm) = ensure_param(it, id) {
            write_keys(prm, &floats(v0), &moves);
        }
    }
    // the point stays: Position(s) = point - (s / s0) * (point - Position0)
    let at = |factor: f64| plan.point - (plan.point - plan.position0) * factor;
    let needs_position = (plan.point - plan.position0).length() > 1e-6;
    if needs_position && let Some(prm) = ensure_param(it, "position") {
        let keys: Vec<(Tick, ParamValue)> = keys_of(1.0).into_iter().map(|(t, f)| (t, ParamValue::Vec2(at(f)))).collect();
        write_keys(prm, &keys, &moves);
    }
}

pub(crate) fn run(s: &mut Session, p: &Value) -> Result<Value> {
    let factor = f64_p(p, "scale").unwrap_or(1.3);
    if !(factor.is_finite() && factor > 0.0 && factor <= 100.0) {
        return Err(bad(ID, "`scale` is a zoom factor above 0 and up to 100 (1.3 zooms in 30%)"));
    }
    let point = match p.get("point").filter(|v| !v.is_null()) {
        None => (0.5, 0.5),
        Some(v) => {
            let xy = match (v.get("x").and_then(Value::as_f64), v.get("y").and_then(Value::as_f64)) {
                (Some(x), Some(y)) => Some((x, y)),
                _ => v.as_array().and_then(|a| Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))),
            };
            xy.filter(|(x, y)| x.is_finite() && y.is_finite() && (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y))
                .ok_or_else(|| bad(ID, "`point` is {x, y} within 0..1 of the frame"))?
        }
    };
    let duration = seconds(p, "duration", Some(DEFAULT_DURATION))?.unwrap_or(DEFAULT_DURATION);
    let out_on = bool_p(p, "out").unwrap_or(false);
    let out_duration = seconds(p, "outDuration", Some(duration))?.unwrap_or(duration);
    if duration <= 0.0 || (out_on && out_duration <= 0.0) {
        return Err(bad(ID, "`duration` must be above 0"));
    }
    let spec = Spec {
        at: seconds(p, "at", Some(0.0))?.unwrap_or(0.0),
        duration,
        hold: seconds(p, "hold", None)?,
        out: out_on.then_some(out_duration),
        factor,
        ease_in: easing(p, "easeIn")?,
        ease_out: easing(p, "easeOut")?,
    };
    let clips = clips_p(s, p);
    if clips.is_empty() {
        return Err(bad(ID, "no clips: pass `clips` or select some"));
    }
    let seq = s.active_sequence().ok_or(crate::EngineError::NoSequence)?;
    let (mut plans, mut skipped) = (Vec::new(), Vec::new());
    for c in clips {
        match plan_clip(s, seq, c, point, &spec) {
            Ok(plan) => plans.push(plan),
            Err(why) => skipped.push(json!({"clip": c.0, "reason": why})),
        }
    }
    if plans.is_empty() {
        let why = skipped.first().and_then(|v| v["reason"].as_str()).unwrap_or("nothing to do");
        return Err(bad(ID, format!("no clip can take the move: {why}")));
    }
    let done: Vec<u64> = plans.iter().map(|p| p.clip.0).collect();
    s.edit_sequence("Punch In", |q, _, _| {
        for plan in &plans {
            if let Some((_, it)) = q.find_item_mut(plan.clip) {
                apply(it, plan, &spec);
            }
        }
        Ok(())
    })?;
    Ok(json!({"clips": done, "skipped": skipped, "scale": factor}))
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: ID,
        label: "Punch In",
        menu: &[],
        shortcut: None,
        params: r#"{"clips":[id]? (default: the selection),"point":{"x":0..1,"y":0..1}? (the spot of the frame that stays put; default the centre),"scale":f64? (zoom factor relative to the clip's current Scale, default 1.3),"at":seconds? (when the move starts, from the clip start; default 0),"duration":seconds? (length of the zoom in; default 0.4),"hold":seconds? (how long to stay zoomed before moving out; default until the move out or the clip end),"out":bool? (zoom back out; default false),"outDuration":seconds? (default = duration; with out and no hold the move ends at the clip end),"easeIn":easing? (curve of the zoom in),"easeOut":easing? (curve of the zoom out); an easing is "linear"|"easeIn"|"easeOut"|"easeInOut" (default) or a cubic-bezier [x1,y1,x2,y2]}"#,
        enabled: has_seq,
        run,
        journal: true,
        named: NamedKeys::NONE,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::Interpolation;

    fn demo() -> (Session, Vec<ClipId>) {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let clips = s.active_sequence().unwrap().video_tracks[0].items.iter().take(2).map(|i| i.id).collect();
        (s, clips)
    }

    /// The scale and the on-screen position of source point `src` at timeline time `t`.
    fn probe(s: &Session, clip: ClipId, t: Tick, src: Vec2) -> (f64, Vec2) {
        let seq = s.active_sequence().unwrap();
        let it = seq.find_item(clip).unwrap().1;
        let mt = it.effect_time_at(t);
        let size = filmcraft_render::source_size(&s.project, it.item).unwrap();
        let m = filmcraft_render::motion_matrix(seq, it, size, filmcraft_render::source_par(&s.project, it.item), mt);
        (it.effect("motion").map_or(100.0, |e| e.f64_at("scale", mt)), m.apply(src))
    }

    fn key_counts(s: &Session, clip: ClipId) -> (usize, usize) {
        let e = s.active_sequence().unwrap().find_item(clip).unwrap().1.effect("motion").unwrap();
        (e.param("scale").map_or(0, |p| p.keyframes.len()), e.param("position").map_or(0, |p| p.keyframes.len()))
    }

    #[test]
    fn scale_follows_the_move_and_the_chosen_point_stays_on_screen() {
        let (mut s, clips) = demo();
        let c = clips[0];
        let start = s.active_sequence().unwrap().find_item(c).unwrap().1.start;
        let (w, h) = {
            let q = s.active_sequence().unwrap();
            (f64::from(q.settings.width), f64::from(q.settings.height))
        };
        let size = {
            let seq = s.active_sequence().unwrap();
            filmcraft_render::source_size(&s.project, seq.find_item(c).unwrap().1.item).unwrap()
        };
        let (scale0, _) = probe(&s, c, start, Vec2::ZERO);
        // an off-centre point, so Position has to compensate
        let src = Vec2::new(f64::from(size.0) * 0.25, f64::from(size.1) * 0.25);
        let (_, screen0) = probe(&s, c, start, src);
        let point = (screen0.x / w, screen0.y / h);
        s.execute(ID, json!({"clips":[c.0], "point":{"x":point.0,"y":point.1}, "scale":1.5, "duration":1.0, "easeIn":"easeInOut"})).unwrap();
        let second = Tick(TICKS_PER_SECOND);
        for (t, expected) in [(start, 1.0), (start + second / 2, 1.25), (start + second, 1.5), (start + second * 2, 1.5)] {
            let (scale, screen) = probe(&s, c, t, src);
            assert!((scale / scale0 - expected).abs() < 0.02, "scale at {t:?}: {scale} vs {expected} * {scale0}");
            assert!((screen.x - screen0.x).abs() < 0.5 && (screen.y - screen0.y).abs() < 0.5, "the point moved at {t:?}: {screen:?} vs {screen0:?}");
        }
        // an eased move is slower than linear at the start
        let (quarter, _) = probe(&s, c, start + second / 4, src);
        assert!(quarter / scale0 < 1.125, "ease-in starts slowly: {}", quarter / scale0);
        let (scale_keys, position_keys) = key_counts(&s, c);
        assert!((2..=4).contains(&scale_keys) && (2..=4).contains(&position_keys), "{scale_keys} {position_keys}");
    }

    #[test]
    fn centre_punch_in_needs_no_position_keys_and_out_returns_to_the_start_scale() {
        let (mut s, clips) = demo();
        let c = clips[0];
        let (start, end) = {
            let it = s.active_sequence().unwrap().find_item(c).unwrap().1.clone();
            (it.start, it.end())
        };
        let (scale0, _) = probe(&s, c, start, Vec2::ZERO);
        s.execute(ID, json!({"clips":[c.0], "scale":1.2, "duration":0.5, "out":true, "hold":0.5, "easeOut":[0.2, 0.0, 0.2, 1.0]})).unwrap();
        let (scale_keys, position_keys) = key_counts(&s, c);
        assert_eq!(scale_keys, 4);
        assert_eq!(position_keys, 0, "the centre point already stays put");
        let half = Tick(TICKS_PER_SECOND / 2);
        let (mid, _) = probe(&s, c, start + half + half / 2, Vec2::ZERO);
        assert!((mid / scale0 - 1.2).abs() < 1e-6, "held at the zoom");
        let (back, _) = probe(&s, c, (start + half * 4).min(end - Tick(1)), Vec2::ZERO);
        assert!((back / scale0 - 1.0).abs() < 1e-6, "back at the start scale, got {}", back / scale0);
        let e = s.active_sequence().unwrap().find_item(c).unwrap().1.effect("motion").unwrap();
        assert!(e.param("scale").unwrap().keyframes.iter().any(|k| k.interp == Interpolation::Bezier));
    }

    #[test]
    fn several_clips_are_one_undo_step_and_few_keys() {
        let (mut s, clips) = demo();
        assert!(clips.len() >= 2);
        let before = serde_json::to_value(&s.project).unwrap();
        let undo = s.history.undo.len();
        let r = s.execute(ID, json!({"clips": clips.iter().map(|c| c.0).collect::<Vec<_>>(), "point":{"x":0.7,"y":0.3}, "out":true, "duration":0.3})).unwrap();
        assert_eq!(r["clips"].as_array().unwrap().len(), clips.len());
        assert_eq!(s.history.undo.len(), undo + 1);
        for c in &clips {
            let (a, b) = key_counts(&s, *c);
            assert!(a <= 4 && b <= 4 && a >= 2, "{a} {b}");
        }
        s.undo();
        assert_eq!(serde_json::to_value(&s.project).unwrap(), before);
    }

    #[test]
    fn bad_requests_change_nothing() {
        let (mut s, clips) = demo();
        let before = serde_json::to_value(&s.project).unwrap();
        for p in [
            json!({"clips":[clips[0].0], "scale":0.0}),
            json!({"clips":[clips[0].0], "point":{"x":2.0,"y":0.5}}),
            json!({"clips":[clips[0].0], "easeIn":"bouncy"}),
            json!({"clips":[clips[0].0], "easeIn":[2.0,0.0,0.5,1.0]}),
            json!({"clips":[clips[0].0], "at":9999.0}),
            json!({"clips":[999_999]}),
        ] {
            assert!(s.execute(ID, p.clone()).is_err(), "{p}");
        }
        assert_eq!(serde_json::to_value(&s.project).unwrap(), before);
    }
}
