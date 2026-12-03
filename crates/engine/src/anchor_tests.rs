//! `motion.alignAnchor`: the picture stays put while the anchor point moves, a selection shares
//! one anchor point, and the whole change is one undo step.

use filmcraft_geom::{Affine, Vec2};
use filmcraft_project::ClipId;
use serde_json::json;

use crate::Session;

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s
}

/// The first two V1 clips, the playhead on the first.
fn two_clips(s: &mut Session) -> (ClipId, ClipId) {
    let v1 = &s.active_sequence().unwrap().video_tracks[0].items;
    let (a, b) = (v1[0].id, v1[1].id);
    let start = v1[0].start;
    s.execute("playhead.set", json!({"time": start.0})).unwrap();
    (a, b)
}

fn matrix(s: &Session, c: ClipId) -> Affine {
    let seq = s.active_sequence().unwrap();
    let it = seq.find_item(c).unwrap().1;
    let size = filmcraft_render::source_size(&s.project, it.item).unwrap_or((seq.settings.width, seq.settings.height));
    let mt = it.effect_time_at(s.playhead().clamp(it.start, it.end() - filmcraft_time::Tick(1)));
    filmcraft_render::motion_matrix(seq, it, size, filmcraft_render::source_par(&s.project, it.item), mt)
}

fn anchor(s: &Session, c: ClipId) -> Vec2 {
    let it = s.active_sequence().unwrap().find_item(c).unwrap().1;
    it.effect("motion").unwrap().vec2_at("anchor", it.effect_time_at(s.playhead()))
}

fn close(a: Vec2, b: Vec2) -> bool {
    (a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6
}

#[test]
fn keeping_position_leaves_the_picture_where_it_was() {
    let mut s = demo();
    let (a, _) = two_clips(&mut s);
    s.execute("effects.setParam", json!({"clip": a.0, "effect": "motion", "param": "rotation", "value": 30.0})).unwrap();
    s.execute("effects.setParam", json!({"clip": a.0, "effect": "motion", "param": "scale", "value": 60.0})).unwrap();
    let probe = Vec2::new(17.0, 23.0);
    let before = matrix(&s, a).apply(probe);
    s.execute("motion.alignAnchor", json!({"clips": [a.0], "to": "topLeft"})).unwrap();
    assert!(close(matrix(&s, a).apply(probe), before), "the picture moved");
    assert!(close(anchor(&s, a), Vec2::ZERO), "the anchor point is not on the clip's top-left corner");
}

#[test]
fn without_keeping_position_the_new_anchor_lands_on_the_old_position() {
    let mut s = demo();
    let (a, _) = two_clips(&mut s);
    let old_position = matrix(&s, a).apply(anchor_or_centre(&s, a));
    s.execute("motion.alignAnchor", json!({"clips": [a.0], "to": "bottomRight", "keepPosition": false})).unwrap();
    assert!(close(matrix(&s, a).apply(anchor(&s, a)), old_position));
}

fn anchor_or_centre(s: &Session, c: ClipId) -> Vec2 {
    let v = anchor(s, c);
    if v.x.is_nan() {
        let it = s.active_sequence().unwrap().find_item(c).unwrap().1;
        let (w, h) = filmcraft_render::source_size(&s.project, it.item).unwrap();
        Vec2::new(f64::from(w) / 2.0, f64::from(h) / 2.0)
    } else {
        v
    }
}

#[test]
fn a_selection_shares_one_anchor_point_and_undoes_in_one_step() {
    let mut s = demo();
    let (a, b) = two_clips(&mut s);
    s.execute("effects.setParam", json!({"clip": b.0, "effect": "motion", "param": "position", "value": [300.0, 200.0]})).unwrap();
    let (before_a, before_b) = (anchor(&s, a), anchor(&s, b));
    s.execute("motion.alignAnchor", json!({"clips": [a.0, b.0], "to": "right", "relativeTo": "selection"})).unwrap();
    // both anchor points land on the same frame point
    let (pa, pb) = (matrix(&s, a).apply(anchor(&s, a)), matrix(&s, b).apply(anchor(&s, b)));
    assert!(close(pa, pb), "{pa:?} vs {pb:?}");
    s.execute("edit.undo", json!({})).unwrap();
    let same = |x: Vec2, y: Vec2| (x.x.is_nan() && y.x.is_nan()) || close(x, y);
    assert!(same(anchor(&s, a), before_a) && same(anchor(&s, b), before_b), "one undo did not restore both clips");
}

#[test]
fn nothing_to_align_is_an_error() {
    let mut s = demo();
    s.state.selection.clear();
    assert!(s.execute("motion.alignAnchor", json!({"to": "center"})).is_err());
    assert!(s.execute("motion.alignAnchor", json!({"to": "nowhere"})).is_err());
}
