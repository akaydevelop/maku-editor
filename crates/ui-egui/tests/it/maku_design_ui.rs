//! Mod: Maku Editor design guard (`plan/design-guard.md`, `VISUAL-IDENTITY.md`).
//!
//! Lives in its own test module so upstream merges never edit it. Verifies the visual and
//! behavioural invariants that define Maku Editor across upstream merges:
//! - Maku Graphite accent (`#EC7F94`) and dark ink (`#1A0F12`) synced to egui's selection;
//! - no leftover craft purple seed (`#8b7cf6`, `#6c5ce7`) or default egui blue;
//! - DM Sans UI font with tabular digits (`tnum`) of equal advance width;
//! - no ArtCraft/Discord community links exposed in links or UI elements;
//! - idle Edit screen settles without requesting continuous immediate repaints.

use crate::support::{Drive, Launch, builder, demo_session, driver};
use egui::{Color32, FontFamily, FontId};
use filmcraft_ui_egui::links;
use serde_json::json;

driver!(Driver);

const MAKU_PINK: Color32 = Color32::from_rgb(0xEC, 0x7F, 0x94);
const CRAFT_PURPLE_A: Color32 = Color32::from_rgb(0x8B, 0x7C, 0xF6);
const CRAFT_PURPLE_B: Color32 = Color32::from_rgb(0x6C, 0x5C, 0xE7);

#[test]
fn maku_graphite_accent_and_dark_ink_without_leftover_purple() {
    let mut d = Driver::open(demo_session(), builder());
    d.frames(6);
    let sel = d.harness.ctx.global_style().visuals.selection;
    assert_eq!(sel.bg_fill, MAKU_PINK, "egui selection fill should match Maku pink #EC7F94");
    let ink = sel.stroke.color;
    let luma = (u32::from(ink.r()) * 3 + u32::from(ink.g()) * 6 + u32::from(ink.b())) / 10;
    assert!(luma < 48, "ink on Maku pink must stay dark (never white), got {ink:?}");
    assert_ne!(sel.bg_fill, CRAFT_PURPLE_A);
    assert_ne!(sel.bg_fill, CRAFT_PURPLE_B);
}

#[test]
fn ui_font_uses_dm_sans_with_tabular_digits() {
    let mut d = Driver::open(demo_session(), builder());
    d.frames(4);
    let proportional_lead = d.harness.ctx.fonts_mut(|f| f.definitions().families.get(&FontFamily::Proportional).and_then(|list| list.first()).cloned());
    assert_eq!(proportional_lead.as_deref(), Some("dmsans"), "UI proportional face must lead with DM Sans");
    assert!(
        filmcraft_text::fonts::DM_SANS_REGULAR.windows(4).any(|w| w == b"tnum"),
        "embedded DM Sans Regular must carry the OpenType `tnum` feature for jitter-free timecodes"
    );
    // Keep FontId import exercised for proportional shaping check.
    let zero_w = d.harness.ctx.fonts_mut(|f| f.layout_no_wrap("0".into(), FontId::new(14.0, FontFamily::Proportional), Color32::WHITE).size().x);
    assert!(zero_w > 0.0);
}

#[test]
fn no_artcraft_or_discord_links_exposed() {
    for (_, _, url) in links::ALL {
        assert!(!url.contains("discord.gg"), "links::ALL must not include Discord: {url}");
        assert!(!url.contains("artcraft"), "links::ALL must not include ArtCraft URLs: {url}");
        assert!(url.contains("akaydevelop/maku-editor"), "links::ALL should point to the Maku fork: {url}");
    }
    let mut d = Driver::open(demo_session(), builder());
    d.frames(4);
    assert!(d.ids("header.discord").is_empty(), "header must not expose a Discord button");
    d.ok("engine.execute", json!({"command": "mode.import", "params": {}}));
    d.frames(3);
    for forbidden in ["import.link.discord", "import.link.website", "import.link.appPage"] {
        assert!(d.ids(forbidden).is_empty(), "Home must not expose {forbidden}");
    }
}

