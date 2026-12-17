//! App-side driver that lends the system colour panel to hosted colour editors.

use std::any::Any;

use craft::color_ui::ui::PickedColor;
use craft::ui::runtime::windows::WindowHost;

use crate::FilmcraftApp;
pub use maku_ui_widgets::color_picker::*;

/// A hosted dialog that edits a colour with [`show`] and `panel: None`.
///
/// [`poll_hosted`] calls `poll` once per pass on the top dialog when it is one of these, after the dialog's own pass.
/// `poll` returns the event the dialog kept from that pass, if any; with none, it applies
/// [`take_panel_color`] to its colour when that differs (a colour the user chose in the panel), so the user's own
/// edit of a pass always wins over the panel's reading. `poll` runs inside the dialog host's lock: it reaches the app
/// through `app`, never through the dialog host.
pub(crate) trait HostedColorEditor {
    fn poll(&mut self, app: &mut FilmcraftApp, ui: &mut egui::Ui) -> Option<ColorEditorEvent>;

    /// The system panel could not open or stopped answering with `error`: an editor that can falls back to its
    /// inline picker and says why, as production's did.
    fn panel_failed(&mut self, _error: &str) {}
}

/// The colour the app-held panel reported this pass for the editor [`poll_hosted`] is polling.
pub(crate) fn take_panel_color(app: &mut FilmcraftApp) -> Option<PickedColor> {
    app.hosted_color_panel.color.take()
}

/// The hosted editor that owns the app-held panel.
#[derive(Default)]
pub(crate) struct HostedPanel {
    /// The dialog whose Choose press opened the panel.
    owner: Option<egui::Id>,
    /// The panel's reading of this pass, until the owner's `poll` takes it.
    color: Option<PickedColor>,
}

fn hosted_editor(dialog: &mut dyn Any) -> Option<&mut dyn HostedColorEditor> {
    use crate::panels::{command_forms::ColorEditor, custom_colors::AddCustomColorDialog, palette_manager::PaletteManagerDialog};

    if dialog.is::<ColorEditor>() {
        return dialog.downcast_mut::<ColorEditor>().map(|editor| editor as &mut dyn HostedColorEditor);
    }
    if dialog.is::<AddCustomColorDialog>() {
        return dialog.downcast_mut::<AddCustomColorDialog>().map(|editor| editor as &mut dyn HostedColorEditor);
    }
    dialog.downcast_mut::<PaletteManagerDialog>().map(|editor| editor as &mut dyn HostedColorEditor)
}

fn close_panel(app: &mut FilmcraftApp) {
    if let Some(panel) = app.color_panel_slot.as_mut() {
        panel.close();
    }
    app.hosted_color_panel.owner = None;
}

/// Syncs the top hosted colour editor and the app-held panel, once per pass: the editor's Choose press opens the
/// panel from `app.color_panel`, its edits set the open panel, the panel's colour goes back to it, and the panel
/// closes when its editor is no longer the top dialog. A failure shows in the status bar.
pub(crate) fn poll_hosted(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    let dialogs = crate::panels::dialogs::host(ui.ctx());
    let failed = dialogs.with(|host| {
        let top = host.stack().top();
        let editor = top.and_then(|id| Some((id, hosted_editor(host.get_dyn_mut(id)?)?)));
        sync(app, ui, editor)
    });
    if let Err(error) = failed {
        app.ui.status = tlf!("System color picker unavailable: {error}", error);
    }
}

fn sync(app: &mut FilmcraftApp, ui: &mut egui::Ui, editor: Option<(egui::Id, &mut dyn HostedColorEditor)>) -> Result<(), String> {
    let Some((id, editor)) = editor else {
        close_panel(app);
        return Ok(());
    };
    if app.hosted_color_panel.owner.is_some_and(|owner| owner != id) {
        close_panel(app);
    }
    if matches!(app.color_panel, ColorPanelSource::Off) {
        app.color_panel_slot = None;
        app.hosted_color_panel.owner = None;
    }
    let mut failed = Ok(());
    if app.hosted_color_panel.owner == Some(id)
        && let Some(reading) = app.color_panel_slot.as_ref().and_then(|panel| panel.poll(ui.ctx()))
    {
        match reading {
            Ok(state) => {
                app.hosted_color_panel.color = state.color.map(picked);
                // A panel hidden while the app is inactive keeps its session; Choose Color brings it back.
                if !state.open && (state.color.is_none() || WindowHost::of(ui.ctx()).shell().window.active) {
                    close_panel(app);
                }
            }
            Err(error) => {
                close_panel(app);
                editor.panel_failed(&error);
                failed = Err(error);
            }
        }
    }
    let event = editor.poll(app, ui);
    app.hosted_color_panel.color = None;
    match event {
        Some(ColorEditorEvent::Choose(color)) => {
            // The source can change between openings (`ui.set colorPanel`), so each opening takes a fresh slot.
            close_panel(app);
            app.color_panel_slot = app.color_panel.slot();
            if let Some(panel) = app.color_panel_slot.as_mut() {
                if let Err(error) = panel.open(bytes(color)) {
                    editor.panel_failed(&error);
                    return Err(error);
                }
                app.hosted_color_panel.owner = Some(id);
            }
        }
        Some(ColorEditorEvent::Values(color)) => {
            if app.hosted_color_panel.owner == Some(id)
                && let Some(panel) = app.color_panel_slot.as_ref()
                && let Err(error) = panel.set(bytes(color))
            {
                close_panel(app);
                editor.panel_failed(&error);
                failed = Err(error);
            }
        }
        Some(ColorEditorEvent::Done) => close_panel(app),
        None => {}
    }
    failed
}
