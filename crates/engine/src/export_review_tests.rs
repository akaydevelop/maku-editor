//! Exports for review copies: a named sequence, encoder options (quality, bitrate, CRF, frame rate,
//! height, faststart), and the review preset, through `file.exportMedia`.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::Session;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let d = filmcraft_testkit::workspace_root().join("target").join("export-tests").join(format!("review-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Scratch(d)
    }
    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().to_string()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn demo() -> Session {
    let mut s = Session::default();
    s.execute("file.openDemoProject", json!({})).unwrap();
    s
}

/// One second of the demo as a small H.264 file with `extra` parameters; the result of the export.
fn export(s: &mut Session, path: &str, extra: Value) -> crate::Result<Value> {
    let mut p =
        json!({"path": path, "format": "h264", "range": "custom", "startSeconds": 0, "endSeconds": 1, "height": 240, "hardwareEncoding": "off", "wait": true});
    for (k, v) in extra.as_object().unwrap() {
        p[k] = v.clone();
    }
    s.execute("file.exportMedia", p)
}

fn size(path: &str) -> u64 {
    std::fs::metadata(path).unwrap().len()
}

/// The top-level box types of an MP4 / QuickTime file, in file order.
fn boxes(path: &str) -> Vec<String> {
    let data = std::fs::read(path).unwrap();
    let (mut at, mut out) = (0usize, Vec::new());
    while at + 8 <= data.len() {
        let mut len = u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        out.push(String::from_utf8_lossy(&data[at + 4..at + 8]).into_owned());
        if len == 1 && at + 16 <= data.len() {
            len = u64::from_be_bytes(data[at + 8..at + 16].try_into().unwrap()) as usize;
        }
        if len < 8 {
            break;
        }
        at += len;
    }
    out
}

fn index_before_media(path: &str) -> bool {
    let b = boxes(path);
    let pos = |t: &str| b.iter().position(|x| x == t).unwrap_or_else(|| panic!("{t} in {b:?}"));
    pos("moov") < pos("mdat")
}

#[test]
fn a_sequence_by_name_is_exported_and_nothing_else_changes() {
    let mut s = demo();
    let dir = Scratch::new("by-name");
    let first = s.state.active_sequence.unwrap();
    s.execute("file.newSequence", json!({"name": "Second Cut", "width": 640, "height": 360, "fps": 25})).unwrap();
    s.execute("sequence.open", json!({"item": first.0})).unwrap();
    let (project, active, revision) = (s.project.clone(), s.state.active_sequence, s.revision);

    // the other sequence's own size and rate, not the active one's
    let r = s.execute("export.resolve", json!({"sequence": "Second Cut", "format": "h264"})).unwrap();
    assert_eq!((r["output"]["width"].as_u64(), r["output"]["height"].as_u64()), (Some(640), Some(360)), "{r}");
    let r = s.execute("export.resolve", json!({"sequence": "second cut", "format": "h264"})).unwrap();
    assert_eq!(r["output"]["width"].as_u64(), Some(640), "a name matches ignoring case");

    let out = dir.path("second.wav");
    let r = s
        .execute(
            "file.exportMedia",
            json!({"sequence": "Second Cut", "format": "wav", "path": out, "range": "custom", "startSeconds": 0, "endSeconds": 0.5, "wait": true}),
        )
        .unwrap();
    assert_eq!(r["path"], json!(out));
    assert!(size(&out) > 44);
    // the id works too, as a number or as text
    for id in [json!(first.0), json!(first.0.to_string())] {
        let r = s.execute("export.resolve", json!({"sequence": id, "format": "h264"})).unwrap();
        assert_eq!(r["output"]["width"].as_u64(), Some(u64::from(s.project.sequence(first).unwrap().settings.width)));
    }
    // export.queue.add also resolves by name without changing the active sequence or project
    let queued = dir.path("queued.wav");
    let q = s
        .execute("export.queue.add", json!({"sequence": "Second Cut", "format": "wav", "path": queued, "range": "custom", "startSeconds": 0, "endSeconds": 0.25, "start": true, "wait": true}))
        .unwrap();
    assert_eq!(q["items"].as_array().unwrap().last().unwrap()["status"], "done");
    assert!(size(&queued) > 44);
    assert_eq!(s.state.active_sequence, active, "the active sequence is unchanged");
    assert_eq!(s.revision, revision, "the project was not edited");
    assert!(std::sync::Arc::ptr_eq(&s.project, &project));

    // exporting by name still works when no sequence is currently open
    s.state.active_sequence = None;
    let r = s.execute("export.resolve", json!({"sequence": "Second Cut", "format": "h264"})).unwrap();
    assert_eq!(r["output"]["width"].as_u64(), Some(640));
    assert_eq!(s.state.active_sequence, None);
}

