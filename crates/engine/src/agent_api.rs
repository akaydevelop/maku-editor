//! What an agent needs from the command interface beyond the commands themselves (Mod: Maku 1.2):
//! named undo groups (`history.beginGroup` / `history.endGroup`, also used by `command_batch`),
//! the filters of `sequence.inspect` (tracks, time range, effects), the `.fcproj` spellings
//! accepted as aliases, and runnable examples for `command.list`.
//!
//! The same names are listed in `docs/agent-schema.md`.

use std::sync::Arc;

use filmcraft_project::{ClipId, ItemId, Sequence, TrackId};
use filmcraft_time::{FrameRate, Tick, parse_timecode};
use serde_json::{Value, json};

use crate::commands::{CommandSpec, bad, tick_or_time_p, time_p_at};
use crate::{EditorState, Result, Session, UndoMark};

// ---------------------------------------------------------------------------------------------
// Undo groups
// ---------------------------------------------------------------------------------------------

/// A group opened by `history.beginGroup`: where the history stood, and what to put back when the
/// group is abandoned.
pub struct OpenGroup {
    mark: UndoMark,
    /// The one undo step the group's edits become; `None` keeps them as separate steps.
    label: Option<String>,
    /// The history limit before the group lifted it (the outermost group only).
    limit: usize,
    document_epoch: u64,
    state: EditorState,
    redo: Vec<(String, Arc<filmcraft_project::Project>, Option<String>)>,
}

impl Session {
    /// Collapse every undo step after `mark` into one step called `label`: one Undo takes all of
    /// them back, one Redo brings them all again. Returns how many steps were collapsed (0 when
    /// there was nothing after `mark`, or `mark` has left the history).
    pub fn group_undo_since(&mut self, mark: UndoMark, label: &str) -> usize {
        let first = match mark {
            UndoMark(None) => 0,
            UndoMark(Some(p)) => match self.history.undo.iter().position(|u| Arc::as_ptr(&u.1) as usize == p) {
                Some(i) => i + 1,
                None => return 0,
            },
        };
        let n = self.history.undo.len().saturating_sub(first);
        if n == 0 {
            return 0;
        }
        // the first step holds the project as it was before the group; the redo step made by Undo
        // is the project after the last edit, taken from the live project then
        let (_, before, origin) = self.history.undo[first].clone();
        self.history.undo.truncate(first);
        self.history.undo.push((label.to_string(), before, origin));
        self.history.merge_key = None;
        n
    }

    /// Open an undo group. Groups nest: an inner group is its own step when it has a label, and
    /// the outer group's label wins for everything inside it. Returns the nesting depth.
    pub fn begin_undo_group(&mut self, label: Option<String>) -> usize {
        if self.undo_groups.is_empty() {
            // keep every step the group makes, however many, so the first one can be found afterwards
            self.undo_groups.push(self.new_group(label, usize::MAX));
            let limit = std::mem::replace(&mut self.history.limit, usize::MAX);
            self.undo_groups[0].limit = limit;
        } else {
            let g = self.new_group(label, usize::MAX);
            self.undo_groups.push(g);
        }
        self.undo_groups.len()
    }

    fn new_group(&self, label: Option<String>, limit: usize) -> OpenGroup {
        OpenGroup {
            mark: self.undo_mark(),
            label,
            limit,
            document_epoch: self.document_epoch,
            state: self.state.clone(),
            redo: self.history.redo.clone(),
        }
    }

    /// Discard any open undo groups (e.g. when the project is replaced or closed).
    pub(crate) fn clear_undo_groups(&mut self) {
        if let Some(first) = self.undo_groups.first() {
            self.history.limit = first.limit;
        }
        self.undo_groups.clear();
    }

