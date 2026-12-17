//! Display format controls for the editor's current sequence.

use filmcraft_time::TimeDisplay;

use crate::FilmcraftApp;

pub fn current(app: &FilmcraftApp) -> TimeDisplay {
    maku_ui_widgets::time_display::current(&app.session)
}

pub fn menu(app: &mut FilmcraftApp, ui: &mut egui::Ui, field: &egui::Response, key: &str) {
    maku_ui_widgets::time_display::menu(&mut app.session, &mut app.ui.status, ui, field, key);
}
