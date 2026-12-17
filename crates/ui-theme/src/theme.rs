//! Design tokens. Every widget reads colours/sizes from [`Tokens`] so themes apply everywhere.
//!
//! The default theme follows the look of Premiere Pro's current dark UI (values measured from
//! black-box screenshots, see `plan/premiere/02-ui-ux.md`); fonts are Inter + JetBrains Mono (OFL).

use egui::{Color32, FontFamily, FontId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ThemeKind {
    /// Premiere-style darkest (default).
    #[default]
    Dark,
    /// Slightly lighter grey panels (Premiere's brightness slider mid position).
    Medium,
    Light,
}

impl ThemeKind {
    /// Settings ▸ Appearance ▸ Color Theme value (`darkest`, `dark`, `light`).
    pub fn pref_name(self) -> &'static str {
        match self {
            ThemeKind::Dark => "darkest",
            ThemeKind::Medium => "dark",
            ThemeKind::Light => "light",
        }
    }
    pub fn from_pref(s: &str) -> ThemeKind {
        match s {
            "dark" => ThemeKind::Medium,
            "light" => ThemeKind::Light,
            _ => ThemeKind::Dark,
        }
    }
    pub fn from_name(s: &str) -> Option<ThemeKind> {
        match s.to_ascii_lowercase().as_str() {
            "dark" | "darkest" => Some(ThemeKind::Dark),
            "medium" | "grey" | "gray" => Some(ThemeKind::Medium),
            "light" => Some(ThemeKind::Light),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub kind: ThemeKind,
    /// Space between panels / app background.
    pub app_bg: Color32,
    /// Header bar (top).
    pub header_bg: Color32,
    /// Panel body.
    pub panel_bg: Color32,
    /// Panel tab strip.
    pub tab_bg: Color32,
    pub tab_text: Color32,
    pub tab_text_active: Color32,
    /// Blue focus rectangle around the active panel.
    pub focus: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub text_faint: Color32,
    pub icon: Color32,
    pub icon_active: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub field_bg: Color32,
    pub field_border: Color32,
    pub separator: Color32,
    pub row_alt: Color32,
    pub row_selected: Color32,
    /// Scrubby (hot-text) numeric value colour.
    pub hot_text: Color32,
    /// Selected pills and compact toggle backgrounds.
    pub pill_active_bg: Color32,
    /// The selected clip bar in Effect Controls.
    pub clip_bar_bg: Color32,
    /// Raised audio control surfaces, such as mixer channel strips.
    pub control_surface: Color32,
    /// Recessed audio control tracks and panner wells.
    pub control_well: Color32,
    pub control_border: Color32,
    pub control_handle_bg: Color32,
    pub control_handle: Color32,
    pub control_handle_dim: Color32,
    /// Data-plot surfaces (keyframe, EQ and dynamics graphs), distinct from media canvases.
    pub plot_bg: Color32,
    pub plot_grid: Color32,
    pub plot_axis: Color32,
    pub plot_handle: Color32,
    pub plot_handle_dim: Color32,
    /// Meter wells and the separate loudness readout surface.
    pub meter_bg: Color32,
    pub meter_readout_bg: Color32,
    pub meter_clip_off: Color32,
    pub panner_bg: Color32,
    pub panner_border: Color32,
    pub panner_speaker: Color32,
    pub fader_knob: Color32,
    pub eq_track: Color32,
    pub eq_tick: Color32,
    pub eq_knob: Color32,
    pub eq_knob_active: Color32,
    pub eq_node: Color32,
    pub eq_node_off: Color32,
    pub crossover_handle: Color32,
    pub keyframe_plot_bg: Color32,
    pub keyframe_plot_grid: Color32,
    pub keyframe_plot_axis: Color32,
    pub keyframe_handle: Color32,
    pub switch_fill: Color32,
    pub switch_knob: Color32,
    pub switch_border: Color32,
    pub slider_disabled_track: Color32,
    pub slider_disabled_knob: Color32,
    pub button_hover: Color32,
    pub button_border: Color32,
    pub caption_track_bg: Color32,
    pub scroll_thumb: Color32,
    pub scroll_thumb_hover: Color32,
    pub vertical_scroll_thumb: Color32,
    pub disabled_clip_bg: Color32,
    // timeline
    pub tl_bg: Color32,
    pub tl_track_bg: Color32,
    pub tl_track_bg_alt: Color32,
    pub tl_header_bg: Color32,
    pub tl_ruler_bg: Color32,
    pub tl_ruler_tick: Color32,
    pub tl_ruler_text: Color32,
    pub playhead: Color32,
    /// Fill of a track header's source-patch / track-targeting button while it is on.
    pub track_target: Color32,
    pub in_out_shade: Color32,
    pub clip_selected_border: Color32,
    pub render_red: Color32,
    pub render_yellow: Color32,
    pub render_green: Color32,
    pub monitor_bg: Color32,
    pub timecode: Color32,
    pub danger: Color32,
    pub radius: f32,
    pub radius_sm: f32,
    pub gap: f32,
    pub tab_h: f32,
}

impl Tokens {
    pub fn for_kind(kind: ThemeKind) -> Self {
        // Measured from Premiere 26 "Darkest" (plan/premiere/02-ui-ux.md §1).
        let dark = Tokens {
            kind,
            app_bg: Color32::from_rgb(0, 0, 0),
            header_bg: Color32::from_rgb(0x1d, 0x1d, 0x1d),
            panel_bg: Color32::from_rgb(0x1d, 0x1d, 0x1d),
            tab_bg: Color32::from_rgb(0x1d, 0x1d, 0x1d),
            tab_text: Color32::from_rgb(0xb0, 0xb0, 0xb0),
            tab_text_active: Color32::from_rgb(0xd1, 0xd1, 0xd1),
            focus: Color32::from_rgb(0xf0, 0x8b, 0x9f),
            accent: Color32::from_rgb(0xec, 0x7f, 0x94),
            accent_hover: Color32::from_rgb(0xf4, 0x93, 0xa6),
            text: Color32::from_rgb(0xd1, 0xd1, 0xd1),
            text_dim: Color32::from_rgb(0xb0, 0xb0, 0xb0),
            text_faint: Color32::from_rgb(0x6e, 0x6e, 0x6e),
            icon: Color32::from_rgb(0xb0, 0xb0, 0xb0),
            icon_active: Color32::from_rgb(0xd1, 0xd1, 0xd1),
            hover: Color32::from_rgb(0x2c, 0x2c, 0x2c),
            pressed: Color32::from_rgb(0x4b, 0x4b, 0x4b),
            field_bg: Color32::from_rgb(0x0e, 0x0e, 0x0e),
            field_border: Color32::from_rgb(0x30, 0x30, 0x30),
            separator: Color32::from_rgb(0x30, 0x30, 0x30),
            row_alt: Color32::from_rgb(0x21, 0x21, 0x21),
            row_selected: Color32::from_rgb(0x33, 0x33, 0x33),
            hot_text: Color32::from_rgb(0xf3, 0x97, 0xa9),
            pill_active_bg: Color32::from_rgb(0x3a, 0x3a, 0x3a),
            clip_bar_bg: Color32::from_rgb(58, 58, 70),
            control_surface: Color32::from_rgb(0x24, 0x24, 0x24),
            control_well: Color32::from_rgb(0x10, 0x10, 0x10),
            control_border: Color32::from_rgb(0x50, 0x50, 0x50),
            control_handle_bg: Color32::from_rgb(0x2a, 0x2a, 0x2a),
            control_handle: Color32::from_rgb(0xe0, 0xe0, 0xe0),
            control_handle_dim: Color32::from_rgb(0xb0, 0xb0, 0xb0),
            plot_bg: Color32::from_rgb(0x18, 0x18, 0x18),
            plot_grid: Color32::from_rgb(0x2c, 0x2c, 0x2c),
            plot_axis: Color32::from_rgb(0x44, 0x44, 0x44),
            plot_handle: Color32::from_rgb(0xe0, 0xe0, 0xe0),
            plot_handle_dim: Color32::from_rgb(0x90, 0x90, 0x90),
            meter_bg: Color32::BLACK,
            meter_readout_bg: Color32::from_rgb(0x14, 0x14, 0x14),
            meter_clip_off: Color32::from_rgb(0x30, 0x30, 0x30),
            panner_bg: Color32::from_gray(22),
            panner_border: Color32::from_gray(96),
            panner_speaker: Color32::from_gray(144),
            fader_knob: Color32::from_gray(90),
            eq_track: Color32::from_gray(48),
            eq_tick: Color32::from_gray(96),
            eq_knob: Color32::from_gray(192),
            eq_knob_active: Color32::from_gray(240),
            eq_node: Color32::from_gray(232),
            eq_node_off: Color32::from_gray(112),
            crossover_handle: Color32::from_gray(255),
            keyframe_plot_bg: Color32::from_gray(25),
            keyframe_plot_grid: Color32::from_gray(42),
            keyframe_plot_axis: Color32::from_gray(51),
            keyframe_handle: Color32::from_gray(208),
            switch_fill: Color32::from_gray(212),
            switch_knob: Color32::from_gray(29),
            switch_border: Color32::from_gray(138),
            slider_disabled_track: Color32::from_gray(74),
            slider_disabled_knob: Color32::from_gray(106),
            button_hover: Color32::from_gray(42),
            button_border: Color32::from_gray(75),
            caption_track_bg: Color32::from_rgb(0x23, 0x20, 0x2a),
            scroll_thumb: Color32::from_gray(0x4b),
            scroll_thumb_hover: Color32::from_gray(0x6a),
            vertical_scroll_thumb: Color32::from_gray(80),
            disabled_clip_bg: Color32::from_gray(0x2a),
            tl_bg: Color32::from_rgb(0x1d, 0x1d, 0x1d),
            tl_track_bg: Color32::from_rgb(0x1d, 0x1d, 0x1d),
            tl_track_bg_alt: Color32::from_rgb(0x1d, 0x1d, 0x1d),
            tl_header_bg: Color32::from_rgb(0x1d, 0x1d, 0x1d),
            tl_ruler_bg: Color32::from_rgb(0x1d, 0x1d, 0x1d),
            tl_ruler_tick: Color32::from_rgb(0x8d, 0x8d, 0x8d),
            tl_ruler_text: Color32::from_rgb(0xb0, 0xb0, 0xb0),
            playhead: Color32::from_rgb(0xf0, 0x8b, 0x9f),
            track_target: Color32::from_rgb(0xc4, 0x63, 0x77),
            in_out_shade: Color32::from_rgb(0x3f, 0x3f, 0x3f),
            clip_selected_border: Color32::from_rgb(0xeb, 0xeb, 0xeb),
            render_red: Color32::from_rgb(0xe3, 0x48, 0x50),
            render_yellow: Color32::from_rgb(0xf0, 0xf0, 0x4f),
            render_green: Color32::from_rgb(0x2d, 0x9d, 0x78),
            monitor_bg: Color32::from_rgb(0x1d, 0x1d, 0x1d),
            timecode: Color32::from_rgb(0xf3, 0x97, 0xa9),
            danger: Color32::from_rgb(0xdc, 0x51, 0x3d),
            radius: 8.0,
            radius_sm: 4.0,
            gap: 4.0,
            tab_h: 32.0,
        };
        let t = match kind {
            ThemeKind::Dark => dark,
            ThemeKind::Medium => Tokens {
                app_bg: Color32::from_rgb(20, 20, 20),
                header_bg: Color32::from_rgb(0x32, 0x32, 0x32),
                panel_bg: Color32::from_rgb(0x32, 0x32, 0x32),
                tab_bg: Color32::from_rgb(0x32, 0x32, 0x32),
                field_bg: Color32::from_rgb(0x22, 0x22, 0x22),
                tl_bg: Color32::from_rgb(0x32, 0x32, 0x32),
                tl_track_bg: Color32::from_rgb(0x32, 0x32, 0x32),
                tl_track_bg_alt: Color32::from_rgb(0x32, 0x32, 0x32),
                tl_header_bg: Color32::from_rgb(0x32, 0x32, 0x32),
                tl_ruler_bg: Color32::from_rgb(0x32, 0x32, 0x32),
                monitor_bg: Color32::from_rgb(0x32, 0x32, 0x32),
                row_alt: Color32::from_rgb(50, 50, 50),
                hover: Color32::from_rgb(64, 64, 64),
                ..dark
            },
            ThemeKind::Light => Tokens {
                app_bg: Color32::from_rgb(180, 180, 180),
                header_bg: Color32::from_rgb(214, 214, 214),
                panel_bg: Color32::from_rgb(232, 232, 232),
                tab_bg: Color32::from_rgb(232, 232, 232),
                tab_text: Color32::from_rgb(90, 90, 90),
                tab_text_active: Color32::from_rgb(20, 20, 20),
                text: Color32::from_rgb(34, 34, 34),
                text_dim: Color32::from_rgb(90, 90, 90),
                text_faint: Color32::from_rgb(140, 140, 140),
                icon: Color32::from_rgb(60, 60, 60),
                hover: Color32::from_rgb(210, 210, 210),
                pressed: Color32::from_rgb(196, 196, 196),
                field_bg: Color32::from_rgb(250, 250, 250),
                field_border: Color32::from_rgb(170, 170, 170),
                separator: Color32::from_rgb(200, 200, 200),
                row_alt: Color32::from_rgb(224, 224, 224),
                row_selected: Color32::from_rgb(240, 198, 208),
                pill_active_bg: Color32::from_rgb(196, 196, 196),
                clip_bar_bg: Color32::from_rgb(190, 203, 224),
                control_surface: Color32::from_rgb(218, 218, 218),
                control_well: Color32::from_rgb(196, 196, 196),
                control_border: Color32::from_rgb(150, 150, 150),
                control_handle_bg: Color32::from_rgb(205, 205, 205),
                control_handle: Color32::from_rgb(50, 50, 50),
                control_handle_dim: Color32::from_rgb(85, 85, 85),
                plot_bg: Color32::from_rgb(245, 245, 245),
                plot_grid: Color32::from_rgb(210, 210, 210),
                plot_axis: Color32::from_rgb(170, 170, 170),
                plot_handle: Color32::from_rgb(50, 50, 50),
                plot_handle_dim: Color32::from_rgb(100, 100, 100),
                meter_bg: Color32::from_rgb(205, 205, 205),
                meter_readout_bg: Color32::from_rgb(218, 218, 218),
                meter_clip_off: Color32::from_rgb(155, 155, 155),
                panner_bg: Color32::from_gray(196),
                panner_border: Color32::from_gray(150),
                panner_speaker: Color32::from_gray(100),
                fader_knob: Color32::from_gray(140),
                eq_track: Color32::from_gray(196),
                eq_tick: Color32::from_gray(150),
                eq_knob: Color32::from_gray(85),
                eq_knob_active: Color32::from_gray(34),
                eq_node: Color32::from_gray(50),
                eq_node_off: Color32::from_gray(140),
                crossover_handle: Color32::from_gray(50),
                keyframe_plot_bg: Color32::from_gray(245),
                keyframe_plot_grid: Color32::from_gray(210),
                keyframe_plot_axis: Color32::from_gray(170),
                keyframe_handle: Color32::from_gray(50),
                switch_fill: Color32::from_gray(60),
                switch_knob: Color32::from_gray(232),
                switch_border: Color32::from_gray(110),
                slider_disabled_track: Color32::from_gray(190),
                slider_disabled_knob: Color32::from_gray(140),
                button_hover: Color32::from_gray(210),
                button_border: Color32::from_gray(170),
                icon_active: Color32::from_rgb(34, 34, 34),
                caption_track_bg: Color32::from_rgb(222, 215, 233),
                scroll_thumb: Color32::from_gray(150),
                scroll_thumb_hover: Color32::from_gray(130),
                vertical_scroll_thumb: Color32::from_gray(150),
                disabled_clip_bg: Color32::from_gray(190),
                in_out_shade: Color32::from_gray(185),
                tl_bg: Color32::from_rgb(210, 210, 210),
                tl_track_bg: Color32::from_rgb(222, 222, 222),
                tl_track_bg_alt: Color32::from_rgb(228, 228, 228),
                tl_header_bg: Color32::from_rgb(214, 214, 214),
                tl_ruler_bg: Color32::from_rgb(226, 226, 226),
                tl_ruler_text: Color32::from_rgb(80, 80, 80),
                ..dark
            },
        };
        t.maku_tint()
    }

    /// Mod: Maku Editor's backgrounds carry a little of the accent's pink: the window, panel, tab,
    /// field and timeline surfaces lean towards it (more red, a little blue, a touch less green),
    /// so the greys read warm without looking coloured. Plots, meters and audio controls keep
    /// their neutral greys.
    fn maku_tint(mut self) -> Self {
        let light = self.kind == ThemeKind::Light;
        let tint = |c: Color32| {
            let [r, g, b, _] = c.to_array();
            if light {
                Color32::from_rgb(r, g.saturating_sub(6), b.saturating_sub(3))
            } else {
                Color32::from_rgb(r.saturating_add(4), g.saturating_sub(1), b.saturating_add(2))
            }
        };
        for c in [
            &mut self.app_bg,
            &mut self.header_bg,
            &mut self.panel_bg,
            &mut self.tab_bg,
            &mut self.field_bg,
            &mut self.hover,
            &mut self.row_alt,
            &mut self.row_selected,
            &mut self.tl_bg,
            &mut self.tl_track_bg,
            &mut self.tl_track_bg_alt,
            &mut self.tl_header_bg,
            &mut self.tl_ruler_bg,
            &mut self.monitor_bg,
        ] {
            *c = tint(*c);
        }
        self
    }

    /// Mod: text and icons drawn on an accent fill: dark ink on a light accent (Maku's pink), white
    /// on a dark one, so labels on primary buttons keep their contrast.
    pub fn on_accent(&self) -> Color32 {
        let lin = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        let [r, g, b, _] = self.accent.to_array();
        let luminance = 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
        if luminance > 0.18 { Color32::from_rgb(0x1f, 0x10, 0x15) } else { Color32::WHITE }
    }

    /// Settings ▸ Appearance on top of a theme: the highlight colour (selections, primary buttons,
    /// the focus outline, the playhead, timecodes, drag values and track targeting) and accessible
    /// colour contrast (brighter secondary text and borders).
    pub fn with_appearance(mut self, highlight: Option<[u8; 3]>, accessible_contrast: bool) -> Self {
        if let Some([r, g, b]) = highlight {
            let c = Color32::from_rgb(r, g, b);
            // A highlight of the user's own also colours the theme's other blues: the same hue, as
            // much more or less saturated and bright as each of them is than the theme's highlight.
            // The theme's own highlight leaves them exactly as designed.
            if c != self.accent {
                let tint = |s: f32, v: f32| {
                    let mut h = egui::ecolor::HsvaGamma::from(c);
                    h.s = (h.s * s).clamp(0.0, 1.0);
                    h.v = (h.v * v).clamp(0.0, 1.0);
                    Color32::from(h)
                };
                self.focus = tint(0.92, 1.06);
                self.playhead = self.focus;
                self.timecode = tint(0.98, 1.09);
                self.hot_text = self.timecode;
                self.track_target = tint(1.0, 0.865);
            }
            let lift = |v: u8| v.saturating_add(16);
            self.accent = c;
            self.accent_hover = Color32::from_rgb(lift(r), lift(g), lift(b));
        }
        if accessible_contrast {
            if self.kind == ThemeKind::Light {
                self.text_dim = Color32::from_rgb(40, 40, 40);
                self.text_faint = Color32::from_rgb(80, 80, 80);
                self.field_border = Color32::from_rgb(110, 110, 110);
            } else {
                self.text_dim = self.text;
                self.text_faint = Color32::from_rgb(0xa8, 0xa8, 0xa8);
                self.tab_text = self.tab_text_active;
                self.field_border = Color32::from_rgb(0x6a, 0x6a, 0x6a);
                self.separator = Color32::from_rgb(0x50, 0x50, 0x50);
            }
        }
        self
    }

    /// Sync Maku's design tokens from `craft`'s live resolved theme tokens so every Maku-exclusive
    /// panel follows Darkest / Dark / Light, High Contrast, and custom highlight colors automatically.
    pub fn from_craft(ct: &craft_theme::Tokens) -> Self {
        let rgba = |c: craft_theme::Rgba| Color32::from_rgba_unmultiplied(c.0[0], c.0[1], c.0[2], c.0[3]);
        let lum = craft_theme::relative_luminance(ct.color.surface.panel);
        let kind = if lum > 0.35 {
            ThemeKind::Light
        } else if lum > 0.028 {
            ThemeKind::Medium
        } else {
            ThemeKind::Dark
        };
        let mut t = Self::for_kind(kind);
        let c = &ct.color;
        t.app_bg = rgba(c.surface.background);
        t.header_bg = rgba(c.surface.chrome);
        t.panel_bg = rgba(c.surface.panel);
        t.tab_bg = rgba(c.surface.chrome);
        t.tab_text = rgba(c.text.muted);
        t.tab_text_active = rgba(c.text.normal);
        t.focus = rgba(c.accent.solid);
        t.accent = rgba(c.accent.solid);
        t.accent_hover = rgba(c.accent.hover);
        t.text = rgba(c.text.normal);
        t.text_dim = rgba(c.text.muted);
        t.text_faint = rgba(c.text.faint);
        t.icon = rgba(c.text.muted);
        t.icon_active = rgba(c.text.normal);
        t.hover = rgba(c.state.hover);
        t.pressed = rgba(c.state.pressed);
        t.field_bg = rgba(c.surface.sunken);
        t.field_border = rgba(c.line.control_edge);
        t.separator = rgba(c.line.border);
        t.row_alt = rgba(c.state.stripe);
        t.row_selected = rgba(c.state.selected);
        t.hot_text = rgba(c.accent.text);
        t.pill_active_bg = rgba(c.state.selected);
        t.control_surface = rgba(c.surface.control);
        t.control_well = rgba(c.surface.sunken);
        t.control_border = rgba(c.line.control_edge);
        t.button_hover = rgba(c.state.hover);
        t.button_border = rgba(c.line.outline);
        t.plot_bg = rgba(c.surface.canvas);
        t.plot_grid = rgba(c.line.divider);
        t.plot_axis = rgba(c.line.border);
        t.tl_bg = rgba(c.surface.panel);
        t.tl_track_bg = rgba(c.surface.panel);
        t.tl_track_bg_alt = rgba(c.surface.panel);
        t.tl_header_bg = rgba(c.surface.panel);
        t.tl_ruler_bg = rgba(c.surface.chrome);
        t.playhead = rgba(c.accent.solid);
        t.track_target = rgba(c.accent.strong);
        t.monitor_bg = rgba(c.surface.panel);
        t.timecode = rgba(c.accent.text);
        t.danger = rgba(c.status.bad.solid);
        // Mod: sync 4 px base corner radius grid (1A: 4 / 8 / 12 px) from Craft's resolved theme.
        t.radius = ct.shape.radius.surface;
        t.radius_sm = ct.shape.radius.sm;
        t
    }

    /// Cached conversion from `craft`'s resolved [`UiTokens`] keyed on its content key.
    pub fn cached_from_craft(ctx: &egui::Context, key: u64, ct: &craft_theme::Tokens) -> Self {
        #[derive(Clone, Default)]
        struct TokensCache {
            entries: Vec<(u64, Tokens)>,
        }
        let id = egui::Id::unique("filmcraft.tokensCache");
        ctx.data_mut(|d| {
            let cache = d.get_temp_mut_or_default::<TokensCache>(id);
            if let Some(pos) = cache.entries.iter().position(|(k, _)| *k == key) {
                let entry = cache.entries[pos];
                if pos != 0 {
                    cache.entries.remove(pos);
                    cache.entries.insert(0, entry);
                }
                return entry.1;
            }
            let computed = Self::from_craft(ct);
            cache.entries.insert(0, (key, computed));
            cache.entries.truncate(16);
            computed
        })
    }

    /// Hash every token field without heap allocation.
    pub fn hash_into(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash as _;
        self.kind.hash(h);
        [
            self.app_bg,
            self.header_bg,
            self.panel_bg,
            self.tab_bg,
            self.tab_text,
            self.tab_text_active,
            self.focus,
            self.accent,
            self.accent_hover,
            self.text,
            self.text_dim,
            self.text_faint,
            self.icon,
            self.icon_active,
            self.hover,
            self.pressed,
            self.field_bg,
            self.field_border,
            self.separator,
            self.row_alt,
            self.row_selected,
            self.hot_text,
            self.pill_active_bg,
            self.clip_bar_bg,
            self.control_surface,
            self.control_well,
            self.control_border,
            self.control_handle_bg,
            self.control_handle,
            self.control_handle_dim,
            self.plot_bg,
            self.plot_grid,
            self.plot_axis,
            self.plot_handle,
            self.plot_handle_dim,
            self.meter_bg,
            self.meter_readout_bg,
            self.meter_clip_off,
            self.panner_bg,
            self.panner_border,
            self.panner_speaker,
            self.fader_knob,
            self.eq_track,
            self.eq_tick,
            self.eq_knob,
            self.eq_knob_active,
            self.eq_node,
            self.eq_node_off,
            self.crossover_handle,
            self.keyframe_plot_bg,
            self.keyframe_plot_grid,
            self.keyframe_plot_axis,
            self.keyframe_handle,
            self.switch_fill,
            self.switch_knob,
            self.switch_border,
            self.slider_disabled_track,
            self.slider_disabled_knob,
            self.button_hover,
            self.button_border,
            self.caption_track_bg,
            self.scroll_thumb,
            self.scroll_thumb_hover,
            self.vertical_scroll_thumb,
            self.disabled_clip_bg,
            self.tl_bg,
            self.tl_track_bg,
            self.tl_track_bg_alt,
            self.tl_header_bg,
            self.tl_ruler_bg,
            self.tl_ruler_tick,
            self.tl_ruler_text,
            self.playhead,
            self.track_target,
            self.in_out_shade,
            self.clip_selected_border,
            self.render_red,
            self.render_yellow,
            self.render_green,
            self.monitor_bg,
            self.timecode,
            self.danger,
        ]
        .hash(h);
        [self.radius.to_bits(), self.radius_sm.to_bits(), self.gap.to_bits(), self.tab_h.to_bits()].hash(h);
    }

    /// Mono font for timecode.
    pub fn mono(size: f32) -> FontId {
        FontId::new(size, FontFamily::Monospace)
    }
    pub fn ui(size: f32) -> FontId {
        FontId::new(size, FontFamily::Proportional)
    }
    pub fn semibold(size: f32) -> FontId {
        FontId::new(size, FontFamily::Name("semibold".into()))
    }
    /// The big blue timecode over the timeline and under the monitors: regular weight, as in
    /// Premiere (Premiere's reads 10 px tall and 76 px wide for 00:00:16:05 at 1x).
    pub fn timecode() -> FontId {
        FontId::new(16.0, FontFamily::Proportional)
    }
}

/// How long egui's fades and slides take (menus, collapsing sections, tooltips); 0 when
/// Settings ▸ Appearance ▸ "Animate zoom, scrolling and menus" is off (#2325).
pub const ANIMATION_TIME: f32 = 0.12;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_theme_has_light_chrome_and_plot_surfaces() {
        let dark = Tokens::for_kind(ThemeKind::Dark);
        let light = Tokens::for_kind(ThemeKind::Light);
        let luminance = |c: Color32| u16::from(c.r()) + u16::from(c.g()) + u16::from(c.b());

        for (name, dark_surface, light_surface) in [
            ("active pill", dark.pill_active_bg, light.pill_active_bg),
            ("clip bar", dark.clip_bar_bg, light.clip_bar_bg),
            ("control surface", dark.control_surface, light.control_surface),
            ("control well", dark.control_well, light.control_well),
            ("plot", dark.plot_bg, light.plot_bg),
            ("keyframe plot", dark.keyframe_plot_bg, light.keyframe_plot_bg),
            ("panner", dark.panner_bg, light.panner_bg),
            ("caption lane", dark.caption_track_bg, light.caption_track_bg),
            ("active toggle", dark.pressed, light.pressed),
            ("meter", dark.meter_bg, light.meter_bg),
            ("meter readout", dark.meter_readout_bg, light.meter_readout_bg),
        ] {
            assert!(luminance(light_surface) > luminance(dark_surface), "{name} did not adapt to Light");
        }
        assert!(luminance(light.control_handle) < luminance(light.control_handle_bg));
        assert!(luminance(light.plot_handle) < luminance(light.plot_bg));
        assert!(luminance(light.icon_active) < luminance(light.pressed));
        assert_eq!(Tokens::for_kind(ThemeKind::Medium).plot_bg, dark.plot_bg, "Medium keeps the established dark plot treatment");
    }

    #[test]
    fn from_craft_adapts_dark_and_light_tokens() {
        let themes = craft_theme::builtins();
        let def = themes.iter().find(|d| d.id.as_str() == "craft.pro").unwrap_or(&themes[0]);
        let app = craft_theme::AppId::parse("filmcraft").ok();
        let dark_ct = craft_theme::resolve(
            def,
            craft_theme::Appearance {
                mode: craft_theme::Mode::Dark,
                contrast: craft_theme::Contrast::Standard,
                size: craft_theme::Size::Compact,
                text_size: craft_theme::TextSize::default(),
                reduced_motion: false,
            },
            app.as_ref(),
        )
        .tokens;
        let light_ct = craft_theme::resolve(
            def,
            craft_theme::Appearance {
                mode: craft_theme::Mode::Light,
                contrast: craft_theme::Contrast::Standard,
                size: craft_theme::Size::Compact,
                text_size: craft_theme::TextSize::default(),
                reduced_motion: false,
            },
            app.as_ref(),
        )
        .tokens;
        assert_ne!(Tokens::from_craft(&dark_ct).kind, ThemeKind::Light);
        assert_eq!(Tokens::from_craft(&light_ct).kind, ThemeKind::Light);
    }
}
