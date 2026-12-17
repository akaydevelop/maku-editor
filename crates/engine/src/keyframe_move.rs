//! Atomic edits of keys across effect/mask parameters: movement, where the common timeline delta
//! keeps relative timing intact, including at the clip boundaries, and interpolation. Selection
//! itself is a UI concern.
use std::collections::{BTreeMap, HashSet};

use filmcraft_project::{ClipId, Keyframe, Param, Sequence, TrackItem};
use filmcraft_time::Tick;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Result, Session, commands::bad};

const COMMAND: &str = "effects.moveKeyframes";
const MAX_KEYS: usize = 4096;

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
struct Key {
    clip: u64,
    effect: usize,
    param: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mask: Option<usize>,
    time: Tick,
}

type Lane = (u64, usize, Option<usize>, String);

fn param_mut<'a>(sequence: &'a mut Sequence, lane: &Lane, command: &str) -> Result<&'a mut Param> {
    let (_, it) = sequence.find_item_mut(ClipId(lane.0)).ok_or_else(|| bad(command, "clip does not exist"))?;
    let effect = it.effects.get_mut(lane.1).ok_or_else(|| bad(command, "effect does not exist"))?;
    match lane.2 {
        Some(mask) => effect.masks.get_mut(mask).and_then(|m| m.param_mut(&lane.3)),
        None => effect.params.get_mut(&lane.3),
    }
    .ok_or_else(|| bad(command, "parameter does not exist"))
}

fn direction(it: &TrackItem) -> f64 {
    it.speed.abs() * if it.reverse { -1.0 } else { 1.0 }
}

pub(crate) fn move_many(s: &mut Session, p: &Value) -> Result<Value> {
    let raw = p.get("keyframes").and_then(Value::as_array).ok_or_else(|| bad(COMMAND, "need keyframes"))?;
    if raw.is_empty() || raw.len() > MAX_KEYS {
        return Err(bad(COMMAND, "keyframe count must be between 1 and 4096"));
    }
    let requested = p.get("delta").and_then(Value::as_i64).ok_or_else(|| bad(COMMAND, "need an integer timeline delta"))?;
    let copy = p.get("copy").and_then(Value::as_bool).unwrap_or(false);
    let mut keys: Vec<Key> = serde_json::from_value(Value::Array(raw.clone())).map_err(|_| bad(COMMAND, "invalid keyframe reference"))?;
    let mut unique = HashSet::new();
    let mut saved = Vec::with_capacity(keys.len());
    let q = s.active_sequence().ok_or(crate::EngineError::NoSequence)?;
    let frame = q.settings.frame_rate.frame_duration();
    let (mut low, mut high) = (i64::MIN, i64::MAX);
    for key in &keys {
        if key.param.len() > 256 || !unique.insert(key.clone()) {
            return Err(bad(COMMAND, "duplicate or invalid keyframe reference"));
        }
        let (_, it) = q.find_item(ClipId(key.clip)).ok_or_else(|| bad(COMMAND, "clip does not exist"))?;
        let effect = it.effects.get(key.effect).ok_or_else(|| bad(COMMAND, "effect does not exist"))?;
        let param = match key.mask {
            Some(mask) => effect.masks.get(mask).and_then(|m| m.param(&key.param)),
            None => effect.params.get(&key.param),
        }
        .ok_or_else(|| bad(COMMAND, "parameter does not exist"))?;
        let k = param.keyframes.iter().find(|k| k.time == key.time).ok_or_else(|| bad(COMMAND, "keyframe does not exist"))?;
        let speed = direction(it);
        if !speed.is_finite() || speed == 0.0 || it.duration < frame {
            return Err(bad(COMMAND, "clip has no movable keyframe range"));
        }
        let a = it.moving_source_time_at(it.start);
        let b = it.moving_source_time_at(it.end() - frame);
        if key.time < a.min(b) || key.time > a.max(b) {
            return Err(bad(COMMAND, "keyframe is outside the visible clip range"));
        }
        let da = (a - key.time).0 as f64 / speed;
        let db = (b - key.time).0 as f64 / speed;
        low = low.max(da.min(db).ceil() as i64);
        high = high.min(da.max(db).floor() as i64);
        saved.push((k.clone(), speed));
    }
    if low > high {
        return Err(bad(COMMAND, "keyframes have no common movement range"));
    }
    let delta = requested.clamp(low, high);
    if delta == 0 {
        return Ok(json!({"delta":0,"keyframes":keys}));
    }
    let mut lanes: BTreeMap<Lane, Vec<(Tick, Keyframe)>> = BTreeMap::new();
    for (key, (mut k, speed)) in keys.iter_mut().zip(saved) {
        let from = key.time;
        k.time += Tick((delta as f64 * speed).round() as i64);
        key.time = k.time;
        lanes.entry((key.clip, key.effect, key.mask, key.param.clone())).or_default().push((from, k));
    }
    let action = if copy { "Copy Keyframes" } else { "Move Keyframes" };
    s.edit_sequence(action, |sequence, _, _| {
        for (lane, moved) in lanes {
            let param = param_mut(sequence, &lane, COMMAND)?;
            let to: HashSet<_> = moved.iter().map(|(_, k)| k.time).collect();
            if copy {
                // When copying, keep originals intact and overwrite any colliding keyframes at destination.
                param.keyframes.retain(|k| !to.contains(&k.time));
            } else {
                let from: HashSet<_> = moved.iter().map(|(t, _)| *t).collect();
                // Remove all originals before inserting any destination: selected keys can move into
                // each other's old positions without overwriting a key still waiting to be moved.
                param.keyframes.retain(|k| !from.contains(&k.time) && !to.contains(&k.time));
            }
            param.keyframes.extend(moved.into_iter().map(|(_, k)| k));
            param.keyframes.sort_by_key(|k| k.time);
        }
        Ok(())
    })?;
    Ok(json!({"delta":delta,"keyframes":keys}))
}

