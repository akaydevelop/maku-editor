//! Command dialogs for Maku Editor.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable))]

use maku_ui_widgets::t;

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

pub mod clip_dialogs;
pub mod command_forms;
pub mod info_dialogs;
pub mod media_dialogs;
pub mod menu_dialogs;
pub mod save_prompts;
pub mod sequence_settings;