#[test]
fn an_unknown_or_ambiguous_sequence_name_lists_the_candidates() {
    let mut s = demo();
    s.execute("file.newSequence", json!({"name": "Twin", "width": 64, "height": 64, "fps": 25})).unwrap();
    s.execute("file.newSequence", json!({"name": "Twin", "width": 64, "height": 64, "fps": 25})).unwrap();
    let e = s.execute("export.resolve", json!({"sequence": "Twin"})).unwrap_err().to_string();
    assert!(e.contains("names 2 sequences") && e.matches("\"Twin\"").count() == 2, "{e}");
    let e = s.execute("export.resolve", json!({"sequence": "Nope"})).unwrap_err().to_string();
    assert!(e.contains("no sequence `Nope`") && e.contains("\"Twin\""), "{e}");
    let e = s.execute("export.resolve", json!({"sequence": 424242})).unwrap_err().to_string();
    assert!(e.contains("424242") && e.contains("\"Twin\""), "{e}");
}

#[test]
fn quality_bitrate_and_crf_steer_the_size_of_the_file() {
    let mut s = demo();
    let dir = Scratch::new("size");
    let mut sized = |name: &str, p: Value| {
        let path = dir.path(name);
        export(&mut s, &path, p).unwrap();
        size(&path)
    };
    let (low_q, high_q) = (sized("q10.mp4", json!({"quality": 10})), sized("q95.mp4", json!({"quality": 95})));
    assert!(low_q < high_q, "quality 10: {low_q} bytes, quality 95: {high_q}");
    let (coarse, fine) = (sized("c45.mp4", json!({"crf": 45})), sized("c15.mp4", json!({"crf": 15})));
    assert!(coarse < fine, "crf 45: {coarse}, crf 15: {fine}");
    let (small, big) = (sized("b200k.mp4", json!({"bitrate": "200k"})), sized("b4m.mp4", json!({"bitrate": "4M"})));
    assert!(small < big, "200k: {small}, 4M: {big}");
}

#[test]
fn rate_options_are_alternatives_and_unusable_ones_are_reported() {
    let mut s = demo();
    let dir = Scratch::new("options");
    for p in [
        json!({"bitrate": "2M", "crf": 20}),
        json!({"quality": 50, "bitrate": "2M"}),
        json!({"quality": 50, "crf": 20}),
        json!({"quality": 50, "bitrateKbps": 2000}),
    ] {
        let e = export(&mut s, &dir.path("x.mp4"), p.clone()).unwrap_err().to_string();
        assert!(e.contains("mutually exclusive"), "{p}: {e}");
    }
    assert!(export(&mut s, &dir.path("x.mp4"), json!({"bitrate": "fast"})).is_err());
    assert!(export(&mut s, &dir.path("x.mp4"), json!({"height": 240, "scale": 0.5})).is_err());
    // H.265 has no constant quality: an error, not a silent default
    for p in [json!({"format": "hevc", "quality": 50}), json!({"format": "hevc", "crf": 22})] {
        let e = s.execute("export.resolve", p).unwrap_err().to_string();
        assert!(e.contains("constant-quality"), "{e}");
    }
    // overriding the review preset's frame_height with explicit width+height succeeds cleanly
    let r = s.execute("export.resolve", json!({"preset": "review", "width": 1280, "height": 720})).unwrap();
    assert_eq!((r["output"]["width"].as_u64(), r["output"]["height"].as_u64()), (Some(1280), Some(720)));
    // a setting the format has no use for is named in the result's warnings
    let r = export(&mut s, &dir.path("p.mov"), json!({"format": "prores", "bitrate": "2M", "quality": 50, "faststart": true, "endSeconds": 0.2})).unwrap();
    let warnings = r["warnings"].to_string();
    assert!(warnings.contains("`bitrate` is ignored") && warnings.contains("`quality` is ignored"), "{warnings}");
    let r = export(&mut s, &dir.path("a.wav"), json!({"format": "wav", "fps": 30, "height": 100, "endSeconds": 0.2})).unwrap();
    let warnings = r["warnings"].to_string();
    assert!(warnings.contains("`fps` is ignored") && warnings.contains("`height` is ignored"), "{warnings}");
}

