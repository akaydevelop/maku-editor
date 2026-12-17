//! Editor integration for the custom colors panel.

use crate::{
    FilmcraftApp,
    widgets::color_picker::{self, ColorEditorEvent, HostedColorEditor},
};

pub use maku_ui_panels::custom_colors::{AddCustomColorDialog, ColorFor};

pub fn available(app: &FilmcraftApp) -> Vec<filmcraft_project::HexColor> {
    maku_ui_panels::custom_colors::available(&app.session)
}

pub fn name(app: &FilmcraftApp, color: filmcraft_project::HexColor) -> String {
    maku_ui_panels::custom_colors::name(&app.session, color)
}

pub(crate) fn items(app: &FilmcraftApp, params: &serde_json::Value, prefix: &str) -> Vec<craft::menu::Node> {
    maku_ui_panels::custom_colors::items(&app.session, params, prefix)
}

pub(crate) fn open_add(app: &mut FilmcraftApp, ctx: &egui::Context, for_: ColorFor) -> Result<serde_json::Value, String> {
    let parent = match &for_ {
        ColorFor::Marker(id) => Some(*id),
        ColorFor::Label(_) => None,
    };
    let host = super::dialogs::host(ctx);
    // A marker's editor starts from the colour its dialog shows: its custom colour, else its label's.
    let seed = parent
        .and_then(|id| host.with(|h| h.get_by_id::<craft::timeline::ui::MarkerDialog>(id).map(|d| (d.draft_value().custom, d.draft_value().color))))
        .and_then(|(custom, color)| custom.or_else(|| super::labels::label_of(color).map(|label| app.session.prefs.labels.rgb(label))))
        .unwrap_or([128, 128, 128]);
    maku_ui_panels::custom_colors::open_add(&app.session, &host, for_, seed, app.color_panel.layout())
}

pub(crate) fn poll(app: &mut FilmcraftApp, ctx: &egui::Context) {
    maku_ui_panels::custom_colors::poll(&mut app.session, ctx, &super::dialogs::host(ctx));
}

impl HostedColorEditor for AddCustomColorDialog {
    fn poll(&mut self, app: &mut FilmcraftApp, _: &mut egui::Ui) -> Option<ColorEditorEvent> {
        self.poll_panel(app.color_panel.layout(), || color_picker::take_panel_color(app))
    }

    fn panel_failed(&mut self, error: &str) {
        self.panel_failed(error);
    }
}