/// `effects.setInterpolation` given a `keyframes` list: every listed key changes in one undo step,
/// so a menu applies to the whole selection (#1916).
pub(crate) fn interpolate_many(s: &mut Session, p: &Value) -> Result<Value> {
    const SET: &str = "effects.setInterpolation";
    let raw = p.get("keyframes").and_then(Value::as_array).ok_or_else(|| bad(SET, "need keyframes"))?;
    if raw.is_empty() || raw.len() > MAX_KEYS {
        return Err(bad(SET, "keyframe count must be between 1 and 4096"));
    }
    let keys: Vec<Key> = serde_json::from_value(Value::Array(raw.clone())).map_err(|_| bad(SET, "invalid keyframe reference"))?;
    let kind = crate::commands::interpolation_p(p);
    s.edit_sequence("Keyframe Interpolation", |sequence, _, _| {
        for key in &keys {
            let lane = (key.clip, key.effect, key.mask, key.param.clone());
            let param = param_mut(sequence, &lane, SET)?;
            let k = param.keyframes.iter_mut().find(|k| k.time == key.time).ok_or_else(|| bad(SET, "keyframe does not exist"))?;
            k.interp = kind;
        }
        Ok(())
    })?;
    Ok(Value::Null)
}

const EASING: &str = "keyframes.setEasing";

/// The segments to ease: in each lane, every segment between two selected keys, and for a lane with
/// one selected key, the segment leaving it. Indices into the lane's keyframes.
fn eased_segments(times: &[Tick], selected: &HashSet<Tick>) -> Vec<usize> {
    let picked: Vec<usize> = times.iter().enumerate().filter(|(_, t)| selected.contains(t)).map(|(i, _)| i).collect();
    match picked.as_slice() {
        [] => Vec::new(),
        [one] => (*one + 1 < times.len()).then_some(*one).into_iter().collect(),
        many => many.windows(2).filter(|w| w[1] == w[0] + 1).map(|w| w[0]).collect(),
    }
}

