//! Per-cue caption style, speakers and speaker colours, drop shadow and word highlight commands.
//!
//! Mod: a cue can carry a style override (layered over its track style), a speaker, and word
//! timings; a track has a speaker-to-colour map, a drop shadow and a word highlight.

use serde_json::{Value, json};

use filmcraft_edit as edit;
use filmcraft_project::{Caption, CaptionAlign, CaptionAnchor, CaptionOverride, CaptionStyle, ClipId, WordSpan};
use filmcraft_time::Tick;

use super::{caption_ids, has_caption_track, has_captions, parse_color, track_param};
use crate::commands::{CommandSpec, bad, bool_p, f64_p};
use crate::{EngineError, Result, Session};

/// Most speaker colours one track keeps.
const MAX_SPEAKER_COLORS: usize = 64;
const MAX_NAME_BYTES: usize = 256;

type Nullable<T> = Option<Option<T>>;

/// A change to a cue's [`CaptionOverride`]: `Some(None)` clears a field, `Some(Some(v))` sets it.
#[derive(Default)]
struct StylePatch {
    clear_all: bool,
    color: Nullable<[u8; 4]>,
    background_color: Nullable<[u8; 4]>,
    background: Nullable<bool>,
    font: Nullable<String>,
    font_style: Nullable<String>,
    size_scale: Nullable<f32>,
    anchor: Nullable<CaptionAnchor>,
    margin: Nullable<f32>,
    align: Nullable<CaptionAlign>,
}

fn nullable<T>(cmd: &str, p: &Value, key: &str, conv: impl Fn(&Value) -> Option<T>) -> Result<Nullable<T>> {
    match p.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => conv(v).map(|x| Some(Some(x))).ok_or_else(|| bad(cmd, format!("`{key}` has an invalid value"))),
    }
}

fn finite(v: &Value) -> Option<f32> {
    v.as_f64().filter(|x| x.is_finite()).map(|x| x as f32)
}

fn name(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| s.len() <= MAX_NAME_BYTES).map(str::to_string)
}

fn anchor(v: &Value) -> Option<CaptionAnchor> {
    match v.as_str()? {
        "top" => Some(CaptionAnchor::Top),
        "middle" => Some(CaptionAnchor::Middle),
        "bottom" => Some(CaptionAnchor::Bottom),
        _ => None,
    }
}

fn align(v: &Value) -> Option<CaptionAlign> {
    match v.as_str()? {
        "left" => Some(CaptionAlign::Left),
        "center" => Some(CaptionAlign::Center),
        "right" => Some(CaptionAlign::Right),
        _ => None,
    }
}

impl StylePatch {
    fn parse(cmd: &str, v: &Value) -> Result<StylePatch> {
        if v.is_null() {
            return Ok(StylePatch { clear_all: true, ..StylePatch::default() });
        }
        if !v.is_object() {
            return Err(bad(cmd, "`style` must be an object or null"));
        }
        let weight = if v.get("fontStyle").is_some() { "fontStyle" } else { "weight" };
        Ok(StylePatch {
            clear_all: bool_p(v, "replace").unwrap_or(false),
            color: nullable(cmd, v, "color", parse_color)?,
            background_color: nullable(cmd, v, "backgroundColor", parse_color)?,
            background: nullable(cmd, v, "background", Value::as_bool)?,
            font: nullable(cmd, v, "font", name)?,
            font_style: nullable(cmd, v, weight, name)?,
            size_scale: nullable(cmd, v, "sizeScale", |x| finite(x).map(|f| f.clamp(0.1, 8.0)))?,
            anchor: nullable(cmd, v, "anchor", anchor)?,
            margin: nullable(cmd, v, "margin", |x| finite(x).map(|f| f.clamp(0.0, 0.45)))?,
            align: nullable(cmd, v, "align", align)?,
        })
    }

