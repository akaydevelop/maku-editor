//! Docking, Menus, Workspaces, Settings, Dialogs, and Startup UI integration tests.

#[path = "it/support.rs"]
mod support;

#[path = "it/browser_files_ui.rs"]
mod browser_files_ui;
#[path = "it/dialog_buttons_ui.rs"]
mod dialog_buttons_ui;
#[path = "it/engine_toast_ui.rs"]
mod engine_toast_ui;
// Mod: upstream `panels::home` (`home.file.*`, `home.recent.*`) was replaced by `panels::import_mode`
// in Maku; gate upstream-Home-only tests behind `upstream-home-tests`.
#[cfg(feature = "upstream-home-tests")]
#[path = "it/home_ui.rs"]
mod home_ui;
#[path = "it/interface_zoom_ui.rs"]
mod interface_zoom_ui;
#[path = "it/keyboard_ui.rs"]
mod keyboard_ui;
#[path = "it/menus_ui.rs"]
mod menus_ui;
#[path = "it/native_dialogs_ui.rs"]
mod native_dialogs_ui;
#[path = "it/native_windows_ui.rs"]
mod native_windows_ui;
// Mod: `home_s_card_creates_a_project_that_is_already_saved` and
// `unsaved_changes_are_asked_about_before_anything_is_created` inside `new_project_ui.rs` depend on
// upstream `panels::home` (`home.file.newProject`) and are gated by `upstream-home-tests`.
#[path = "it/new_project_ui.rs"]
mod new_project_ui;
#[path = "it/notice_ui.rs"]
mod notice_ui;
// Mod: `home_recent_*`, `home_open_project_*`, and `home_s_*` inside `open_project_prompt_ui.rs`
// depend on upstream `panels::home` (`home.file.*`, `home.recent.*`) and are gated by
// `upstream-home-tests`.
#[path = "it/open_project_prompt_ui.rs"]
mod open_project_prompt_ui;
#[path = "it/os_requests_ui.rs"]
mod os_requests_ui;
#[path = "it/panels_ui.rs"]
mod panels_ui;
#[path = "it/scripted.rs"]
mod scripted;
#[path = "it/settings_menus_ui.rs"]
mod settings_menus_ui;
#[path = "it/settings_ui.rs"]
mod settings_ui;
#[path = "it/shared_docking_ui.rs"]
mod shared_docking_ui;
#[path = "it/status_bar_ui.rs"]
mod status_bar_ui;
#[path = "it/ui_control_input.rs"]
mod ui_control_input;
#[path = "it/ui_keyboard_focus.rs"]
mod ui_keyboard_focus;
#[path = "it/workspaces_ui.rs"]
mod workspaces_ui;
