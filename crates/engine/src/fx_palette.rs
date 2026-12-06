//! Mod: Native FX Palette preferences, smart synthetic item placement, multi-effect chains,
//! aliases, favorites, recents, and atomic command dispatch (`fxPalette.*`).
//!
//! Inspired by the `FX.palette` keyboard-first workflow: effects, transitions, effect presets,
//! color grading presets, project items, smart synthetic layers, labels, chains, and actions all
//! apply in a single atomic undo step via `Session::edit_group`.

use std::collections::BTreeMap;
use std::path::Path;

use filmcraft_project::{EffectKind, ItemId, ItemKind, Label, effect_defs, find_effect};
use filmcraft_time::Tick;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commands::{CommandSpec, NamedKeys, always, bad};
use crate::{EngineError, Result, Session};

fn persist_prefs(s: &mut Session) {
    let p = s.prefs.clone();
    let _ = s.set_prefs(p);
}

const MAX_RECENTS: usize = 24;

/// A reference to any item the FX Palette can search, favorite, alias, chain, or apply.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FxItemRef {
    Effect { id: String },
    Transition { id: String },
    Preset { name: String },
    LumetriPreset { name: String },
    /// `"adjustment_layer"` | `"color_matte"` | `"text_layer"`.
    Synthetic { synthetic: String },
    /// One of the 16 `Label::ALL` preset names (e.g. `"Violet"`, `"Rose"`).
    Label { name: String },
    ProjectItem { id: u64 },
    /// Built-in action command id (e.g. `"clip.nest"`, `"mode.export"`, `"fxPalette.repeatLast"`).
    Action { command: String },
    /// User-defined multi-step macro chain id.
    Chain { id: String },
}

impl FxItemRef {
    /// Stable canonical string key used for frecency counters (`usage`).
    pub fn canonical_key(&self) -> String {
        match self {
            FxItemRef::Effect { id } => format!("effect:{id}"),
            FxItemRef::Transition { id } => format!("transition:{id}"),
            FxItemRef::Preset { name } => format!("preset:{name}"),
            FxItemRef::LumetriPreset { name } => format!("lumetri:{name}"),
            FxItemRef::Synthetic { synthetic } => format!("synthetic:{synthetic}"),
            FxItemRef::Label { name } => format!("label:{name}"),
            FxItemRef::ProjectItem { id } => format!("item:{id}"),
            FxItemRef::Action { command } => format!("action:{command}"),
            FxItemRef::Chain { id } => format!("chain:{id}"),
        }
    }

    /// Whether this item is durable enough to persist across sessions (ProjectItem ids are per-project).
    pub fn is_persistent(&self) -> bool {
        !matches!(self, FxItemRef::ProjectItem { .. })
    }
}

/// A named sequence of effects, presets, or actions applied in one atomic undo step.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FxChain {
    pub id: String,
    pub name: String,
    pub category: String,
    pub steps: Vec<FxItemRef>,
}

/// A user-defined shorthand alias (e.g. `"gl"` → `fc_glow`) resolved directly in search.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FxAlias {
    pub trigger: String,
    pub target: FxItemRef,
}

fn default_true() -> bool {
    true
}

fn default_synth_secs() -> f64 {
    5.0
}

/// Persisted user configuration for the native FX Palette (`Preferences.fx_palette`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FxPalettePrefs {
    pub favorites: Vec<FxItemRef>,
    pub recents: Vec<FxItemRef>,
    pub usage: BTreeMap<String, u32>,
    pub chains: Vec<FxChain>,
    pub aliases: Vec<FxAlias>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_applied: Option<FxItemRef>,
    #[serde(default = "default_true")]
    pub close_on_apply: bool,
    pub remember_last_query: bool,
    pub show_legacy_effects: bool,
    #[serde(default = "default_synth_secs")]
    pub synthetic_default_seconds: f64,
}

impl Default for FxPalettePrefs {
    fn default() -> Self {
        Self {
            favorites: Vec::new(),
            recents: Vec::new(),
            usage: BTreeMap::new(),
            chains: Vec::new(),
            aliases: Vec::new(),
            last_applied: None,
            close_on_apply: true,
            remember_last_query: false,
            show_legacy_effects: false,
            synthetic_default_seconds: 5.0,
        }
    }
}

