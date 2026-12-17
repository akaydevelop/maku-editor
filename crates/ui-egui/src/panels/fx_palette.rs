//! Mod: Native FX Palette floating popup (`Ctrl+Space`), inspired by the `FX.palette`
//! keyboard-first workflow.
//!
//! Unifies Video/Audio Effects, Transitions, Effect Presets (`.prfpset` + user), Color Grading
//! Presets, Project Items, Synthetic Layers (Adjustment Layer / Color Matte / Text with smart
//! track placement), Labels (16 color swatches), Multi-Effect Chains, Aliases, Favorites, and
//! Repeat Last Action inside one instant fuzzy-search popup.
//!
//! Automation ids: `fxPalette.modal`, `fxPalette.search`, `fxPalette.tab.<id>`,
//! `fxPalette.item.<idx>`, `fxPalette.star.<idx>`, `fxPalette.newChain`, `fxPalette.settings`.

use egui::{Align2, Color32, Key, Modifiers, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};
use filmcraft_engine::fx_palette::{FxChain, FxItemRef};
use filmcraft_project::{EffectKind, ItemKind, Label, effect_defs, find_effect, search_aliases};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::dock::PanelKind;
use crate::icons::{self, Icon};
use crate::theme::Tokens;

// Category accent colors (All uses Maku's #EC7F94 brand pink).
const COL_ALL: Color32 = Color32::from_rgb(0xEC, 0x7F, 0x94);
const COL_VIDEO: Color32 = Color32::from_rgb(0x58, 0xE0, 0xB5);
const COL_AUDIO: Color32 = Color32::from_rgb(0xFF, 0xBC, 0x70);
const COL_TRANSITION: Color32 = Color32::from_rgb(0xFF, 0x88, 0xB0);
const COL_PRESET: Color32 = Color32::from_rgb(0xC7, 0xA0, 0xFF);
const COL_PROJECT: Color32 = Color32::from_rgb(0x73, 0xBC, 0xFF);
const COL_FAVORITE: Color32 = Color32::from_rgb(0xF4, 0xD2, 0x6A);
const COL_LABEL: Color32 = Color32::from_rgb(0xE5, 0xA1, 0xED);
const COL_CHAIN: Color32 = Color32::from_rgb(0x73, 0xDC, 0xEC);
const COL_ASSET: Color32 = Color32::from_rgb(0xA8, 0xE0, 0x6C);

fn lighten(c: Color32, t: f32) -> Color32 {
    let blend = |ch: u8| -> u8 { (ch as f32 + (255.0 - ch as f32) * t).clamp(0.0, 255.0).round() as u8 };
    Color32::from_rgba_unmultiplied(blend(c.r()), blend(c.g()), blend(c.b()), c.a())
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).clamp(0.0, 255.0).round() as u8 };
    Color32::from_rgba_unmultiplied(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()), f(a.a(), b.a()))
}

/// Draw a crisp filled 5-point star centered at `center` (triangulated from center so it renders
/// cleanly without convex-hull artifacts).
fn paint_filled_star(painter: &egui::Painter, center: egui::Pos2, outer_r: f32, color: Color32) {
    let inner_r = outer_r * 0.43;
    let pts: Vec<egui::Pos2> = (0..10)
        .map(|i| {
            let angle = (-90.0 + i as f32 * 36.0).to_radians();
            let r = if i % 2 == 0 { outer_r } else { inner_r };
            pos2(center.x + r * angle.cos(), center.y + r * angle.sin())
        })
        .collect();
    for i in 0..10 {
        let a = pts[i];
        let b = pts[(i + 1) % 10];
        painter.add(egui::Shape::convex_polygon(vec![center, a, b], color, Stroke::NONE));
    }
}

/// Draw a compact filled lightning bolt inside `rect` for the GPU-accelerated badge.
fn paint_filled_bolt(painter: &egui::Painter, rect: Rect, color: Color32) {
    let p = |nx: f32, ny: f32| pos2(rect.left() + rect.width() * nx, rect.top() + rect.height() * ny);
    painter.add(egui::Shape::convex_polygon(vec![p(0.60, 0.0), p(0.08, 0.56), p(0.50, 0.56)], color, Stroke::NONE));
    painter.add(egui::Shape::convex_polygon(vec![p(0.40, 1.0), p(0.92, 0.44), p(0.50, 0.44)], color, Stroke::NONE));
}

const SEARCH_ID_SALT: &str = "fx-palette-search";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FxPaletteTab {
    #[default]
    All,
    Favorites,
    Video,
    Audio,
    Transitions,
    Presets,
    /// Layers the palette creates (Adjustment Layer, Color Matte, Text Layer).
    Assets,
    Project,
    Labels,
    Chains,
}

impl FxPaletteTab {
    const ALL: [FxPaletteTab; 10] = [
        FxPaletteTab::All,
        FxPaletteTab::Favorites,
        FxPaletteTab::Video,
        FxPaletteTab::Audio,
        FxPaletteTab::Transitions,
        FxPaletteTab::Presets,
        FxPaletteTab::Assets,
        FxPaletteTab::Project,
        FxPaletteTab::Labels,
        FxPaletteTab::Chains,
    ];

