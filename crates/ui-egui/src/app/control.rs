use craft::automation::ControlRequest;
use craft::automation::control::ControlResponse;
use craft::automation::screenshot::DocumentId;
use craft::ui::runtime::motion;
use craft::ui::runtime::windows::WindowHost;
use serde_json::{Value, json};

use super::FilmcraftApp;
use super::access_gate::needs_tree;
use crate::control;

/// The reason every waiting reply gets when the app quits.
const QUITTING: &str = "the app is quitting";
/// The reason the waiting replies of the agent link's channel get when its server stops or restarts.
#[cfg(not(target_arch = "wasm32"))]
const AGENTS_STOPPED: &str = "the agent connection closed: the ArtCraft Launcher's switch or Settings › AI Integrations changed";

impl FilmcraftApp {
    // ---------------------------------------------------------------- control channel

    /// Make the UI pass run for a control request without stealing the user's keyboard focus: an
    /// occluded or minimized window runs no UI pass of its own.
    pub(crate) fn raise_for_control(&mut self, ctx: &egui::Context) {
        WindowHost::of(ctx).paint_while_hidden();
        ctx.request_repaint();
    }

    /// The document a screenshot belongs to. The framework compares only the generation, so the
    /// generation names the project (the engine's generation of it, which changes whenever another
    /// project replaces it, also on a switch away and back), the active sequence and the revision: a
    /// sequence switch or an edit between admission and capture fails the screenshot rather than
    /// return pixels of another sequence or of a later edit. Passes on the same sequence keep it.
    pub(crate) fn control_document(&self) -> DocumentId {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        (self.session.document_epoch, self.session.state.active_sequence.map(|id| id.0), self.session.revision).hash(&mut hasher);
        DocumentId::new(hasher.finish(), self.session.revision)
    }

