//! Mod (deprecated: off unless `MAKU_ENABLE_CEP=1`, see [`locate`]): Premiere CEP extension
//! panels docked inside FilmCraft's workspace. When the CEP host
//! (`tools/cep-host`, an Electron runtime) is installed, FilmCraft starts it in the background; the
//! host loads every extension's scripts against FilmCraft's control channel, runs background
//! panels, and reports the panels a user opens, which Window ▸ Extensions lists. Choosing a Panel
//! extension docks it as a real FilmCraft tab (`PanelKind::Extension`) whose body hosts the live
//! Chromium panel synced to its exact rect and occlusion clips. The host exits with FilmCraft.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

use crate::dock::PanelKind;

/// The menu path extension panels are listed under.
pub const MENU: [&str; 2] = ["Window", "Extensions"];
/// Command id prefix of an extension panel's menu item (`window.extension.<extension id>`).
pub const COMMAND_PREFIX: &str = "window.extension.";

/// A panel the host can open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionPanel {
    pub id: String,
    pub name: String,
    /// True for dockable CEP panels (`Panel` / `Dashboard`); false for standalone `ModalDialog` /
    /// `Modeless` popups.
    pub dockable: bool,
}

/// Reverse event emitted by `cep-host` to FilmCraft.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionEvent {
    /// The user clicked/focused inside a docked CEP panel.
    Focus(String),
    /// A docked CEP panel closed itself via `closeExtension`.
    Close(String),
    /// An extension requested opening another dockable CEP panel via `requestOpenExtension`.
    Open(String),
}

/// Physical client-pixel placement of one docked CEP panel inside FilmCraft's main window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockedPanelLayout {
    pub id: String,
    pub visible: bool,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// Higher-layer egui areas (menus, popups, tooltips, floating panels) overlapping this panel,
    /// in physical pixels relative to `(x, y)` as `[x0, y0, x1, y1]`.
    pub occlusions: Vec<[i32; 4]>,
}

/// Snapshot of all docked CEP panels for one frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DockSyncState {
    pub panels: Vec<DockedPanelLayout>,
    /// All extension IDs currently present in `ui.dock` (visible or inactive tab).
    pub open_ids: Vec<String>,
}

#[derive(Default)]
struct HostState {
    port: Option<u16>,
    panels: Vec<ExtensionPanel>,
    events: Vec<ExtensionEvent>,
    exited: bool,
    /// Extensions popped out into their own framed OS window by user choice.
    popped_out: Vec<String>,
}

enum OutMsg {
    Sync(Value),
    Command(Value),
}

/// The running CEP host.
pub struct ExtensionHost {
    child: Mutex<Child>,
    token: String,
    state: Arc<Mutex<HostState>>,
    tx: Mutex<Option<Sender<OutMsg>>>,
    last_sync: Mutex<Option<DockSyncState>>,
}

/// Mod: the CEP extension host is deprecated. Maku Editor's native panels replace the extensions
/// it ran, so it no longer starts on its own; set `MAKU_ENABLE_CEP=1` to try it anyway.
pub const ENABLE_ENV: &str = "MAKU_ENABLE_CEP";

