//! UI widget modules and thin Maku-specific helpers.

pub mod color_picker;

/// Give an egui widget a spoken name for screen readers and automation.
pub fn accessible_name(r: egui::Response, label: &str) -> egui::Response {
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Unknown, true, label));
    r
}

/// Mod: frosted-glass backdrop (a Gaussian-blurred, smoothly vignetted, dimmed still of the window,
/// see [`crate::backdrop`]), painted strictly behind modal popup dialogs (never behind right-click
/// context menus or hamburger menus).
pub fn paint_modal_backdrop(painter: &egui::Painter, screen: egui::Rect, alpha_mul: f32) {
    let k = alpha_mul.clamp(0.0, 1.0);
    let _ = crate::backdrop::paint(painter, screen, k);
}