    /// Close the innermost undo group. With `revert` every edit made since it began is taken back
    /// (project, selection and playhead; the redo steps from before return); otherwise its edits
    /// become one undo step when it has a label. Returns `(undo steps involved, label)`.
    pub fn end_undo_group(&mut self, revert: bool) -> Result<(usize, Option<String>)> {
        let g = self.undo_groups.pop().ok_or_else(|| bad("history.endGroup", "no group is open (call history.beginGroup first)"))?;
        let outermost = self.undo_groups.is_empty();
        let same_doc = g.document_epoch == self.document_epoch;
        let r = if !same_doc {
            Err(bad(
                "history.endGroup",
                "the undo history no longer contains the start of this group (it was undone, cleared or the project was replaced), so it can't be reverted",
            ))
        } else if revert {
            let known = match g.mark {
                UndoMark(None) => true,
                UndoMark(Some(p)) => self.history.undo.iter().any(|u| Arc::as_ptr(&u.1) as usize == p),
            };
            if known {
                let n = self.revert_to(g.mark);
                self.state = g.state;
                self.history.redo = g.redo;
                self.fix_state();
                if n > 0 {
                    self.bump_group();
                }
                Ok((n, g.label))
            } else {
                Err(bad(
                    "history.endGroup",
                    "the undo history no longer contains the start of this group (it was undone, cleared or the project was replaced), so it can't be reverted",
                ))
            }
        } else {
            let n = g.label.as_deref().map_or(0, |l| self.group_undo_since(g.mark, l));
            Ok((n, g.label))
        };
        if outermost {
            self.history.limit = g.limit;
            while self.history.undo.len() > self.history.limit {
                self.history.undo.remove(0);
            }
        }
        r
    }

    fn bump_group(&mut self) {
        // the document changed back: frame caches and views refresh
        self.revision += 1;
        self.events.push(crate::Event::ProjectChanged { revision: self.revision });
    }

    /// How many groups are open (0 = none).
    pub fn undo_group_depth(&self) -> usize {
        self.undo_groups.len()
    }
}

fn begin_group(s: &mut Session, p: &Value) -> Result<Value> {
    let label = match p.get("label") {
        None | Some(Value::Null) => None,
        Some(Value::String(l)) if !l.trim().is_empty() => Some(l.trim().to_string()),
        Some(_) => return Err(bad("history.beginGroup", "`label` must be a non-empty string")),
    };
    let depth = s.begin_undo_group(label);
    Ok(json!({"depth": depth}))
}

fn end_group(s: &mut Session, p: &Value) -> Result<Value> {
    let revert = match p.get("revert") {
        None | Some(Value::Null) => false,
        Some(v) => v.as_bool().ok_or_else(|| bad("history.endGroup", "`revert` must be a boolean"))?,
    };
    let (steps, label) = s.end_undo_group(revert)?;
    Ok(json!({"depth": s.undo_group_depth(), "label": label, if revert { "reverted" } else { "collapsed" }: steps}))
}

/// The commands of this module, added to the registry by `commands::build`.
pub(crate) fn commands() -> Vec<CommandSpec> {
    use crate::commands::{NamedKeys, always};
    let spec =
        |id, label, params, run| CommandSpec { id, label, menu: &[], shortcut: None, params, enabled: always, run, journal: false, named: NamedKeys::NONE };
    vec![
        spec(
            "history.beginGroup",
            "Begin Undo Group",
            r#"{"label":str? (the undo step's name, e.g. "Zoom pass": every edit until history.endGroup becomes ONE undo step; without it the edits stay separate steps)}"#,
            begin_group,
        ),
        spec(
            "history.endGroup",
            "End Undo Group",
            r#"{"revert":bool=false (take back every edit since the matching history.beginGroup instead of keeping them)}"#,
            end_group,
        ),
    ]
}

// ---------------------------------------------------------------------------------------------
// sequence.inspect filters
// ---------------------------------------------------------------------------------------------

/// The optional filters of `sequence.inspect`.
pub(crate) struct InspectFilter {
    tracks: Option<Vec<TrackId>>,
    range: Option<(Tick, Tick)>,
    effects: bool,
}

/// Every track of `q` as `(id, "V1"/"A2" style name, its own name)`.
fn track_names(q: &Sequence) -> Vec<(TrackId, String, String)> {
    let numbered = |prefix: char, tracks: &[filmcraft_project::Track]| -> Vec<(TrackId, String, String)> {
        tracks.iter().enumerate().map(|(i, t)| (t.id, format!("{prefix}{}", i + 1), t.name.clone())).collect()
    };
    let mut all = numbered('V', &q.video_tracks);
    all.extend(numbered('A', &q.audio_tracks));
    all
}

