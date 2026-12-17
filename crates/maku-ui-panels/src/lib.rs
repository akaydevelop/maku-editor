//! Maku Editor's self-contained native egui panels and durable panel store.
//!
//! Kept independent of `craft-ui` and `filmcraft-ui-egui` so Maku's own panels compile against a
//! narrow [`MakuPanelHost`] trait boundary and stay isolated from upstream `ui-egui` churn.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable))]

use std::path::Path;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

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
/// i18n tests scan every `tl!` literal in this crate alongside `filmcraft-ui-egui`.
macro_rules! tl {
    ($s:literal) => {
        $crate::t($s)
    };
}

/// A translated template with `{name}` placeholders filled in, for text that `format!` would build.
/// After the template literal come the values: `n = count`, or just `gain` for a variable of the
/// same name. Values are formatted with `Display`; the translation may reorder placeholders.
macro_rules! tlf {
    (@v $k:ident = $v:expr) => {
        $v
    };
    (@v $k:ident) => {
        $k
    };
    ($s:literal $(, $k:ident $(= $v:expr)?)* $(,)?) => {
        craft_i18n::fmt(tl!($s), &[$((stringify!($k), ToString::to_string(&tlf!(@v $k $(= $v)?)).as_str())),*])
    };
}

/// Give an egui widget a spoken name for screen readers and automation.
pub fn accessible_name(r: egui::Response, label: &str) -> egui::Response {
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Unknown, true, label));
    r
}

/// A keyframe selected in the Effect Controls keyframe lane: clip, effect index, parameter (of an
/// effect mask when `mask` is set) and the keyframe's media time. The panel drops references that
/// no longer match a keyframe (deleted, moved, another clip selected).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyframeRef {
    pub clip: u64,
    pub effect: usize,
    pub param: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<usize>,
    pub time: filmcraft_time::Tick,
}

/// Host bridge implemented by the main egui shell (`FilmcraftApp`) for Maku's self-contained panels.
pub trait MakuPanelHost {
    fn session(&self) -> &filmcraft_engine::Session;
    fn session_mut(&mut self) -> &mut filmcraft_engine::Session;
    fn tokens(&self) -> filmcraft_ui_theme::theme::Tokens;
    fn auto_mut(&mut self) -> &mut filmcraft_ui_theme::automation::Registry;
    fn set_status(&mut self, status: String);
    fn keyframe_selection(&self) -> &[KeyframeRef];
    fn invoke_menu(&mut self, ctx: &egui::Context, id: &str, params: serde_json::Value) -> Result<serde_json::Value, String>;
    fn open_settings(&mut self, page: &str);
    fn open_url(&mut self, ctx: &egui::Context, url: &str);
    fn open_path(&mut self, ctx: &egui::Context, path: &Path) -> Result<(), String>;
    fn run_heavy_status(
        &mut self,
        id: &str,
        params: serde_json::Value,
        on_done: Box<dyn FnOnce(&Result<serde_json::Value, String>) -> String>,
    ) -> Result<serde_json::Value, String>;
}

pub mod anchor;
pub mod auto_organize;
pub mod curves;
pub mod custom_colors;
pub mod cutflow;
pub mod dialogue_leveler;
pub mod downflow;
pub mod multicam;
pub mod notebook;
pub mod palette_manager;
pub mod panel_store;
pub mod quick_tools;
pub mod voiceover;
