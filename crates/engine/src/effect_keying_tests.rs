//! Copying, cutting and pasting keyframes in Effect Controls (`effects.copyKeyframes` and friends).

use filmcraft_project::{ClipId, Interpolation, Keyframe};
use filmcraft_time::Tick;
use serde_json::{Value, json};

use crate::Session;

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s
}

fn clip_ids(s: &Session) -> (u64, u64) {
    let items = &s.active_sequence().unwrap().video_tracks[0].items;
    (items[0].id.0, items[1].id.0)
}

fn keys(s: &Session, clip: u64, param: &str) -> Vec<Keyframe> {
    s.active_sequence().unwrap().find_item(ClipId(clip)).unwrap().1.effect("motion").unwrap().params[param].keyframes.clone()
}

/// Keys the first clip's Scale at two times (the first Bezier, the second with another value) and returns their refs.
fn keyed(s: &mut Session, clip: u64) -> Vec<Value> {
    let start = s.active_sequence().unwrap().find_item(ClipId(clip)).unwrap().1.start;
    let frame = s.sequence_rate().frame_duration();
    let mut refs = Vec::new();
    for (n, (frames, value)) in [(2, 120.0), (14, 60.0)].into_iter().enumerate() {
        s.execute("playhead.set", json!({"time": (start + Tick(frame.0 * frames)).0})).unwrap();
        let mut p = json!({"clip": clip, "effect": "motion", "param": "scale", "value": value, "keyframe": true});
        if n == 0 {
            p["interp"] = json!("bezier");
        }
        s.execute("effects.setParam", p).unwrap();
    }
    let it = s.active_sequence().unwrap().find_item(ClipId(clip)).unwrap().1;
    let effect = it.effects.iter().position(|e| e.effect == "motion").unwrap();
    for k in keys(s, clip, "scale") {
        refs.push(json!({"clip": clip, "effect": effect, "param": "scale", "time": k.time.0}));
    }
    refs
}

fn gaps(k: &[Keyframe]) -> Vec<i64> {
    k.windows(2).map(|w| (w[1].time - w[0].time).0).collect()
}

#[test]
fn pasted_keyframes_keep_spacing_values_and_interpolation_in_one_undo_step() {
    let mut s = demo();
    let (a, b) = clip_ids(&s);
    let refs = keyed(&mut s, a);
    let original = keys(&s, a, "scale");
    assert_eq!(original.len(), 2);
    s.execute("effects.copyKeyframes", json!({"keyframes": refs})).unwrap();

    // on the same clip, later: the first copied key lands at the playhead
    let frame = s.sequence_rate().frame_duration();
    let start = s.active_sequence().unwrap().find_item(ClipId(a)).unwrap().1.start;
    let target = start + Tick(frame.0 * 30);
    s.execute("playhead.set", json!({"time": target.0})).unwrap();
    let steps = s.history.undo.len();
    let r = s.execute("effects.pasteKeyframes", json!({"clips": [a]})).unwrap();
    assert_eq!(r["pasted"], 2, "{r}");
    assert_eq!(s.history.undo.len(), steps + 1, "one undo step");
    let now = keys(&s, a, "scale");
    assert_eq!(now.len(), 4);
    let it = s.active_sequence().unwrap().find_item(ClipId(a)).unwrap().1.clone();
    assert_eq!(now[2].time, it.effect_time_at(target), "the first pasted key sits at the playhead");
    assert_eq!(gaps(&now[2..]), gaps(&original), "the spacing is kept");
    assert_eq!((now[2].value.clone(), now[3].value.clone()), (original[0].value.clone(), original[1].value.clone()));
    assert_eq!(now[2].interp, Interpolation::Bezier, "the interpolation is kept");
    s.undo();
    assert_eq!(keys(&s, a, "scale"), original);

    // on another clip
    let start_b = s.active_sequence().unwrap().find_item(ClipId(b)).unwrap().1.start;
    s.execute("playhead.set", json!({"time": (start_b + Tick(frame.0 * 4)).0})).unwrap();
    s.execute("effects.pasteKeyframes", json!({"clips": [b]})).unwrap();
    let on_b = keys(&s, b, "scale");
    assert_eq!(gaps(&on_b), gaps(&original));
    assert_eq!(on_b[0].value, original[0].value);
    assert_eq!(keys(&s, a, "scale"), original, "the source clip is untouched");
}

