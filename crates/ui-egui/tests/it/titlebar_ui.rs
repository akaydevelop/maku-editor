//! The header in the title bar under each frame the main window can open with: over a macOS full-size content view
//! (the inset frame) Home and the mode tabs start after the traffic lights' room, as production's header reserved it.

use egui_kittest::kittest::Queryable;
use std::sync::{Arc, mpsc::channel};

use crate::support::{Drive, builder, demo_session, driver, start};
use craft::window::desktop::{Desktop, DesktopKind};
use craft::window::policy::{Decision, Frame, MacInset};
use craft::window::system::NoWindows;
use filmcraft_ui_egui::{
    FilmcraftApp,
    framework::{HostServices, install_headless_framed},
};

driver!(Driver);

impl Driver {
    /// The demo project in a main window the runtime was told was opened with `frame`, or with no decision.
    fn framed(frame: Option<Frame>) -> Self {
        let session = demo_session();
        let (tx, rx) = channel();
        let decision = frame.map(|frame| Decision {
            frame,
            overridden: None,
            desktop: Desktop { kind: DesktopKind::Other, ssd: None, gtk_theme: None, icon_theme: None },
        });
        let harness = builder().build_eframe(move |cc| {
            install_headless_framed(&cc.egui_ctx, Arc::new(NoWindows), HostServices::headless(), decision);
            FilmcraftApp::new(session, &cc.egui_ctx).with_control(rx)
        });
        start(Driver { harness, tx })
    }

    /// The left edges of Home and of the Import tab.
    fn starts(&mut self) -> (f64, f64) {
        (self.expect_rect("header.home")[0], self.expect_rect("header.mode.import")[0])
    }
}

/// The traffic lights take the start of an inset frame's bar: Home and the Import tab begin after their room, not
/// under the lights (production: `header.rs` started at 104 points with `integrated_titlebar`, else at 14).
#[test]
fn the_header_starts_after_the_traffic_lights_of_an_inset_frame() {
    let lights = MacInset::default();
    let (home, import) = Driver::framed(Some(Frame::Inset(lights))).starts();
    assert!(home >= f64::from(lights.leading), "Home starts at {home}, under the traffic lights' {} points", lights.leading);
    assert!(import > home, "the Import tab ({import}) follows Home ({home})");
}

/// A window the OS frames (and a harness with no decision) has no lights over the bar: the header keeps only its
/// padding at the start, as production's did off macOS.
#[test]
fn the_header_starts_at_the_edge_without_the_inset_frame() {
    let leading = f64::from(MacInset::default().leading);
    for frame in [Some(Frame::Native), None] {
        let (home, _) = Driver::framed(frame.clone()).starts();
        assert!(home < leading, "Home starts at {home} under {frame:?}, as if traffic lights took the start");
    }
}

impl Driver {
    /// The app sent `cmd` to the root window in the last frame.
    fn sent(&self, cmd: &egui::ViewportCommand) -> bool {
        self.harness.output().viewport_output.get(&egui::ViewportId::ROOT).is_some_and(|v| v.commands.contains(cmd))
    }
}

/// The Close caption button of the integrated title bar asks the window to close, which is where the unsaved-changes
/// prompt of a close is decided: the bar only reports the click.
#[test]
fn the_close_caption_button_asks_the_window_to_close() {
    use craft::window::Layout;
    use craft::window::policy::{CaptionFamily, Captions};
    let captions = Captions { family: CaptionFamily::Windows, layout: Layout::default() };
    let mut d = Driver::framed(Some(Frame::Integrated(captions)));
    d.frames(3);
    let at = d.harness.get_by_label("Close").rect().center();
    assert!(!d.sent(&egui::ViewportCommand::Close));
    let click = d.call("ui.click", serde_json::json!({"x": at.x, "y": at.y}));
    assert_eq!(click["ok"], serde_json::json!(true), "{click}");
    // the close goes out in the frame the click is released in
    let mut sent = d.sent(&egui::ViewportCommand::Close);
    for _ in 0..6 {
        if sent {
            break;
        }
        d.frames(1);
        sent = d.sent(&egui::ViewportCommand::Close);
    }
    assert!(sent, "the Close button sent no close to the window");
}