impl FxPalettePrefs {
    pub fn is_favorite(&self, item: &FxItemRef) -> bool {
        self.favorites.contains(item)
    }

    pub fn toggle_favorite(&mut self, item: FxItemRef) -> bool {
        if let Some(pos) = self.favorites.iter().position(|x| x == &item) {
            self.favorites.remove(pos);
            false
        } else {
            self.favorites.push(item);
            true
        }
    }

    pub fn record_use(&mut self, item: &FxItemRef) {
        if matches!(item, FxItemRef::Action { command } if command == "fxPalette.repeatLast") {
            return;
        }
        self.last_applied = Some(item.clone());
        if !item.is_persistent() {
            return;
        }
        let key = item.canonical_key();
        let entry = self.usage.entry(key).or_insert(0);
        *entry = entry.saturating_add(1);
        self.recents.retain(|r| r != item);
        self.recents.insert(0, item.clone());
        self.recents.truncate(MAX_RECENTS);
    }

    pub fn usage_count(&self, item: &FxItemRef) -> u32 {
        self.usage.get(&item.canonical_key()).copied().unwrap_or(0)
    }

    pub fn recent_rank(&self, item: &FxItemRef) -> Option<usize> {
        self.recents.iter().position(|r| r == item)
    }
}

/// Plans smart synthetic placement (matching `FX.palette`'s `planSyntheticPlacement`):
/// spans the selected clips on the first free video track at/above the lowest selected video clip,
/// or places at the playhead for `default_seconds` when nothing is selected.
fn plan_synthetic_placement(s: &Session, default_seconds: f64) -> Result<(Tick, Tick, usize, bool)> {
    let seq = s.active_sequence().ok_or_else(|| bad("fxPalette.apply", "no active sequence"))?;
    let fps = seq.settings.frame_rate;
    let default_dur = Tick::from_seconds_f64(default_seconds.clamp(0.25, 3600.0)).max(fps.frame_duration());

    let mut min_start: Option<Tick> = None;
    let mut max_end: Option<Tick> = None;
    let mut min_video_idx: Option<usize> = None;

    for &clip_id in &s.state.selection {
        if let Some((track_id, it)) = seq.find_item(clip_id) {
            let st = it.start;
            let en = it.end();
            min_start = Some(min_start.map_or(st, |m| m.min(st)));
            max_end = Some(max_end.map_or(en, |m| m.max(en)));
            if let Some(vi) = seq.video_tracks.iter().position(|t| t.id == track_id) {
                min_video_idx = Some(min_video_idx.map_or(vi, |m| m.min(vi)));
            }
        }
    }

    let (start, end, base_track) = match (min_start, max_end) {
        (Some(st), Some(en)) if en > st => (st, en, min_video_idx.unwrap_or(0)),
        _ => {
            let ph = s.playhead();
            (ph, ph + default_dur, 0)
        }
    };

    // Find first video track >= base_track with no overlapping clip in [start, end).
    let mut chosen = None;
    for idx in base_track..seq.video_tracks.len() {
        let track = &seq.video_tracks[idx];
        let busy = track.items.iter().any(|it| it.start < end && it.end() > start);
        if !busy {
            chosen = Some(idx);
            break;
        }
    }
    match chosen {
        Some(idx) => Ok((start, end - start, idx, false)),
        None => Ok((start, end - start, seq.video_tracks.len(), true)),
    }
}

