//! Connect the panel poll to the editor dock.

pub use maku_ui_panels::cutflow::*;

pub fn poll(app: &mut crate::FilmcraftApp, ctx: &egui::Context) {
    if app.ui.dock.contains(&crate::dock::PanelKind::Cutflow) {
        maku_ui_panels::cutflow::poll(app, ctx);
    }
}
