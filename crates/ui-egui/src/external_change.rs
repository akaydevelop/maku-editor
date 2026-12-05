//! Mod: "<project> was changed by another program." with Reload / Keep my version.
//!
//! An agent that works through the headless CLI saves the project file under the open window.
//! About once a second the app compares the file's size and modification time with the stamp the
//! session took when it last wrote or read the file (`Session::disk_stamp`; our own saves update
//! it, so they never prompt). A difference shows a notice that does not block the window:
//! Reload runs `file.reloadFromDisk`, Keep my version remembers that stamp so the same outside
//! version is not offered again. Reloading replaces the open project, so unsaved changes are lost
//! and the notice says so.
//!
//! Automation ids: `externalChange` (the notice), `externalChange.reload`, `externalChange.keep`.

use filmcraft_engine::DiskStamp;
use serde_json::json;

use crate::FilmcraftApp;

/// How often the file is looked at. Just over a second: an idle window wakes this rarely.
const POLL_SECONDS: f64 = 1.25;

/// What the window knows about the open file's changes.
#[derive(Default)]
pub(crate) struct State {
    next_poll: f64,
    /// The outside version waiting for an answer.
    pending: Option<DiskStamp>,
    /// The outside version the user chose to ignore.
    kept: Option<DiskStamp>,
    /// The notice has been given keyboard focus once.
    focused: bool,
}

impl FilmcraftApp {
    /// Look at the project file now (the poll runs this about once a second). Returns whether an
    /// outside change is waiting for an answer.
    pub fn check_external_change(&mut self) -> bool {
        let state = &mut self.external_change;
        let Some(path) = self.session.path.as_deref() else {
            *state = State::default();
            return false;
        };
        let Some(now) = DiskStamp::of(path) else { return state.pending.is_some() };
        match self.session.disk_stamp {
            // nothing known yet (a recovered project): start from what is there
            None => {
                self.session.disk_stamp = Some(now);
                state.pending = None;
            }
            Some(known) if known == now => state.pending = None,
            Some(_) if state.kept == Some(now) => state.pending = None,
            Some(_) => {
                if state.pending != Some(now) {
                    state.focused = false;
                }
                state.pending = Some(now);
            }
        }
        state.pending.is_some()
    }

    /// Whether the "changed by another program" notice is showing.
    pub fn external_change_pending(&self) -> bool {
        self.external_change.pending.is_some()
    }

    /// Keep my version: ignore this outside version.
    pub fn keep_my_version(&mut self) {
        self.external_change.kept = self.external_change.pending.take();
    }
}

/// Poll on the timer; called once per real UI pass.
pub(crate) fn poll(app: &mut FilmcraftApp, ctx: &egui::Context) {
    if app.session.path.is_none() {
        app.external_change = State::default();
        return;
    }
    let now = ctx.input(|i| i.time);
    if now >= app.external_change.next_poll {
        app.external_change.next_poll = now + POLL_SECONDS;
        app.check_external_change();
    }
    ctx.request_repaint_after(std::time::Duration::from_secs_f64(POLL_SECONDS));
}

pub(crate) fn show(app: &mut FilmcraftApp, ctx: &egui::Context) {
    if app.external_change.pending.is_none() {
        return;
    }
    let name = app.session.path.as_deref().and_then(|p| std::path::Path::new(p).file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let title = tlf!("{name} was changed by another program.", name = name);
    let detail = if app.session.is_dirty() {
        tl!("Reloading loads the new version and discards your unsaved changes.")
    } else {
        tl!("Reload to see the new version, or keep working on yours.")
    };
    let (mut reload, mut keep) = (false, false);
    let shown =
        egui::Window::new("external-change").title_bar(false).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_BOTTOM, [0.0, -40.0]).show(
            ctx,
            |ui| {
                ui.set_max_width(420.0);
                let heading = ui.label(egui::RichText::new(&title).strong());
                // a live region: a screen reader reads the notice when it appears
                ctx.accesskit_node_builder(heading.id, |node| node.set_live(egui::accesskit::Live::Polite));
                ui.label(detail);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let label = tl!("Reload");
                    let r = ui.button(label);
                    app.auto.add_response("externalChange.reload", &r, label);
                    if !app.external_change.focused && ctx.memory(|m| m.focused().is_none()) {
                        // only when nothing else has the keyboard: never take it from a text field
                        r.request_focus();
                        app.external_change.focused = true;
                    }
                    reload = r.clicked();
                    let label = tl!("Keep my version");
                    let k = ui.button(label);
                    app.auto.add_response("externalChange.keep", &k, label);
                    keep = k.clicked();
                });
            },
        );
    if let Some(shown) = shown {
        app.auto.add("externalChange", shown.response.rect, &title);
    }
    if reload {
        match crate::menus::invoke_command(app, ctx, "file.reloadFromDisk", json!({})) {
            Ok(_) => app.ui.status = tlf!("Reloaded {name} from disk.", name = name),
            Err(e) => app.ui.status = e,
        }
        app.external_change.pending = None;
    } else if keep {
        app.keep_my_version();
    }
}