fn apply_synthetic(s: &mut Session, kind: &str) -> Result<Value> {
    let default_secs = s.prefs.fx_palette.synthetic_default_seconds;
    let (start, dur, track_idx, need_new_track) = plan_synthetic_placement(s, default_secs)?;
    let secs = dur.seconds().max(0.1);
    let label = match kind {
        "adjustment_layer" => "Add Adjustment Layer",
        "color_matte" => "Add Color Matte",
        "text_layer" => "Add Text Layer",
        other => return Err(bad("fxPalette.apply", format!("unknown synthetic item \"{other}\""))),
    };
    s.edit_group(label, |s| {
        if need_new_track {
            let _ = s.execute("sequence.addTracks", json!({"video": 1}))?;
        }
        let track_name = format!("V{}", track_idx + 1);
        match kind {
            "adjustment_layer" => {
                let created = s.execute("file.newAdjustmentLayer", json!({"seconds": secs}))?;
                let item_id = created["item"].as_u64().ok_or_else(|| bad("fxPalette.apply", "adjustment layer returned no item id"))?;
                let placed = s.execute("timeline.place", json!({"item": item_id, "track": track_name, "time": start.0, "duration": dur.0}))?;
                Ok(json!({"synthetic": kind, "item": item_id, "track": track_name, "placed": placed}))
            }
            "color_matte" => {
                let created = s.execute("file.newColorMatte", json!({"seconds": secs}))?;
                let item_id = created["item"].as_u64().ok_or_else(|| bad("fxPalette.apply", "color matte returned no item id"))?;
                let placed = s.execute("timeline.place", json!({"item": item_id, "track": track_name, "time": start.0, "duration": dur.0}))?;
                Ok(json!({"synthetic": kind, "item": item_id, "track": track_name, "placed": placed}))
            }
            "text_layer" => {
                let res = s.execute(
                    "graphics.newText",
                    json!({"text": "New Text", "newClip": true, "seconds": secs, "track": track_idx, "time": start.0}),
                )?;
                Ok(json!({"synthetic": kind, "track": track_name, "result": res}))
            }
            _ => Err(bad("fxPalette.apply", format!("unknown synthetic item \"{kind}\""))),
        }
    })
}

fn apply_single(s: &mut Session, item: &FxItemRef, clips: Option<&[u64]>, depth: usize) -> Result<Value> {
    if depth > 8 {
        return Err(bad("fxPalette.apply", "chain nesting limit exceeded"));
    }
    match item {
        FxItemRef::Effect { id } | FxItemRef::Transition { id } => {
            let mut params = json!({"effect": id});
            if let Some(c) = clips {
                params["clips"] = json!(c);
            }
            s.execute("effects.apply", params)
        }
        FxItemRef::Preset { name } => {
            let mut params = json!({"name": name});
            if let Some(c) = clips {
                params["clips"] = json!(c);
            }
            s.execute("presets.apply", params)
        }
        FxItemRef::LumetriPreset { name } => {
            let mut params = json!({"name": name});
            if let Some(c) = clips {
                params["clips"] = json!(c);
            }
            s.execute("lumetri.applyPreset", params)
        }
        FxItemRef::Synthetic { synthetic } => apply_synthetic(s, synthetic),
        FxItemRef::Label { name } => {
            let mut params = json!({"label": name});
            if let Some(c) = clips {
                params["clips"] = json!(c);
            }
            s.execute("edit.label", params)
        }
        FxItemRef::ProjectItem { id } => {
            let pi = s.project.item(ItemId(*id)).ok_or_else(|| bad("fxPalette.apply", format!("project item {id} not found")))?;
            match &pi.kind {
                ItemKind::Sequence(_) => s.execute("sequence.open", json!({"item": id})),
                _ => s.execute("timeline.place", json!({"item": id})),
            }
        }
        FxItemRef::Action { command } => {
            if command == "fxPalette.repeatLast" {
                let last = s.prefs.fx_palette.last_applied.clone().ok_or_else(|| bad("fxPalette.repeatLast", "no previous FX Palette action"))?;
                return apply_single(s, &last, clips, depth + 1);
            }
            s.execute(command, json!({}))
        }
        FxItemRef::Chain { id } => {
            let chain = s
                .prefs
                .fx_palette
                .chains
                .iter()
                .find(|c| c.id == *id)
                .cloned()
                .ok_or_else(|| bad("fxPalette.apply", format!("chain \"{id}\" not found")))?;
            if chain.steps.is_empty() {
                return Err(bad("fxPalette.apply", format!("chain \"{}\" has no steps", chain.name)));
            }
            let group_label = format!("Apply {}", chain.name);
            s.edit_group(&group_label, |s| {
                let mut results = Vec::with_capacity(chain.steps.len());
                for step in &chain.steps {
                    results.push(apply_single(s, step, clips, depth + 1)?);
                }
                Ok(json!({"chain": chain.id, "applied": results.len(), "results": results}))
            })
        }
    }
}