    fn id(self) -> &'static str {
        match self {
            FxPaletteTab::All => "all",
            FxPaletteTab::Favorites => "favorites",
            FxPaletteTab::Video => "video",
            FxPaletteTab::Audio => "audio",
            FxPaletteTab::Transitions => "transitions",
            FxPaletteTab::Presets => "presets",
            FxPaletteTab::Assets => "assets",
            FxPaletteTab::Project => "project",
            FxPaletteTab::Labels => "labels",
            FxPaletteTab::Chains => "chains",
        }
    }

    fn label(self) -> &'static str {
        match self {
            FxPaletteTab::All => tl!("All"),
            FxPaletteTab::Favorites => tl!("Favorites"),
            FxPaletteTab::Video => tl!("Video"),
            FxPaletteTab::Audio => tl!("Audio"),
            FxPaletteTab::Transitions => tl!("Transitions"),
            FxPaletteTab::Presets => tl!("Presets"),
            FxPaletteTab::Assets => tl!("Assets"),
            FxPaletteTab::Project => tl!("Project"),
            FxPaletteTab::Labels => tl!("Labels"),
            FxPaletteTab::Chains => tl!("Chains"),
        }
    }

    fn color(self) -> Color32 {
        match self {
            FxPaletteTab::All => COL_ALL,
            FxPaletteTab::Favorites => COL_FAVORITE,
            FxPaletteTab::Video => COL_VIDEO,
            FxPaletteTab::Audio => COL_AUDIO,
            FxPaletteTab::Transitions => COL_TRANSITION,
            FxPaletteTab::Presets => COL_PRESET,
            FxPaletteTab::Assets => COL_ASSET,
            FxPaletteTab::Project => COL_PROJECT,
            FxPaletteTab::Labels => COL_LABEL,
            FxPaletteTab::Chains => COL_CHAIN,
        }
    }

    fn step(self, delta: isize) -> Self {
        let idx = Self::ALL.iter().position(|t| *t == self).unwrap_or(0) as isize;
        let len = Self::ALL.len() as isize;
        let next = (idx + delta).rem_euclid(len) as usize;
        Self::ALL.get(next).copied().unwrap_or(FxPaletteTab::All)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ChainDraft {
    pub name: String,
    pub category: String,
    pub steps: Vec<FxItemRef>,
    pub step_filter: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AliasDraft {
    pub trigger: String,
    pub target: FxItemRef,
    pub target_name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FxPaletteState {
    pub query: String,
    pub tab: FxPaletteTab,
    pub selected: usize,
    pub prev_focus: PanelKind,
    #[serde(skip)]
    pub just_opened: bool,
    #[serde(skip)]
    pub scroll_to_selected: bool,
    #[serde(skip)]
    pub opened_at: f64,
    #[serde(skip)]
    pub chain_draft: Option<ChainDraft>,
    #[serde(skip)]
    pub alias_draft: Option<AliasDraft>,
}

impl Default for FxPaletteState {
    fn default() -> Self {
        Self {
            query: String::new(),
            tab: FxPaletteTab::All,
            selected: 0,
            prev_focus: PanelKind::Timeline,
            just_opened: false,
            scroll_to_selected: false,
            opened_at: 0.0,
            chain_draft: None,
            alias_draft: None,
        }
    }
}

/// Open or toggle the native FX Palette popup, preserving the previously focused panel.
pub fn toggle(app: &mut FilmcraftApp, ctx: &egui::Context) {
    if app.ui.fx_palette.is_some() {
        close(app, ctx);
        return;
    }
    let last_query = if app.session.prefs.fx_palette.remember_last_query {
        ctx.data(|d| d.get_temp::<String>(egui::Id::unique("fx-palette-last-query"))).unwrap_or_default()
    } else {
        String::new()
    };
    app.ui.fx_palette = Some(FxPaletteState {
        query: last_query,
        tab: FxPaletteTab::All,
        selected: 0,
        prev_focus: app.ui.focused,
        just_opened: true,
        scroll_to_selected: true,
        opened_at: ctx.input(|i| i.time),
        chain_draft: None,
        alias_draft: None,
    });
    ctx.request_repaint();
}

/// Close the popup, surrender `TextEdit` focus, and return focus cleanly to the previous panel.
pub fn close(app: &mut FilmcraftApp, ctx: &egui::Context) {
    if let Some(st) = app.ui.fx_palette.take() {
        if app.session.prefs.fx_palette.remember_last_query {
            ctx.data_mut(|d| d.insert_temp(egui::Id::unique("fx-palette-last-query"), st.query));
        }
        app.ui.focused = st.prev_focus;
    }
    ctx.memory_mut(|m| m.surrender_focus(egui::Id::unique(SEARCH_ID_SALT)));
    ctx.request_repaint();
}

#[derive(Clone)]
struct Entry {
    item: FxItemRef,
    name: String,
    canonical: String,
    subtitle: String,
    badge: &'static str,
    tab: FxPaletteTab,
    color: Color32,
    swatch: Option<Color32>,
    icon: Icon,
    accelerated: bool,
    search_extra: String,
    score: i32,
}

#[derive(Clone, Copy)]
struct SelectionContext {
    video_clips: usize,
    audio_clips: usize,
    edit_points: usize,
    has_sequence: bool,
}

impl SelectionContext {
    fn from_app(app: &FilmcraftApp) -> Self {
        let Some(seq) = app.session.active_sequence() else {
            return Self { video_clips: 0, audio_clips: 0, edit_points: 0, has_sequence: false };
        };
        let mut video_clips = 0usize;
        let mut audio_clips = 0usize;
        for &cid in &app.session.state.selection {
            if let Some((tid, _)) = seq.find_item(cid) {
                if seq.video_tracks.iter().any(|t| t.id == tid) {
                    video_clips += 1;
                } else {
                    audio_clips += 1;
                }
            }
        }
        Self { video_clips, audio_clips, edit_points: app.session.state.edit_points.len(), has_sequence: true }
    }

    fn pill_label(self) -> String {
        if !self.has_sequence {
            return tl!("No active sequence").to_string();
        }
        if self.edit_points > 0 {
            return tlf!("{n} edit point(s)", n = self.edit_points);
        }
        match (self.video_clips, self.audio_clips) {
            (0, 0) => tl!("No clips selected").to_string(),
            (v, 0) => tlf!("{n} Video clip(s)", n = v),
            (0, a) => tlf!("{n} Audio clip(s)", n = a),
            (v, a) => tlf!("{v}V + {a}A clips", v = v, a = a),
        }
    }
}

/// Strip diacritics & lowercase ASCII/common Latin accents for fast accent-insensitive search.
fn fold_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        for lc in ch.to_lowercase() {
            let mapped = match lc {
                'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => 'a',
                'é' | 'è' | 'ê' | 'ë' => 'e',
                'í' | 'ì' | 'î' | 'ï' => 'i',
                'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
                'ú' | 'ù' | 'û' | 'ü' => 'u',
                'ç' => 'c',
                'ñ' => 'n',
                other => other,
            };
            out.push(mapped);
        }
    }
    out
}

/// Parse legacy slash filter prefixes (`/v`, `/a`, `/t`, `/p`, `/i`, `/l`, `/c`, `/f`).
fn parse_slash_filter(raw: &str) -> (Option<FxPaletteTab>, &str) {
    let trimmed = raw.trim_start();
    if !trimmed.starts_with('/') {
        return (None, trimmed);
    }
    let (prefix, rest) = match trimmed.find(char::is_whitespace) {
        Some(idx) => (&trimmed[..idx], trimmed[idx..].trim_start()),
        None => (trimmed, ""),
    };
    let tab = match prefix.to_ascii_lowercase().as_str() {
        "/v" | "/video" => Some(FxPaletteTab::Video),
        "/a" | "/audio" => Some(FxPaletteTab::Audio),
        "/t" | "/tr" | "/trans" | "/transitions" => Some(FxPaletteTab::Transitions),
        "/p" | "/preset" | "/presets" => Some(FxPaletteTab::Presets),
        "/r" | "/asset" | "/assets" => Some(FxPaletteTab::Assets),
        "/i" | "/proj" | "/project" | "/item" => Some(FxPaletteTab::Project),
        "/l" | "/label" | "/labels" => Some(FxPaletteTab::Labels),
        "/c" | "/chain" | "/chains" | "/alias" => Some(FxPaletteTab::Chains),
        "/f" | "/fav" | "/favorites" => Some(FxPaletteTab::Favorites),
        _ => None,
    };
    match tab {
        Some(t) => (Some(t), rest),
        None => (None, trimmed),
    }
}

/// Replace glyphs missing from egui's bundled font (e.g., `▸` in `.prfpset` folder chains) so no
/// tofu boxes appear in FX Palette rows.
fn sanitize_display(s: &str) -> String {
    s.replace(['▸', '‣', '▶'], ">")
}

/// Fuzzy + acronym + substring scorer (returns `None` when no match).
/// `canonical` holds alternative full names (e.g. English name when UI is localized to PT-BR/ES)
/// separated by `|`, scored at the same exact/prefix tier as `name`.
fn match_score(name: &str, canonical: &str, extra: &str, query: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let nf = fold_text(name);
    let qf = fold_text(query);
    let score_primary = |cand: &str| -> Option<i32> {
        if cand.is_empty() {
            return None;
        }
        if cand == qf {
            return Some(500);
        }
        if cand.starts_with(&qf) {
            return Some(410 - (cand.len() as i32).min(80));
        }
        let initials: String = cand.split(|c: char| !c.is_alphanumeric()).filter_map(|w| w.chars().next()).collect();
        if !initials.is_empty() && initials.starts_with(&qf) {
            return Some(340 - (initials.len() as i32).min(40));
        }
        if cand.contains(&qf) {
            let pos = cand.find(&qf).unwrap_or(0) as i32;
            return Some(290 - pos.min(60));
        }
        None
    };

    let mut best = score_primary(&nf);
    for alt in canonical.split('|') {
        let af = fold_text(alt.trim());
        if let Some(s) = score_primary(&af) {
            best = Some(best.map_or(s, |b| b.max(s)));
        }
    }
    if let Some(s) = best {
        return Some(s);
    }

    // Multi-word token match across name + canonical + extra (aliases, category, id).
    let combined = format!("{nf} {} {}", fold_text(canonical), fold_text(extra));
    let tokens: Vec<&str> = qf.split_whitespace().collect();
    if tokens.len() > 1 && tokens.iter().all(|tok| combined.contains(tok)) {
        return Some(240);
    }
    if (!extra.is_empty() || !canonical.is_empty()) && combined.contains(&qf) {
        return Some(210);
    }
    // Ordered subsequence match on name (typo-tolerant / fast initials).
    let mut q_chars = qf.chars().peekable();
    let mut prev_matched = false;
    let mut streak = 0i32;
    let mut bonus = 0i32;
    let mut prev_sep = true;
    for ch in nf.chars() {
        if q_chars.peek() == Some(&ch) {
            q_chars.next();
            if prev_matched {
                streak += 1;
                bonus += streak * 6;
            } else {
                streak = 1;
            }
            if prev_sep {
                bonus += 14;
            }
            prev_matched = true;
        } else {
            prev_matched = false;
            streak = 0;
        }
        prev_sep = !ch.is_alphanumeric();
    }
    if q_chars.peek().is_none() {
        return Some(120 + bonus.min(90) - (nf.len() as i32).min(60));
    }
    None
}

fn item_display_name(item: &FxItemRef) -> String {
    match item {
        FxItemRef::Effect { id } | FxItemRef::Transition { id } => find_effect(id).map(|d| crate::i18n::t(d.name).to_string()).unwrap_or_else(|| id.clone()),
        FxItemRef::Preset { name } | FxItemRef::LumetriPreset { name } => name.clone(),
        FxItemRef::Synthetic { synthetic } => match synthetic.as_str() {
            "adjustment_layer" => tl!("Adjustment Layer").to_string(),
            "color_matte" => tl!("Color Matte").to_string(),
            "text_layer" => tl!("Text Layer").to_string(),
            other => other.to_string(),
        },
        FxItemRef::Label { name } => crate::i18n::t(name).to_string(),
        FxItemRef::ProjectItem { id } => format!("Item #{id}"),
        FxItemRef::Action { command } => match command.as_str() {
            "clip.nest" => tl!("Nest Selected Clips").to_string(),
            "mode.export" => tl!("Export Media").to_string(),
            "fxPalette.repeatLast" => tl!("Repeat Last Action").to_string(),
            other => other.to_string(),
        },
        FxItemRef::Chain { id } => id.clone(),
    }
}

// Mod: split out of `build_catalog` to keep its cognitive complexity within the clippy limit
fn push_effect_entries(entries: &mut Vec<Entry>, query: &str, show_legacy: bool) {
    // 5. Video FX, Audio FX, Transitions
    for d in effect_defs() {
        if d.intrinsic || filmcraft_project::graphic::is_layer_id(d.id) {
            continue;
        }
        let is_legacy = d.category.iter().any(|c| c.eq_ignore_ascii_case("Obsolete") || c.eq_ignore_ascii_case("Legacy"));
        if is_legacy && !show_legacy && query.is_empty() {
            continue;
        }
        let (tab, color, badge, icon, item) = match d.kind {
            EffectKind::Video => (FxPaletteTab::Video, COL_VIDEO, tl!("Video FX"), Icon::Fx, FxItemRef::Effect { id: d.id.into() }),
            EffectKind::Audio => (FxPaletteTab::Audio, COL_AUDIO, tl!("Audio FX"), Icon::Audio, FxItemRef::Effect { id: d.id.into() }),
            EffectKind::VideoTransition => {
                (FxPaletteTab::Transitions, COL_TRANSITION, tl!("Transition"), Icon::Rolling, FxItemRef::Transition { id: d.id.into() })
            }
            EffectKind::AudioTransition => {
                (FxPaletteTab::Transitions, COL_TRANSITION, tl!("Transition"), Icon::Rolling, FxItemRef::Transition { id: d.id.into() })
            }
        };
        let cat_path = d.category.iter().map(|c| crate::i18n::t(c)).collect::<Vec<_>>().join(" > ");
        let aliases = search_aliases(d).join(" ");
        entries.push(Entry {
            item,
            name: crate::i18n::t(d.name).to_string(),
            canonical: d.name.to_string(),
            subtitle: cat_path.clone(),
            badge,
            tab,
            color,
            swatch: None,
            icon,
            accelerated: d.accelerated,
            search_extra: format!("{} {} {} {aliases}", d.id, d.name, cat_path),
            score: 0,
        });
    }
}

// Mod: split out of `build_catalog` to keep its cognitive complexity within the clippy limit
fn push_project_entries(app: &FilmcraftApp, entries: &mut Vec<Entry>) {
    // 8. Project Items (clips & sequences)
    for pi in app.session.project.items.values() {
        let (badge, icon, extra_kind) = match &pi.kind {
            ItemKind::Sequence(_) => (tl!("Sequence"), Icon::Sequence, "sequence sequencia"),
            ItemKind::Media(m) => match m.info.kind {
                filmcraft_media::MediaKind::AudioOnly => (tl!("Audio"), Icon::Audio, "audio sound sfx"),
                filmcraft_media::MediaKind::Still => (tl!("Image"), Icon::Image, "image still photo"),
                _ => (tl!("Video"), Icon::Film, "video clip footage"),
            },
            _ => (tl!("Project"), Icon::Folder, "project item"),
        };
        entries.push(Entry {
            item: FxItemRef::ProjectItem { id: pi.id.0 },
            name: sanitize_display(&pi.name),
            canonical: String::new(),
            subtitle: tl!("Project item").to_string(),
            badge,
            tab: FxPaletteTab::Project,
            color: COL_PROJECT,
            swatch: None,
            icon,
            accelerated: false,
            search_extra: format!("project {extra_kind}"),
            score: 0,
        });
    }
}

fn build_catalog(app: &FilmcraftApp, active_tab: FxPaletteTab, query: &str, sel: SelectionContext) -> Vec<Entry> {
    let prefs = &app.session.prefs.fx_palette;
    let show_legacy = prefs.show_legacy_effects;
    let mut entries = Vec::with_capacity(280);

    // 1. Repeat Last Action (if available)
    if let Some(last) = &prefs.last_applied {
        let last_name = item_display_name(last);
        entries.push(Entry {
            item: FxItemRef::Action { command: "fxPalette.repeatLast".into() },
            name: tlf!("Repeat: {name}", name = last_name),
            canonical: format!("Repeat: {last_name}"),
            subtitle: tl!("Repeat last FX Palette action").to_string(),
            badge: tl!("Repeat"),
            tab: FxPaletteTab::Chains,
            color: COL_FAVORITE,
            swatch: None,
            icon: Icon::Reset,
            accelerated: false,
            search_extra: format!("repeat last again {last_name}"),
            score: 0,
        });
    }

    // 2. User Multi-Effect Chains
    for chain in &prefs.chains {
        let cat = if chain.category.is_empty() { tl!("Multi-Effect Chain").to_string() } else { chain.category.clone() };
        entries.push(Entry {
            item: FxItemRef::Chain { id: chain.id.clone() },
            name: sanitize_display(&chain.name),
            canonical: chain.name.clone(),
            subtitle: tlf!("{cat} · {n} step(s)", cat = cat, n = chain.steps.len()),
            badge: tl!("Chain"),
            tab: FxPaletteTab::Chains,
            color: COL_CHAIN,
            swatch: None,
            icon: Icon::Automate,
            accelerated: false,
            search_extra: format!("chain macro {} {}", chain.id, chain.category),
            score: 0,
        });
    }

    // 3. User Aliases (surface directly so typing trigger jumps straight to the target)
    for alias in &prefs.aliases {
        let target_label = item_display_name(&alias.target);
        entries.push(Entry {
            item: alias.target.clone(),
            name: format!("{} → {}", alias.trigger, target_label),
            canonical: alias.trigger.clone(),
            subtitle: tl!("Alias").to_string(),
            badge: tl!("Alias"),
            tab: FxPaletteTab::Chains,
            color: COL_CHAIN,
            swatch: None,
            icon: Icon::Link,
            accelerated: false,
            search_extra: format!("alias {} {}", alias.trigger, target_label),
            score: 0,
        });
    }

    // 4. Smart Synthetic Assets & Quick Timeline Actions
    for (synth, title, canonical, sub, icon, extra) in [
        (
            "adjustment_layer",
            tl!("Adjustment Layer"),
            "Adjustment Layer|Camada de ajuste|Capa de ajuste",
            tl!("Smart placement above selection"),
            Icon::Adjust,
            "adjustment layer camada ajuste synthetic",
        ),
        (
            "color_matte",
            tl!("Color Matte"),
            "Color Matte|Cor fosca|Color mate",
            tl!("Smart placement above selection"),
            Icon::Square,
            "color matte fosco cores solid synthetic",
        ),
        (
            "text_layer",
            tl!("Text Layer"),
            "Text Layer|Camada de texto|Capa de texto",
            tl!("Smart placement above selection"),
            Icon::Type,
            "text title layer texto titulo synthetic",
        ),
    ] {
        entries.push(Entry {
            item: FxItemRef::Synthetic { synthetic: synth.into() },
            name: title.to_string(),
            canonical: canonical.to_string(),
            subtitle: sub.to_string(),
            badge: tl!("Asset"),
            tab: FxPaletteTab::Assets,
            color: COL_ASSET,
            swatch: None,
            icon,
            accelerated: false,
            search_extra: extra.to_string(),
            score: 0,
        });
    }
    entries.push(Entry {
        item: FxItemRef::Action { command: "clip.nest".into() },
        name: tl!("Nest Selected Clips").to_string(),
        canonical: "Nest Selected Clips|Aninhar clipes".into(),
        subtitle: tl!("Group selected clips into a nested sequence").to_string(),
        badge: tl!("Nest"),
        tab: FxPaletteTab::Chains,
        color: COL_CHAIN,
        swatch: None,
        icon: Icon::Nest,
        accelerated: false,
        search_extra: "nest aninhar precompose".into(),
        score: 0,
    });
    entries.push(Entry {
        item: FxItemRef::Action { command: "mode.export".into() },
        name: tl!("Export Media").to_string(),
        canonical: "Export Media|Exportar mídia".into(),
        subtitle: tl!("Open Export mode").to_string(),
        badge: tl!("Export"),
        tab: FxPaletteTab::Chains,
        color: COL_CHAIN,
        swatch: None,
        icon: Icon::Export,
        accelerated: false,
        search_extra: "export render media exportar".into(),
        score: 0,
    });

    push_effect_entries(&mut entries, query, show_legacy);

    // 6. Effect Presets (user + imported .prfpset + built-in)
    for preset in app.session.presets.all() {
        let clean = sanitize_display(&preset.name);
        entries.push(Entry {
            item: FxItemRef::Preset { name: preset.name.clone() },
            name: clean,
            canonical: String::new(),
            subtitle: tlf!("Preset · {n} effect(s)", n = preset.effects.len()),
            badge: tl!("Preset"),
            tab: FxPaletteTab::Presets,
            color: COL_PRESET,
            swatch: None,
            icon: Icon::Sparkle,
            accelerated: false,
            search_extra: format!("preset prfpset {}", preset.description),
            score: 0,
        });
    }

    // 7. Color Grading (Lumetri) Presets
    for lp in filmcraft_render::lumetri_presets::presets() {
        entries.push(Entry {
            item: FxItemRef::LumetriPreset { name: lp.name.to_string() },
            name: crate::i18n::t(lp.name).to_string(),
            canonical: lp.name.to_string(),
            subtitle: format!("{} > {}", tl!("Color Grading"), crate::i18n::t(lp.folder)),
            badge: tl!("Color"),
            tab: FxPaletteTab::Presets,
            color: COL_PRESET,
            swatch: None,
            icon: Icon::Palette,
            accelerated: true,
            search_extra: format!("lumetri color grade lut {} {}", lp.name, lp.folder),
            score: 0,
        });
    }

    push_project_entries(app, &mut entries);

    // 9. Labels (all 16 spectrum colors with real swatches)
    for label in Label::ALL {
        let [r, g, b] = label.rgb();
        entries.push(Entry {
            item: FxItemRef::Label { name: label.name().to_string() },
            name: crate::i18n::t(label.name()).to_string(),
            canonical: label.name().to_string(),
            subtitle: tl!("Set clip label color").to_string(),
            badge: tl!("Label"),
            tab: FxPaletteTab::Labels,
            color: COL_LABEL,
            swatch: Some(Color32::from_rgb(r, g, b)),
            icon: Icon::Palette,
            accelerated: false,
            search_extra: format!("label color tag {}", label.name()),
            score: 0,
        });
    }

    // Filter + Score
    let mut ranked = Vec::new();
    let q_chars_len = query.trim().chars().count();
    for mut e in entries {
        let is_fav = prefs.is_favorite(&e.item);
        let tab_ok = match active_tab {
            FxPaletteTab::All => true,
            FxPaletteTab::Favorites => is_fav,
            other => e.tab == other,
        };
        if !tab_ok {
            continue;
        }
        let Some(mut score) = match_score(&e.name, &e.canonical, &e.search_extra, query) else { continue };
        // Promote native Smart Synthetic Layer creators (Adjustment Layer / Color Matte / Text Layer)
        // to the top once the user types >= 3 characters matching them.
        if matches!(e.item, FxItemRef::Synthetic { .. }) && q_chars_len >= 3 {
            score += 220;
        }
        // Exact alias boost so user aliases win immediately.
        if e.badge == tl!("Alias") && !query.is_empty() && fold_text(&e.name).starts_with(&fold_text(query)) {
            score += 180;
        }
        if is_fav {
            score += if query.is_empty() { 120 } else { 30 };
        }
        if let Some(rank) = prefs.recent_rank(&e.item) {
            score += (24 - rank as i32).max(2) * if query.is_empty() { 3 } else { 1 };
        }
        score += (prefs.usage_count(&e.item).min(20)) as i32;
        // Context-awareness boost based on active Timeline selection.
        if (sel.edit_points > 0 && e.tab == FxPaletteTab::Transitions) || (sel.video_clips == 0 && sel.audio_clips > 0 && e.tab == FxPaletteTab::Audio) {
            score += 25;
        } else if sel.video_clips > 0 && matches!(e.tab, FxPaletteTab::Video | FxPaletteTab::Presets) {
            score += 10;
        }
        if query.is_empty() && e.badge == tl!("Repeat") {
            score += 200;
        }
        e.score = score;
        ranked.push(e);
    }

    ranked.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    if active_tab == FxPaletteTab::All {
        // Mod: in All, keep each kind together under its own heading, the kinds ordered by their
        // best match and each kind by score, so an asset never hides between two effects.
        let mut order: Vec<Option<FxPaletteTab>> = Vec::new();
        for e in &ranked {
            if !order.contains(&e.section()) {
                order.push(e.section());
            }
        }
        ranked.sort_by_key(|e| order.iter().position(|s| *s == e.section()).unwrap_or(order.len()));
    }
    ranked
}

impl Entry {
    /// The heading this entry sits under in All; `None` for Repeat, which leads without one.
    fn section(&self) -> Option<FxPaletteTab> {
        (self.badge != tl!("Repeat")).then_some(self.tab)
    }
}

fn execute_item(app: &mut FilmcraftApp, ctx: &egui::Context, item: &FxItemRef) -> Result<(), String> {
    if let FxItemRef::Action { command } = item
        && command == "mode.export"
    {
        return crate::menus::invoke(app, ctx, "mode.export", json!({})).map(|_| ());
    }
    let val = serde_json::to_value(item).map_err(|e| e.to_string())?;
    app.session.execute("fxPalette.apply", json!({"item": val})).map(|_| ()).map_err(|e| e.to_string())
}

fn start_drag_for(app: &FilmcraftApp, ui: &egui::Ui, item: &FxItemRef) -> bool {
    use crate::drag::DragPayload;
    let payload = match item {
        FxItemRef::Effect { id } | FxItemRef::Transition { id } => DragPayload::Effect(id.clone()),
        FxItemRef::Preset { name } => DragPayload::Effect(format!("{}{name}", crate::drag::PRESET_PREFIX)),
        FxItemRef::LumetriPreset { name } => DragPayload::Effect(format!("{}{name}", crate::drag::LUMETRI_PRESET_PREFIX)),
        _ => return false,
    };
    let preview = payload.preview(app);
    let env = craft::ui::runtime::env::Env::of(ui);
    craft::ui::runtime::drag::start(ui.ctx(), ui.scope_id(), &env.view(), std::sync::Arc::new(payload), Vec::new(), preview);
    true
}

/// Renders the FX Palette floating overlay when `app.ui.fx_palette` is `Some`.
pub fn show(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let Some(mut state) = app.ui.fx_palette.take() else { return };

    // Close via Escape (`craft-ui` routes Esc through `take_window_cancel`).
    if crate::framework::take_window_cancel(ctx) {
        if state.chain_draft.is_some() {
            state.chain_draft = None;
            app.ui.fx_palette = Some(state);
            return;
        }
        if state.alias_draft.is_some() {
            state.alias_draft = None;
            app.ui.fx_palette = Some(state);
            return;
        }
        app.ui.fx_palette = Some(state);
        close(app, ctx);
        return;
    }

    // Also allow Ctrl+Space again to toggle closed cleanly.
    let toggle_close = ctx.input_mut(|i| {
        let mut hit = false;
        i.events.retain(|e| match e {
            egui::Event::Key { key: egui::Key::Space, modifiers: m, pressed: true, repeat, .. } if m.command && !m.shift && !m.alt => {
                hit |= !repeat;
                false
            }
            _ => true,
        });
        hit
    });
    if toggle_close && !state.just_opened {
        app.ui.fx_palette = Some(state);
        close(app, ctx);
        return;
    }

    let t = app.tokens;
    let screen = ctx.content_rect();
    // Mod: wait for the blurred still before showing, so the capture's hitch lands before the fade, and the palette
    // stays out of the still it blurs.
    if !crate::backdrop::ready(ctx) {
        state.opened_at = ctx.input(|i| i.time);
        app.ui.fx_palette = Some(state);
        return;
    }
    let elapsed = (ctx.input(|i| i.time) - state.opened_at).max(0.0);
    let alpha_mul = if app.session.prefs.appearance.animations { (elapsed / 0.12).clamp(0.0, 1.0) as f32 } else { 1.0 };
    if alpha_mul < 1.0 {
        ctx.request_repaint();
    }

    let width = (screen.width() - 48.0).clamp(360.0, 640.0);
    let max_h = (screen.height() - 100.0).clamp(300.0, 500.0);
    let top_y = screen.top() + (screen.height() * 0.14).clamp(28.0, 120.0) + (1.0 - alpha_mul) * 8.0;
    let card_rect = Rect::from_min_size(pos2(screen.center().x - width * 0.5, top_y), vec2(width, max_h));

    let mut should_close = false;

    let (slash_tab, effective_query) = {
        let (t, q) = parse_slash_filter(&state.query);
        (t, q.to_string())
    };
    let effective_tab = slash_tab.unwrap_or(state.tab);
    let sel = SelectionContext::from_app(app);
    let items = build_catalog(app, effective_tab, &effective_query, sel);
    if !items.is_empty() {
        state.selected = state.selected.min(items.len() - 1);
    } else {
        state.selected = 0;
    }

    // Consume keyboard navigation BEFORE TextEdit paints so arrows/Tab/Enter never leak.
    let mut trigger_apply: Option<(FxItemRef, bool)> = None;
    let mut trigger_fav: Option<FxItemRef> = None;
    let in_sub_drawer = state.chain_draft.is_some() || state.alias_draft.is_some();

    if !in_sub_drawer {
        ctx.input_mut(|i| {
            let down = i.consume_key(Modifiers::NONE, Key::ArrowDown) || i.consume_key(Modifiers::CTRL, Key::N);
            let up = i.consume_key(Modifiers::NONE, Key::ArrowUp) || i.consume_key(Modifiers::CTRL, Key::P);
            let pgdn = i.consume_key(Modifiers::NONE, Key::PageDown);
            let pgup = i.consume_key(Modifiers::NONE, Key::PageUp);
            // Match exact Shift+Tab vs plain Tab via raw events so `NONE` never swallows `Shift+Tab`.
            let mut tab_back = false;
            let mut tab_fwd = false;
            i.events.retain(|e| match e {
                egui::Event::Key { key: Key::Tab, pressed: true, modifiers: m, .. } if !m.ctrl && !m.command && !m.alt => {
                    if m.shift {
                        tab_back = true;
                    } else {
                        tab_fwd = true;
                    }
                    false
                }
                _ => true,
            });
            let shift_enter = i.consume_key(Modifiers::SHIFT, Key::Enter);
            let plain_enter = i.consume_key(Modifiers::NONE, Key::Enter);
            let toggle_fav = i.consume_key(Modifiers::COMMAND, Key::D) || i.consume_key(Modifiers::CTRL, Key::D);

            if !items.is_empty() {
                if down {
                    state.selected = (state.selected + 1) % items.len();
                    state.scroll_to_selected = true;
                } else if up {
                    state.selected = if state.selected == 0 { items.len() - 1 } else { state.selected - 1 };
                    state.scroll_to_selected = true;
                } else if pgdn {
                    state.selected = (state.selected + 8).min(items.len() - 1);
                    state.scroll_to_selected = true;
                } else if pgup {
                    state.selected = state.selected.saturating_sub(8);
                    state.scroll_to_selected = true;
                }
                if plain_enter {
                    if let Some(entry) = items.get(state.selected) {
                        trigger_apply = Some((entry.item.clone(), app.session.prefs.fx_palette.close_on_apply));
                    }
                } else if shift_enter {
                    if let Some(entry) = items.get(state.selected) {
                        trigger_apply = Some((entry.item.clone(), !app.session.prefs.fx_palette.close_on_apply));
                    }
                } else if toggle_fav && let Some(entry) = items.get(state.selected) {
                    trigger_fav = Some(entry.item.clone());
                }
                // Alt+1..9 instant apply for top 9 rows.
                const DIGITS: [Key; 9] = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
                for (slot, key) in DIGITS.iter().enumerate() {
                    if i.consume_key(Modifiers::ALT, *key)
                        && let Some(entry) = items.get(slot)
                    {
                        trigger_apply = Some((entry.item.clone(), app.session.prefs.fx_palette.close_on_apply));
                    }
                }
            }
            if tab_back {
                state.tab = state.tab.step(-1);
                state.selected = 0;
                state.scroll_to_selected = true;
            } else if tab_fwd {
                state.tab = state.tab.step(1);
                state.selected = 0;
                state.scroll_to_selected = true;
            }
        });
    }

    let mut open_settings = false;
    let mut started_drag = false;

    // Paint frosted backdrop and modal card in ONE Order::Foreground Area so the backdrop is
    // strictly behind the modal card and can never obfuscate it.
    egui::Area::new(egui::Id::unique("fx-palette-modal")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
        crate::widgets::paint_modal_backdrop(ui.painter(), screen, alpha_mul);
        // Four click-outside strips around card_rect block clicks from leaking to panels behind.
        let strips = [
            Rect::from_min_max(screen.min, pos2(screen.max.x, card_rect.min.y)),
            Rect::from_min_max(pos2(screen.min.x, card_rect.max.y), screen.max),
            Rect::from_min_max(pos2(screen.min.x, card_rect.min.y), pos2(card_rect.min.x, card_rect.max.y)),
            Rect::from_min_max(pos2(card_rect.max.x, card_rect.min.y), pos2(screen.max.x, card_rect.max.y)),
        ];
        for (si, strip) in strips.into_iter().enumerate() {
            if strip.is_positive() && ui.interact(strip, egui::Id::unique(("fx-palette-scrim-strip", si)), Sense::click()).clicked() {
                should_close = true;
            }
        }

        let card_res = ui.scope_builder(egui::UiBuilder::new().max_rect(card_rect), |ui| {
            let frame = egui::Frame::new()
                .fill(t.panel_bg)
                .stroke(Stroke::new(1.25, effective_tab.color().gamma_multiply(0.65)))
                .corner_radius(10.0)
                .shadow(egui::Shadow { offset: [0, 14], blur: 36, spread: 2, color: Color32::from_black_alpha(190) })
                .inner_margin(egui::Margin::same(10));

            let frame_resp = frame.show(ui, |ui| {
                ui.set_width(width - 20.0);
                ui.set_max_height(max_h - 20.0);

                // ---- Top Search Bar (Option B: full-width search field with integrated selection pill) ----
                const FIELD_H: f32 = 30.0;
                let row_w = ui.available_width();
                let (field_r, _) = ui.allocate_exact_size(vec2(row_w, FIELD_H), Sense::hover());
                ui.painter().rect(field_r, 7.0, t.control_well, Stroke::new(1.0, effective_tab.color().gamma_multiply(0.45)), StrokeKind::Inside);
                let ico_r = Rect::from_center_size(pos2(field_r.left() + 15.0, field_r.center().y), vec2(14.0, 14.0));
                icons::paint(ui.painter(), ico_r, Icon::Search, effective_tab.color());

                let pill_text = sel.pill_label();
                let has_target = sel.video_clips > 0 || sel.audio_clips > 0 || sel.edit_points > 0;
                let pill_fg = if has_target { lighten(effective_tab.color(), 0.42) } else { t.text_dim };
                let pill_bg = if has_target { effective_tab.color().gamma_multiply(0.16) } else { Color32::from_white_alpha(15) };
                let pill_galley = ui.painter().layout_no_wrap(pill_text, Tokens::ui(10.5), pill_fg);
                let pill_w = (pill_galley.size().x + 18.0).clamp(64.0, (row_w * 0.42).max(120.0));
                let pill_h = 22.0;
                let pill_r = Rect::from_min_size(pos2(field_r.right() - pill_w - 4.0, field_r.center().y - pill_h * 0.5), vec2(pill_w, pill_h));
                ui.painter().rect_filled(pill_r, 5.0, pill_bg);
                ui.painter().galley(pos2(pill_r.center().x - pill_galley.size().x * 0.5, pill_r.center().y - pill_galley.size().y * 0.5), pill_galley, pill_fg);

                let edit_r =
                    Rect::from_min_max(pos2(field_r.left() + 30.0, field_r.top()), pos2((pill_r.left() - 8.0).max(field_r.left() + 60.0), field_r.bottom()));
                let search_id = egui::Id::unique(SEARCH_ID_SALT);
                let edit = egui::TextEdit::singleline(&mut state.query)
                    .id(search_id)
                    .frame(egui::Frame::NONE)
                    .font(Tokens::ui(13.5))
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width(edit_r.width())
                    .hint_text(tl!("Search FX, transitions, presets, /v /a /t /p /r /l /c…"));
                let search_resp = ui
                    .scope_builder(egui::UiBuilder::new().max_rect(edit_r).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
                        crate::widgets::accessible_name(ui.add_sized(edit_r.size(), edit), tl!("FX Palette search"))
                    })
                    .inner;
                app.auto.add("fxPalette.search", search_resp.rect, tl!("FX Palette search"));
                if state.just_opened {
                    search_resp.request_focus();
                    state.just_opened = false;
                }
                if search_resp.changed() {
                    state.selected = 0;
                    state.scroll_to_selected = true;
                }

                ui.add_space(6.0);

                // ---- Category Filter Pills (single row, flush edge-to-edge with animated highlight) ----
                let anim_on = app.session.prefs.appearance.animations;
                let tab_labels: Vec<&str> = FxPaletteTab::ALL.iter().map(|tab| tab.label()).collect();
                let text_widths: Vec<f32> = FxPaletteTab::ALL
                    .iter()
                    .zip(&tab_labels)
                    .map(|(&tab, &lbl)| {
                        let tw = ui.painter().layout_no_wrap(lbl.to_string(), Tokens::ui(10.5), t.text).size().x;
                        if tab == FxPaletteTab::Favorites { tw + 13.0 } else { tw }
                    })
                    .collect();
                let gap = 4.0;
                let gaps_total = gap * (tab_labels.len() - 1) as f32;
                let natural_total: f32 = text_widths.iter().sum();
                let extra_per_tab = ((row_w - natural_total - gaps_total) / tab_labels.len() as f32).max(10.0);
                let mut tab_widths: Vec<f32> = text_widths.iter().map(|w| (w + extra_per_tab).floor()).collect();
                let sum_w: f32 = tab_widths.iter().sum::<f32>() + gaps_total;
                if sum_w <= row_w + 1.0
                    && let Some(last) = tab_widths.last_mut()
                {
                    *last += row_w - sum_w;
                }

                egui::ScrollArea::horizontal().id_salt("fx-palette-tabs").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(
                    ui,
                    |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = vec2(gap, 0.0);
                            for ((tab, &label), &tw) in FxPaletteTab::ALL.into_iter().zip(&tab_labels).zip(&tab_widths) {
                                let active = effective_tab == tab;
                                let (r_rect, r) = ui.allocate_exact_size(vec2(tw, 23.0), Sense::click());
                                let active_t = if anim_on {
                                    ctx.animate_bool_with_time(egui::Id::unique(("fxp-tab-anim", tab.id())), active, 0.08)
                                } else if active {
                                    1.0
                                } else {
                                    0.0
                                };
                                let accent = tab.color();
                                let base_bg = if r.hovered() && !active { t.hover } else { t.control_well };
                                let fill = lerp_color(base_bg, accent.gamma_multiply(0.22), active_t);
                                let border = lerp_color(t.separator, accent, active_t);
                                let fg = lerp_color(if r.hovered() { t.text } else { t.text_dim }, lighten(accent, 0.72), active_t);
                                ui.painter().rect(r_rect, 6.0, fill, Stroke::new(1.0, border), StrokeKind::Inside);

                                let g = ui.painter().layout_no_wrap(label.to_string(), Tokens::ui(10.5), fg);
                                if tab == FxPaletteTab::Favorites {
                                    let content_w = 9.0 + 4.0 + g.size().x;
                                    let start_x = r_rect.center().x - content_w * 0.5;
                                    let star_col = lerp_color(fg, COL_FAVORITE, active_t.max(0.55));
                                    paint_filled_star(ui.painter(), pos2(start_x + 4.5, r_rect.center().y), 4.5, star_col);
                                    ui.painter().galley(pos2(start_x + 13.0, r_rect.center().y - g.size().y * 0.5), g, fg);
                                } else {
                                    ui.painter().galley(pos2(r_rect.center().x - g.size().x * 0.5, r_rect.center().y - g.size().y * 0.5), g, fg);
                                }

                                if active && state.scroll_to_selected {
                                    r.scroll_to_me(None);
                                }
                                app.auto.add(&format!("fxPalette.tab.{}", tab.id()), r_rect, label);
                                if r.clicked() {
                                    state.tab = tab;
                                    if slash_tab.is_some() {
                                        state.query = effective_query.to_string();
                                    }
                                    state.selected = 0;
                                    state.scroll_to_selected = true;
                                }
                            }
                        });
                    },
                );

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                // ---- Optional Sub-Drawers (New Chain / Set Alias) ----
                if let Some(mut draft) = state.chain_draft.take() {
                    if show_chain_drawer(app, ui, &mut draft) {
                        state.chain_draft = Some(draft);
                    }
                } else if let Some(mut draft) = state.alias_draft.take() {
                    if show_alias_drawer(app, ui, &mut draft) {
                        state.alias_draft = Some(draft);
                    }
                } else {
                    // ---- Scrollable Results List ----
                    let list_h = (max_h - 148.0).max(140.0);
                    egui::ScrollArea::vertical().id_salt("fx-palette-results").max_height(list_h).auto_shrink([false, false]).show(ui, |ui| {
                        if items.is_empty() {
                            ui.add_space(36.0);
                            ui.vertical_centered(|ui| {
                                ui.label(egui::RichText::new(tl!("No matching items")).color(t.text_dim).size(13.0));
                                ui.label(egui::RichText::new(tl!("Try /v, /a, /t, /p, /i, /l, /c, or clear the search filter")).color(t.text_faint).size(11.0));
                            });
                            return;
                        }
                        let shift_held = ui.input(|i| i.modifiers.shift);
                        let mut last_section: Option<Option<FxPaletteTab>> = None;
                        for (idx, entry) in items.iter().enumerate() {
                            // Mod: a heading wherever the kind changes in All (see `build_catalog`).
                            if effective_tab == FxPaletteTab::All
                                && last_section.is_some_and(|s| s != entry.section())
                                && let Some(sec) = entry.section()
                            {
                                let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
                                let g = ui.painter().layout_no_wrap(sec.label().to_uppercase(), Tokens::semibold(9.5), t.text_dim);
                                let gw = g.size().x;
                                ui.painter().galley(pos2(hr.left() + 8.0, hr.center().y - g.size().y * 0.5 + 2.0), g, t.text_dim);
                                ui.painter().hline((hr.left() + 16.0 + gw)..=(hr.right() - 8.0), hr.center().y + 2.0, Stroke::new(1.0, t.separator));
                            }
                            last_section = Some(entry.section());
                            let selected = idx == state.selected;
                            let fav = app.session.prefs.fx_palette.is_favorite(&entry.item);
                            let (row_rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click_and_drag());
                            if selected && state.scroll_to_selected {
                                ui.scroll_to_rect(row_rect, Some(egui::Align::Center));
                                state.scroll_to_selected = false;
                            }
                            if resp.hovered() && ui.input(|i| i.pointer.delta() != Vec2::ZERO) {
                                state.selected = idx;
                            }

                            // Category-tinted selection fill + 1 px matching border + 3 px accent bar.
                            let bg = if selected {
                                entry.color.gamma_multiply(0.18)
                            } else if resp.hovered() {
                                t.hover
                            } else {
                                Color32::TRANSPARENT
                            };
                            let border = if selected { Stroke::new(1.0, entry.color.gamma_multiply(0.75)) } else { Stroke::NONE };
                            ui.painter().rect(row_rect, 6.0, bg, border, StrokeKind::Inside);
                            if selected {
                                let bar = Rect::from_min_size(pos2(row_rect.left() + 1.0, row_rect.top() + 5.0), vec2(3.0, row_rect.height() - 10.0));
                                ui.painter().rect_filled(bar, 1.5, entry.color);
                            }

                            // Left icon or real color swatch (65% opacity when unselected, 100% when selected).
                            let icon_color = if selected { entry.color } else { entry.color.gamma_multiply(0.65) };
                            let ico_center = pos2(row_rect.left() + 20.0, row_rect.center().y);
                            if let Some(sw) = entry.swatch {
                                ui.painter().circle(ico_center, 7.0, sw, Stroke::new(1.0, Color32::from_white_alpha(120)));
                            } else {
                                icons::paint(ui.painter(), Rect::from_center_size(ico_center, vec2(15.0, 15.0)), entry.icon, icon_color);
                            }

                            // Right-side controls: Filled Favorite star + Badge (fused GPU pair when accelerated) + Alt+1..9 slot hint.
                            let star_rect = Rect::from_center_size(pos2(row_rect.right() - 16.0, row_rect.center().y), vec2(22.0, 22.0));
                            let star_resp = ui.interact(star_rect, egui::Id::unique(("fxp-star", idx)), Sense::click());
                            let star_vis = fav || selected || ui.rect_contains_pointer(row_rect);
                            if star_vis {
                                let star_col = if fav {
                                    COL_FAVORITE
                                } else if star_resp.hovered() {
                                    COL_FAVORITE.gamma_multiply(0.75)
                                } else {
                                    Color32::from_white_alpha(64)
                                };
                                paint_filled_star(ui.painter(), star_rect.center(), 5.6, star_col);
                            }
                            app.auto.add(&format!("fxPalette.star.{idx}"), star_rect, tl!("Favorite"));
                            if star_resp.clicked() {
                                trigger_fav = Some(entry.item.clone());
                            }

                            let badge_galley = ui.painter().layout_no_wrap(entry.badge.to_string(), Tokens::ui(10.0), entry.color);
                            let badge_w = badge_galley.size().x + 12.0;
                            let badge_rect = Rect::from_min_size(pos2(star_rect.left() - badge_w - 6.0, row_rect.center().y - 9.0), vec2(badge_w, 18.0));

                            let mut right_edge = badge_rect.left() - 6.0;
                            if entry.accelerated {
                                // Option B: two-tone fused pill sharing the category's exact hue and 18px height.
                                let gpu_fg = lighten(entry.color, 0.52);
                                let g = ui.painter().layout_no_wrap("GPU".into(), Tokens::semibold(9.0), gpu_fg);
                                let bolt_w = 7.0;
                                let gpu_w = 5.0 + bolt_w + 3.0 + g.size().x + 5.0;
                                let gpu_rect = Rect::from_min_size(pos2(badge_rect.left() - gpu_w, badge_rect.top()), vec2(gpu_w, 18.0));
                                let left_r = egui::CornerRadius { nw: 4, sw: 4, ne: 0, se: 0 };
                                let right_r = egui::CornerRadius { nw: 0, sw: 0, ne: 4, se: 4 };
                                ui.painter().rect_filled(gpu_rect, left_r, entry.color.gamma_multiply(0.28));
                                ui.painter().rect_filled(badge_rect, right_r, entry.color.gamma_multiply(0.14));
                                let bolt_r = Rect::from_min_size(pos2(gpu_rect.left() + 5.0, gpu_rect.center().y - 4.5), vec2(bolt_w, 9.0));
                                paint_filled_bolt(ui.painter(), bolt_r, gpu_fg);
                                ui.painter().galley(pos2(bolt_r.right() + 3.0, gpu_rect.center().y - g.size().y * 0.5), g, gpu_fg);
                                ui.painter().galley(
                                    pos2(badge_rect.left() + 6.0, badge_rect.center().y - badge_galley.size().y * 0.5),
                                    badge_galley,
                                    entry.color,
                                );
                                ui.interact(gpu_rect, egui::Id::unique(("fxp-gpu", idx)), Sense::hover())
                                    .on_hover_text(tl!("GPU-accelerated: renders on the graphics card and plays back in real time"));
                                right_edge = gpu_rect.left() - 6.0;
                            } else {
                                ui.painter().rect_filled(badge_rect, 4.0, entry.color.gamma_multiply(0.14));
                                ui.painter().galley(
                                    pos2(badge_rect.left() + 6.0, badge_rect.center().y - badge_galley.size().y * 0.5),
                                    badge_galley,
                                    entry.color,
                                );
                            }
                            if idx < 9 {
                                let hint = format!("Alt+{}", idx + 1);
                                let g = ui.painter().layout_no_wrap(hint, Tokens::ui(9.0), t.text_faint);
                                let hr = Rect::from_min_size(pos2(right_edge - g.size().x, row_rect.center().y - g.size().y * 0.5), g.size());
                                ui.painter().galley(hr.min, g, t.text_faint);
                                ui.interact(hr, egui::Id::unique(("fxp-slot", idx)), Sense::hover()).on_hover_text(tl!("Apply this result with this shortcut"));
                                right_edge = hr.left() - 8.0;
                            }

                            // Name + Subtitle clipped cleanly before right-side badges.
                            let text_rect = Rect::from_min_max(
                                pos2(row_rect.left() + 36.0, row_rect.top()),
                                pos2(right_edge.max(row_rect.left() + 80.0), row_rect.bottom()),
                            );
                            let tp = ui.painter().with_clip_rect(text_rect);
                            tp.text(pos2(text_rect.left(), row_rect.top() + 11.5), Align2::LEFT_CENTER, &entry.name, Tokens::semibold(12.5), t.text);
                            tp.text(pos2(text_rect.left(), row_rect.top() + 24.5), Align2::LEFT_CENTER, &entry.subtitle, Tokens::ui(10.0), t.text_dim);

                            app.auto.add(&format!("fxPalette.item.{idx}"), row_rect, &entry.name);

                            if resp.clicked() && !star_resp.clicked() {
                                let close_after =
                                    if shift_held { !app.session.prefs.fx_palette.close_on_apply } else { app.session.prefs.fx_palette.close_on_apply };
                                trigger_apply = Some((entry.item.clone(), close_after));
                            }
                            if resp.drag_started_by(egui::PointerButton::Primary) && start_drag_for(app, ui, &entry.item) {
                                started_drag = true;
                            }
                            resp.context_menu(|ui| {
                                if ui.button(tl!("Apply")).clicked() {
                                    trigger_apply = Some((entry.item.clone(), true));
                                    ui.close();
                                }
                                if ui.button(tl!("Apply & Keep Open")).clicked() {
                                    trigger_apply = Some((entry.item.clone(), false));
                                    ui.close();
                                }
                                if ui.button(if fav { tl!("Remove from Favorites") } else { tl!("Add to Favorites") }).clicked() {
                                    trigger_fav = Some(entry.item.clone());
                                    ui.close();
                                }
                                if ui.button(tl!("Add Alias…")).clicked() {
                                    state.alias_draft =
                                        Some(AliasDraft { trigger: String::new(), target: entry.item.clone(), target_name: entry.name.clone() });
                                    ui.close();
                                }
                                if ui.button(tl!("Add to New Chain…")).clicked() {
                                    state.chain_draft = Some(ChainDraft {
                                        name: String::new(),
                                        category: String::new(),
                                        steps: vec![entry.item.clone()],
                                        step_filter: String::new(),
                                    });
                                    ui.close();
                                }
                            });
                        }
                    });
                }

                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);

                // ---- Footer Key Legend + Actions ----
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(tl!("↵ Apply   ⇧↵ Keep open   ⇥ Category   Ctrl+D ★   Alt+1-9   Esc")).size(10.0).color(t.text_faint));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let gear = icons::button(ui, Icon::Gear, 20.0, false, &t, tl!("FX Palette settings"));
                        app.auto.add("fxPalette.settings", gear.rect, tl!("FX Palette settings"));
                        if gear.clicked() {
                            open_settings = true;
                        }
                        let chain_btn = ui.small_button(tl!("+ Chain")).on_hover_text(tl!("Create a multi-effect chain (applies in 1 undo step)"));
                        app.auto.add("fxPalette.newChain", chain_btn.rect, tl!("New Chain"));
                        if chain_btn.clicked() {
                            state.chain_draft = Some(ChainDraft::default());
                        }
                    });
                });
            });
            app.auto.add("fxPalette.modal", frame_resp.response.rect, tl!("FX Palette"));
        });
        let _ = card_res;
    });

    if let Some(fav_item) = trigger_fav
        && let Ok(val) = serde_json::to_value(&fav_item)
        && let Err(e) = app.session.execute("fxPalette.toggleFavorite", json!({"item": val}))
    {
        app.ui.status = e.to_string();
    }

    if let Some((apply_item, close_after)) = trigger_apply {
        match execute_item(app, ctx, &apply_item) {
            Ok(()) => {
                if close_after {
                    should_close = true;
                }
            }
            Err(e) => {
                app.ui.status = e;
            }
        }
    }

    if started_drag {
        should_close = true;
    }

    if open_settings {
        app.ui.fx_palette = Some(state);
        close(app, ctx);
        let _ = crate::panels::settings::open(app, "fxPalette");
        return;
    }

    app.ui.fx_palette = Some(state);
    if should_close {
        close(app, ctx);
    }
}

