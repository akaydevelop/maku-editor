//! Mod: when the control channel and the agent link may keep egui's AccessKit tree on.
//!
//! Building the tree costs a few milliseconds a pass, and with it on the Timeline and still-panel replays refuse to
//! run. Only a `ui.*` request (`ui.click`, `ui.elements`, `ui.accessTree`, `ui.screenshot`, …) reads the tree, so it
//! stays on for [`KEEP`] after the last one and while a screenshot is pending, then goes off again.
//!
//! The gate is pure: every method takes the time, and the app does the egui calls its answers ask for.

use std::time::Duration;

use craft::ui::runtime::motion::Instant;

/// How long the tree stays on after the last request that needed it.
pub(crate) const KEEP: Duration = Duration::from_secs(5);

/// Whether a control request reads the access tree.
pub(crate) fn needs_tree(method: &str) -> bool {
    method.starts_with("ui.")
}

/// The marker a context carries when a test harness runs it: `egui_kittest` expects the tree of every pass and
/// panics without one, so such a context keeps it on.
fn headless_id() -> egui::Id {
    static ID: std::sync::OnceLock<egui::Id> = std::sync::OnceLock::new();
    *ID.get_or_init(|| egui::Id::unique("filmcraft.accessGate.headless"))
}

/// A test harness runs `ctx` (set by `framework::install_headless_framed`): the tree is never turned off.
pub(crate) fn mark_headless(ctx: &egui::Context) {
    ctx.data_mut(|data| data.insert_temp(headless_id(), true));
}

/// `ctx` is no harness's after all: a test that runs the passes itself.
#[cfg(test)]
pub(crate) fn unmark_headless(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove_temp::<bool>(headless_id()));
}

/// Whether a test harness runs `ctx`.
pub(crate) fn is_headless(ctx: &egui::Context) -> bool {
    ctx.data(|data| data.get_temp::<bool>(headless_id())).unwrap_or(false)
}

#[derive(Default)]
pub(crate) struct AccessTreeGate {
    /// The tree stays on until then.
    keep_until: Option<Instant>,
    /// Maku turned the tree off at the end of the last pass and nothing of Maku's has turned it on since.
    maku_off: bool,
    /// A screen reader (eframe turns the tree on when one activates) holds the tree on: Maku leaves it alone.
    external: bool,
}

impl AccessTreeGate {
    /// A request needed the tree at `now`.
    pub(crate) fn need(&mut self, now: Instant) {
        self.keep_until = Some(now + KEEP);
    }

    /// Maku turned the tree on (a request waits for it, or the agent server started and does it itself).
    pub(crate) fn enabled(&mut self) {
        self.maku_off = false;
    }

    /// The start of a UI pass, `tree_on` being whether the pass builds the tree. On although Maku turned it off and
    /// has not turned it on since can only be a screen reader activating: the tree stays on until a pass sees it off
    /// that Maku did not switch off (the screen reader went away).
    pub(crate) fn observe(&mut self, tree_on: bool) {
        if tree_on {
            if self.maku_off {
                self.external = true;
                self.maku_off = false;
            }
        } else if self.external {
            self.external = false;
        }
    }

    /// The end of a pass, after the framework turned the tree on again: whether to turn it off.
    /// `pending`: a screenshot waits and reads it.
    pub(crate) fn off_at_pass_end(&mut self, now: Instant, pending: bool) -> bool {
        let kept = self.keep_until.is_some_and(|until| now < until);
        if self.external || pending || kept {
            return false;
        }
        self.maku_off = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_on_while_a_request_was_recent_and_goes_off_after_the_idle_span() {
        let start = Instant::now();
        let mut gate = AccessTreeGate::default();
        gate.need(start);
        assert!(!gate.off_at_pass_end(start + KEEP / 2, false));
        assert!(gate.off_at_pass_end(start + KEEP + Duration::from_millis(1), false));
    }

    #[test]
    fn a_later_request_extends_the_span() {
        let start = Instant::now();
        let mut gate = AccessTreeGate::default();
        gate.need(start);
        gate.need(start + KEEP / 2);
        assert!(!gate.off_at_pass_end(start + KEEP + Duration::from_millis(1), false));
    }

    #[test]
    fn nothing_requested_means_off() {
        let mut gate = AccessTreeGate::default();
        assert!(gate.off_at_pass_end(Instant::now(), false));
    }

    #[test]
    fn stays_on_while_a_capture_is_pending() {
        let start = Instant::now();
        let mut gate = AccessTreeGate::default();
        gate.need(start);
        let late = start + KEEP * 10;
        assert!(!gate.off_at_pass_end(late, true));
        assert!(gate.off_at_pass_end(late, false));
    }

    #[test]
    fn a_tree_that_came_on_after_maku_turned_it_off_is_never_turned_off() {
        let start = Instant::now();
        let mut gate = AccessTreeGate::default();
        assert!(gate.off_at_pass_end(start, false));
        // the next pass builds the tree: nobody of Maku's asked for it
        gate.observe(true);
        let late = start + KEEP * 10;
        for _ in 0..3 {
            assert!(!gate.off_at_pass_end(late, false));
            gate.observe(true);
        }
        // the screen reader goes away: Maku is back in charge
        gate.observe(false);
        assert!(gate.off_at_pass_end(late, false));
    }

    #[test]
    fn a_tree_maku_turned_on_is_its_own() {
        let start = Instant::now();
        let mut gate = AccessTreeGate::default();
        assert!(gate.off_at_pass_end(start, false));
        gate.observe(false);
        gate.enabled();
        gate.need(start);
        gate.observe(true);
        assert!(gate.off_at_pass_end(start + KEEP * 2, false));
    }
}