    fn apply(&self, o: &mut CaptionOverride) {
        fn set<T: Clone>(slot: &mut Option<T>, v: &Nullable<T>) {
            if let Some(x) = v {
                *slot = x.clone();
            }
        }
        if self.clear_all {
            *o = CaptionOverride::default();
        }
        set(&mut o.color, &self.color);
        set(&mut o.background_color, &self.background_color);
        set(&mut o.background, &self.background);
        set(&mut o.font, &self.font);
        set(&mut o.font_style, &self.font_style);
        set(&mut o.size_scale, &self.size_scale);
        set(&mut o.anchor, &self.anchor);
        set(&mut o.margin, &self.margin);
        set(&mut o.align, &self.align);
    }
}

/// One edit of `captions.setCueStyle`.
struct Item {
    ids: Vec<ClipId>,
    style: Option<StylePatch>,
    speaker: Nullable<String>,
}

fn parse_item(cmd: &str, ids: Vec<ClipId>, p: &Value) -> Result<Item> {
    let style = p.get("style").map(|v| StylePatch::parse(cmd, v)).transpose()?;
    let speaker = nullable(cmd, p, "speaker", name)?.map(|o| o.filter(|s| !s.is_empty()));
    if style.is_none() && speaker.is_none() {
        return Err(bad(cmd, "need `style` (object, or null to clear) or `speaker` (string, or null)"));
    }
    Ok(Item { ids, style, speaker })
}

fn set_cue_style(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "captions.setCueStyle";
    let items = match p.get("items").and_then(Value::as_array) {
        Some(list) => {
            let mut out = Vec::with_capacity(list.len());
            for it in list {
                let id = it.get("caption").and_then(Value::as_u64).ok_or_else(|| bad(CMD, "each item needs `caption`"))?;
                out.push(parse_item(CMD, vec![ClipId(id)], it)?);
            }
            out
        }
        None => vec![parse_item(CMD, caption_ids(s, p), p)?],
    };
    if items.iter().all(|i| i.ids.is_empty()) {
        return Err(bad(CMD, "no caption (pass `caption`, `captions` or `items`, or select one)"));
    }
    let n = s.edit_sequence("Caption Cue Style", |q, _, _| {
        let mut n = 0;
        for it in &items {
            n += edit::captions::update_captions(q, &it.ids, &mut |_, c: &mut Caption| {
                if let Some(patch) = &it.style {
                    let mut o = c.style_override.take().unwrap_or_default();
                    patch.apply(&mut o);
                    c.style_override = Some(o).filter(|o| !o.is_empty());
                }
                if let Some(sp) = &it.speaker {
                    c.speaker = sp.clone();
                }
            })?;
            n += it.ids.len();
        }
        Ok(n)
    })?;
    Ok(json!({"updated": n}))
}

fn set_speaker_colors(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "captions.setSpeakerColors";
    let tid = track_param(s, p).ok_or_else(|| bad(CMD, "no such caption track"))?;
    let map = p.get("colors").and_then(Value::as_object).ok_or_else(|| bad(CMD, "need `colors`: {\"Speaker\": \"#rrggbb\" | null}"))?;
    let mut patch: Vec<(String, Option<[u8; 4]>)> = Vec::new();
    for (k, v) in map {
        let key = k.trim();
        if key.is_empty() || key.len() > MAX_NAME_BYTES {
            return Err(bad(CMD, "speaker names must be 1-256 bytes"));
        }
        let c = if v.is_null() { None } else { Some(parse_color(v).ok_or_else(|| bad(CMD, format!("`{k}`: invalid colour")))?) };
        patch.push((key.to_string(), c));
    }
    let replace = bool_p(p, "replace").unwrap_or(false);
    let count = s.edit_sequence("Speaker Colors", |q, _, _| {
        let t = q.caption_track_mut(tid).ok_or_else(|| bad(CMD, "no such caption track"))?;
        let mut next = if replace { Default::default() } else { t.style.speaker_colors.clone() };
        for (k, c) in patch {
            match c {
                Some(c) => next.insert(k, c),
                None => next.remove(&k),
            };
        }
        if next.len() > MAX_SPEAKER_COLORS {
            return Err(bad(CMD, format!("at most {MAX_SPEAKER_COLORS} speaker colours per track")));
        }
        t.style.speaker_colors = next;
        Ok(t.style.speaker_colors.len())
    })?;
    Ok(json!({"track": tid.0, "speakers": count}))
}

