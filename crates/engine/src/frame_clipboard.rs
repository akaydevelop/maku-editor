//! Mod: Frame Clipboard, FilmCraft's own take on a copy-frame / paste-image workflow.
//!
//! `frames.copyFrame` renders the Program frame at the playhead to a PNG: kept in the frames
//! folder under a name built from wildcards when Settings ▸ Frame Clipboard ▸ Keep a copy is on,
//! else in a private temporary file. The frontend puts that PNG on the system clipboard.
//!
//! `frames.placeImages` brings image files (a pasted clipboard image the frontend saved, or files
//! copied in the file manager) into the project, in the Settings bin, and places them at the
//! playhead: Overlay on the first free video track, or Insert (ripple). One undo step.

use serde_json::{Value, json};

use filmcraft_project::{BinEntry, BinId, Project};

use crate::commands::{CommandSpec, always, bad};
use crate::{EngineError, Result, Session};

/// Settings ▸ Frame Clipboard.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FrameClipboardPrefs {
    /// Also keep each copied frame as a PNG in `folder`.
    pub save_copies: bool,
    /// Where copies go; empty = a "Frames" folder next to the project.
    pub folder: String,
    /// File name of a kept copy: `{sequence}`, `{timecode}`, `{frame}`, `{date}`, `{time}` (UTC).
    pub name_pattern: String,
    /// `overlay` (first free track at the playhead) or `insert`.
    pub paste_mode: String,
    /// Bin pasted images go to ("A/B" creates nested bins); empty = the import bin.
    pub bin: String,
}

impl Default for FrameClipboardPrefs {
    fn default() -> Self {
        Self {
            save_copies: false,
            folder: String::new(),
            name_pattern: "{sequence} {timecode}".into(),
            paste_mode: "overlay".into(),
            bin: "Pasted Frames".into(),
        }
    }
}

/// The wildcards a name pattern can use, for the Settings page.
pub const WILDCARDS: &str = "{sequence} {timecode} {frame} {date} {time}";

/// Characters Windows, macOS and Linux all accept in a file name.
fn safe(name: &str) -> String {
    let s: String = name.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '-' } else { c }).collect();
    let s = s.trim().trim_end_matches('.').to_string();
    if s.is_empty() { "Frame".into() } else { s }
}

/// The current time (UTC: the workspace builds chrono without its time-zone clock).
fn now_utc() -> chrono::NaiveDateTime {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    chrono::DateTime::from_timestamp(i64::try_from(secs).unwrap_or(0), 0).map(|d| d.naive_utc()).unwrap_or_default()
}

/// `pattern` with its wildcards filled in.
pub fn expand(pattern: &str, sequence: &str, timecode: &str, frame: i64, now: chrono::NaiveDateTime) -> String {
    let out = pattern
        .replace("{sequence}", sequence)
        .replace("{timecode}", timecode)
        .replace("{frame}", &frame.to_string())
        .replace("{date}", &now.format("%Y-%m-%d").to_string())
        .replace("{time}", &now.format("%H-%M-%S").to_string());
    safe(&out)
}

fn frames_folder(s: &Session) -> Result<String> {
    let f = s.prefs.frame_clipboard.folder.trim();
    if !f.is_empty() {
        return Ok(crate::export_tools::expand_home(f));
    }
    // next to the project, or (unsaved) the data folder's own "Frames" fallback
    let d = crate::voiceover::media_dir(s, &Value::Null, "Frames")?;
    let p = std::path::Path::new(&d);
    Ok(if p.file_name().is_some_and(|n| n == "Frames") { d } else { p.join("Frames").to_string_lossy().into_owned() })
}

fn copy_frame(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "frames.copyFrame";
    let seq = s.active_sequence().ok_or(EngineError::NoSequence)?;
    let rate = seq.settings.frame_rate;
    let t = s.playhead();
    let tc = filmcraft_time::format_time(t, rate, seq.settings.drop_frame, filmcraft_time::TimeDisplay::Timecode, i64::from(seq.settings.sample_rate));
    let name = s.state.active_sequence.and_then(|i| s.project.item(i)).map(|i| i.name.clone()).unwrap_or_default();
    let keep = p.get("keep").and_then(Value::as_bool).unwrap_or(s.prefs.frame_clipboard.save_copies);
    let path = if keep {
        let dir = frames_folder(s)?;
        if !cfg!(target_arch = "wasm32") {
            std::fs::create_dir_all(&dir).map_err(|e| EngineError::Other(format!("{dir}: {e}")))?;
        }
        let base = expand(&s.prefs.frame_clipboard.name_pattern, &name, &tc.replace([':', ';'], "-"), rate.frame_at(t), now_utc());
        (1..=9_999u32)
            .map(|k| if k == 1 { format!("{base}.png") } else { format!("{base} ({k}).png") })
            .map(|f| std::path::Path::new(&dir).join(f).to_string_lossy().into_owned())
            .find(|f| s.services.file_size(f).is_err())
            .ok_or_else(|| bad(cmd, format!("{dir}: no free file name for \"{base}\"")))?
    } else {
        let dir = crate::private_temp_dir().map_err(|e| EngineError::Other(format!("no private temporary folder: {e}")))?;
        dir.join("clipboard-frame.png").to_string_lossy().into_owned()
    };
    let r = s.execute("file.exportFrame", json!({"target": "program", "path": path, "format": "png"}))?;
    Ok(json!({"path": path, "kept": keep, "timecode": tc, "width": r["width"], "height": r["height"]}))
}

