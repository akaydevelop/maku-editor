//! Connect the panel poll to the editor dock.

pub use maku_ui_panels::downflow::*;

pub fn poll(app: &mut crate::FilmcraftApp, ctx: &egui::Context) {
    if app.ui.dock.contains(&crate::dock::PanelKind::DownFlow) {
        maku_ui_panels::downflow::poll(app, ctx);
    }
}