fn resolve_tracks(q: &Sequence, v: &Value) -> Result<Vec<TrackId>> {
    const CMD: &str = "sequence.inspect";
    let all = track_names(q);
    let list: Vec<&Value> = match v {
        Value::Array(a) => a.iter().collect(),
        other => vec![other],
    };
    let mut out = Vec::new();
    for t in list {
        let found = match t {
            Value::Number(n) => n.as_u64().and_then(|id| all.iter().find(|(i, ..)| i.0 == id)),
            Value::String(name) => {
                let name = name.trim();
                all.iter()
                    .find(|(_, short, _)| short.eq_ignore_ascii_case(name))
                    .or_else(|| name.parse::<u64>().ok().and_then(|id| all.iter().find(|(i, ..)| i.0 == id)))
                    .or_else(|| all.iter().find(|(_, _, own)| own.eq_ignore_ascii_case(name)))
            }
            _ => None,
        };
        let (id, ..) = found.ok_or_else(|| {
            let known: Vec<String> = all.iter().map(|(id, short, _)| format!("{short} (id {})", id.0)).collect();
            bad(CMD, format!("no track {t} in this sequence (`tracks` takes track ids or names like \"V1\", \"A2\"; this sequence has {})", known.join(", ")))
        })?;
        if !out.contains(id) {
            out.push(*id);
        }
    }
    Ok(out)
}

/// One bound of `range`: ticks, a timecode string, `{"seconds": s}` / `{"frame": n}` / `{"timecode": t}`
/// / `{"time": ticks}`, or the flat spellings `startSeconds`, `endFrame`, ….
fn range_bound(r: &Value, key: &str, rate: FrameRate, df: bool) -> Result<Option<Tick>> {
    const CMD: &str = "sequence.inspect";
    match r.get(key) {
        None | Some(Value::Null) => Ok(time_p_at(r, key, rate, df, Tick::ZERO)),
        Some(Value::String(tc)) => {
            parse_timecode(tc, rate, df, 0).map(|f| Some(rate.tick_of(f))).map_err(|_| bad(CMD, format!("`range.{key}` \"{tc}\" is not a timecode")))
        }
        Some(_) => tick_or_time_p(r, key, rate, df, CMD),
    }
}

impl InspectFilter {
    /// The filters in `p`; `None` when it has none (the full, unchanged output).
    pub(crate) fn parse(q: &Sequence, p: &Value) -> Result<Option<Self>> {
        const CMD: &str = "sequence.inspect";
        let tracks = match p.get("tracks") {
            None | Some(Value::Null) => None,
            Some(v) => Some(resolve_tracks(q, v)?),
        };
        let range = match p.get("range") {
            None | Some(Value::Null) => None,
            Some(r) if r.is_object() => {
                let (rate, df) = (q.settings.frame_rate, q.settings.drop_frame);
                let start = range_bound(r, "start", rate, df)?;
                let end = range_bound(r, "end", rate, df)?;
                if start.is_none() && end.is_none() {
                    return Err(bad(CMD, "`range` needs `start` and/or `end` (ticks, {\"seconds\": s}, {\"frame\": n} or a timecode string)"));
                }
                let (start, end) = (start.unwrap_or(Tick::ZERO), end.unwrap_or(Tick(i64::MAX)));
                if end < start {
                    return Err(bad(CMD, "`range.end` is before `range.start`"));
                }
                Some((start, end))
            }
            Some(_) => return Err(bad(CMD, "`range` must be an object {start, end}")),
        };
        let effects = match p.get("effects") {
            None | Some(Value::Null) => true,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(bad(CMD, "`effects` must be a boolean")),
        };
        Ok((tracks.is_some() || range.is_some() || !effects).then_some(Self { tracks, range, effects }))
    }

    /// Whether `[start, start + duration)` overlaps the range (a zero-length item counts when it
    /// sits inside it).
    fn overlaps(&self, start: i64, duration: i64) -> bool {
        let Some((rs, re)) = self.range else { return true };
        if duration <= 0 { start >= rs.0 && start < re.0 } else { start < re.0 && start.saturating_add(duration) > rs.0 }
    }

    fn describe(&self, q: &Sequence) -> Value {
        let names = track_names(q);
        json!({
            "tracks": self.tracks.as_ref().map(|t| t.iter().filter_map(|id| names.iter().find(|n| n.0 == *id).map(|n| n.1.clone())).collect::<Vec<_>>()),
            "range": self.range.map(|(s, e)| json!({"start": s.0, "end": (e.0 != i64::MAX).then_some(e.0)})),
            "effects": self.effects,
        })
    }
}