/// The bin at `path` ("A/B"), created when missing.
fn ensure_bin(p: &mut Project, path: &str) -> Option<BinId> {
    let mut parent: Option<BinId> = None;
    for name in path.split(['/', '\\']).map(str::trim).filter(|x| !x.is_empty()) {
        let children = match parent {
            None => &p.root.children,
            Some(b) => &p.root.find_bin(b)?.children,
        };
        let found = children.iter().find_map(|c| match c {
            BinEntry::Bin(b) if b.name.eq_ignore_ascii_case(name) => Some(b.id),
            _ => None,
        });
        parent = Some(match found {
            Some(b) => b,
            None => p.add_bin(name, parent),
        });
    }
    parent
}

fn place_images(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "frames.placeImages";
    let paths: Vec<String> =
        p.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if paths.is_empty() {
        return Err(bad(cmd, "need `paths`"));
    }
    if s.active_sequence().is_none() {
        return Err(EngineError::NoSequence);
    }
    let mode = p.get("mode").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| s.prefs.frame_clipboard.paste_mode.clone());
    let insert = match mode.as_str() {
        "overlay" => false,
        "insert" => true,
        m => return Err(bad(cmd, format!("unknown mode \"{m}\"; use overlay or insert"))),
    };
    let bin_path = p.get("bin").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| s.prefs.frame_clipboard.bin.clone());
    let n0 = s.history.undo.len();
    let bin = if bin_path.trim().is_empty() {
        None
    } else {
        let mut id = None;
        s.edit("New Bin", |pr, _| {
            id = ensure_bin(pr, &bin_path);
            Ok(())
        })?;
        id
    };
    let mut params = json!({"paths": paths, "insert": insert, "place": true});
    if let Some(b) = bin {
        params["bin"] = json!(b.0);
    }
    let r = s.execute("edit.pasteMedia", params);
    crate::clip_ops::collapse_history(s, n0, "Paste Frame");
    let r = r?;
    Ok(json!({"mode": mode, "bin": bin.map(|b| b.0), "result": r}))
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "frames.copyFrame",
            label: "Copy Frame",
            menu: &[],
            shortcut: None,
            params: r#"{"keep":bool?}"#,
            enabled: always,
            run: copy_frame,
            journal: false,
            named: crate::commands::NamedKeys::NONE,
        },
        CommandSpec {
            id: "frames.placeImages",
            label: "Paste Frame",
            menu: &[],
            shortcut: None,
            params: r#"{"paths":[str],"mode":"overlay|insert"?,"bin":"A/B"?}"#,
            enabled: always,
            run: place_images,
            journal: true,
            named: crate::commands::NamedKeys::NONE,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_patterns_fill_wildcards_and_stay_valid_file_names() {
        let now = now_utc();
        let n = expand("{sequence} {timecode} #{frame}", "Cut: v2/final", "00-00-01-05", 29, now);
        assert!(n.contains("Cut- v2-final") && n.contains("00-00-01-05") && n.contains("#29"), "{n}");
        assert!(!n.contains(['/', ':', '\\']));
        assert_eq!(expand("  ", "", "", 0, now), "Frame");
    }

    /// A copied frame lands on disk; placing it twice in Overlay mode stacks it on free tracks in
    /// the named bin, and each paste is one undo step.
    #[test]
    fn copy_then_place_overlays_in_the_bin_with_one_undo_step() {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let dir = tempfile::tempdir().unwrap();
        s.prefs.frame_clipboard.folder = dir.path().to_string_lossy().into_owned();
        let c = s.execute("frames.copyFrame", json!({"keep": true})).unwrap();
        let path = c["path"].as_str().unwrap().to_string();
        assert!(std::path::Path::new(&path).exists(), "{path} was not written");
        let clips = |s: &Session| s.active_sequence().map(|q| q.video_tracks.iter().map(|t| t.items.len()).sum::<usize>()).unwrap_or(0);
        let before = clips(&s);
        let undo_before = s.history.undo.len();
        s.execute("frames.placeImages", json!({"paths": [path], "bin": "Grabs/Today"})).unwrap();
        assert!(clips(&s) > before, "the frame was not placed");
        assert_eq!(s.history.undo.len(), undo_before + 1, "paste was not one undo step");
        let grabs = s.project.root.children.iter().any(|c| matches!(c, BinEntry::Bin(b) if b.name == "Grabs"));
        assert!(grabs, "the bin was not created");
        s.undo();
        assert_eq!(clips(&s), before);
        assert!(s.execute("frames.placeImages", json!({"paths": ["x.png"], "mode": "sideways"})).is_err());
    }
}