/// `keyframes.setEasing`: gives the selected keyframe segments the cubic-bezier curve
/// `[x1, y1, x2, y2]` (CSS order, in the segment's normalized time and value), all in one undo step.
pub(crate) fn set_easing(s: &mut Session, p: &Value) -> Result<Value> {
    let raw = p.get("keyframes").and_then(Value::as_array).ok_or_else(|| bad(EASING, "need keyframes"))?;
    if raw.is_empty() || raw.len() > MAX_KEYS {
        return Err(bad(EASING, "keyframe count must be between 1 and 4096"));
    }
    let keys: Vec<Key> = serde_json::from_value(Value::Array(raw.clone())).map_err(|_| bad(EASING, "invalid keyframe reference"))?;
    let curve: Vec<f64> = p.get("curve").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default();
    let [x1, y1, x2, y2] = curve.as_slice() else { return Err(bad(EASING, "need `curve`: [x1, y1, x2, y2]")) };
    if ![*x1, *y1, *x2, *y2].iter().all(|v| v.is_finite()) || !(0.0..=1.0).contains(x1) || !(0.0..=1.0).contains(x2) || y1.abs() > 4.0 || (y2 - 1.0).abs() > 4.0
    {
        return Err(bad(EASING, "x1 and x2 must be within 0..1, y1 and y2 within -3..4"));
    }
    let (x1, y1, x2, y2) = (*x1, *y1, *x2, *y2);
    let mut lanes: BTreeMap<Lane, HashSet<Tick>> = BTreeMap::new();
    for k in keys {
        lanes.entry((k.clip, k.effect, k.mask, k.param)).or_default().insert(k.time);
    }
    let segments = s.edit_sequence("Keyframe Easing", |sequence, _, _| {
        let mut count = 0;
        for (lane, selected) in &lanes {
            let param = param_mut(sequence, lane, EASING)?;
            let times: Vec<Tick> = param.keyframes.iter().map(|k| k.time).collect();
            for i in eased_segments(&times, selected) {
                let (a, b) = param.keyframes.split_at_mut(i + 1);
                let (a, b) = (&mut a[i], &mut b[0]);
                filmcraft_project::ease_segment(a, b, [x1, y1, x2, y2]);
                count += 1;
            }
        }
        Ok(count)
    })?;
    Ok(json!({"segments": segments}))
}

/// Deletes selected keys across lanes in one edit.
pub(crate) fn delete_many(s: &mut Session, p: &Value) -> Result<Value> {
    const DELETE: &str = "effects.deleteKeyframes";
    let raw = p.get("keyframes").and_then(Value::as_array).ok_or_else(|| bad(DELETE, "need keyframes"))?;
    if raw.is_empty() || raw.len() > MAX_KEYS {
        return Err(bad(DELETE, "keyframe count must be between 1 and 4096"));
    }
    let keys: Vec<Key> = serde_json::from_value(Value::Array(raw.clone())).map_err(|_| bad(DELETE, "invalid keyframe reference"))?;
    let mut unique = HashSet::new();
    if keys.iter().any(|key| key.param.len() > 256 || !unique.insert(key.clone())) {
        return Err(bad(DELETE, "duplicate or invalid keyframe reference"));
    }
    s.edit_sequence("Delete Keyframes", |sequence, _, _| {
        for key in &keys {
            let lane = (key.clip, key.effect, key.mask, key.param.clone());
            let param = param_mut(sequence, &lane, DELETE)?;
            if !param.remove_keyframe_at(key.time) {
                return Err(bad(DELETE, "keyframe does not exist"));
            }
        }
        Ok(())
    })?;
    Ok(json!({"removed": keys.len()}))
}

// Mod: copy, cut and paste of keyframes (Effect Controls' Ctrl+C, Ctrl+X, Ctrl+V on selected keys).

/// A keyframe's place in timeline ticks from its clip's start; the clip's speed and direction are applied.
fn timeline_rel(it: &TrackItem, media: Tick) -> f64 {
    let offset = if it.reverse { it.source_out() - media - Tick(1) } else { media - it.source_in };
    offset.0 as f64 / it.speed.abs().max(1e-6)
}

fn keys_of(p: &Value, what: &str) -> Result<Vec<Key>> {
    let raw = p.get("keyframes").and_then(Value::as_array).ok_or_else(|| bad(what, "need keyframes"))?;
    if raw.is_empty() || raw.len() > MAX_KEYS {
        return Err(bad(what, "keyframe count must be between 1 and 4096"));
    }
    let keys: Vec<Key> = serde_json::from_value(Value::Array(raw.clone())).map_err(|_| bad(what, "invalid keyframe reference"))?;
    let mut unique = HashSet::new();
    if keys.iter().any(|key| key.param.len() > 256 || !unique.insert(key.clone())) {
        return Err(bad(what, "duplicate or invalid keyframe reference"));
    }
    Ok(keys)
}