fn span(v: &Value) -> (i64, i64) {
    (v["start"].as_i64().unwrap_or(0), v["duration"].as_i64().unwrap_or(0))
}

/// `sequence.inspect` with the filters in `p` applied to the full inspection `full`. Without any
/// filter `full` is returned as it is. With one, only the asked tracks and the clips, transitions
/// and markers overlapping the range remain, `effects: false` drops the effect stacks (each clip
/// then has `effectCount`), and the totals `clipCount` (all clips of the sequence), `returned`
/// (clips in this reply) and `markerCount` say what was left out.
/// Mod: a sequence's settings as agents see them (`sequence.inspect`, `sequence.settings` with no
/// changes): camelCase keys, the spelling `sequence.settings` takes (`sampleRate`, `dropFrame`,
/// `maxRenderQuality`…), plus `fps` as a number next to the exact `frameRate {num, den}`. The
/// .fcproj file keeps its own snake_case names (docs/agent-schema.md).
pub(crate) fn settings_json(settings: &filmcraft_project::SequenceSettings) -> Value {
    let mut v = camel_keys(serde_json::to_value(settings).unwrap_or(Value::Null));
    let fps = v["frameRate"]["num"].as_f64().zip(v["frameRate"]["den"].as_f64()).filter(|(_, d)| *d > 0.0).map(|(n, d)| n / d);
    if let (Some(obj), Some(fps)) = (v.as_object_mut(), fps) {
        obj.insert("fps".into(), json!(fps));
    }
    v
}

/// Object keys from snake_case to camelCase, at every depth.
fn camel_keys(v: Value) -> Value {
    match v {
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, v)| (camel(&k), camel_keys(v))).collect()),
        Value::Array(items) => Value::Array(items.into_iter().map(camel_keys).collect()),
        other => other,
    }
}

