//! Mod: Settings ▸ General ▸ "Let agents control this window".
//!
//! With the setting on, the desktop host starts a control listener on a free loopback port with a
//! fresh token and publishes where it is (`filmcraft_engine::agent_link`), so
//! `maku-editor-cli mcp --bridge auto` can reach the window the user already has open; edits go
//! through the normal commands and undo. Turning the setting off, or quitting, stops the listener
//! and removes the file. The token stays inside the host: this module only sees the port.
//!
//! The setting does nothing when the app was started with `--control` (the host then offers no
//! [`Host`]): that listener is already the way in.

use std::sync::mpsc::Receiver;

use crate::{ControlRequest, FilmcraftApp};

/// A listener the host started.
pub struct Started {
    pub rx: Receiver<ControlRequest>,
    pub port: u16,
}

/// What the desktop host provides: start the listener (and publish it), or stop and unpublish it.
pub struct Host {
    pub start: Box<dyn FnMut(&egui::Context) -> Result<Started, String>>,
    pub stop: Box<dyn FnMut()>,
}

/// Whether the window is listening for agents.
#[derive(Default)]
pub(crate) struct State {
    pub(crate) port: Option<u16>,
    /// Requests from the agent-control listener (kept separate from `app.control`, which may
    /// serve `--control` or the private extension host).
    pub(crate) channel: Option<craft::automation::ControlChannel>,
    /// Why the last start failed; cleared when the setting is turned off.
    pub(crate) error: Option<String>,
}

/// Bring the listener in line with the setting; called once per real UI pass.
pub(crate) fn sync(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let wanted = app.session.prefs.general.agent_control;
    if app.hooks.agent_control.is_none() {
        return;
    }
    if wanted && app.agent_control.port.is_none() && app.agent_control.error.is_none() {
        let result = match app.hooks.agent_control.as_mut() {
            Some(host) => (host.start)(ctx),
            None => return,
        };
        match result {
            Ok(started) => {
                app.agent_control.channel = Some(craft::automation::ControlChannel::new(started.rx));
                app.agent_control.port = Some(started.port);
            }
            Err(e) => {
                app.ui.status = tlf!("Agents cannot control this window: {error}", error = e);
                app.agent_control.error = Some(e);
            }
        }
    } else if !wanted {
        stop(app);
        app.agent_control.error = None;
    }
}

/// Stop listening and unpublish (setting turned off, or the app is quitting).
pub(crate) fn stop(app: &mut FilmcraftApp) {
    if app.agent_control.port.take().is_some() {
        // dropping the channel ends the connections that are still open
        app.agent_control.channel = None;
        if let Some(host) = app.hooks.agent_control.as_mut() {
            (host.stop)();
        }
        app.ui.status = tl!("Agent control off").into();
    }
}

impl FilmcraftApp {
    /// The port agents can connect to, while the setting is on and the listener is up.
    pub fn agent_control_port(&self) -> Option<u16> {
        self.agent_control.port
    }

    /// Why the listener could not start, if the setting is on but it failed.
    pub fn agent_control_error(&self) -> Option<&str> {
        self.agent_control.error.as_deref()
    }
}