/// `effects.copyKeyframes`: the keyframes listed go to the keyframes clipboard, keeping their values, interpolation and
/// the spacing between them. Copying them empties the effects clipboard, so a paste knows what was copied last.
pub(crate) fn copy_many(s: &mut Session, p: &Value) -> Result<Value> {
    const COPY: &str = "effects.copyKeyframes";
    let keys = keys_of(p, COPY)?;
    let q = s.active_sequence().ok_or(crate::EngineError::NoSequence)?;
    let mut copied = Vec::with_capacity(keys.len());
    for key in &keys {
        let (_, it) = q.find_item(ClipId(key.clip)).ok_or_else(|| bad(COPY, "clip does not exist"))?;
        let effect = it.effects.get(key.effect).ok_or_else(|| bad(COPY, "effect does not exist"))?;
        let param = match key.mask {
            Some(mask) => effect.masks.get(mask).and_then(|m| m.param(&key.param)),
            None => effect.params.get(&key.param),
        }
        .ok_or_else(|| bad(COPY, "parameter does not exist"))?;
        let k = param.keyframes.iter().find(|k| k.time == key.time).ok_or_else(|| bad(COPY, "keyframe does not exist"))?;
        let instance = it.effects.iter().take(key.effect).filter(|e| e.effect == effect.effect).count();
        copied.push((effect.effect.clone(), instance, key.mask, key.param.clone(), timeline_rel(it, key.time), k.clone()));
    }
    let first = copied.iter().map(|c| c.4).fold(f64::INFINITY, f64::min);
    let n = copied.len();
    let keys = copied
        .into_iter()
        .map(|(effect, instance, mask, param, rel, key)| crate::ClipboardKey { effect, instance, mask, param, offset: Tick((rel - first).round() as i64), key })
        .collect();
    s.state.keyframe_clipboard = Some(crate::KeyframeClipboard { keys });
    s.state.effect_clipboard = None;
    Ok(json!({"copied": n}))
}

/// `effects.cutKeyframes`: [`copy_many`], then the same keys are deleted, as one undo step.
pub(crate) fn cut_many(s: &mut Session, p: &Value) -> Result<Value> {
    let copied = copy_many(s, p)?;
    delete_many(s, p)?;
    Ok(copied)
}