fn cmd_apply(s: &mut Session, p: &Value) -> Result<Value> {
    let clips: Option<Vec<u64>> = match p.get("clips") {
        None | Some(Value::Null) => None,
        Some(v) => Some(serde_json::from_value(v.clone()).map_err(|_| bad("fxPalette.apply", "`clips` must be an array of clip ids"))?),
    };
    if let Some(items_val) = p.get("items") {
        let items: Vec<FxItemRef> = serde_json::from_value(items_val.clone()).map_err(|e| bad("fxPalette.apply", format!("invalid `items`: {e}")))?;
        if items.is_empty() {
            return Err(bad("fxPalette.apply", "`items` must not be empty"));
        }
        let res = s.edit_group("Apply FX Chain", |s| {
            let mut results = Vec::with_capacity(items.len());
            for it in &items {
                results.push(apply_single(s, it, clips.as_deref(), 0)?);
            }
            Ok(json!({"applied": results.len(), "results": results}))
        })?;
        for it in &items {
            s.prefs.fx_palette.record_use(it);
        }
        persist_prefs(s);
        return Ok(res);
    }
    let item_val = p.get("item").ok_or_else(|| bad("fxPalette.apply", "need `item` or `items`"))?;
    let item: FxItemRef = serde_json::from_value(item_val.clone()).map_err(|e| bad("fxPalette.apply", format!("invalid `item`: {e}")))?;
    let res = apply_single(s, &item, clips.as_deref(), 0)?;
    s.prefs.fx_palette.record_use(&item);
    persist_prefs(s);
    Ok(res)
}

fn cmd_repeat_last(s: &mut Session, p: &Value) -> Result<Value> {
    let last = s.prefs.fx_palette.last_applied.clone().ok_or_else(|| bad("fxPalette.repeatLast", "no previous FX Palette action to repeat"))?;
    let mut forward = p.clone();
    if let Some(obj) = forward.as_object_mut() {
        obj.insert("item".into(), serde_json::to_value(&last).unwrap_or(Value::Null));
    } else {
        forward = json!({"item": last});
    }
    cmd_apply(s, &forward)
}

fn cmd_toggle_favorite(s: &mut Session, p: &Value) -> Result<Value> {
    let item_val = p.get("item").ok_or_else(|| bad("fxPalette.toggleFavorite", "need `item`"))?;
    let item: FxItemRef = serde_json::from_value(item_val.clone()).map_err(|e| bad("fxPalette.toggleFavorite", format!("invalid `item`: {e}")))?;
    let fav = s.prefs.fx_palette.toggle_favorite(item);
    persist_prefs(s);
    Ok(json!({"favorite": fav, "count": s.prefs.fx_palette.favorites.len()}))
}

fn cmd_save_chain(s: &mut Session, p: &Value) -> Result<Value> {
    let mut chain: FxChain = serde_json::from_value(p.clone()).map_err(|e| bad("fxPalette.saveChain", format!("invalid chain: {e}")))?;
    chain.name = chain.name.trim().to_string();
    if chain.name.is_empty() {
        return Err(bad("fxPalette.saveChain", "chain `name` must not be empty"));
    }
    if chain.steps.is_empty() {
        return Err(bad("fxPalette.saveChain", "chain `steps` must not be empty"));
    }
    if chain.id.trim().is_empty() {
        let slug: String = chain.name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let mut candidate = slug.trim_matches('-').to_string();
        if candidate.is_empty() {
            candidate = "chain".into();
        }
        let base = candidate.clone();
        let mut n = 2usize;
        while s.prefs.fx_palette.chains.iter().any(|c| c.id == candidate) {
            candidate = format!("{base}-{n}");
            n += 1;
        }
        chain.id = candidate;
    }
    if let Some(existing) = s.prefs.fx_palette.chains.iter_mut().find(|c| c.id == chain.id) {
        *existing = chain.clone();
    } else {
        s.prefs.fx_palette.chains.push(chain.clone());
    }
    persist_prefs(s);
    Ok(json!({"chain": chain}))
}

fn cmd_delete_chain(s: &mut Session, p: &Value) -> Result<Value> {
    let id = p.get("id").and_then(Value::as_str).ok_or_else(|| bad("fxPalette.deleteChain", "need `id`"))?;
    let before = s.prefs.fx_palette.chains.len();
    s.prefs.fx_palette.chains.retain(|c| c.id != id);
    let removed = s.prefs.fx_palette.chains.len() != before;
    if removed {
        s.prefs.fx_palette.favorites.retain(|f| !matches!(f, FxItemRef::Chain { id: cid } if cid == id));
        s.prefs.fx_palette.recents.retain(|r| !matches!(r, FxItemRef::Chain { id: cid } if cid == id));
        persist_prefs(s);
    }
    Ok(json!({"removed": removed}))
}