/// Where the CEP host lives: `FILMCRAFT_CEP_HOST`, else `tools/cep-host` of the checkout the
/// executable was built in (`target/<profile>/filmcraft.exe`), else `cep-host` next to the
/// executable. Returns the host directory and its Electron executable. Mod: `None` unless
/// [`ENABLE_ENV`] is set (the host is deprecated).
pub fn locate() -> Option<(PathBuf, PathBuf)> {
    if std::env::var_os(ENABLE_ENV).is_none_or(|v| v.is_empty() || v == "0") {
        return None;
    }
    let electron = |dir: &Path| {
        let exe = if cfg!(windows) { "electron.exe" } else { "electron" };
        let p = dir.join("node_modules").join("electron").join("dist").join(exe);
        p.is_file().then_some(p)
    };
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::var_os("FILMCRAFT_CEP_HOST").filter(|d| !d.is_empty()) {
        candidates.push(PathBuf::from(dir));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(bin) = exe.parent()
    {
        if let Some(root) = bin.parent().and_then(Path::parent) {
            candidates.push(root.join("tools").join("cep-host"));
        }
        candidates.push(bin.join("cep-host"));
    }
    candidates.into_iter().find_map(|dir| electron(&dir).map(|e| (dir, e)))
}

impl ExtensionHost {
    /// Starts the host found by [`locate`], connected to FilmCraft's control server at `port`
    /// with `token`. `wake` is called whenever the host reports panels or focus/close events so the
    /// UI repaints immediately.
    pub fn start(port: u16, token: &str, wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Result<Self, String> {
        let (dir, electron) = locate().ok_or("the CEP extension host is not installed (tools/cep-host)")?;
        let mut child = Command::new(&electron)
            .arg(&dir)
            .current_dir(&dir)
            .env("CEP_HOST_EMBEDDED", "1")
            .env("FILMCRAFT_PID", std::process::id().to_string())
            .env("FILMCRAFT_CONTROL_PORT", port.to_string())
            .env("FILMCRAFT_CONTROL_TOKEN", token)
            .env("FILMCRAFT_EXE", std::env::current_exe().unwrap_or_default())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("could not start the CEP extension host: {e}"))?;
        let state = Arc::new(Mutex::new(HostState::default()));
        let (tx, rx) = mpsc::channel::<OutMsg>();
        if let Some(out) = child.stdout.take() {
            let state_out = Arc::clone(&state);
            let wake_out = wake.clone();
            std::thread::Builder::new()
                .name("cep-host-log".into())
                .spawn(move || read_host_output(out, &state_out, wake_out.as_deref()))
                .map_err(|e| format!("could not read the CEP extension host: {e}"))?;
        }
        let state_send = Arc::clone(&state);
        std::thread::Builder::new()
            .name("cep-host-send".into())
            .spawn(move || send_loop(rx, &state_send))
            .map_err(|e| format!("could not start the CEP extension sender: {e}"))?;
        Ok(Self { child: Mutex::new(child), token: token.to_string(), state, tx: Mutex::new(Some(tx)), last_sync: Mutex::new(None) })
    }

    /// The panels the host reported (empty until it has started).
    pub fn panels(&self) -> Vec<ExtensionPanel> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).panels.clone()
    }

    /// Look up an extension panel by its `PanelKind::Extension(slot)` id.
    pub fn panel_by_slot(&self, slot: u32) -> Option<ExtensionPanel> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).panels.iter().find(|p| PanelKind::extension_slot(&p.id) == slot).cloned()
    }

    /// Look up an extension panel by its CEP extension id.
    pub fn panel_by_id(&self, id: &str) -> Option<ExtensionPanel> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).panels.iter().find(|p| p.id == id).cloned()
    }

    /// Map of `slot -> display title` for `FilmSpecs`.
    pub fn titles_by_slot(&self) -> BTreeMap<u32, String> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).panels.iter().map(|p| (PanelKind::extension_slot(&p.id), p.name.clone())).collect()
    }

    /// Whether `id` is currently popped out into its own standalone OS window.
    pub fn is_popped_out(&self, id: &str) -> bool {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).popped_out.iter().any(|x| x == id)
    }

    /// Drain reverse events (`Focus`, `Close`, `Open`) reported by `cep-host`.
    pub fn take_events(&self) -> Vec<ExtensionEvent> {
        std::mem::take(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner).events)
    }

    /// Opens (or brings forward) a standalone floating window for `id` (used for ModalDialog /
    /// Modeless dialogs or when explicitly popped out).
    pub fn open(&self, id: &str) -> Result<Value, String> {
        self.request(&json!({"token": self.token, "open": id}))
    }

    /// Reload a running CEP panel's web page.
    pub fn reload(&self, id: &str) {
        self.enqueue(OutMsg::Command(json!({"token": self.token, "reload": id})));
    }

    /// Open detached DevTools for a running CEP panel.
    pub fn devtools(&self, id: &str) {
        self.enqueue(OutMsg::Command(json!({"token": self.token, "devtools": id})));
    }

    /// Pop a docked CEP panel out into a standalone OS window, or dock it back inside FilmCraft.
    pub fn set_popped_out(&self, id: &str, popout: bool) {
        {
            let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            s.popped_out.retain(|x| x != id);
            if popout {
                s.popped_out.push(id.to_string());
            }
        }
        // Force next frame to resend dock layout immediately.
        *self.last_sync.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.enqueue(OutMsg::Command(json!({"token": self.token, "popout": id, "floating": popout})));
    }

    /// Non-blocking layout sync called at the end of each FilmCraft UI pass. Coalesces and sends
    /// nothing while the layout is unchanged.
    pub fn sync_dock(&self, state: DockSyncState, focus_owner: bool) {
        {
            let s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if s.exited || s.port.is_none() {
                return;
            }
        }
        {
            let mut last = self.last_sync.lock().unwrap_or_else(PoisonError::into_inner);
            if !focus_owner && last.as_ref() == Some(&state) {
                return;
            }
            *last = Some(state.clone());
        }
        let panels: Vec<Value> = state
            .panels
            .iter()
            .map(|p| {
                json!({
                    "id": p.id,
                    "visible": p.visible,
                    "x": p.x,
                    "y": p.y,
                    "w": p.w,
                    "h": p.h,
                    "occlusions": p.occlusions,
                })
            })
            .collect();
        self.enqueue(OutMsg::Sync(json!({
            "token": self.token,
            "sync": {
                "panels": panels,
                "openIds": state.open_ids,
                "focusOwner": focus_owner,
            }
        })));
    }

    /// Whether the host is up and answering.
    pub fn status(&self) -> Value {
        let s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        json!({"running": !s.exited && s.port.is_some(), "starting": !s.exited && s.port.is_none(), "panels": s.panels.len()})
    }

    fn enqueue(&self, msg: OutMsg) {
        if let Some(tx) = self.tx.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            let _ = tx.send(msg);
        }
    }

    fn request(&self, msg: &Value) -> Result<Value, String> {
        let port = {
            let s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if s.exited {
                return Err("the CEP extension host has stopped".into());
            }
            s.port.ok_or("the CEP extension host is still starting")?
        };
        let mut sock = TcpStream::connect(("127.0.0.1", port)).map_err(|e| format!("CEP extension host: {e}"))?;
        sock.set_read_timeout(Some(Duration::from_secs(10))).ok();
        sock.write_all(format!("{msg}\n").as_bytes()).map_err(|e| format!("CEP extension host: {e}"))?;
        let mut line = String::new();
        BufReader::new(sock).read_line(&mut line).map_err(|e| format!("CEP extension host: {e}"))?;
        let reply: Value = serde_json::from_str(&line).map_err(|e| format!("CEP extension host: {e}"))?;
        if reply.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(reply)
        } else {
            Err(reply.get("error").and_then(Value::as_str).unwrap_or("the CEP extension host refused").to_string())
        }
    }
}

