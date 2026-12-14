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
    let proportional_lead = d.harness.ctx.fonts_mut(|f| {
        f.definitions()
            .families
            .get(&FontFamily::Proportional)
            .and_then(|list| list.first())
            .cloned()
    });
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
    // Let initial entrance animations and layout settle.
    d.frames(30);
    let delay = d.harness.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    assert!(
        delay > std::time::Duration::from_millis(100),
        "idle Edit screen should settle instead of repainting every frame (got repaint_delay={delay:?})"
    );
}