/// `effects.pasteKeyframes`: the copied keyframes onto the same parameters of `clips` (default the selection), the
/// earliest one at `time` (default the playhead) and the rest after it with their spacing, as one undo step. A key lands
/// on the same kind of effect (the same instance when the clip has several) and parameter; one that falls outside the
/// clip, or has no such parameter there, is skipped and counted. A key already at a pasted time is replaced.
pub(crate) fn paste_many(s: &mut Session, p: &Value) -> Result<Value> {
    const PASTE: &str = "effects.pasteKeyframes";
    let Some(cb) = s.state.keyframe_clipboard.clone() else {
        return Err(bad(PASTE, "nothing copied yet: copy keyframes first"));
    };
    let targets = crate::commands::clips_p(s, p);
    if targets.is_empty() {
        return Err(bad(PASTE, "select the clips to paste the keyframes on"));
    }
    let at = crate::commands::time_p(s, p, "").unwrap_or_else(|| s.playhead());
    let (pasted, skipped) = s.edit_sequence("Paste Keyframes", |q, _, _| {
        let (mut pasted, mut skipped) = (0usize, 0usize);
        for clip in &targets {
            let Some((_, it)) = q.find_item_mut(*clip) else { continue };
            for k in &cb.keys {
                let when = at + k.offset;
                if when < it.start || when >= it.end() {
                    skipped += 1;
                    continue;
                }
                let media = it.effect_time_at(when);
                let same = |e: &&filmcraft_project::EffectInstance| e.effect == k.effect;
                let slot = it.effects.iter().enumerate().filter(|(_, e)| same(e)).map(|(i, _)| i).collect::<Vec<_>>();
                let Some(e) = slot.get(k.instance).or(slot.first()).and_then(|i| it.effects.get_mut(*i)) else {
                    skipped += 1;
                    continue;
                };
                let param = match k.mask {
                    Some(mask) => e.masks.get_mut(mask).and_then(|m| m.param_mut(&k.param)),
                    None => e.params.get_mut(&k.param),
                };
                let Some(param) = param else {
                    skipped += 1;
                    continue;
                };
                let mut key = k.key.clone();
                key.time = media;
                match param.keyframes.binary_search_by_key(&media, |x| x.time) {
                    Ok(i) => param.keyframes[i] = key,
                    Err(i) => param.keyframes.insert(i, key),
                }
                pasted += 1;
            }
        }
        if pasted == 0 {
            return Err(bad(PASTE, "no copied keyframe fits the selected clips here"));
        }
        Ok((pasted, skipped))
    })?;
    Ok(json!({"pasted": pasted, "skipped": skipped}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::Interpolation;
    use std::sync::Arc;

    fn fixture() -> (Session, Vec<Value>) {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let clip = s.active_sequence().unwrap().video_tracks[0].items[0].id;
        let mut keys = Vec::new();
        for (param, seconds) in [("scale", 0.5), ("scale", 1.0), ("rotation", 1.5)] {
            s.execute("playhead.set", json!({"seconds":seconds})).unwrap();
            s.execute("effects.addKeyframe", json!({"clip":clip.0,"effect":"motion","param":param})).unwrap();
            let it = s.active_sequence().unwrap().find_item(clip).unwrap().1;
            let effect = it.effects.iter().position(|e| e.effect == "motion").unwrap();
            keys.push(json!({"clip":clip.0,"effect":effect,"param":param,"time":it.source_time_at(s.playhead()).0}));
        }
        (s, keys)
    }

    fn values(s: &Session, key: &Value) -> Vec<Keyframe> {
        let it = s.active_sequence().unwrap().find_item(ClipId(key["clip"].as_u64().unwrap())).unwrap().1;
        it.effects[key["effect"].as_u64().unwrap() as usize].params[key["param"].as_str().unwrap()].keyframes.clone()
    }

    #[test]
    fn deleting_keys_across_lanes_is_atomic_and_undoable() {
        const DELETE: &str = "effects.deleteKeyframes";
        let (mut session, keys) = fixture();
        let original = session.project.clone();
        let undo = session.history.undo.len();
        let mut missing = keys[2].clone();
        missing["param"] = json!("missing");
        for request in [json!([keys[0], missing]), json!([keys[0], keys[0]]), json!([])] {
            assert!(session.execute(DELETE, json!({"keyframes": request})).is_err());
            assert!(Arc::ptr_eq(&session.project, &original));
            assert_eq!(session.history.undo.len(), undo);
        }
        session.execute(DELETE, json!({"keyframes": [keys[0], keys[2]]})).unwrap();
        assert_eq!(values(&session, &keys[0]).len(), 1);
        assert!(values(&session, &keys[2]).is_empty());
        assert_eq!(session.history.undo.len(), undo + 1);
        session.undo();
        assert_eq!(serde_json::to_value(&session.project).unwrap(), serde_json::to_value(original).unwrap());
    }

    #[test]
    fn movement_across_lanes_is_atomic_and_one_undo_step() {
        let (mut s, keys) = fixture();
        let project = s.project.clone();
        let before = values(&s, &keys[0]);
        let undo = s.history.undo.len();
        // Scale's first key moves into the second one's old position. Both must survive.
        let delta = before[1].time - before[0].time;
        let result = s.execute(COMMAND, json!({"keyframes":keys,"delta":delta.0})).unwrap();
        let after = values(&s, &keys[0]);
        assert_eq!(after.len(), 2);
        for (old, new) in before.iter().zip(&after) {
            assert_eq!(new.time, old.time + delta);
            assert_eq!(serde_json::to_value(&new.value).unwrap(), serde_json::to_value(&old.value).unwrap());
            assert_eq!(new.interp, old.interp);
            assert_eq!(new.in_influence, old.in_influence);
            assert_eq!(new.out_influence, old.out_influence);
        }
        assert_eq!(result["keyframes"][2]["time"].as_i64().unwrap(), keys[2]["time"].as_i64().unwrap() + delta.0);
        assert_eq!(s.history.undo.len(), undo + 1);
        let moved = serde_json::to_value(&s.project).unwrap();
        s.undo();
        assert_eq!(serde_json::to_value(&s.project).unwrap(), serde_json::to_value(project).unwrap());
        s.redo();
        assert_eq!(serde_json::to_value(&s.project).unwrap(), moved);
    }

    #[test]
    fn bounds_clamp_the_group_without_changing_its_spacing() {
        let (mut s, keys) = fixture();
        let undo = s.history.undo.len();
        let result = s.execute(COMMAND, json!({"keyframes":keys,"delta":i64::MAX})).unwrap();
        let delta = result["delta"].as_i64().unwrap();
        assert!(delta > 0 && delta < i64::MAX);
        for (old, new) in keys.iter().zip(result["keyframes"].as_array().unwrap()) {
            assert_eq!(new["time"].as_i64().unwrap() - old["time"].as_i64().unwrap(), delta);
        }
        assert_eq!(s.history.undo.len(), undo + 1);
        s.execute(COMMAND, json!({"keyframes":result["keyframes"],"delta":i64::MAX})).unwrap();
        assert_eq!(s.history.undo.len(), undo + 1, "a boundary no-op creates no edit");
    }

    #[test]
    fn invalid_references_and_hostile_requests_cannot_make_partial_edits() {
        let (mut s, keys) = fixture();
        let before = s.project.clone();
        let undo = s.history.undo.len();
        let mut invalid = keys[1].clone();
        invalid["param"] = json!("missing");
        for request in [
            json!({"keyframes":[keys[0],invalid],"delta":100}),
            json!({"keyframes":[keys[0],keys[0]],"delta":100}),
            json!({"keyframes":[],"delta":100}),
            json!({"keyframes":vec![keys[0].clone();MAX_KEYS+1],"delta":100}),
            json!({"keyframes":[{"clip":keys[0]["clip"],"effect":u64::MAX,"param":"scale","time":0}],"delta":i64::MIN}),
            json!({"keyframes":keys,"delta":"fast"}),
        ] {
            assert!(s.execute(COMMAND, request).is_err());
            assert!(Arc::ptr_eq(&before, &s.project));
            assert_eq!(s.history.undo.len(), undo);
        }
    }

    #[test]
    fn interpolation_of_listed_keys_across_lanes_is_one_undo_step() {
        const SET: &str = "effects.setInterpolation";
        let (mut s, keys) = fixture();
        let project = s.project.clone();
        let undo = s.history.undo.len();
        s.execute(SET, json!({"keyframes":[keys[0],keys[2]],"interpolation":"hold"})).unwrap();
        let interps = |s: &Session, key: &Value| values(s, key).iter().map(|k| k.interp).collect::<Vec<_>>();
        assert_eq!(interps(&s, &keys[0]), [Interpolation::Hold, Interpolation::Linear], "the unlisted Scale key stays linear");
        assert_eq!(interps(&s, &keys[2]), [Interpolation::Hold]);
        assert_eq!(s.history.undo.len(), undo + 1);
        s.undo();
        assert_eq!(serde_json::to_value(&s.project).unwrap(), serde_json::to_value(&project).unwrap());

        let before = s.project.clone();
        let mut invalid = keys[1].clone();
        invalid["time"] = json!(invalid["time"].as_i64().unwrap() + 1);
        for request in [
            json!({"keyframes":[keys[0],invalid],"interpolation":"hold"}),
            json!({"keyframes":[],"interpolation":"hold"}),
            json!({"keyframes":vec![keys[0].clone();MAX_KEYS+1],"interpolation":"hold"}),
            json!({"keyframes":[{"clip":keys[0]["clip"],"effect":u64::MAX,"param":"scale","time":0}],"interpolation":"hold"}),
            json!({"keyframes":[{"clip":keys[0]["clip"],"effect":0,"param":"scale","mask":3,"time":0}],"interpolation":"hold"}),
            json!({"keyframes":"all","interpolation":"hold"}),
        ] {
            assert!(s.execute(SET, request).is_err());
            assert!(Arc::ptr_eq(&before, &s.project));
        }
    }

    #[test]
    fn media_times_follow_clip_speed_and_reverse() {
        for reverse in [false, true] {
            let (mut s, keys) = fixture();
            let clip = ClipId(keys[0]["clip"].as_u64().unwrap());
            s.edit_sequence("test speed", |q, _, _| {
                let it = q.find_item_mut(clip).unwrap().1;
                it.speed = 2.0;
                it.reverse = reverse;
                Ok(())
            })
            .unwrap();
            let delta = Tick::from_seconds_f64(0.1);
            let result = s.execute(COMMAND, json!({"keyframes":keys,"delta":delta.0})).unwrap();
            for (old, new) in keys.iter().zip(result["keyframes"].as_array().unwrap()) {
                let diff = new["time"].as_i64().unwrap() - old["time"].as_i64().unwrap();
                assert_eq!(diff, delta.0 * 2 * if reverse { -1 } else { 1 });
            }
        }
    }

    fn scale_at(s: &Session, key: &Value, frac: f64) -> (f64, f64, f64) {
        let it = s.active_sequence().unwrap().find_item(ClipId(key["clip"].as_u64().unwrap())).unwrap().1;
        let p = &it.effects[key["effect"].as_u64().unwrap() as usize].params["scale"];
        let (a, b) = (p.keyframes[0].time, p.keyframes[1].time);
        let t = Tick(a.0 + ((b.0 - a.0) as f64 * frac) as i64);
        (p.f64_at(a), p.f64_at(t), p.f64_at(b))
    }

    #[test]
    fn easing_reaches_past_the_end_value_with_an_overshoot_curve_and_undoes_in_one_step() {
        let (mut s, keys) = fixture();
        // two different values so the segment moves
        let it = s.active_sequence().unwrap().find_item(ClipId(keys[1]["clip"].as_u64().unwrap())).unwrap().1;
        let mt = keys[1]["time"].as_i64().unwrap();
        let start = it.start + Tick(mt - it.source_in.0);
        s.execute("playhead.set", json!({"time": start.0})).unwrap();
        s.execute("effects.setParam", json!({"clip": keys[1]["clip"], "effect": "motion", "param": "scale", "value": 200.0})).unwrap();
        let undo = s.history.undo.len();
        let scale_keys = json!([keys[0], keys[1]]);
        let r = s.execute(EASING, json!({"keyframes": scale_keys, "curve": [0.34, 1.56, 0.64, 1.0]})).unwrap();
        assert_eq!(r["segments"], 1);
        let (from, late, to) = scale_at(&s, &keys[0], 0.8);
        assert!(to > from && late > to, "an overshoot curve passes the end value: {from} {late} {to}");
        assert_eq!(s.history.undo.len(), undo + 1);
        s.execute(EASING, json!({"keyframes": scale_keys, "curve": [0.42, 0.0, 0.58, 1.0]})).unwrap();
        let (from, early, _) = scale_at(&s, &keys[0], 0.2);
        let linear = from + (to - from) * 0.2;
        assert!(early < linear, "an ease-in-out starts slower than linear: {early} vs {linear}");
        assert!(s.execute(EASING, json!({"keyframes": scale_keys, "curve": [1.5, 0.0, 0.5, 1.0]})).is_err());
    }

    #[test]
    fn copy_keyframes_preserves_originals_and_creates_duplicates() {
        let (mut s, keys) = fixture();
        let clip = ClipId(keys[0]["clip"].as_u64().unwrap());
        let before_it = s.active_sequence().unwrap().find_item(clip).unwrap().1.clone();
        let scale_before = before_it.effect("motion").unwrap().param("scale").unwrap().keyframes.clone();
        assert_eq!(scale_before.len(), 2);

        let delta = Tick::from_seconds_f64(0.2);
        let result = s.execute(COMMAND, json!({"keyframes": keys[..2], "delta": delta.0, "copy": true})).unwrap();
        assert_eq!(result["delta"], delta.0);

        let after_it = s.active_sequence().unwrap().find_item(clip).unwrap().1.clone();
        let scale_after = after_it.effect("motion").unwrap().param("scale").unwrap().keyframes.clone();
        assert_eq!(scale_after.len(), 4, "both originals and copied keyframes are present");

        for orig in &scale_before {
            assert!(scale_after.iter().any(|k| k.time == orig.time && k.value == orig.value));
        }
        for orig in &scale_before {
            assert!(scale_after.iter().any(|k| k.time == orig.time + delta && k.value == orig.value));
        }

        s.execute("edit.undo", json!({})).unwrap();
        let undone_it = s.active_sequence().unwrap().find_item(clip).unwrap().1.clone();
        let scale_undone = undone_it.effect("motion").unwrap().param("scale").unwrap().keyframes.clone();
        assert_eq!(scale_undone, scale_before);
    }
}
