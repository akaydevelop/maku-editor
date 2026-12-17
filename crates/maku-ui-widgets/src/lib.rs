//! Shared egui controls for Maku Editor.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable))]

use std::sync::OnceLock;

static TRANSLATOR: OnceLock<for<'a> fn(&'a str) -> &'a str> = OnceLock::new();

/// Install the host UI's translator function (called once at app startup).
pub fn set_translator(f: for<'a> fn(&'a str) -> &'a str) {
    let _ = TRANSLATOR.set(f);
}

/// Translate `text` through the installed translator, falling back to `text` itself.
pub fn t(text: &str) -> &str {
    TRANSLATOR.get().map_or(text, |f| f(text))
}

/// A literal UI string in the language the interface is drawn in. Only literals: the
/// shell scans these literals for translation coverage.
macro_rules! tl {
    ($s:literal) => {
        $crate::t($s)
    };
}

pub mod color_picker;
pub mod time_display;

/// Give an egui widget a spoken name for screen readers and automation.
pub fn accessible_name(r: egui::Response, label: &str) -> egui::Response {
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Unknown, true, label));
    r
}

/// Mod: frosted-glass backdrop (a Gaussian-blurred, smoothly vignetted, dimmed still of the window,
/// see [`filmcraft_ui_theme::backdrop`]), painted strictly behind modal popup dialogs (never behind right-click
/// context menus or hamburger menus).
pub fn paint_modal_backdrop(painter: &egui::Painter, screen: egui::Rect, alpha_mul: f32) {
    let k = alpha_mul.clamp(0.0, 1.0);
    let _ = filmcraft_ui_theme::backdrop::paint(painter, screen, k);
}

/// Opacity of the shade behind modal dialogs.
pub const MODAL_SHADE: u8 = 100;