fn camel(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    let mut upper = false;
    for c in key.chars() {
        if c == '_' {
            upper = !out.is_empty();
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

pub(crate) fn filter_inspect(q: &Sequence, p: &Value, mut full: Value) -> Result<Value> {
    let Some(f) = InspectFilter::parse(q, p)? else { return Ok(full) };
    let clip_count: usize = q.video_tracks.iter().chain(&q.audio_tracks).map(|t| t.items.len()).sum();
    let mut returned = 0;
    for key in ["video", "audio"] {
        let Some(tracks) = full[key].as_array_mut() else { continue };
        tracks.retain(|t| f.tracks.as_ref().is_none_or(|ids| t["id"].as_u64().is_some_and(|id| ids.contains(&TrackId(id)))));
        for t in tracks {
            let total = t["items"].as_array().map_or(0, Vec::len);
            if let Some(items) = t["items"].as_array_mut() {
                items.retain(|i| {
                    let (start, duration) = span(i);
                    f.overlaps(start, duration)
                });
                if !f.effects {
                    for i in items.iter_mut() {
                        let n = i["effects"].as_array().map_or(0, Vec::len);
                        if let Some(o) = i.as_object_mut() {
                            o.remove("effects");
                            o.insert("effectCount".into(), json!(n));
                        }
                    }
                }
                returned += items.len();
            }
            if let Some(trs) = t["transitions"].as_array_mut() {
                trs.retain(|x| {
                    let (start, duration) = span(x);
                    f.overlaps(start, duration)
                });
            }
            t["clipCount"] = json!(total);
        }
    }
    let marker_count = full["markers"].as_array().map_or(0, Vec::len);
    if let Some(ms) = full["markers"].as_array_mut() {
        ms.retain(|m| {
            let (start, duration) = span(m);
            f.overlaps(start, duration)
        });
    }
    full["markerCount"] = json!(marker_count);
    full["clipCount"] = json!(clip_count);
    full["returned"] = json!(returned);
    full["filter"] = f.describe(q);
    Ok(full)
}

// ---------------------------------------------------------------------------------------------
// Spellings
// ---------------------------------------------------------------------------------------------

/// Move `from` to `to` in the object `o` unless `to` is already there.
fn alias(o: &mut serde_json::Map<String, Value>, from: &str, to: &str) {
    if !o.contains_key(to)
        && let Some(v) = o.remove(from)
    {
        o.insert(to.to_string(), v);
    }
}

/// `params` of command `id` with the `.fcproj` file spellings turned into the names the command
/// reads: `keyframes` / `interp` / `time` / `id` for `effects.setKeys` and `source_in` for
/// `timeline.place`. A canonical name given as well wins. Other commands are untouched.
pub(crate) fn with_aliases(id: &str, mut params: Value) -> Value {
    let Some(o) = params.as_object_mut() else { return params };
    match id {
        "effects.setKeys" => {
            alias(o, "keyframes", "keys");
            alias(o, "id", "clip");
            if let Some(keys) = o.get_mut("keys").and_then(Value::as_array_mut) {
                for k in keys.iter_mut().filter_map(Value::as_object_mut) {
                    alias(k, "interp", "interpolation");
                    // a key read back from `sequence.inspect` (`time`) or the file: media time
                    if !k.keys().any(|n| n.starts_with("clip")) {
                        alias(k, "time", "mediaTime");
                    }
                }
            }
        }
        "timeline.place" => alias(o, "source_in", "sourceIn"),
        _ => {}
    }
    params
}

/// The media time of one `effects.setKeys` key: `mediaTime` (source-media time, as `sequence.inspect`
/// reports a keyframe's `time`) or `clipTime` (ticks from the clip's start on the timeline; also
/// `clipSeconds`, `clipFrame`), never both. `effect_time_at` maps a timeline time to media time.
pub(crate) fn key_media_time(key: &Value, clip: &filmcraft_project::TrackItem, rate: FrameRate, drop_frame: bool) -> Result<Tick> {
    const WHAT: &str = "effects.setKeys";
    let media = key.get("mediaTime").filter(|v| !v.is_null());
    let clip_rel = time_p_at(key, "clip", rate, drop_frame, Tick::ZERO);
    match (media, clip_rel) {
        (Some(_), Some(_)) => Err(bad(WHAT, "a key takes `mediaTime` (source-media time) or `clipTime` (from the clip's start), not both")),
        (Some(m), None) => m.as_i64().map(Tick).ok_or_else(|| bad(WHAT, "`mediaTime` must be an integer number of ticks")),
        (None, Some(rel)) => Ok(clip.effect_time_at(clip.start + rel)),
        (None, None) => Err(bad(WHAT, "each key needs `mediaTime` (source-media ticks) or `clipTime` (ticks from the clip's start)")),
    }
}

// ---------------------------------------------------------------------------------------------
// Examples
// ---------------------------------------------------------------------------------------------

/// What an example needs from the open project: real ids, so the example runs as shown.
pub struct ExampleCtx {
    clip: Option<(ClipId, Tick, Tick)>,
    sequence: Option<ItemId>,
    media: Option<ItemId>,
    marker: Option<u64>,
    frame: Tick,
}

impl ExampleCtx {
    pub fn new(s: &Session) -> Self {
        let q = s.active_sequence();
        let clip = q.and_then(|q| q.video_tracks.first().and_then(|t| t.items.first())).map(|c| (c.id, c.start, c.duration));
        let media = s.project.items.values().find(|i| matches!(i.kind, filmcraft_project::ItemKind::Media(_))).map(|i| i.id);
        Self {
            clip,
            sequence: s.state.active_sequence,
            media,
            marker: q.and_then(|q| q.markers.first()).map(|m| m.id.0),
            frame: s.sequence_rate().frame_duration(),
        }
    }

    /// The hand-written example of command `id` as `{"id", "params", "note"?}`, ready for
    /// `command_run`; `None` for a command with no example (or when the open project has no
    /// clip, sequence or media for it to name).
    pub fn example(&self, id: &str) -> Option<Value> {
        let params = self.params(id)?;
        let mut e = json!({"id": id, "params": params});
        if let Some(note) = note(id) {
            e["note"] = json!(note);
        }
        Some(e)
    }

    fn params(&self, id: &str) -> Option<Value> {
        let clip = || self.clip.map(|(c, start, dur)| (c.0, start, dur));
        Some(match id {
            "effects.setKeys" => {
                let (c, _, dur) = clip()?;
                json!({"clip": c, "effect": "motion", "param": "scale", "keys": [
                    {"clipTime": 0, "value": 100.0},
                    {"clipTime": dur.0 / 2, "value": 120.0, "interpolation": "bezier"},
                    {"clipTime": dur.0 - self.frame.0, "value": 100.0}
                ]})
            }
            "timeline.move" => {
                let (c, start, _) = clip()?;
                json!({"moves": [{"clip": c, "track": "V1", "time": {"seconds": (start + self.frame * 24).0 as f64 / filmcraft_time::TICKS_PER_SECOND as f64}}], "linked": false})
            }
            "timeline.trim" => json!({"clip": clip()?.0, "edge": "out", "mode": "regular", "deltaFrames": -6, "linked": false}),
            "timeline.razor" => {
                let (_, start, dur) = clip()?;
                json!({"time": (start + Tick(dur.0 / 2)).0, "track": "V1"})
            }
            "timeline.delete" => json!({"clips": [clip()?.0], "ripple": false}),
            "timeline.select" => json!({"clips": [clip()?.0]}),
            "timeline.place" => json!({"item": self.media?.0, "track": "V1", "seconds": 0, "insert": false}),
            "sequence.open" => json!({"item": self.sequence?.0}),
            "markers.add" => json!({"time": (self.frame * 48).0, "name": "Beat", "comment": "cut on the downbeat", "color": "Green"}),
            "markers.edit" => json!({"marker": self.marker?, "name": "Renamed", "comment": "edited by an agent"}),
            "captions.add" => json!({"text": "Hello", "seconds": 1.0, "durationSeconds": 2.0}),
            "graphics.newText" => json!({"text": "Title", "seconds": 5, "time": 0}),
            "timeline.setTrack" => json!({"track": "V1", "name": "Main", "locked": false}),
            "file.save" => json!({"path": "/path/to/edit.fcproj"}),
            "file.saveAs" => json!({"path": "/path/to/edit.fcproj"}),
            "file.exportMedia" => {
                json!({"path": "/path/to/out.mp4", "format": "h264", "range": "custom", "startSeconds": 0.0, "endSeconds": 1.0, "wait": true})
            }
            "playhead.set" => json!({"seconds": 4.5}),
            "history.beginGroup" => json!({"label": "Zoom pass"}),
            "history.endGroup" => json!({"revert": false}),
            "sequence.inspect" => json!({"tracks": ["V1"], "range": {"start": {"seconds": 0}, "end": {"seconds": 10}}, "effects": false}),
            "command.list" => json!({}),
            _ => return None,
        })
    }
}

/// A sentence that goes with an example, where a reader would guess wrong.
fn note(id: &str) -> Option<&'static str> {
    Some(match id {
        "effects.setKeys" => {
            "mediaTime is SOURCE-MEDIA time (the clip's sourceIn plus how far into the media the key is), not time from the clip's start: for a clip whose sourceIn is not 0 use clipTime (ticks from the clip's start on the timeline) instead. A key takes one of them."
        }
        "timeline.move" => "`time` is where the clip's first frame goes on the timeline: ticks, or {seconds}/{frame}/{timecode}.",
        "timeline.trim" => "A negative delta shortens the out edge; `deltaFrames` is in sequence frames, `delta` in ticks.",
        "history.beginGroup" => "Every edit until history.endGroup is one undo step named by `label`. endGroup {revert: true} takes them all back instead.",
        "sequence.inspect" => {
            "Only V1's clips overlapping 0 to 10 s, without their effect stacks (each clip has effectCount). clipCount and returned give the totals."
        }
        "file.exportMedia" => "`wait: true` blocks until the file is written; without it the call returns a job to poll with jobs.list.",
        _ => return None,
    })
}

/// Ids of the commands that have a hand-written example.
pub const EXAMPLE_IDS: &[&str] = &[
    "effects.setKeys",
    "timeline.move",
    "timeline.trim",
    "timeline.razor",
    "timeline.delete",
    "timeline.select",
    "timeline.place",
    "sequence.open",
    "markers.add",
    "markers.edit",
    "captions.add",
    "graphics.newText",
    "timeline.setTrack",
    "file.save",
    "file.saveAs",
    "file.exportMedia",
    "playhead.set",
    "history.beginGroup",
    "history.endGroup",
    "sequence.inspect",
    "command.list",
];