fn tick_field(v: &Value, key: &str, secs_key: &str) -> Option<Tick> {
    v.get(key).and_then(Value::as_i64).map(Tick).or_else(|| f64_p(v, secs_key).filter(|x| x.is_finite()).map(Tick::from_seconds_f64))
}

/// Word spans (sequence ticks) of one cue, as relative spans clamped into the cue.
fn relative_spans(cmd: &str, words: &[Value], c: &Caption) -> Result<Vec<WordSpan>> {
    let mut out: Vec<WordSpan> = Vec::with_capacity(words.len());
    for w in words {
        let (Some(a), Some(b)) = (tick_field(w, "start", "startSeconds"), tick_field(w, "end", "endSeconds")) else {
            return Err(bad(cmd, "each word needs `start` and `end` (ticks) or `startSeconds` and `endSeconds`"));
        };
        let (a, b) = ((a - c.start).clamp(Tick::ZERO, c.duration), (b - c.start).clamp(Tick::ZERO, c.duration));
        if b < a || out.last().is_some_and(|prev| a < prev.start) {
            return Err(bad(cmd, "word times must be in order and end after they start"));
        }
        out.push(WordSpan { start: a, end: b });
    }
    Ok(out)
}

fn set_word_times(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "captions.setWordTimes";
    let list: Vec<Value> = match p.get("items").and_then(Value::as_array) {
        Some(a) => a.clone(),
        None => vec![p.clone()],
    };
    let mut plan: Vec<(ClipId, Vec<WordSpan>, usize)> = Vec::new();
    for it in &list {
        let id = it.get("caption").and_then(Value::as_u64).map(ClipId).or_else(|| caption_ids(s, p).first().copied());
        let id = id.ok_or_else(|| bad(CMD, "each item needs `caption`"))?;
        let c = s.active_sequence().and_then(|q| q.find_caption(id)).map(|(_, c)| c.clone()).ok_or(EngineError::Edit(edit::EditError::NoItem(id)))?;
        let spans = match it.get("words") {
            Some(Value::Array(w)) => relative_spans(CMD, w, &c)?,
            Some(Value::Null) | None => Vec::new(),
            Some(_) => return Err(bad(CMD, "`words` must be a list of {start,end}, or null to clear")),
        };
        plan.push((id, spans, c.words().len()));
    }
    let ids: Vec<ClipId> = plan.iter().map(|(id, _, _)| *id).collect();
    s.edit_sequence("Caption Word Times", |q, _, _| {
        Ok(edit::captions::update_captions(q, &ids, &mut |id, c| {
            if let Some((_, spans, _)) = plan.iter().find(|(i, _, _)| *i == id) {
                c.word_times = spans.clone();
            }
        })?)
    })?;
    let mismatched: Vec<u64> = plan.iter().filter(|(_, sp, n)| !sp.is_empty() && sp.len() != *n).map(|(id, _, _)| id.0).collect();
    let mut r = json!({"updated": ids.len()});
    if !mismatched.is_empty() {
        r["warning"] = json!("word count differs from the caption text's words; those captions spread their words by character count instead");
        r["mismatched"] = json!(mismatched);
    }
    Ok(r)
}

/// Apply `shadow` and `wordHighlight` objects (or the flat forms the dedicated commands take) of `p`.
pub(super) fn apply_effects(cmd: &str, y: &mut CaptionStyle, p: &Value) -> Result<()> {
    let sh = p.get("shadow").filter(|v| v.is_object()).unwrap_or(p);
    let sh_on = p.get("shadow").is_some_and(Value::is_object) || cmd == "captions.setShadow";
    if sh_on {
        if let Some(b) = bool_p(sh, "enabled") {
            y.shadow.enabled = b;
        }
        if let Some(c) = sh.get("color").and_then(parse_color) {
            y.shadow.color = c;
        }
        for (key, slot, lo, hi) in [
            ("opacity", &mut y.shadow.opacity, 0.0, 1.0),
            ("offsetX", &mut y.shadow.offset_x, -200.0, 200.0),
            ("offsetY", &mut y.shadow.offset_y, -200.0, 200.0),
            ("blur", &mut y.shadow.blur, 0.0, 64.0),
        ] {
            if let Some(v) = sh.get(key) {
                *slot = finite(v).ok_or_else(|| bad(cmd, format!("shadow `{key}` must be a number")))?.clamp(lo, hi);
            }
        }
    }
    let wh = p.get("wordHighlight").filter(|v| v.is_object()).unwrap_or(p);
    if p.get("wordHighlight").is_some_and(Value::is_object) || cmd == "captions.setWordHighlight" {
        if let Some(b) = bool_p(wh, "enabled") {
            y.word_highlight.enabled = b;
        }
        if let Some(c) = wh.get("color").and_then(parse_color) {
            y.word_highlight.color = c;
        }
        if let Some(b) = bool_p(wh, "box") {
            y.word_highlight.box_enabled = b;
        }
        if let Some(c) = wh.get("boxColor").and_then(parse_color) {
            y.word_highlight.box_color = c;
        }
    }
    Ok(())
}

