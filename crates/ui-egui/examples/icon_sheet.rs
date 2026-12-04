//! Mod: an icon sheet for auditing the code-drawn icons: every icon at 16, 24 and 32 points with
//! its name, light on dark, written to the PNG given as the first argument.
//! `cargo run -p filmcraft-ui-egui --example icon_sheet -- target/icons.png`

use egui::{Align2, Color32, FontId, Rect, pos2, vec2};
use egui_kittest::Harness;
use filmcraft_ui_egui::icons::{self, Icon};

const ICONS: &[(&str, Icon)] = &[
    ("Selection", Icon::Selection),
    ("TrackSelectFwd", Icon::TrackSelectFwd),
    ("TrackSelectBack", Icon::TrackSelectBack),
    ("Ripple", Icon::Ripple),
    ("Rolling", Icon::Rolling),
    ("RateStretch", Icon::RateStretch),
    ("Remix", Icon::Remix),
    ("Razor", Icon::Razor),
    ("Slip", Icon::Slip),
    ("Slide", Icon::Slide),
    ("Pen", Icon::Pen),
    ("Rectangle", Icon::Rectangle),
    ("Ellipse", Icon::Ellipse),
    ("Hand", Icon::Hand),
    ("Zoom", Icon::Zoom),
    ("Type", Icon::Type),
    ("Play", Icon::Play),
    ("Pause", Icon::Pause),
    ("StepBack", Icon::StepBack),
    ("StepFwd", Icon::StepFwd),
    ("GoToIn", Icon::GoToIn),
    ("GoToOut", Icon::GoToOut),
    ("PrevEdit", Icon::PrevEdit),
    ("NextEdit", Icon::NextEdit),
    ("MarkIn", Icon::MarkIn),
    ("MarkOut", Icon::MarkOut),
    ("Marker", Icon::Marker),
    ("Insert", Icon::Insert),
    ("Overwrite", Icon::Overwrite),
    ("Lift", Icon::Lift),
    ("Extract", Icon::Extract),
    ("Camera", Icon::Camera),
    ("Loop", Icon::Loop),
    ("Wrench", Icon::Wrench),
    ("Plus", Icon::Plus),
    ("Eye", Icon::Eye),
    ("EyeOff", Icon::EyeOff),
    ("Speaker", Icon::Speaker),
    ("Mute", Icon::Mute),
    ("Lock", Icon::Lock),
    ("Unlock", Icon::Unlock),
    ("SyncLock", Icon::SyncLock),
    ("Mic", Icon::Mic),
    ("Folder", Icon::Folder),
    ("Film", Icon::Film),
    ("Sequence", Icon::Sequence),
    ("Audio", Icon::Audio),
    ("Image", Icon::Image),
    ("Search", Icon::Search),
    ("ListView", Icon::ListView),
    ("IconView", Icon::IconView),
    ("Freeform", Icon::Freeform),
    ("NewItem", Icon::NewItem),
    ("Trash", Icon::Trash),
    ("Home", Icon::Home),
    ("Workspaces", Icon::Workspaces),
    ("Hamburger", Icon::Hamburger),
    ("ChevronDown", Icon::ChevronDown),
    ("ChevronRight", Icon::ChevronRight),
    ("Magnet", Icon::Magnet),
    ("Link", Icon::Link),
    ("ExternalLink", Icon::ExternalLink),
    ("Keyframe", Icon::Keyframe),
    ("Stopwatch", Icon::Stopwatch),
    ("Fx", Icon::Fx),
    ("Reset", Icon::Reset),
    ("Close", Icon::Close),
    ("Fullscreen", Icon::Fullscreen),
    ("Export", Icon::Export),
    ("Import", Icon::Import),
    ("Gear", Icon::Gear),
    ("Info", Icon::Info),
    ("Captions", Icon::Captions),
    ("Adjust", Icon::Adjust),
    ("Nest", Icon::Nest),
    ("Undo", Icon::Undo),
    ("Redo", Icon::Redo),
    ("Bell", Icon::Bell),
    ("Chat", Icon::Chat),
    ("Globe", Icon::Globe),
    ("Code", Icon::Code),
    ("Sparkle", Icon::Sparkle),
    ("Grid", Icon::Grid),
    ("Square", Icon::Square),
    ("Proxy", Icon::Proxy),
    ("Offline", Icon::Offline),
    ("TrackMaskBack", Icon::TrackMaskBack),
    ("TrackMaskBackFrame", Icon::TrackMaskBackFrame),
    ("TrackMaskFwdFrame", Icon::TrackMaskFwdFrame),
    ("TrackMaskFwd", Icon::TrackMaskFwd),
    ("SortIcons", Icon::SortIcons),
    ("Automate", Icon::Automate),
    ("Star", Icon::Star),
    ("ChevronLeft", Icon::ChevronLeft),
    ("ArrowUp", Icon::ArrowUp),
    ("Drive", Icon::Drive),
    ("Network", Icon::Network),
    ("Clock", Icon::Clock),
    ("Monitor", Icon::Monitor),
    ("Sun", Icon::Sun),
    ("Moon", Icon::Moon),
    ("Eyedropper", Icon::Eyedropper),
    ("Bug", Icon::Bug),
    ("Glow", Icon::Glow),
    ("Shake", Icon::Shake),
    ("Bounce", Icon::Bounce),
    ("Waves", Icon::Waves),
    ("Distort", Icon::Distort),
    ("Blur", Icon::Blur),
    ("Shadow", Icon::Shadow),
    ("Palette", Icon::Palette),
    ("Copy", Icon::Copy),
    ("Paste", Icon::Paste),
    ("FreezeFrame", Icon::FreezeFrame),
    ("Reorganize", Icon::Reorganize),
];

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "icons.png".into());
    let cols = 6usize;
    let (cw, ch) = (230.0_f32, 52.0_f32);
    let rows = ICONS.len().div_ceil(cols);
    let size = vec2(cw * cols as f32 + 16.0, ch * rows as f32 + 16.0);
    let mut h = Harness::builder().with_size(size).with_pixels_per_point(2.0).wgpu().build_ui(move |ui| {
        filmcraft_ui_egui::framework::install_headless(ui.ctx());
        let p = ui.painter();
        p.rect_filled(ui.max_rect(), 0.0, Color32::from_gray(30));
        for (n, (name, icon)) in ICONS.iter().enumerate() {
            let o = pos2(8.0 + (n % cols) as f32 * cw, 8.0 + (n / cols) as f32 * ch);
            let mut x = o.x;
            for s in [16.0_f32, 24.0, 32.0] {
                icons::paint(p, Rect::from_min_size(pos2(x, o.y + (34.0 - s) / 2.0), vec2(s, s)), *icon, Color32::from_gray(225));
                x += s + 8.0;
            }
            p.text(pos2(x + 2.0, o.y + 17.0), Align2::LEFT_CENTER, format!("{n} {name}"), FontId::proportional(12.0), Color32::from_gray(200));
        }
    });
    h.run();
    match h.render() {
        Ok(img) => {
            img.save(&out).expect("write the sheet");
            println!("{out}");
        }
        Err(e) => eprintln!("no renderer: {e}"),
    }
}