/// Inline multi-effect chain builder drawer; returns `true` while open.
fn show_chain_drawer(app: &mut FilmcraftApp, ui: &mut egui::Ui, draft: &mut ChainDraft) -> bool {
    let t = app.tokens;
    let mut keep_open = true;
    ui.label(egui::RichText::new(tl!("New Multi-Effect Chain")).strong().color(COL_CHAIN));
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(tl!("Name"));
        ui.add(egui::TextEdit::singleline(&mut draft.name).desired_width(180.0).hint_text(tl!("e.g. Anime Glow + Shake")));
        ui.label(tl!("Tag"));
        ui.add(egui::TextEdit::singleline(&mut draft.category).desired_width(110.0).hint_text(tl!("Look")));
    });
    ui.add_space(4.0);
    // Quick capture from currently selected clip!
    if ui.small_button(tl!("Capture Selected Clip's Effects")).clicked()
        && let Some(seq) = app.session.active_sequence()
        && let Some(&cid) = app.session.state.selection.first()
        && let Some((_, it)) = seq.find_item(cid)
    {
        for e in &it.effects {
            if e.enabled && e.def().is_some_and(|d| !d.intrinsic) && !filmcraft_project::graphic::is_layer(e) {
                draft.steps.push(FxItemRef::Effect { id: e.effect.clone() });
            }
        }
    }
    ui.add_space(4.0);
    let mut remove_idx = None;
    for (i, step) in draft.steps.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(format!("{}. {}", i + 1, item_display_name(step)));
            if ui.small_button("×").clicked() {
                remove_idx = Some(i);
            }
        });
    }
    if let Some(i) = remove_idx {
        draft.steps.remove(i);
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(tl!("Add step"));
        ui.add(egui::TextEdit::singleline(&mut draft.step_filter).desired_width(220.0).hint_text(tl!("Filter effect name…")));
    });
    let filter_q = fold_text(draft.step_filter.trim());
    egui::ScrollArea::vertical().id_salt("fxp-chain-picker").max_height(120.0).show(ui, |ui| {
        for d in effect_defs().iter().filter(|d| !d.intrinsic && !filmcraft_project::graphic::is_layer_id(d.id)) {
            let disp = crate::i18n::t(d.name);
            if !filter_q.is_empty() && !fold_text(disp).contains(&filter_q) && !fold_text(d.id).contains(&filter_q) {
                continue;
            }
            if ui.selectable_label(false, disp).clicked() {
                let step = match d.kind {
                    EffectKind::Video | EffectKind::Audio => FxItemRef::Effect { id: d.id.into() },
                    EffectKind::VideoTransition | EffectKind::AudioTransition => FxItemRef::Transition { id: d.id.into() },
                };
                draft.steps.push(step);
            }
        }
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let can_save = !draft.name.trim().is_empty() && !draft.steps.is_empty();
        if ui.add_enabled(can_save, egui::Button::new(tl!("Save Chain"))).clicked() {
            let chain =
                FxChain { id: String::new(), name: draft.name.trim().to_string(), category: draft.category.trim().to_string(), steps: draft.steps.clone() };
            if let Ok(val) = serde_json::to_value(&chain) {
                match app.session.execute("fxPalette.saveChain", val) {
                    Ok(_) => keep_open = false,
                    Err(e) => app.ui.status = e.to_string(),
                }
            }
        }
        if ui.button(tl!("Cancel")).clicked() {
            keep_open = false;
        }
        if !can_save {
            ui.label(egui::RichText::new(tl!("Enter a name and at least one step")).color(t.text_faint).size(10.5));
        }
    });
    keep_open
}