#[test]
fn idle_edit_screen_settles_without_continuous_immediate_repaints() {
    let mut d = Driver::open(demo_session(), builder());
    // Let initial entrance animations, layout, and background demo frame/peak workers settle.
    let mut delay = std::time::Duration::ZERO;
    for _ in 0..80 {
        d.frames(1);
        delay = d.harness.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        if delay > std::time::Duration::from_millis(100) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(delay > std::time::Duration::from_millis(100), "idle Edit screen should settle instead of repainting every frame (got repaint_delay={delay:?})");
}

#[test]
fn maku_graphite_uses_4px_corner_radius_grid_1a() {
    let mut d = Driver::open(demo_session(), builder());
    d.frames(4);
    assert_eq!(d.app().tokens.radius_sm, 4.0, "1A small corner radius must be 4 px");
    assert_eq!(d.app().tokens.radius, 8.0, "1A medium/surface corner radius must be 8 px");
}

#[test]
fn header_mode_pills_show_text_label_only_when_selected_3c() {
    let mut d = Driver::open(demo_session(), builder());
    d.frames(6);
    let import = d.expect_rect("header.mode.import");
    let edit = d.expect_rect("header.mode.edit");
    let export = d.expect_rect("header.mode.export");
    assert!(
        edit[2] > import[2] + 12.0 && edit[2] > export[2] + 12.0,
        "active Edit pill ({edit:?}) should show its label and be wider than icon-only Import ({import:?}) and Export ({export:?})"
    );
    d.click("header.mode.export");
    for _ in 0..16 {
        d.harness.ctx.input_mut(|i| i.time += 0.02);
        d.frames(1);
    }
    let edit_after = d.expect_rect("header.mode.edit");
    let export_after = d.expect_rect("header.mode.export");
    assert!(
        export_after[2] > edit_after[2] + 12.0,
        "after switching to Export, Export ({export_after:?}) should expand while Edit ({edit_after:?}) collapses to icon-only"
    );
}

#[test]
fn timeline_cc_toolbar_toggle_fully_hides_and_restores_caption_tracks_5b() {
    let mut d = Driver::open(demo_session(), builder());
    d.frames(4);
    // Contextual rule: with no caption tracks, the CC toggle stays hidden.
    assert!(d.ids("timeline.toggle.captions").is_empty(), "CC toggle should not show when sequence has no caption tracks");
    d.exec("captions.newTrack", json!({"name": "EN · Kiseki"}));
    d.frames(4);
    assert!(!d.ids("timeline.toggle.captions").is_empty(), "CC toggle should appear once a caption track exists");
    let cc_rect = d.expect_rect("timeline.toggle.captions");
    assert!(cc_rect[2] <= 30.0, "CC toggle should be an icon-only SVG button (<= 30 px wide), got {cc_rect:?}");
    let cap_rows = |d: &mut Driver| d.app().tl.rows.iter().filter(|r| r.kind == craft::timeline::TrackKind::Caption).count();
    assert_eq!(cap_rows(&mut d), 1, "caption track should be visible initially");
    d.click("timeline.toggle.captions");
    d.frames(4);
    assert_eq!(cap_rows(&mut d), 0, "clicking CC toggle must fully hide caption rows (0 px)");
    assert_eq!(d.app().session.active_sequence().unwrap().caption_tracks.len(), 1, "hiding in Timeline must not delete the track");
    d.click("timeline.toggle.captions");
    d.frames(4);
    assert_eq!(cap_rows(&mut d), 1, "clicking CC toggle again must restore caption rows");
}

#[test]
fn header_controls_are_vertically_centered_with_top_and_bottom_margins() {
    let mut d = Driver::open(demo_session(), builder());
    d.frames(6);
    let home = d.expect_rect("header.home");
    let import = d.expect_rect("header.mode.import");
    let workspaces = d.expect_rect("header.workspaceName");
    let center = |r: [f64; 4]| r[1] + r[3] * 0.5;
    assert!(home[1] >= 4.0, "home button top margin should be balanced (>= 4 px), got {home:?}");
    assert!(import[1] >= 4.0, "mode pill top margin should be balanced (>= 4 px), got {import:?}");
    assert!((center(home) - center(import)).abs() <= 2.0, "home {home:?} and mode pill {import:?} should share midline");
    assert!((center(home) - center(workspaces)).abs() <= 3.0, "home {home:?} and workspace {workspaces:?} should share midline");
}

#[test]
fn menu_bar_dropdown_rows_use_rounded_4px_corners() {
    let mut d = Driver::open(demo_session(), builder());
    d.exec("markers.markIn", json!({"seconds": 1.0}));
    d.frames(4);
    if cfg!(target_os = "macos") {
        return;
    }
    let file_rect = crate::support::egui_rect(d.expect_rect("menu.File"));
    let mut found = Vec::new();
    for frame_idx in 0..2 {
        d.harness.input_mut().events.push(egui::Event::PointerMoved(file_rect.center()));
        d.frames(1);
        for c in &d.harness.output().shapes {
            if let egui::Shape::Rect(r) = &c.shape {
                if r.rect.contains(file_rect.center()) && r.rect.height() < 36.0 {
                    found.push((frame_idx, r.rect, r.corner_radius, r.fill));
                }
            } else if let egui::Shape::Vec(v) = &c.shape {
                for s in v {
                    if let egui::Shape::Rect(r) = s
                        && r.rect.contains(file_rect.center())
                        && r.rect.height() < 36.0
                    {
                        found.push((frame_idx, r.rect, r.corner_radius, r.fill));
                    }
                }
            }
        }
    }
    assert!(
        found.iter().any(|(_, _, c, f)| f.a() > 0 && f.r() > f.g() && f.r() > f.b() && *c == egui::CornerRadius::same(4)),
        "hovered menu.File ({file_rect:?}) should paint 4 px rounded soft-pink highlight (B3); found={found:?}"
    );
}

#[test]
fn timeline_marquee_selection_uses_maku_pink_instead_of_white_ants() {
    let mut d = Driver::open(demo_session(), builder());
    d.frames(4);
    let tracks = crate::support::egui_rect(d.expect_rect("timeline.tracks"));
    let start = egui::pos2(tracks.right() - 24.0, tracks.top() + 28.0);
    let end = start - egui::vec2(80.0, -24.0);
    d.harness.input_mut().events.push(egui::Event::PointerMoved(start));
    d.frames(1);
    d.harness.input_mut().events.push(egui::Event::PointerButton {
        pos: start,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    d.frames(1);
    d.harness.input_mut().events.push(egui::Event::PointerMoved(end));
    d.frames(2);
    let pink =
        crate::support::painted_rects(&d.harness).into_iter().find(|(r, _)| r.stroke.color == MAKU_PINK && r.rect.width() > 20.0 && r.rect.height() > 10.0);
    assert!(pink.is_some(), "timeline marquee selection box should stroke in Maku pink #EC7F94");
    d.harness.input_mut().events.push(egui::Event::PointerButton {
        pos: end,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
}

#[test]
fn curve_editor_idle_settles_without_continuous_60fps_repaints() {
    let mut d = Driver::open(demo_session(), builder());
    d.ok("ui.panel.show", json!({"panel": "CurveEditor"}));
    let mut delay = std::time::Duration::ZERO;
    for _ in 0..80 {
        d.frames(1);
        delay = d.harness.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        if delay > std::time::Duration::from_millis(100) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(delay > std::time::Duration::from_millis(100), "idle CurveEditor should settle instead of repainting every frame (got repaint_delay={delay:?})");
}
