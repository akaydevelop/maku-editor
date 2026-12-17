//! Unsaved changes dialog presentation.

use craft::quit::CloseScope;
use craft::ui::dialog::{HostedUnsavedChangesDialog, UnsavedChangesDialog};

pub fn dialog(scope: CloseScope, name: &str, key: &str, reason: Option<String>) -> HostedUnsavedChangesDialog {
    let mut dialog = UnsavedChangesDialog::new(scope, name).automation_key(key);
    if scope != CloseScope::Revert {
        // Production's Save Project stood 360 points across, less its margins.
        dialog = dialog
            .title(tl!("Save Project"))
            .message(tlf!("Save changes to “{name}” before closing?", name))
            .box_width(craft::ui::contract::LeastWidth::Points(344));
    }
    if let Some(reason) = reason {
        dialog = dialog.reason(reason);
    }
    HostedUnsavedChangesDialog::new(dialog)
}
