//! Opaque sRGB editing for colour dialogs and form colour requests.

use std::{cell::RefCell, rc::Rc};

use craft::color_ui::ui::{ColorPicker, ColorPickerLayout, ColorPickerOutput, PanelSession, PickedColor, SystemPanel};
use craft::theme::{Rgba, Srgba};
use craft::ui::contract::Bind;
use filmcraft_project::HexColor;

/// The source of the app's system colour panel.
#[derive(Clone, Default)]
pub enum ColorPanelSource {
    /// The platform's colour panel.
    #[default]
    System,
    /// A panel the harness scripts.
    Scripted(Rc<RefCell<dyn FnMut([u8; 3]) -> Result<Box<dyn PanelSession>, String>>>),
    /// No system panel.
    Off,
}

impl ColorPanelSource {
    /// A slot whose sessions open from this source; `None` for `Off`.
    pub fn slot(&self) -> Option<SystemPanel> {
        match self {
            ColorPanelSource::System => Some(SystemPanel::new()),
            ColorPanelSource::Scripted(open) => {
                let open = Rc::clone(open);
                Some(SystemPanel::with(move |color| (open.borrow_mut())(color)))
            }
            ColorPanelSource::Off => None,
        }
    }

    /// The picker layout for this source: Choose Color shows only when a panel can open. Where the platform has no
    /// system panel, the editor shows inline, as production's did off macOS.
    pub fn layout(&self) -> ColorPickerLayout {
        match self {
            ColorPanelSource::System if craft::window::color_panel::available() => ColorPickerLayout::SystemPanel,
            ColorPanelSource::System | ColorPanelSource::Off => ColorPickerLayout::Compact,
            ColorPanelSource::Scripted(_) => ColorPickerLayout::SystemPanel,
        }
    }
}

/// A colour value being edited before confirmation.
#[derive(Clone, Debug)]
pub struct ColorDraft {
    /// The current colour.
    pub color: PickedColor,
}

impl ColorDraft {
    /// A draft of opaque sRGB bytes.
    pub fn new(rgb: [u8; 3]) -> Self {
        Self { color: picked(rgb) }
    }

    /// The current opaque sRGB colour.
    pub fn value(&self) -> HexColor {
        HexColor(bytes(self.color))
    }
}

pub fn picked([r, g, b]: [u8; 3]) -> PickedColor {
    PickedColor::rgb(Srgba::from(Rgba::rgb(r, g, b)))
}

pub fn bytes(color: PickedColor) -> [u8; 3] {
    let [r, g, b, _] = color.color.to_rgba().0;
    [r, g, b]
}

/// Shows the editor over `value`, which takes its edits, in `layout` (`ColorPanelSource::layout` of the app's source,
/// so no Choose Color button shows when no panel is offered). `panel` lends a system panel slot to the picker; a
/// hosted dialog passes `None`: the app holds the panel, offered where the layout is `SystemPanel`, and the dialog
/// keeps the output's Choose press and edits as its next `ColorEditorEvent`, and the panel reaches it through
/// the hosted panel driver. Incomplete hex digits stay in the hex field and the colour stays the last valid one, as production's
/// editor kept them, so a Choose press with half-typed digits opens the panel on that colour.
pub fn show(ui: &mut egui::Ui, prefix: &str, value: &mut PickedColor, panel: Option<&mut SystemPanel>, layout: ColorPickerLayout) -> ColorPickerOutput {
    let picker = ColorPicker::new(tl!("Color"), Bind::bound(value))
        .layout(layout)
        .automation_key(prefix)
        .keeps_incomplete_hex(true)
        // Production's colour editors opened with nothing focused.
        .hex_unfocused(true)
        // Production said what the hex field wants under it while its digits were no colour, in its own words. The
        // picker's own note line, not a words override around it: an override applied inside a dialog body would be
        // re-derived in each of the body's measuring runs.
        .incomplete_hex_note(tl!("Enter six hex digits, for example FF80C0."));
    match panel {
        Some(panel) => picker.system_panel(panel).show(ui),
        None => picker.hosted_panel(layout == ColorPickerLayout::SystemPanel).show(ui),
    }
}

/// What a hosted colour editor reports to the shell in one pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColorEditorEvent {
    /// The user edited the colour; the payload is the colour after the edits. An open panel is set to it.
    Values(PickedColor),
    /// The user pressed Choose Color; the payload is the editor's colour, which the panel opens with.
    Choose(PickedColor),
    /// The editor stopped editing a colour while its dialog stays open (the palette manager back at its list); an
    /// open panel closes.
    Done,
}

impl ColorEditorEvent {
    /// The event of a pass of [`show`]: its Choose press, else its edits, with `value`, the colour after them.
    pub fn of(output: &ColorPickerOutput, value: PickedColor) -> Option<ColorEditorEvent> {
        if output.choose {
            Some(ColorEditorEvent::Choose(value))
        } else if !output.events.is_empty() {
            Some(ColorEditorEvent::Values(value))
        } else {
            None
        }
    }
}