fn cmd_set_alias(s: &mut Session, p: &Value) -> Result<Value> {
    let trigger = p.get("trigger").and_then(Value::as_str).map(str::trim).unwrap_or("").to_lowercase();
    if trigger.is_empty() {
        return Err(bad("fxPalette.setAlias", "need non-empty `trigger`"));
    }
    let target_val = p.get("target").ok_or_else(|| bad("fxPalette.setAlias", "need `target`"))?;
    let target: FxItemRef = serde_json::from_value(target_val.clone()).map_err(|e| bad("fxPalette.setAlias", format!("invalid `target`: {e}")))?;
    if let Some(existing) = s.prefs.fx_palette.aliases.iter_mut().find(|a| a.trigger.eq_ignore_ascii_case(&trigger)) {
        existing.trigger = trigger.clone();
        existing.target = target;
    } else {
        s.prefs.fx_palette.aliases.push(FxAlias { trigger: trigger.clone(), target });
    }
    persist_prefs(s);
    Ok(json!({"trigger": trigger, "count": s.prefs.fx_palette.aliases.len()}))
}

fn cmd_delete_alias(s: &mut Session, p: &Value) -> Result<Value> {
    let trigger = p.get("trigger").and_then(Value::as_str).map(str::trim).unwrap_or("");
    let before = s.prefs.fx_palette.aliases.len();
    s.prefs.fx_palette.aliases.retain(|a| !a.trigger.eq_ignore_ascii_case(trigger));
    let removed = s.prefs.fx_palette.aliases.len() != before;
    if removed {
        persist_prefs(s);
    }
    Ok(json!({"removed": removed}))
}

/// Resolves a human effect/transition/label/preset name (such as from an external FX.palette
/// `settings.json`) to a native `FxItemRef`.
fn resolve_external_name(s: &Session, raw: &str) -> Option<FxItemRef> {
    let name = raw.trim();
    if name.is_empty() {
        return None;
    }
    if let Some(def) = find_effect(name).or_else(|| effect_defs().iter().find(|d| d.name.eq_ignore_ascii_case(name))) {
        return Some(match def.kind {
            EffectKind::Video | EffectKind::Audio => FxItemRef::Effect { id: def.id.to_string() },
            EffectKind::VideoTransition | EffectKind::AudioTransition => FxItemRef::Transition { id: def.id.to_string() },
        });
    }
    if s.presets.find(name).is_some() {
        return Some(FxItemRef::Preset { name: name.to_string() });
    }
    if filmcraft_render::lumetri_presets::find(name).is_some() {
        return Some(FxItemRef::LumetriPreset { name: name.to_string() });
    }
    if let Some(l) = Label::ALL.iter().find(|l| l.name().eq_ignore_ascii_case(name)) {
        return Some(FxItemRef::Label { name: l.name().to_string() });
    }
    match name.to_ascii_lowercase().as_str() {
        "adjustment layer" | "camada de ajuste" => Some(FxItemRef::Synthetic { synthetic: "adjustment_layer".into() }),
        "color matte" | "fosco de cores" => Some(FxItemRef::Synthetic { synthetic: "color_matte".into() }),
        "text" | "text layer" => Some(FxItemRef::Synthetic { synthetic: "text_layer".into() }),
        _ => None,
    }
}