#[test]
fn cut_keyframes_leave_in_one_step_and_paste_back() {
    let mut s = demo();
    let (a, _) = clip_ids(&s);
    let refs = keyed(&mut s, a);
    let original = keys(&s, a, "scale");
    let steps = s.history.undo.len();
    s.execute("effects.cutKeyframes", json!({"keyframes": refs})).unwrap();
    assert_eq!(s.history.undo.len(), steps + 1, "a cut is one undo step");
    assert!(keys(&s, a, "scale").is_empty());
    s.execute("effects.pasteKeyframes", json!({"clips": [a]})).unwrap();
    assert_eq!(gaps(&keys(&s, a, "scale")), gaps(&original));
    s.undo();
    s.undo();
    assert_eq!(keys(&s, a, "scale"), original, "undoing both steps restores the keys");
}

#[test]
fn the_last_thing_copied_is_what_a_paste_has() {
    let mut s = demo();
    let (a, _) = clip_ids(&s);
    let refs = keyed(&mut s, a);
    s.execute("timeline.select", json!({"clips": [a]})).unwrap();
    s.execute("effects.select", json!({"clip": a, "effect": "motion"})).unwrap();
    s.execute("effects.copy", json!({})).unwrap();
    assert!(s.execute("effects.pasteKeyframes", json!({"clips": [a]})).is_err(), "effects were copied last");
    s.execute("effects.copyKeyframes", json!({"keyframes": refs})).unwrap();
    assert!(s.state.effect_clipboard.is_none());
    assert!(s.execute("effects.paste", json!({"clips": [a]})).is_err(), "keyframes were copied last");
}

#[test]
fn a_paste_with_nothing_that_fits_is_refused_without_an_edit() {
    let mut s = demo();
    let (a, b) = clip_ids(&s);
    let refs = keyed(&mut s, a);
    s.execute("effects.copyKeyframes", json!({"keyframes": refs})).unwrap();
    // the second key falls past the end of clip `b` when pasted at its last frame, and the first is on its last frame
    let it = s.active_sequence().unwrap().find_item(ClipId(b)).unwrap().1.clone();
    let steps = s.history.undo.len();
    let r = s.execute("effects.pasteKeyframes", json!({"clips": [b], "time": (it.end() + Tick(1)).0}));
    assert!(r.is_err());
    assert_eq!(s.history.undo.len(), steps);
}

/// What is set at the playhead on an animated parameter is keyed at the playhead, in the clip's media time (the clip
/// starts at an offset into its source), holds there and after the last key, and leaves the other keys and the static
/// value alone.
#[test]
fn a_value_keyed_at_the_playhead_holds_there_and_after() {
    let mut s = demo();
    let (a, _) = clip_ids(&s);
    let it = s.active_sequence().unwrap().find_item(ClipId(a)).unwrap().1.clone();
    assert!(it.source_in > Tick::ZERO, "the premise: the clip starts inside its source");
    let frame = s.sequence_rate().frame_duration();
    let at = |frames: i64| it.start + Tick(frame.0 * frames);
    let position = |s: &Session| s.active_sequence().unwrap().find_item(ClipId(a)).unwrap().1.effect("motion").unwrap().params["position"].clone();
    let x_at = |s: &Session, t: Tick| {
        let it = s.active_sequence().unwrap().find_item(ClipId(a)).unwrap().1;
        position(s).vec2_at(it.effect_time_at(t)).x
    };
    s.execute("playhead.set", json!({"time": at(10).0})).unwrap();
    s.execute("effects.toggleAnimation", json!({"clip": a, "effect": "motion", "param": "position"})).unwrap();
    let before = position(&s);
    let first = x_at(&s, at(10));
    s.execute("playhead.set", json!({"time": at(40).0})).unwrap();
    s.execute("effects.setParam", json!({"clip": a, "effect": "motion", "param": "position", "value": [first + 300.0, 540.0]})).unwrap();
    let now = position(&s);
    assert_eq!(now.value, before.value, "the static value is not touched");
    assert_eq!(now.keyframes.len(), 2);
    assert_eq!(now.keyframes[0], before.keyframes[0], "the first key is not touched");
    assert_eq!(now.keyframes[1].time, it.effect_time_at(at(40)), "the key sits at the playhead in media time");
    for frames in [40, 41, 80] {
        assert_eq!(x_at(&s, at(frames)), first + 300.0, "the value holds at and after the playhead (frame {frames})");
    }
    assert!(x_at(&s, at(25)) > first && x_at(&s, at(25)) < first + 300.0, "and moves towards it before");
    // changing it again at the same frame updates that key, not a second one
    s.execute("effects.setParam", json!({"clip": a, "effect": "motion", "param": "position", "value": [first + 100.0, 540.0]})).unwrap();
    assert_eq!(position(&s).keyframes.len(), 2);
    assert_eq!(x_at(&s, at(70)), first + 100.0);
}
