//! Mod: Frame Clipboard panel, FilmCraft's native counterpart of a copy-frame / paste-image
//! extension. Copy Frame puts the Program frame at the playhead on the system clipboard (and keeps
//! a PNG when Settings ▸ Frame Clipboard says so); Paste Frame brings the clipboard's image (or
//! image files copied in the file manager) into the project and onto the Timeline at the playhead,
//! over the clips or inserted, as one undo step. The engine side is `frames.copyFrame` and
//! `frames.placeImages`.
//!
//! Automation ids: `frameClipboard.copy`, `frameClipboard.paste`, `frameClipboard.mode.overlay`,
//! `frameClipboard.mode.insert`, `frameClipboard.settings`.

use egui::{Rect, vec2};
use serde_json::json;

use crate::FilmcraftApp;
use crate::icons::Icon;

/// Copy Frame: render, then put the pixels on the system clipboard.
pub fn copy(app: &mut FilmcraftApp, ctx: &egui::Context) -> Result<String, String> {
    let r = app.session.execute("frames.copyFrame", json!({})).map_err(|e| e.to_string())?;
    let path = r["path"].as_str().unwrap_or_default().to_string();
    let img = image::open(&path).map_err(|e| format!("{path}: {e}"))?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let image = std::sync::Arc::new(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()));
    let _written = craft::ui::runtime::commands::ClipboardHandle::of(ctx)
        .offer(&[craft::ui::runtime::commands::ClipItem::Image(image)])
        .map_err(|e| tlf!("Could not copy the frame: {e}", e = e.to_string()).to_string())?;
    let tc = r["timecode"].as_str().unwrap_or_default();
    Ok(if r["kept"].as_bool() == Some(true) { tlf!("Frame {tc} copied and saved to {path}", tc, path) } else { tlf!("Frame {tc} copied", tc) })
}

/// Paste Frame: image files copied in the file manager, or the clipboard's image (saved as a PNG
/// first), placed at the playhead.
pub fn paste(app: &mut FilmcraftApp, ctx: &egui::Context, mode: &str) -> Result<String, String> {
    let clipboard = craft::ui::runtime::commands::ClipboardHandle::of(ctx);
    let paths = match clipboard.read_files() {
        Ok(Some(files)) if !files.is_empty() => files.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
        _ => {
            let image = clipboard.read_image().ok().flatten().ok_or_else(|| tl!("The clipboard has no image.").to_string())?;
            let img = image::RgbaImage::from_raw(image.width, image.height, image.rgba).ok_or("the image on the clipboard is malformed")?;
            let mut png = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
            vec![filmcraft_engine::paste_media::save_pasted_image(&mut app.session, &png).map_err(|e| e.to_string())?]
        }
    };
    let n = paths.len();
    app.session.execute("frames.placeImages", json!({"paths": paths, "mode": mode})).map_err(|e| e.to_string())?;
    Ok(tlf!("Pasted {n} image(s) at the playhead", n))
}

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 6.0))).id_salt("frame-clipboard"));
    let ui = &mut child;
    let mut mode = app.session.prefs.frame_clipboard.paste_mode.clone();
    let has_seq = app.session.active_sequence().is_some();
    let mut act: Option<bool> = None; // Some(true) copy, Some(false) paste
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
        let r = ui
            .add_enabled_ui(has_seq, |ui| {
                crate::icons::button(ui, Icon::Copy, 34.0, false, &t, tl!("Copy Frame: the Program frame at the playhead to the clipboard"))
            })
            .inner;
        if has_seq && r.clicked() {
            act = Some(true);
        }
        app.auto.add("frameClipboard.copy", r.rect, tl!("Copy Frame"));
        let r = ui
            .add_enabled_ui(has_seq, |ui| {
                crate::icons::button(ui, Icon::Paste, 34.0, false, &t, tl!("Paste Frame: the clipboard's image onto the Timeline at the playhead"))
            })
            .inner;
        if has_seq && r.clicked() {
            act = Some(false);
        }
        app.auto.add("frameClipboard.paste", r.rect, tl!("Paste Frame"));
        ui.separator();
        for (id, label, hint) in [
            ("overlay", tl!("Over"), tl!("Paste over the clips, on the first free track")),
            ("insert", tl!("Insert"), tl!("Paste and push the clips after the playhead later")),
        ] {
            let r = ui.selectable_label(mode == id, label).on_hover_text(hint);
            if r.clicked() && mode != id {
                mode = id.to_string();
                if let Err(e) = app.session.execute("prefs.set", json!({"key": "frameClipboard.pasteMode", "value": id})) {
                    app.ui.status = e.to_string();
                }
            }
            app.auto.add(&format!("frameClipboard.mode.{id}"), r.rect, label);
        }
        let r = crate::icons::button(ui, Icon::Gear, 24.0, false, &t, tl!("Frame Clipboard settings: folder, file names, bin"));
        if r.clicked() {
            let _ = crate::panels::settings::open(app, "frameClipboard");
        }
        app.auto.add("frameClipboard.settings", r.rect, tl!("Frame Clipboard settings"));
    });
    if !has_seq {
        ui.label(egui::RichText::new(tl!("Open a sequence first.")).color(t.text_dim).size(11.0));
    }
    let Some(copying) = act else { return };
    let r = if copying { copy(app, ui.ctx()) } else { paste(app, ui.ctx(), &mode) };
    app.ui.status = match r {
        Ok(s) | Err(s) => s,
    };
}