    /// The logic pass's control step: run every queued request through the method table and
    /// settle its reply, answer held access-tree requests, then collect finished screenshots.
    /// The integration runs it at the start of every pass, before the UI, so a frame egui runs
    /// again runs it again. A request reads the layout of the pass that ran last; the input it
    /// injects is handed to the next frame's first pass, since this pass already took its input.
    pub(super) fn drain_control(&mut self, ctx: &egui::Context) {
        // While the ArtCraft Launcher's switch lets agents in, the agent link's server is the control channel
        // (`LinkUpdate::requests`); when it stops or restarts, the old channel's waiting replies get an error. Under
        // `--control` the link never starts (`Agents::managed_by_launch`) and the launch's channel stays.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let update = self.agents.sync(&self.session.prefs.integrations, ctx);
            if update.stopped || update.requests.is_some() {
                self.cancel_control_with(AGENTS_STOPPED);
                self.control = None;
            }
            if let Some(requests) = update.requests {
                // Mod: the agent server turns the access tree on itself when it starts
                self.access_gate.enabled();
                self.control = Some(craft::automation::ControlChannel::new(requests));
            }
        }
        if let Some(channel) = self.control.take() {
            self.control = Some(self.drain_channel(ctx, channel));
        }
        if let Some(channel) = self.agent_control.channel.take() {
            self.agent_control.channel = Some(self.drain_channel(ctx, channel));
        }
    }

    fn drain_channel(&mut self, ctx: &egui::Context, mut channel: craft::automation::ControlChannel) -> craft::automation::ControlChannel {
        let host = WindowHost::of(ctx);
        // Mod: the access tree is what `ui.click {id}`, `ui.elements` and the screenshot regions read. It is on only while
        // such requests come (`AccessTreeGate`): one that arrives with no settled tree waits for it, at the front of the queue.
        let settled = host.access_tree(egui::ViewportId::ROOT).is_some();
        let deferred = std::cell::Cell::new(false);
        self.answer_resizes(ctx);
        while self.resizes.is_empty()
            && let Some(req) = channel.next_request_if(|req| {
                let ready = settled || !needs_tree(&req.method);
                deferred.set(!ready);
                ready
            })
        {
            if needs_tree(&req.method) {
                self.access_gate.need(motion::now());
                self.raise_for_control(ctx);
            }
            if req.method == "ui.resize" {
                self.start_resize(ctx, req);
                // the requests after it wait for a pass at the new size (`answer_resizes`)
                host.paint_while_hidden();
                ctx.request_repaint();
                break;
            }
            // A panel or dock change lays the window out anew: the requests after it wait for
            // a pass that drew the new layout, rather than read the access tree drawn before it.
            let changes_layout = matches!(req.method.as_str(), "ui.set" | "ui.panel.show" | "ui.panel.close");
            let reply = control::handle(self, ctx, &req);
            channel.settle(req, reply, Some(self.control_document()), craft::automation::screenshot::settle_ms(ctx.global_style().animation_time));
            if changes_layout {
                host.paint_while_hidden();
                ctx.request_repaint();
                break;
            }
        }
        if deferred.get() {
            // Mod: the next passes build the tree; the request runs once one has settled
            ctx.enable_accesskit();
            self.access_gate.enabled();
            self.access_gate.need(motion::now());
            self.raise_for_control(ctx);
        }
        channel.poll_access_trees(ctx);
        let document = Some(self.control_document());
        channel.captures.note_windows(&host, document);
        let finished = channel.captures.drain(motion::now(), document);
        channel.finish_captures(finished, &mut write_png);
        if channel.captures.any_pending() {
            // Mod: a capture reads the tree's regions
            self.access_gate.need(motion::now());
            // A capture needs real passes, hidden window or not: to settle and issue in, and once issued for the
            // frame whose submit reads its pixels back (`Captures::any_pending`).
            host.paint_while_hidden();
            ctx.request_repaint();
        }
        channel
    }

    /// The end of every UI pass: answer the input waiters once the pass consumed the last
    /// injected step, and count and issue screenshots. A pass egui will discard and run again in
    /// the same frame neither counts toward a screenshot's settling nor issues one: its layout is
    /// not the one presented. The input waiters are the framework's to judge there
    /// (`injected_idle_at_pass_end` keeps a step a discarded pass carried in flight).
    pub(super) fn control_after_pass(&mut self, ctx: &egui::Context) {
        let document = Some(self.control_document());
        let host = WindowHost::of(ctx);
        let will_discard = ctx.will_discard();
        let size = ctx.content_rect().size();
        if !will_discard {
            for wait in &mut self.resizes {
                wait.drawn |= (size - wait.size).abs().max_elem() < RESIZE_SLACK;
            }
        }
        for channel in self.control.as_mut().into_iter().chain(self.agent_control.channel.as_mut()) {
            channel.poll_input(&host);
            if !will_discard {
                channel.captures.note_pass();
                let finished = channel.captures.issue(&host, motion::now(), document);
                channel.finish_captures(finished, &mut write_png);
            }
        }
        // Mod: `poll_input` turned the access tree on again; off when no request has needed it for a while
        let pending = self.control.iter().chain(self.agent_control.channel.iter()).any(|channel| channel.captures.any_pending());
        if (self.control.is_some() || self.agent_control.channel.is_some())
            && !super::access_gate::is_headless(ctx)
            && self.access_gate.off_at_pass_end(motion::now(), pending)
        {
            ctx.disable_accesskit();
        }
    }

    /// Mod: the start of a UI pass: tell the gate whether this pass builds the access tree, so it can tell a screen
    /// reader that turned it on from Maku's own switching. No channel, no gate.
    pub(super) fn observe_access_tree(&mut self, ui: &egui::Ui) {
        if self.control.is_some() || self.agent_control.channel.is_some() {
            self.access_gate.observe(ui.ctx().accesskit_node_builder(ui.scope_id(), |_| ()).is_some());
        }
    }

    /// The app is exiting: every waiting screenshot and input reply gets an error now, rather
    /// than a timeout once the transport gives up.
    pub(super) fn cancel_control(&mut self) {
        self.cancel_control_with(QUITTING);
    }

    /// Every waiting screenshot and input reply of the control channel gets `reason` now.
    fn cancel_control_with(&mut self, reason: &str) {
        for wait in self.resizes.drain(..) {
            let _ = wait.reply.send(json!({"ok": false, "error": reason}));
        }
        let Some(channel) = self.control.as_mut() else { return };
        let finished = channel.captures.cancel_all(reason);
        channel.finish_captures(finished, &mut write_png);
        channel.input_cancelled(reason);
    }

    /// `ui.resize {width, height}`: asks the window for that inner size (points). The reply waits for
    /// the window to present a frame at that size, so the next request reads the new layout:
    /// `ui.click {id}`, `ui.elements` and screenshot regions read the access tree of the frame last
    /// presented, and a click sent right after the resize would otherwise aim at where the target was
    /// in the old window, which may lie outside the new one.
    fn start_resize(&mut self, ctx: &egui::Context, req: ControlRequest) {
        let dim = |key: &str, default: f32| req.params.get(key).and_then(Value::as_f64).map_or(default, |v| v as f32);
        let size = egui::vec2(dim("width", 1600.0), dim("height", 1000.0));
        if !(size.x.is_finite() && size.y.is_finite() && size.x >= 1.0 && size.y >= 1.0) {
            let _ = req.reply.send(json!({"ok": false, "error": "ui.resize: `width` and `height` must be positive"}));
            return;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        ctx.request_repaint();
        self.resizes.push(ResizeWait { size, reply: req.reply, deadline: motion::now() + RESIZE_WAIT, drawn: false });
    }

    /// Answers the `ui.resize` requests whose size a presented frame has (the pass before this one, which
    /// [`Self::control_after_pass`] judged), and with an error those the window has not reached within
    /// [`RESIZE_WAIT`] (a window manager may refuse or clamp a size, and the web build cannot resize).
    fn answer_resizes(&mut self, ctx: &egui::Context) {
        if self.resizes.is_empty() {
            return;
        }
        let now = motion::now();
        let have = ctx.content_rect().size();
        self.resizes.retain(|wait| {
            let answer = if wait.drawn {
                json!({"ok": true, "result": {"width": wait.size.x, "height": wait.size.y}})
            } else if now >= wait.deadline {
                let error = format!("ui.resize: the window is {}×{} points, not the {}×{} asked for", have.x.round(), have.y.round(), wait.size.x, wait.size.y);
                json!({"ok": false, "error": error})
            } else {
                return true;
            };
            let _ = wait.reply.send(answer);
            false
        });
        if !self.resizes.is_empty() {
            // A window already at the size gets no resize event: the passes that judge and answer must still run.
            WindowHost::of(ctx).paint_while_hidden();
            ctx.request_repaint();
        }
    }
}

