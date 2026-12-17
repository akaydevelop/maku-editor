//! Shared command form sizing and owner responses.

use craft::ui::contract::LeastWidth;
use craft::ui::dialog::{Dialog, StandardPrompt};

/// The content width of production's Edit, Clip and File menu dialogs (Paste Attributes, Make Subclip, Clip Speed /
/// Duration): 360 points across, less the dialog's padding on both sides.
pub const CLIP_DIALOG: LeastWidth = LeastWidth::Points(344);

/// The content width of production's other menu dialogs (Find, Project Settings, Properties, Automate To Sequence):
/// 420 points across, less the dialog's padding.
pub const MENU_DIALOG: LeastWidth = LeastWidth::Points(404);

/// A form dialog at least `width` wide, as production's window of that dialog stood: `ParamDialog::shaped`'s shape.
pub fn width<'a>(width: LeastWidth) -> impl FnOnce(Dialog<'a>) -> Dialog<'a> {
    move |dialog| dialog.least_width(width)
}

/// What a form's owner answers to the form's OK.
pub enum Accepted {
    /// Close the form.
    Close,
    /// Keep the form open with a note.
    KeepOpen(String),
    /// Enable OK again and show the message until a value changes; the form stays open.
    Refused(String),
    /// Ask a confirmation before closing.
    Confirm(Box<StandardPrompt>),
    /// Keep OK held: the owner answers it from `each_pass`.
    Later,
}

/// What a form's owner answers to an action button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActionDone {
    /// Keep the form open.
    #[default]
    Stay,
    /// Close the form.
    Close,
}
