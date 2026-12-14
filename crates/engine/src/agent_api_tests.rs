//! The agent-facing contract: inspect filters, undo groups, the media/clip time of keyframes, the
//! file spellings and the runnable examples of `command.list`.

use filmcraft_time::TICKS_PER_SECOND;
use serde_json::{Value, json};

use crate::Session;
use crate::agent_api::{EXAMPLE_IDS, ExampleCtx};

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s
}

fn clips(v: &Value) -> Vec<&Value> {
    ["video", "audio"].iter().flat_map(|k| v[*k].as_array().unwrap().iter()).flat_map(|t| t["items"].as_array().unwrap().iter()).collect()
}

#[test]
fn inspect_filters_narrow_tracks_range_and_effects_and_report_totals() {
    let mut s = demo();
    let full = s.execute("sequence.inspect", json!({})).unwrap();
    assert!(full.get("clipCount").is_none(), "an unfiltered inspect has no totals: today's output");
    let all = clips(&full).len();

    let v1 = s.execute("sequence.inspect", json!({"tracks": ["V1"]})).unwrap();
    assert_eq!(v1["audio"].as_array().unwrap().len(), 0, "only the asked track is returned");
    assert_eq!(v1["video"].as_array().unwrap().len(), 1);
    assert!(clips(&v1).len() < all);
    assert_eq!(v1["clipCount"], all, "the total counts every track");
    assert_eq!(v1["returned"], clips(&v1).len());
    // an id and a name pick the same track
    let id = full["video"][0]["id"].clone();
    assert_eq!(s.execute("sequence.inspect", json!({"tracks": id})).unwrap()["video"], v1["video"]);

    // a range returns only overlapping clips, in any time spelling
    let first = &full["video"][0]["items"][0];
    let (start, end) = (first["start"].as_i64().unwrap(), first["end"].as_i64().unwrap());
    let r = s.execute("sequence.inspect", json!({"tracks": "V1", "range": {"start": start, "end": end}})).unwrap();
    let hit = clips(&r);
    assert!(!hit.is_empty() && hit.len() < clips(&v1).len(), "clips after the first end don't overlap");
    for c in &hit {
        assert!(c["start"].as_i64().unwrap() < end && c["end"].as_i64().unwrap() > start, "{c}");
    }
    let secs = start as f64 / TICKS_PER_SECOND as f64;
    let by_seconds = s
        .execute("sequence.inspect", json!({"tracks": "V1", "range": {"start": {"seconds": secs}, "end": {"seconds": end as f64 / TICKS_PER_SECOND as f64}}}))
        .unwrap();
    assert_eq!(by_seconds["video"], r["video"]);
    let by_flat = s.execute("sequence.inspect", json!({"tracks": "V1", "range": {"startSeconds": secs, "end": end}})).unwrap();
    assert_eq!(by_flat["video"], r["video"]);

    // effects: false drops the stacks and keeps their count
    let plain = s.execute("sequence.inspect", json!({"effects": false})).unwrap();
    for (a, b) in clips(&full).into_iter().zip(clips(&plain)) {
        assert!(b.get("effects").is_none());
        assert_eq!(b["effectCount"], a["effects"].as_array().unwrap().len());
        assert_eq!(a["clip"], b["clip"]);
    }
    assert!(plain.to_string().len() < full.to_string().len());

    // bad input says what is valid
    let e = s.execute("sequence.inspect", json!({"tracks": ["V9"]})).unwrap_err().to_string();
    assert!(e.contains("V1"), "{e}");
    assert!(s.execute("sequence.inspect", json!({"range": {"start": 10, "end": 5}})).is_err());
}