/// Inline alias drawer; returns `true` while open.
fn show_alias_drawer(app: &mut FilmcraftApp, ui: &mut egui::Ui, draft: &mut AliasDraft) -> bool {
    let mut keep_open = true;
    ui.label(egui::RichText::new(tlf!("Add Alias for {name}", name = draft.target_name)).strong().color(COL_CHAIN));
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(tl!("Trigger"));
        ui.add(egui::TextEdit::singleline(&mut draft.trigger).desired_width(180.0).hint_text(tl!("e.g. gl, sh, adj")));
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let can_save = !draft.trigger.trim().is_empty();
        if ui.add_enabled(can_save, egui::Button::new(tl!("Save Alias"))).clicked()
            && let Ok(target) = serde_json::to_value(&draft.target)
        {
            match app.session.execute("fxPalette.setAlias", json!({"trigger": draft.trigger.trim(), "target": target})) {
                Ok(_) => keep_open = false,
                Err(e) => app.ui.status = e.to_string(),
            }
        }
        if ui.button(tl!("Cancel")).clicked() {
            keep_open = false;
        }
    });
    keep_open
}

/// Settings ▸ FX Palette custom manager: Chains, Aliases, and read-only FX.palette importer.
pub fn settings_page(app: &mut FilmcraftApp, ui: &mut egui::Ui, _values: &mut Value) {
    let t = app.tokens;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.button(tl!("Import Favorites & Aliases from FX.palette")).clicked() {
            match app.session.execute("fxPalette.importExternal", json!({})) {
                Ok(r) => {
                    let f = r["favoritesImported"].as_u64().unwrap_or(0);
                    let a = r["aliasesImported"].as_u64().unwrap_or(0);
                    app.ui.status = tlf!("Imported {f} favorite(s) and {a} alias(es) from FX.palette", f = f, a = a);
                }
                Err(e) => {
                    app.ui.status = e.to_string();
                }
            }
        }
        ui.label(egui::RichText::new(tl!("Read-only import from your existing FX.palette settings.json")).color(t.text_dim).size(11.0));
    });

    ui.add_space(8.0);
    ui.label(egui::RichText::new(tl!("Multi-Effect Chains")).strong().color(t.text));
    let chains = app.session.prefs.fx_palette.chains.clone();
    if chains.is_empty() {
        ui.label(egui::RichText::new(tl!("No chains yet. Press Ctrl+Space and click + Chain to create one.")).color(t.text_dim).size(11.0));
    } else {
        for ch in &chains {
            ui.horizontal(|ui| {
                ui.label(format!("{} ({})", ch.name, ch.steps.len()));
                if ui.small_button(tl!("Delete")).clicked() {
                    let _ = app.session.execute("fxPalette.deleteChain", json!({"id": ch.id}));
                }
            });
        }
    }

    ui.add_space(8.0);
    ui.label(egui::RichText::new(tl!("Aliases")).strong().color(t.text));
    let aliases = app.session.prefs.fx_palette.aliases.clone();
    if aliases.is_empty() {
        ui.label(egui::RichText::new(tl!("No aliases yet. Right-click any item in the FX Palette to add one.")).color(t.text_dim).size(11.0));
    } else {
        for al in &aliases {
            ui.horizontal(|ui| {
                ui.label(format!("{} → {}", al.trigger, item_display_name(&al.target)));
                if ui.small_button(tl!("Delete")).clicked() {
                    let _ = app.session.execute("fxPalette.deleteAlias", json!({"trigger": al.trigger}));
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slash_filter_and_acronym_matching_work() {
        assert_eq!(parse_slash_filter("/v blur"), (Some(FxPaletteTab::Video), "blur"));
        assert_eq!(parse_slash_filter("/a eq"), (Some(FxPaletteTab::Audio), "eq"));
        assert_eq!(parse_slash_filter("/t cross"), (Some(FxPaletteTab::Transitions), "cross"));
        assert_eq!(parse_slash_filter("/l rose"), (Some(FxPaletteTab::Labels), "rose"));
        assert_eq!(parse_slash_filter("gaussian"), (None, "gaussian"));

        let s_exact = match_score("Gaussian Blur", "Gaussian Blur", "", "gaussian blur").unwrap();
        let s_prefix = match_score("Gaussian Blur", "Gaussian Blur", "", "gaus").unwrap();
        let s_acronym = match_score("Gaussian Blur", "Gaussian Blur", "", "gb").unwrap();
        let s_sub = match_score("Gaussian Blur", "Gaussian Blur", "", "blur").unwrap();
        assert!(s_exact > s_prefix);
        assert!(s_prefix > s_acronym);
        assert!(s_acronym > s_sub);
        assert!(match_score("Ajuste de Cores", "", "", "ajuste").is_some());
        assert!(match_score("Sequência", "", "", "sequencia").is_some());
        // Localized Adjustment Layer still scores as exact match when searched in English
        let s_adj = match_score("Camada de ajuste", "Adjustment Layer|Camada de ajuste", "adjustment layer", "adjustment layer").unwrap();
        assert_eq!(s_adj, 500);
        // Tab forward and Shift+Tab backward wrap cleanly
        assert_eq!(FxPaletteTab::All.step(1), FxPaletteTab::Favorites);
        assert_eq!(FxPaletteTab::Favorites.step(-1), FxPaletteTab::All);
        assert_eq!(FxPaletteTab::All.step(-1), FxPaletteTab::Chains);
        assert_eq!(sanitize_display("Finzar ▸ Intro Shakes"), "Finzar > Intro Shakes");
    }
}