impl Drop for ExtensionHost {
    fn drop(&mut self) {
        // Drop sender first so the background sender thread exits cleanly.
        self.tx.lock().unwrap_or_else(PoisonError::into_inner).take();
        let mut child = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Persistent localhost TCP sender for non-blocking layout sync and commands. Coalesces bursts of
/// `Sync` messages so resizing a divider always delivers the freshest rect immediately.
fn send_loop(rx: Receiver<OutMsg>, state: &Mutex<HostState>) {
    let mut conn: Option<(TcpStream, BufReader<TcpStream>)> = None;
    let mut send_one = |msg: &Value| {
        let port = {
            let s = state.lock().unwrap_or_else(PoisonError::into_inner);
            if s.exited {
                return;
            }
            s.port
        };
        let Some(port) = port else { return };
        let line = format!("{msg}\n");
        for attempt in 0..2 {
            if conn.is_none() {
                if let Ok(sock) = TcpStream::connect(("127.0.0.1", port)) {
                    let _ = sock.set_nodelay(true);
                    let _ = sock.set_read_timeout(Some(Duration::from_secs(5)));
                    if let Ok(reader) = sock.try_clone() {
                        conn = Some((sock, BufReader::new(reader)));
                    }
                } else {
                    return;
                }
            }
            if let Some((sock, reader)) = conn.as_mut()
                && sock.write_all(line.as_bytes()).is_ok()
            {
                let mut reply = String::new();
                if reader.read_line(&mut reply).is_ok() && !reply.is_empty() {
                    return;
                }
            }
            conn = None;
            if attempt == 1 {
                return;
            }
        }
    };
    while let Ok(first) = rx.recv() {
        let mut latest_sync: Option<Value> = None;
        let mut commands: Vec<Value> = Vec::new();
        match first {
            OutMsg::Sync(v) => latest_sync = Some(v),
            OutMsg::Command(v) => commands.push(v),
        }
        while let Ok(next) = rx.try_recv() {
            match next {
                OutMsg::Sync(v) => latest_sync = Some(v),
                OutMsg::Command(v) => commands.push(v),
            }
        }
        for cmd in &commands {
            send_one(cmd);
        }
        if let Some(sync) = &latest_sync {
            send_one(sync);
        }
    }
}

/// Reads the host's stdout: `@@cep-host {port, panels}`, `@@cep-focus <id>`, `@@cep-close <id>`,
/// `@@cep-open <id>`, and log lines.
fn read_host_output(out: std::process::ChildStdout, state: &Mutex<HostState>, wake: Option<&(dyn Fn() + Send + Sync)>) {
    let ping = || {
        if let Some(w) = wake {
            w();
        }
    };
    for line in BufReader::new(out).lines() {
        let Ok(line) = line else { break };
        if let Some(rest) = line.strip_prefix("@@cep-host ") {
            if let Ok(v) = serde_json::from_str::<Value>(rest) {
                let mut s = state.lock().unwrap_or_else(PoisonError::into_inner);
                s.port = v.get("port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok());
                s.panels = v
                    .get("panels")
                    .and_then(Value::as_array)
                    .map(|a| {
                        let mut panels: Vec<ExtensionPanel> = a
                            .iter()
                            .filter_map(|p| {
                                let id = p.get("id")?.as_str()?.to_string();
                                let name = p.get("name")?.as_str()?.to_string();
                                let kind = p.get("type").and_then(Value::as_str).unwrap_or("Panel");
                                let dockable = kind.eq_ignore_ascii_case("Panel") || kind.eq_ignore_ascii_case("Dashboard");
                                Some(ExtensionPanel { id, name, dockable })
                            })
                            .collect();
                        panels.sort_by_key(|p| p.name.to_lowercase());
                        panels
                    })
                    .unwrap_or_default();
                log::info!("CEP extension host ready on port {:?} with {} panels", s.port, s.panels.len());
            }
            ping();
        } else if let Some(id) = line.strip_prefix("@@cep-focus ") {
            let id = id.trim();
            if !id.is_empty() {
                state.lock().unwrap_or_else(PoisonError::into_inner).events.push(ExtensionEvent::Focus(id.to_string()));
                ping();
            }
        } else if let Some(id) = line.strip_prefix("@@cep-close ") {
            let id = id.trim();
            if !id.is_empty() {
                let mut s = state.lock().unwrap_or_else(PoisonError::into_inner);
                s.popped_out.retain(|x| x != id);
                s.events.push(ExtensionEvent::Close(id.to_string()));
                drop(s);
                ping();
            }
        } else if let Some(id) = line.strip_prefix("@@cep-open ") {
            let id = id.trim();
            if !id.is_empty() {
                state.lock().unwrap_or_else(PoisonError::into_inner).events.push(ExtensionEvent::Open(id.to_string()));
                ping();
            }
        } else if !line.trim().is_empty() {
            log::debug!("cep-host: {line}");
        }
    }
    state.lock().unwrap_or_else(PoisonError::into_inner).exited = true;
    log::info!("CEP extension host exited");
    ping();
}