fn labels(s: &mut Session) -> Vec<String> {
    let h = s.execute("history.list", json!({})).unwrap();
    h["undo"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect()
}

#[test]
fn an_undo_group_is_one_step_that_undo_and_redo_move_as_a_whole() {
    let mut s = demo();
    s.execute("file.newBin", json!({"name": "before"})).unwrap();
    let before = s.project.clone();
    let steps = labels(&mut s).len();

    s.execute("history.beginGroup", json!({"label": "Agent pass"})).unwrap();
    for n in ["a", "b", "c"] {
        s.execute("file.newBin", json!({"name": n})).unwrap();
    }
    assert_eq!(labels(&mut s).len(), steps + 3, "separate steps while the group is open");
    let r = s.execute("history.endGroup", json!({})).unwrap();
    assert_eq!(r["collapsed"], 3);
    let after = s.project.clone();
    let l = labels(&mut s);
    assert_eq!(l.len(), steps + 1);
    assert_eq!(l.last().unwrap(), "Agent pass", "the menu shows the group's label");

    s.execute("edit.undo", json!({})).unwrap();
    assert_eq!(*s.project, *before, "one undo takes back the whole group");
    s.execute("edit.redo", json!({})).unwrap();
    assert_eq!(*s.project, *after, "one redo brings it all back");
}

#[test]
fn reverting_a_group_restores_the_project_and_the_redo_steps() {
    let mut s = demo();
    s.execute("file.newBin", json!({"name": "x"})).unwrap();
    s.execute("file.newBin", json!({"name": "y"})).unwrap();
    s.execute("edit.undo", json!({})).unwrap();
    let (project, undo, redo) = (s.project.clone(), labels(&mut s), s.history.redo.len());
    let playhead = s.playhead();

    s.execute("history.beginGroup", json!({})).unwrap();
    s.execute("file.newBin", json!({"name": "z"})).unwrap();
    s.execute("playhead.set", json!({"seconds": 3})).unwrap();
    let r = s.execute("history.endGroup", json!({"revert": true})).unwrap();
    assert!(r["reverted"].as_u64().unwrap() >= 1);
    assert_eq!(*s.project, *project);
    assert_eq!(labels(&mut s), undo);
    assert_eq!(s.history.redo.len(), redo, "what Redo could bring back is still there");
    assert_eq!(s.playhead(), playhead);
}

#[test]
fn groups_nest_and_ending_without_a_group_is_an_error() {
    let mut s = demo();
    assert!(s.execute("history.endGroup", json!({})).is_err());
    let steps = labels(&mut s).len();
    s.execute("history.beginGroup", json!({"label": "outer"})).unwrap();
    s.execute("file.newBin", json!({"name": "1"})).unwrap();
    assert_eq!(s.execute("history.beginGroup", json!({"label": "inner"})).unwrap()["depth"], 2);
    s.execute("file.newBin", json!({"name": "2"})).unwrap();
    s.execute("history.endGroup", json!({})).unwrap();
    s.execute("file.newBin", json!({"name": "3"})).unwrap();
    s.execute("history.endGroup", json!({})).unwrap();
    assert_eq!(labels(&mut s).len(), steps + 1);
    assert_eq!(labels(&mut s).last().unwrap(), "outer");
    assert_eq!(s.undo_group_depth(), 0);
    assert_ne!(s.history.limit, usize::MAX, "the history limit is back");
}

/// A clip whose media starts at `sourceIn` > 0 so media time and clip time differ.
fn clip_with_source_in(s: &mut Session) -> (u64, i64, i64) {
    let c = s.active_sequence().unwrap().video_tracks[0].items[0].id;
    s.execute("timeline.select", json!({"clips": [c.0]})).unwrap();
    s.execute("timeline.razor", json!({"time": s.active_sequence().unwrap().video_tracks[0].items[0].start.0 + s.active_sequence().unwrap().video_tracks[0].items[0].duration.0 / 3, "track": "V1"})).unwrap();
    let it = s.active_sequence().unwrap().video_tracks[0].items[1].clone();
    assert!(it.source_in.0 > 0, "the second half starts inside its media");
    (it.id.0, it.start.0, it.effect_time_at(it.start + filmcraft_time::Tick(TICKS_PER_SECOND / 4)).0)
}

fn scale_keys(s: &Session, clip: u64) -> Vec<(i64, Value)> {
    let v = crate::commands::inspect_sequence(s, s.state.active_sequence.unwrap(), s.active_sequence().unwrap(), None);
    let c = clips(&v).into_iter().find(|c| c["clip"] == clip).unwrap().clone();
    let m = c["effects"].as_array().unwrap().iter().find(|e| e["effect"] == "motion").unwrap().clone();
    m["params"]["scale"]["keys"].as_array().unwrap().iter().map(|k| (k["time"].as_i64().unwrap(), k["json"].clone())).collect()
}

#[test]
fn set_keys_clip_time_and_media_time_write_the_same_key() {
    let mut a = demo();
    let (clip, _, media) = clip_with_source_in(&mut a);
    let mut b = demo();
    let (clip_b, ..) = clip_with_source_in(&mut b);
    a.execute("effects.setKeys", json!({"clip": clip, "effect": "motion", "param": "scale", "keys": [{"mediaTime": media, "value": 130.0}]})).unwrap();
    b.execute("effects.setKeys", json!({"clip": clip_b, "effect": "motion", "param": "scale", "keys": [{"clipTime": TICKS_PER_SECOND / 4, "value": 130.0}]}))
        .unwrap();
    let (ka, kb) = (scale_keys(&a, clip), scale_keys(&b, clip_b));
    assert_eq!(ka.len(), 1);
    assert_eq!(ka[0].0, media, "the key sits at source-media time");
    assert_eq!(ka, kb, "clipTime is converted to the same media time");
    assert_ne!(media, TICKS_PER_SECOND / 4, "the two time bases differ on this clip");

    // both, or neither, is an error
    let both = json!({"clip": clip, "param": "scale", "keys": [{"mediaTime": media, "clipTime": 0, "value": 1.0}]});
    assert!(a.execute("effects.setKeys", both).is_err());
    assert!(a.execute("effects.setKeys", json!({"clip": clip, "param": "scale", "keys": [{"value": 1.0}]})).is_err());
}

#[test]
fn file_spellings_are_accepted_as_aliases() {
    let mut a = demo();
    let (clip, _, media) = clip_with_source_in(&mut a);
    a.execute("effects.setKeys", json!({"id": clip, "param": "scale", "keyframes": [{"time": media, "value": 140.0, "interp": "Hold"}]})).unwrap();
    let k = scale_keys(&a, clip);
    assert_eq!(k.len(), 1);
    assert_eq!(k[0].0, media);
    let v = crate::commands::inspect_sequence(&a, a.state.active_sequence.unwrap(), a.active_sequence().unwrap(), None);
    let c = clips(&v).into_iter().find(|c| c["clip"] == clip).unwrap().clone();
    let m = c["effects"].as_array().unwrap().iter().find(|e| e["effect"] == "motion").unwrap().clone();
    assert_eq!(m["params"]["scale"]["keys"][0]["interp"], "Hold");
    // the canonical name wins over the alias
    let w = crate::agent_api::with_aliases("timeline.place", json!({"source_in": 1, "sourceIn": 2}));
    assert_eq!(w["sourceIn"], 2);
}

#[test]
fn command_list_says_why_a_command_is_disabled_and_gives_examples() {
    let mut s = Session::default();
    let list = s.execute("command.list", json!({})).unwrap();
    let list = list.as_array().unwrap();
    let razor = list.iter().find(|c| c["id"] == "timeline.razor").unwrap();
    assert_eq!(razor["enabled"], false);
    assert!(razor["whyDisabled"].as_str().is_some_and(|w| !w.is_empty()), "{razor}");
    let on = list.iter().find(|c| c["id"] == "file.newBin").unwrap();
    assert!(on["whyDisabled"].is_null());
    // every command still has the old keys
    for c in list {
        for k in ["id", "label", "params", "enabled"] {
            assert!(c.get(k).is_some());
        }
    }
    let demo = demo().execute("command.list", json!({})).unwrap();
    let set_keys = demo.as_array().unwrap().iter().find(|c| c["id"] == "effects.setKeys").unwrap().clone();
    assert!(set_keys["example"]["note"].as_str().unwrap().contains("SOURCE-MEDIA"), "{set_keys}");
}

#[test]
fn every_hand_written_example_runs_on_a_demo_session() {
    let dir = tempfile::tempdir().unwrap();
    for id in EXAMPLE_IDS {
        let mut s = demo();
        let e = ExampleCtx::new(&s).example(id).unwrap_or_else(|| panic!("{id} has no example"));
        assert_eq!(e["id"], *id);
        let mut params = e["params"].clone();
        // a path in the example is a placeholder: point it into a folder of ours
        if let Some(p) = params.get_mut("path") {
            let name = std::path::Path::new(p.as_str().unwrap()).file_name().unwrap().to_owned();
            *p = json!(dir.path().join(format!("{id}-{}", name.to_string_lossy())).to_string_lossy());
        }
        let grouped = *id == "history.endGroup";
        if grouped {
            s.execute("history.beginGroup", json!({})).unwrap();
        }
        s.execute(id, params).unwrap_or_else(|err| panic!("the example of {id} fails: {err}"));
    }
}