/// Read-only import of favorites & aliases from an existing external `FX.palette` `settings.json`.
fn cmd_import_external(s: &mut Session, p: &Value) -> Result<Value> {
    let explicit = p.get("path").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    let candidate = explicit.or_else(default_external_settings_path);
    let Some(path) = candidate else {
        return Err(EngineError::Other("no FX.palette settings.json found; pass a path explicitly".into()));
    };
    let raw = std::fs::read_to_string(&path).map_err(|e| EngineError::Other(format!("{}: {e}", path.display())))?;
    let val: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|e| EngineError::Other(format!("invalid JSON: {e}")))?;

    let mut favs_added = 0usize;
    let mut aliases_added = 0usize;

    // Favorites can be an array of strings or objects with `name` / `matchName`.
    for key in ["favorites", "favoriteItems", "pinnedEffects"] {
        if let Some(arr) = val.get(key).and_then(Value::as_array) {
            for entry in arr {
                let name = entry.as_str().or_else(|| entry.get("name").and_then(Value::as_str)).or_else(|| entry.get("matchName").and_then(Value::as_str));
                if let Some(name) = name
                    && let Some(item) = resolve_external_name(s, name)
                    && !s.prefs.fx_palette.favorites.contains(&item)
                {
                    s.prefs.fx_palette.favorites.push(item);
                    favs_added += 1;
                }
            }
        }
    }

    // Aliases can be an object (`{"trigger": "Target Name"}`) or array (`[{"alias": ..., "target": ...}]`).
    if let Some(map) = val.get("aliases").and_then(Value::as_object) {
        for (trigger, target_v) in map {
            let trig = trigger.trim().to_lowercase();
            let target_name = target_v.as_str().or_else(|| target_v.get("name").and_then(Value::as_str));
            if !trig.is_empty()
                && let Some(tn) = target_name
                && let Some(item) = resolve_external_name(s, tn)
                && !s.prefs.fx_palette.aliases.iter().any(|a| a.trigger.eq_ignore_ascii_case(&trig))
            {
                s.prefs.fx_palette.aliases.push(FxAlias { trigger: trig, target: item });
                aliases_added += 1;
            }
        }
    } else if let Some(arr) = val.get("aliases").and_then(Value::as_array) {
        for entry in arr {
            let trig = entry
                .get("trigger")
                .or_else(|| entry.get("alias"))
                .or_else(|| entry.get("key"))
                .and_then(Value::as_str)
                .map(|v| v.trim().to_lowercase())
                .unwrap_or_default();
            let tn = entry.get("target").or_else(|| entry.get("name")).and_then(Value::as_str);
            if !trig.is_empty()
                && let Some(tn) = tn
                && let Some(item) = resolve_external_name(s, tn)
                && !s.prefs.fx_palette.aliases.iter().any(|a| a.trigger.eq_ignore_ascii_case(&trig))
            {
                s.prefs.fx_palette.aliases.push(FxAlias { trigger: trig, target: item });
                aliases_added += 1;
            }
        }
    }

    if favs_added > 0 || aliases_added > 0 {
        persist_prefs(s);
    }
    Ok(json!({
        "path": path.to_string_lossy(),
        "favoritesImported": favs_added,
        "aliasesImported": aliases_added,
    }))
}

fn default_external_settings_path() -> Option<std::path::PathBuf> {
    let candidates = [
        std::env::var_os("LOCALAPPDATA").map(|d| Path::new(&d).join("FxPalette").join("settings.json")),
        std::env::var_os("APPDATA").map(|d| Path::new(&d).join("FxPalette").join("settings.json")),
        std::env::var_os("APPDATA").map(|d| Path::new(&d).join("Adobe").join("CEP").join("extensions").join("com.akaydevelops.fxpalette").join("settings.json")),
    ];
    candidates.into_iter().flatten().find(|p| p.is_file())
}

