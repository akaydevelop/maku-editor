//! Mod: the Maku Editor (幕) app icon, decoded once and kept as a texture. The ArtCraft wordmark
//! FilmCraft drew here was removed: its brand licence (`docs/brand/LICENSE-brand.txt`) says forks
//! must not use it.

const MAKU_ICON_PNG: &[u8] = include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.filmcraft.png");

/// The Maku Editor (幕) app icon decoded once and cached as a GPU texture.
pub fn maku_icon(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let id = egui::Id::unique("maku-app-icon");
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(t);
    }
    let img = image::load_from_memory_with_format(MAKU_ICON_PNG, image::ImageFormat::Png).ok()?.to_rgba8();
    let color = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
    let tex = ctx.load_texture("maku-app-icon", color, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    Some(tex)
}

/// Paint the Maku Editor (幕) app icon inside `rect`.
pub fn paint_maku_icon(painter: &egui::Painter, ctx: &egui::Context, rect: egui::Rect) -> bool {
    let Some(tex) = maku_icon(ctx) else { return false };
    painter.image(tex.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
    true
}
