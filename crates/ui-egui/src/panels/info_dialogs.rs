//! The information dialogs: properties, source settings and reports.

use std::sync::{Arc, Mutex, PoisonError};

use craft::platform::clipboard::Written;
use craft::platform::diagnostics;
use craft::platform::diagnostics::RuntimeDiagnostics;
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Politeness, Props as _, Show as _, announce};
use craft::ui::dialog::Prompt;
use craft::ui::display::{Shade, Text};
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamResult};
use craft::ui::runtime::commands::{ClipItem, ClipboardHandle};
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::text::SelectableText;
use serde_json::{Value, json};

use super::command_forms::{self, Accepted, FormOwner};
use crate::FilmcraftApp;

struct ReadOnly;

impl FormOwner for ReadOnly {
    fn accept(&mut self, _: &mut FilmcraftApp, _: &egui::Context, _: &ParamResult) -> Accepted {
        Accepted::Close
    }
}

fn open_read_only(app: &mut FilmcraftApp, ctx: &egui::Context, command: &str, rows: Vec<Param>) {
    let Some((title, key, ok)): Option<(&'static str, &'static str, &'static str)> = super::menu_dialogs::meta(command) else { return };
    let form = HostedParamDialog::new(ctx, key, DialogFields::new(), move |fields| {
        ParamDialog::new(key, title, rows.clone())
            .read_only(true)
            .ok_label(ok.into())
            .values(Bind::bound(fields))
            .shaped(command_forms::width(command_forms::MENU_DIALOG))
    });
    if let Err(error) = command_forms::open(app, ctx, form, Box::new(ReadOnly)) {
        app.ui.status = error;
    }
}

fn string(value: &Value) -> String {
    value.as_str().map(str::to_owned).unwrap_or_else(|| if value.is_null() { String::new() } else { value.to_string() })
}

/// Open the Properties dialog for `info`.
pub(crate) fn open_properties(app: &mut FilmcraftApp, ctx: &egui::Context, info: &Value) {
    open_read_only(app, ctx, "file.mediaProperties", maku_ui_dialogs::info_dialogs::properties_rows(info));
}

/// Open the Source Settings dialog.
pub(crate) fn open_source_settings(app: &mut FilmcraftApp, ctx: &egui::Context) {
    match app.session.execute("clip.sourceSettings", json!({})) {
        Ok(info) => open_read_only(
            app,
            ctx,
            "clip.sourceSettings",
            vec![Param::content_line("codec", tlf!("Codec: {codec}", codec = string(&info["codec"]))).full_width(), {
                let message = string(&info["message"]);
                Param::custom("message", "", move |ui, _, _| Text::new(message.clone()).shade(Shade::Muted).show(ui)).full_width()
            }],
        ),
        Err(error) => app.ui.status = error.to_string(),
    }
}

/// Open the report dialog: production's plain report, the app's name, a line per check with its mark, then each list
/// written out as one wrapped line, closed by its one Close button.
pub(crate) fn open_report(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let report = super::menu_commands::system_report(app);
    open_read_only(app, ctx, "help.systemCompatibilityReport", maku_ui_dialogs::info_dialogs::report_rows(&report));
}

pub(crate) struct SystemInfo {
    /// The FilmCraft build line.
    head: String,
    /// The build architecture and graphics lines.
    rest: String,
    /// The operating system lines, once they are known.
    os: Arc<Mutex<Option<String>>>,
    /// Whether the report being ready has been announced.
    announced: bool,
    /// Why the last Copy failed, shown beside the report.
    copy_error: Option<String>,
}

/// The report: the build, then the operating system lines, then the architecture and graphics.
fn compose(head: &str, os: &str, rest: &str) -> String {
    format!("{head}\n{os}\n{rest}")
}

/// What the report says when the native details are missing.
fn without_details(fallback: &str) -> String {
    format!("{fallback}\nOS details: could not be collected")
}

/// The operating system lines from a native snapshot, or `fallback` where the target has none.
fn os_block(fallback: &str) -> String {
    let Some(info) = diagnostics::collect(RuntimeDiagnostics::default()) else { return fallback.to_owned() };
    let mut block = format!("Operating system: {}", info.os);
    for (label, value) in [("OS version", info.os_version), ("Kernel or OS build", info.kernel_version), ("CPU", info.cpu_model)] {
        if let Some(value) = value {
            block.push_str(&format!("\n{label}: {value}"));
        }
    }
    block
}

/// Hands the worker's operating system lines to the dialog. Dropped without lines (the worker died, or never
/// started), it hands over `fallback` and says the details are missing, so the dialog never waits for good.
#[cfg(not(target_arch = "wasm32"))]
struct Delivery {
    output: Arc<Mutex<Option<String>>>,
    wake: egui::Context,
    fallback: String,
    block: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Delivery {
    fn drop(&mut self) {
        let block = self.block.take().unwrap_or_else(|| without_details(&self.fallback));
        *self.output.lock().unwrap_or_else(PoisonError::into_inner) = Some(block);
        self.wake.request_repaint();
    }
}

/// Collect an allowlisted snapshot on demand. Project data stays outside the copied report. The native part is read
/// on a worker; with `collect_now` (a script or agent asked) it is also read here, and the whole report comes back.
pub(crate) fn open_system_info(app: &mut FilmcraftApp, ctx: &egui::Context, collect_now: bool) -> Option<String> {
    let adapter = app.gpu.as_ref().filter(|gpu| !gpu.broken.load(std::sync::atomic::Ordering::Relaxed)).map(|gpu| gpu.render_state.adapter.get_info());
    let platform = if cfg!(target_arch = "wasm32") { "Web" } else { std::env::consts::OS };
    let head = format!("FilmCraft {}", crate::os_window::display_version());
    let mut rest = format!("Build architecture: {}", std::env::consts::ARCH);
    if let Some(info) = adapter {
        rest.push_str(&format!("\nGPU: {}\nGraphics backend: {:?}", info.name, info.backend));
        for (label, value) in [("GPU driver", info.driver), ("GPU driver details", info.driver_info)] {
            if !value.trim().is_empty() {
                rest.push_str(&format!("\n{label}: {value}"));
            }
        }
    } else {
        rest.push_str("\nPreview compositor: CPU");
    }
    let fallback = format!("Operating system: {platform}");
    let report = collect_now.then(|| compose(&head, &os_block(&fallback), &rest));
    let os = Arc::new(Mutex::new(None::<String>));
    #[cfg(not(target_arch = "wasm32"))]
    if diagnostics::available() {
        let delivery = Delivery { output: Arc::clone(&os), wake: ctx.clone(), fallback: fallback.clone(), block: None };
        let spawned = std::thread::Builder::new().name("filmcraft-system-info".into()).spawn(move || {
            let mut delivery = delivery;
            delivery.block = Some(os_block(&delivery.fallback));
        });
        if let Err(error) = spawned {
            log::warn!("can't collect the system information on a worker: {error}");
            os.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_with(|| without_details(&fallback));
        }
    } else {
        *os.lock().unwrap_or_else(PoisonError::into_inner) = Some(fallback);
    }
    #[cfg(target_arch = "wasm32")]
    {
        *os.lock().unwrap_or_else(PoisonError::into_inner) = Some(fallback);
    }
    app.system_info = Some(SystemInfo { head, rest, os, announced: false, copy_error: None });
    ctx.request_repaint();
    report
}

pub(crate) fn show_system_info(app: &mut FilmcraftApp, ui: &mut egui::Ui) {
    let Some(info) = app.system_info.as_mut() else { return };
    let os = info.os.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let text = os.map(|os| compose(&info.head, &os, &info.rest));
    if text.is_some() && !info.announced {
        info.announced = true;
        announce(ui.ctx(), tl!("System information is ready to copy"), Politeness::Polite);
    }
    let copy_error = info.copy_error.clone();
    let mut open = true;
    let mut copied = None;
    let prompt = Prompt::new(tl!("System Info"), tl!("Copy these details into your bug report."))
        .automation_key("systemInfo")
        .opened(Bind::bound(&mut open))
        .extras(|ui| {
            let Some(text) = text.as_deref() else {
                Text::new(tl!("Collecting system information…")).show(ui);
                return;
            };
            let _ = SelectableText::new(tl!("System information"), text).multiline().automation_key("systemInfo.report").show(ui);
            if let Some(error) = copy_error.as_ref() {
                Text::new(error.clone()).show(ui);
            }
            if Button::new(tl!("Copy")).automation_key("systemInfo.copy").show(ui).clicked() {
                copied = Some(ClipboardHandle::of(ui.ctx()).offer(&[ClipItem::Text(Arc::from(text))]));
            }
        })
        .answers([FooterButton::new(tl!("Close"), DialogRole::Cancel).key("close")]);
    let shown = craft::ui::runtime::env::with_env(ui, super::dialogs::small_window, |ui| prompt.show(ui));
    if shown.picked.is_some() || shown.closed.is_some() || !open {
        app.system_info = None;
        return;
    }
    let Some(result) = copied else { return };
    match result {
        Ok(Written::Written) => {
            announce(ui.ctx(), tl!("System information copied"), Politeness::Polite);
            if let Some(info) = app.system_info.as_mut() {
                info.copy_error = None;
            }
        }
        // a write the clipboard fenced off kept what the user had copied; nothing was copied, and nothing failed
        Ok(_) => {}
        Err(error) => {
            let message = tlf!("Couldn't copy the system information: {error}", error = error.to_string());
            announce(ui.ctx(), message.clone(), Politeness::Assertive);
            if let Some(info) = app.system_info.as_mut() {
                info.copy_error = Some(message.to_string());
            }
        }
    }
}