fn set_effects(s: &mut Session, p: &Value, cmd: &'static str) -> Result<Value> {
    let tid = track_param(s, p).ok_or_else(|| bad(cmd, "no such caption track"))?;
    let mut style = s.active_sequence().and_then(|q| q.caption_track(tid)).map(|t| t.style.clone()).ok_or(EngineError::NoSequence)?;
    apply_effects(cmd, &mut style, p)?;
    s.edit_sequence(
        if cmd == "captions.setShadow" { "Caption Shadow" } else { "Caption Word Highlight" },
        move |q, _, _| {
            if let Some(t) = q.caption_track_mut(tid) {
                t.style.shadow = style.shadow;
                t.style.word_highlight = style.word_highlight;
            }
            Ok(())
        },
    )?;
    Ok(json!({"track": tid.0}))
}

pub(super) fn commands() -> Vec<CommandSpec> {
    let spec = |id, label, params, enabled, run| CommandSpec {
        id,
        label,
        menu: &[],
        shortcut: None,
        params,
        enabled,
        run,
        journal: true,
        named: crate::commands::NamedKeys::NONE,
    };
    vec![
        spec(
            "captions.setCueStyle",
            "Caption Cue Style",
            r##"{"caption":id?,"captions":[id]?,"style":{"color":"#rrggbb[aa]"?,"backgroundColor":str?,"background":bool?,"font":str?,"fontStyle|weight":str?,"sizeScale":f32?,"anchor":"top|middle|bottom"?,"align":"left|center|right"?,"margin":0..0.45?,"replace":bool?}|null?,"speaker":str|null?,"items":[{"caption":id,"style":…?,"speaker":…?}]?}"##,
            has_captions as fn(&Session) -> std::result::Result<(), String>,
            set_cue_style as fn(&mut Session, &Value) -> Result<Value>,
        ),
        spec(
            "captions.setSpeakerColors",
            "Caption Speaker Colors",
            r##"{"track":id|"C1"?,"colors":{"Speaker":"#rrggbb"|null},"replace":bool?}"##,
            has_caption_track,
            set_speaker_colors,
        ),
        spec(
            "captions.setWordTimes",
            "Caption Word Times",
            r#"{"caption":id,"words":[{"start":ticks,"end":ticks}|{"startSeconds":f64,"endSeconds":f64}]|null,"items":[{"caption":id,"words":[…]}]?}"#,
            has_captions,
            set_word_times,
        ),
        spec(
            "captions.setShadow",
            "Caption Drop Shadow",
            r##"{"track":id|"C1"?,"enabled":bool?,"color":"#rrggbb[aa]"?,"opacity":0..1?,"offsetX":px?,"offsetY":px?,"blur":px?}"##,
            has_caption_track,
            |s, p| set_effects(s, p, "captions.setShadow"),
        ),
        spec(
            "captions.setWordHighlight",
            "Caption Word Highlight",
            r##"{"track":id|"C1"?,"enabled":bool?,"color":"#rrggbb[aa]"?,"box":bool?,"boxColor":"#rrggbb[aa]"?}"##,
            has_caption_track,
            |s, p| set_effects(s, p, "captions.setWordHighlight"),
        ),
    ]
}
