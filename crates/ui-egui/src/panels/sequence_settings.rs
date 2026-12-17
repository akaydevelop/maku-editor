//! Open Sequence Settings and New Sequence from the editor shell.

use craft::ui::patterns::form_dialogs::{HostedParamDialog, ParamResult};
use filmcraft_project::SequenceSettings;
use maku_ui_dialogs::sequence_settings::Owner;

use super::command_forms::{self, Accepted, FormOwner};
use crate::FilmcraftApp;

struct SequenceOwner(Owner);

impl FormOwner for SequenceOwner {
    fn edited(&mut self, _app: &mut FilmcraftApp, form: &mut HostedParamDialog, keys: &[String]) {
        self.0.edited(form, keys);
    }

    fn accept(&mut self, app: &mut FilmcraftApp, _: &egui::Context, result: &ParamResult) -> Accepted {
        match self.0.accept(&mut app.session, result) {
            Ok(()) => Accepted::Close,
            Err(error) => Accepted::Refused(error),
        }
    }
}

fn make_form(app: &mut FilmcraftApp, ctx: &egui::Context, cur: SequenceSettings, name: String, bin: Option<u64>, new_sequence: bool) {
    let (form, owner) = maku_ui_dialogs::sequence_settings::form(ctx, &app.session, cur, name, bin, new_sequence);
    let _ = command_forms::open(app, ctx, form, Box::new(SequenceOwner(owner)));
}

/// Open settings for the active sequence.
pub fn open(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let Some(sequence) = app.session.active_sequence() else { return };
    let cur = sequence.settings.clone();
    let name = app.session.state.active_sequence.and_then(|id| app.session.project.item(id)).map(|i| i.name.clone()).unwrap_or_default();
    make_form(app, ctx, cur, name, None, false)
}
/// Open the new sequence form in the selected bin.
pub fn open_new(app: &mut FilmcraftApp, ctx: &egui::Context, bin: Option<Option<u64>>) {
    let name = format!("Sequence {:02}", app.session.project.sequences().count() + 1);
    let bin = bin.unwrap_or_else(|| crate::panels::project::shown_bin(app));
    make_form(app, ctx, SequenceSettings::default(), name, bin, true)
}