pub fn commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "fxPalette.apply",
            label: "FX Palette Apply",
            menu: &[],
            shortcut: None,
            params: r#"{"item":FxItemRef?,"items":[FxItemRef]?,"clips":[clipId]?}"#,
            enabled: always,
            run: cmd_apply,
            journal: true,
            named: NamedKeys::NONE,
        },
        CommandSpec {
            id: "fxPalette.repeatLast",
            label: "Repeat Last FX Palette Action",
            menu: &[],
            shortcut: None,
            params: r#"{"clips":[clipId]?}"#,
            enabled: |s| s.prefs.fx_palette.last_applied.is_some().then_some(()).ok_or_else(|| "no previous FX Palette action".into()),
            run: cmd_repeat_last,
            journal: true,
            named: NamedKeys::NONE,
        },
        CommandSpec {
            id: "fxPalette.toggleFavorite",
            label: "Toggle FX Palette Favorite",
            menu: &[],
            shortcut: None,
            params: r#"{"item":FxItemRef}"#,
            enabled: always,
            run: cmd_toggle_favorite,
            journal: false,
            named: NamedKeys::NONE,
        },
        CommandSpec {
            id: "fxPalette.saveChain",
            label: "Save FX Palette Chain",
            menu: &[],
            shortcut: None,
            params: r#"{"id":str?,"name":str,"category":str?,"steps":[FxItemRef]}"#,
            enabled: always,
            run: cmd_save_chain,
            journal: false,
            named: NamedKeys::NONE,
        },
        CommandSpec {
            id: "fxPalette.deleteChain",
            label: "Delete FX Palette Chain",
            menu: &[],
            shortcut: None,
            params: r#"{"id":str}"#,
            enabled: always,
            run: cmd_delete_chain,
            journal: false,
            named: NamedKeys::NONE,
        },
        CommandSpec {
            id: "fxPalette.setAlias",
            label: "Set FX Palette Alias",
            menu: &[],
            shortcut: None,
            params: r#"{"trigger":str,"target":FxItemRef}"#,
            enabled: always,
            run: cmd_set_alias,
            journal: false,
            named: NamedKeys::NONE,
        },
        CommandSpec {
            id: "fxPalette.deleteAlias",
            label: "Delete FX Palette Alias",
            menu: &[],
            shortcut: None,
            params: r#"{"trigger":str}"#,
            enabled: always,
            run: cmd_delete_alias,
            journal: false,
            named: NamedKeys::NONE,
        },
        CommandSpec {
            id: "fxPalette.importExternal",
            label: "Import FX.palette Settings",
            menu: &[],
            shortcut: None,
            params: r#"{"path":str?}"#,
            enabled: always,
            run: cmd_import_external,
            journal: false,
            named: NamedKeys::NONE,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_applies_multiple_effects_in_one_undo_step() {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let seq = s.active_sequence().unwrap();
        let clip = seq.video_tracks[0].items[0].id;
        s.state.selection = vec![clip];
        let before_undo = s.history.undo.len();
        let before_fx = s.active_sequence().unwrap().find_item(clip).unwrap().1.effects.len();

        s.execute(
            "fxPalette.saveChain",
            json!({
                "name": "Anime Pop",
                "category": "Look",
                "steps": [
                    {"kind": "effect", "id": "gaussian_blur"},
                    {"kind": "effect", "id": "fc_glow"}
                ]
            }),
        )
        .unwrap();
        let chain_id = s.prefs.fx_palette.chains[0].id.clone();

        s.execute("fxPalette.apply", json!({"item": {"kind": "chain", "id": chain_id}})).unwrap();
        assert_eq!(s.history.undo.len(), before_undo + 1, "chain must be strictly 1 undo step");
        let after_fx = s.active_sequence().unwrap().find_item(clip).unwrap().1.effects.len();
        assert_eq!(after_fx, before_fx + 2);

        s.execute("edit.undo", json!({})).unwrap();
        let undone_fx = s.active_sequence().unwrap().find_item(clip).unwrap().1.effects.len();
        assert_eq!(undone_fx, before_fx);
    }

    #[test]
    fn smart_synthetic_places_adjustment_layer_above_selected_clip_in_one_undo_step() {
        let mut s = Session::default();
        s.execute("file.openDemoProject", json!({})).unwrap();
        let seq = s.active_sequence().unwrap();
        let clip = seq.video_tracks[0].items[0].id;
        let expected_start = seq.video_tracks[0].items[0].start;
        let expected_dur = seq.video_tracks[0].items[0].duration;
        s.state.selection = vec![clip];
        let before_undo = s.history.undo.len();

        let res = s.execute("fxPalette.apply", json!({"item": {"kind": "synthetic", "synthetic": "adjustment_layer"}})).unwrap();
        assert_eq!(s.history.undo.len(), before_undo + 1);
        let track_name = res["track"].as_str().unwrap();
        assert_ne!(track_name, "V1", "should place above busy V1 clip");
        let seq = s.active_sequence().unwrap();
        let t_idx: usize = track_name.trim_start_matches('V').parse::<usize>().unwrap() - 1;
        let placed = seq.video_tracks[t_idx].items.iter().find(|it| it.start == expected_start).unwrap();
        assert_eq!(placed.duration, expected_dur);

        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(s.history.undo.len(), before_undo);
    }

    #[test]
    fn prefs_round_trip_preserves_defaults_when_missing() {
        let parsed: crate::autosave::Preferences = serde_json::from_str("{}").unwrap();
        assert!(parsed.fx_palette.close_on_apply);
        assert_eq!(parsed.fx_palette.synthetic_default_seconds, 5.0);
        assert!(parsed.fx_palette.favorites.is_empty());
    }
}