/// How far, in points, a window's size may lie from a `ui.resize` request's and still count as it:
/// a fractional display scale rounds the inner size to whole pixels.
const RESIZE_SLACK: f32 = 1.0;
/// How long a `ui.resize` waits for the window to reach its size.
const RESIZE_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// A `ui.resize` request waiting for a presented frame at its size.
pub(crate) struct ResizeWait {
    /// The inner size asked for, in points.
    size: egui::Vec2,
    reply: std::sync::mpsc::Sender<ControlResponse>,
    deadline: motion::Instant,
    /// A pass that egui presented ran at `size`; the next pass answers.
    drawn: bool,
}

/// Writes a `ui.screenshot {path}` PNG: the desktop writes the file the request names.
#[cfg(not(target_arch = "wasm32"))]
fn write_png(path: &str, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes).map_err(|e| format!("writing {path}: {e}"))
}

/// The web build has no file system: a screenshot comes back in the reply.
#[cfg(target_arch = "wasm32")]
fn write_png(_path: &str, _bytes: &[u8]) -> Result<(), String> {
    Err("the web build has no file system: leave out `path` to get the PNG in the reply".into())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::FilmcraftApp;

    /// A screenshot's document changes with the active sequence and with an edit, so the framework fails a capture
    /// admitted before either; passes that change neither keep it.
    #[test]
    fn the_screenshot_document_follows_the_sequence_and_the_revision() {
        let mut session = filmcraft_engine::Session::default();
        session.execute("file.openDemoProject", json!({})).unwrap();
        let mut app = FilmcraftApp::new(session, &egui::Context::default());
        let first = app.control_document();
        assert!(first.same_document(app.control_document()), "nothing changed");
        let a = app.session.state.active_sequence.unwrap();
        app.session.execute("file.newSequence", json!({"name": "B"})).unwrap();
        assert_ne!(app.session.state.active_sequence, Some(a));
        let b = app.control_document();
        assert!(!first.same_document(b), "another sequence is another document");
        app.session.execute("markers.add", json!({})).unwrap();
        assert!(!b.same_document(app.control_document()), "an edit changes what the capture shows");
    }

    /// Mod: with the access tree off (nothing needed it), a `ui.*` request is not failed: it waits at the front of the
    /// queue while the tree comes on, then runs on a later pass and gets its real answer.
    #[test]
    fn a_ui_request_with_the_access_tree_off_waits_for_it_and_is_answered() {
        use craft::ui::runtime::windows::WindowHost;

        let mut session = filmcraft_engine::Session::default();
        session.execute("file.openDemoProject", json!({})).unwrap();
        let ctx = egui::Context::default();
        crate::framework::install_headless(&ctx);
        // this test runs the passes itself, without a harness that needs the tree
        crate::app::access_gate::unmark_headless(&ctx);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut app = FilmcraftApp::new(session, &ctx).with_control(rx);
        let pass = |app: &mut FilmcraftApp| {
            let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))), ..Default::default() };
            let _ = ctx.run_ui(input, |ui| {
                app.observe_access_tree(ui);
                app.drain_control(ui.ctx());
                app.control_after_pass(ui.ctx());
            });
        };
        let tree_settled = || WindowHost::of(&ctx).access_tree(egui::ViewportId::ROOT).is_some();
        for _ in 0..3 {
            pass(&mut app);
        }
        assert!(!tree_settled(), "nothing asked for the tree: it is off");

        let (request, reply) = crate::control::ControlRequest::new("ui.elements", json!({}));
        tx.send(request).unwrap();
        pass(&mut app);
        assert!(reply.try_recv().is_err(), "the request waits for the tree rather than run without it");
        let mut answer = None;
        for _ in 0..10 {
            pass(&mut app);
            if let Ok(found) = reply.try_recv() {
                answer = Some(found);
                break;
            }
        }
        let answer = answer.expect("the request ran once the tree had settled");
        assert_eq!(answer["ok"], true, "{answer}");
        assert!(tree_settled(), "the request kept the tree on");
    }
}
