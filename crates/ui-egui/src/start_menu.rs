//! Mod: the Start menu entry (the applications menu on Linux) for a portable copy.
//!
//! A portable zip is not an installed app, so the operating system and tools that allow apps by
//! name (remote access, the taskbar's grouping) do not know it. `app.addToStartMenu` makes a
//! shortcut named "Maku Editor" that points at the running program; `app.removeFromStartMenu`
//! takes it away. The desktop host does the work ([`Host`]); this module is the commands, the
//! one-time offer on the first start of a copy that has no entry, and the state the Settings page
//! shows.
//!
//! The offer is a small notice, never a modal dialog. Automation ids: `startMenuOffer`,
//! `startMenuOffer.add`, `startMenuOffer.dismiss`.

use serde_json::{Value, json};

use crate::FilmcraftApp;

/// Where this copy stands with the entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// This system or this kind of install (a package, a sandbox) has nothing to add.
    Unsupported,
    /// No entry yet.
    NotAdded,
    /// An entry points at this program.
    Added,
    /// An entry exists but points at another copy of the program (the folder was moved).
    Moved,
}

impl Status {
    /// The word automation reports.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Unsupported => "unsupported",
            Status::NotAdded => "notAdded",
            Status::Added => "added",
            Status::Moved => "moved",
        }
    }
}

/// What the desktop host provides.
pub struct Host {
    pub status: Box<dyn Fn() -> Status>,
    /// Create the entry, or point an existing one at this program.
    pub add: Box<dyn FnMut() -> Result<Status, String>>,
    pub remove: Box<dyn FnMut() -> Result<Status, String>>,
    /// Whether to show the one-time first-start offer (release builds only, not dev builds).
    pub offer_on_first_start: bool,
    /// Optional `.fcproj` project file association (Windows per-user `HKCU\Software\Classes`).
    pub fcproj_status: Option<Box<dyn Fn() -> Status>>,
    pub fcproj_register: Option<Box<dyn FnMut() -> Result<Status, String>>>,
    pub fcproj_unregister: Option<Box<dyn FnMut() -> Result<Status, String>>>,
}

#[derive(Default)]
pub(crate) struct State {
    checked: bool,
    offer: bool,
}

/// The status as the host reports it now (`Unsupported` without a host).
pub(crate) fn status(app: &FilmcraftApp) -> Status {
    app.hooks.start_menu.as_ref().map_or(Status::Unsupported, |host| (host.status)())
}

/// The `.fcproj` file-association status as the host reports it (`Unsupported` if unavailable).
pub(crate) fn fcproj_status(app: &FilmcraftApp) -> Status {
    app.hooks.start_menu.as_ref().and_then(|host| host.fcproj_status.as_ref()).map_or(Status::Unsupported, |f| f())
}

/// `app.addToStartMenu` / `app.removeFromStartMenu` / `app.registerFileAssociation` / `app.unregisterFileAssociation`.
pub(crate) fn run(app: &mut FilmcraftApp, id: &str) -> Result<Value, String> {
    if id == "app.registerFileAssociation" || id == "app.unregisterFileAssociation" {
        let reg = id == "app.registerFileAssociation";
        let host = app.hooks.start_menu.as_mut().ok_or_else(|| tl!("This build cannot register .fcproj files.").to_string())?;
        let status = if reg {
            let f = host.fcproj_register.as_mut().ok_or_else(|| tl!("This build cannot register .fcproj files.").to_string())?;
            f()?
        } else {
            let f = host.fcproj_unregister.as_mut().ok_or_else(|| tl!("This build cannot register .fcproj files.").to_string())?;
            f()?
        };
        app.ui.status = if reg {
            tl!(".fcproj files are now associated with Maku Editor.").into()
        } else {
            tl!(".fcproj file association was removed.").into()
        };
        return Ok(json!({"status": status.as_str()}));
    }
    let adding = id == "app.addToStartMenu";
    let host = app.hooks.start_menu.as_mut().ok_or_else(|| tl!("This build cannot add itself to the Start menu.").to_string())?;
    let status = if adding { (host.add)()? } else { (host.remove)()? };
    app.ui.status = if adding { tl!("Maku Editor is in the Start menu.").into() } else { tl!("Maku Editor was removed from the Start menu.").into() };
    if adding {
        answer_offer(app);
    }
    Ok(json!({"status": status.as_str()}))
}

/// The offer is answered: it is not made again.
fn answer_offer(app: &mut FilmcraftApp) {
    app.start_menu.offer = false;
    if !app.session.prefs.general.start_menu_offer_answered {
        let mut next = app.session.prefs.clone();
        next.general.start_menu_offer_answered = true;
        if let Err(e) = app.session.set_prefs(next) {
            log::warn!("could not remember the Start menu answer: {e}");
        }
    }
}

/// Decide once, on the first real pass, whether to offer the entry.
pub(crate) fn check_offer(app: &mut FilmcraftApp) {
    if app.start_menu.checked {
        return;
    }
    app.start_menu.checked = true;
    // never for a dev build, never for a session an agent started (`--control`), and not again once answered
    if !app.hooks.start_menu.as_ref().is_some_and(|h| h.offer_on_first_start)
        || app.control_status.is_some()
        || app.control_input_only
        || app.session.prefs.general.start_menu_offer_answered
    {
        return;
    }
    app.start_menu.offer = matches!(status(app), Status::NotAdded | Status::Moved);
}

/// Draw the offer (bottom right, above the status bar) until it is answered.
pub(crate) fn show_offer(app: &mut FilmcraftApp, ctx: &egui::Context) {
    if !app.start_menu.offer {
        return;
    }
    let title = tl!("Add Maku Editor to the Start menu?");
    let (mut add, mut dismiss) = (false, false);
    let shown =
        egui::Window::new("start-menu-offer").title_bar(false).collapsible(false).resizable(false).anchor(egui::Align2::RIGHT_BOTTOM, [-12.0, -32.0]).show(
            ctx,
            |ui| {
                ui.set_max_width(360.0);
                let heading = ui.label(egui::RichText::new(title).strong());
                ctx.accesskit_node_builder(heading.id, |node| node.set_live(egui::accesskit::Live::Polite));
                ui.label(tl!("Apps that allow programs by name, and the taskbar, can then find it."));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let label = tl!("Add to Start menu");
                    let a = ui.button(label);
                    app.auto.add_response("startMenuOffer.add", &a, label);
                    add = a.clicked();
                    let label = tl!("Not now");
                    let n = ui.button(label);
                    app.auto.add_response("startMenuOffer.dismiss", &n, label);
                    dismiss = n.clicked();
                });
            },
        );
    if let Some(shown) = shown {
        app.auto.add("startMenuOffer", shown.response.rect, title);
    }
    if add {
        if let Err(e) = run(app, "app.addToStartMenu") {
            app.ui.status = e;
            app.start_menu.offer = false;
        }
    } else if dismiss {
        answer_offer(app);
    }
}