#[test]
fn faststart_puts_the_index_before_the_media() {
    let mut s = demo();
    let dir = Scratch::new("faststart");
    let (default, off) = (dir.path("default.mp4"), dir.path("off.mp4"));
    export(&mut s, &default, json!({})).unwrap();
    export(&mut s, &off, json!({"faststart": false})).unwrap();
    assert!(index_before_media(&default), "MP4 streams by default: {:?}", boxes(&default));
    assert!(!index_before_media(&off), "faststart false keeps the index at the end: {:?}", boxes(&off));
    // QuickTime files get it when asked
    let (plain, fast) = (dir.path("plain.mov"), dir.path("fast.mov"));
    export(&mut s, &plain, json!({"settings": {"multiplexer": "mov"}})).unwrap();
    export(&mut s, &fast, json!({"settings": {"multiplexer": "mov"}, "faststart": true})).unwrap();
    assert!(!index_before_media(&plain) && index_before_media(&fast));
}

#[test]
fn fps_converts_the_frame_rate_of_the_output() {
    let mut s = demo();
    let dir = Scratch::new("fps");
    let frames = |s: &mut Session, name: &str, fps: u32| export(s, &dir.path(name), json!({"fps": fps})).unwrap()["result"]["frames"].as_u64().unwrap();
    let (ten, thirty) = (frames(&mut s, "ten.mp4", 10), frames(&mut s, "thirty.mp4", 30));
    assert!(ten * 2 < thirty, "1 s at 10 fps: {ten} frames, at 30 fps: {thirty}");
}

#[test]
fn the_review_preset_makes_a_small_540_line_30_fps_streamable_copy() {
    let mut s = demo();
    let dir = Scratch::new("review");
    let listed = s.execute("export.presets.list", json!({"query": "review"})).unwrap();
    assert!(listed["presets"].as_array().unwrap().iter().any(|p| p["name"] == "Review proxy (540p)"), "{listed}");
    let path = dir.path("review.mp4");
    let r = s
        .execute(
            "file.exportMedia",
            json!({"preset": "review", "path": path, "range": "custom", "startSeconds": 0, "endSeconds": 2, "hardwareEncoding": "off", "wait": true}),
        )
        .unwrap();
    assert_eq!(r["preset"], "Review proxy (540p)");
    assert!(index_before_media(&path));
    // about 2 Mbps: well under the 20 Mbps default for two seconds
    assert!(size(&path) < 2 * 20_000_000 / 8 / 4, "{} bytes", size(&path));
    let resolved = s.execute("export.resolve", json!({"preset": "review"})).unwrap();
    assert_eq!(resolved["output"]["height"], 540);
    assert_eq!(resolved["output"]["fps"], "30");
    assert_eq!(resolved["settings"]["audio"]["bitrate_kbps"], 128);
    if let Some(ffprobe) = filmcraft_testkit::ffprobe_or_skip("review preset") {
        let out = std::process::Command::new(ffprobe).args(["-v", "error", "-of", "json", "-show_streams", &path]).output().unwrap();
        let j: Value = serde_json::from_slice(&out.stdout).unwrap();
        let st = |kind: &str| j["streams"].as_array().unwrap().iter().find(|x| x["codec_type"] == kind).cloned();
        let (v, a) = (st("video").unwrap(), st("audio"));
        assert_eq!((v["codec_name"].as_str(), v["height"].as_u64(), v["r_frame_rate"].as_str()), (Some("h264"), Some(540), Some("30/1")));
        assert_eq!(a.and_then(|a| a["codec_name"].as_str().map(str::to_string)), Some("aac".to_string()));
    }
}
