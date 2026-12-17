//! Editor integration for the palette manager panel.

use crate::{
    FilmcraftApp,
    widgets::color_picker::{self, ColorEditorEvent, HostedColorEditor},
};

pub use maku_ui_panels::palette_manager::PaletteManagerDialog;

pub fn open(app: &mut FilmcraftApp, ctx: &egui::Context) {
    maku_ui_panels::palette_manager::open(&app.session, &super::dialogs::host(ctx), app.color_panel.layout());
}

pub(crate) fn poll(app: &mut FilmcraftApp, ctx: &egui::Context) {
    maku_ui_panels::palette_manager::poll(&mut app.session, ctx, &super::dialogs::host(ctx));
}

impl HostedColorEditor for PaletteManagerDialog {
    fn poll(&mut self, app: &mut FilmcraftApp, _: &mut egui::Ui) -> Option<ColorEditorEvent> {
        self.poll_panel(app.color_panel.layout(), || color_picker::take_panel_color(app))
    }

    fn panel_failed(&mut self, error: &str) {
        self.panel_failed(error);
    }
}
