//! Mod: smoke tests for Maku's native panels and Maku's start page (`panels::import_mode`).
//!
//! Verifies that Maku's native docked panels (`QuickTools`, `CurveEditor`, `AnchorPoint`,
//! `DialogueLeveler`, `Notebook`, `Assets`), the `FxPalette` popup (`window.fxPalette`), and
//! `AutoOrganize` (`app.settings.organize`) open and render cleanly without panics, and that both
//! `Mode::Home` and `Mode::Import` show Maku's start page without ArtCraft/Discord branding.

use crate::support::{Drive, Launch, builder, demo_session, driver, painted_texts};
use filmcraft_ui_egui::state::Mode;
use serde_json::json;

driver!(Driver);

#[test]
fn maku_native_panels_open_and_render_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    // Keep Assets isolated from the host's real home directory so the smoke test stays instant.
    std::fs::write(
        dir.path().join("assets_library.json"),
        serde_json::to_vec(&json!({
            "roots": [],
            "current": null,
            "favorites_only": false,
            "favorites": [],
            "subfolders": false,
            "kind": "all",
            "size": 150.0,
            "expanded": []
        }))
        .unwrap(),
    )
    .unwrap();
    let mut session = demo_session();
    session.prefs_path = Some(dir.path().join("preferences.json"));

    let mut d = Driver::open(session, builder());
    for (panel, element) in [
        ("QuickTools", "quickTools.settings"),
        ("CurveEditor", "curves.apply"),
        ("AnchorPoint", "anchor.point.center"),
        ("DialogueLeveler", "leveler.apply"),
        ("Notebook", "notebook.search"),
        ("Assets", "assets.search"),
    ] {
        d.ok("ui.panel.show", json!({"panel": panel}));
        d.frames(2);
        assert!(d.has(&format!("panel.tab.{panel}")), "{panel} should open as a docked panel");
        assert!(d.has(element), "{panel} should register {element}: {:?}", d.ids(element.split('.').next().unwrap()));
    }

    // FX Palette (floating modal opened via Window -> Effects Palette)
    d.menu("window.fxPalette");
    d.frames(2);
    assert!(d.has("fxPalette.modal"), "FxPalette modal should open");
    assert!(d.has("fxPalette.search"), "FxPalette search field should render");
    d.ok("ui.key", json!({"key": "Escape"}));
    d.frames(2);
    assert!(!d.has("fxPalette.modal"), "Escape should close FxPalette");

    // Re-Organize rules page in Preferences (AutoOrganize)
    d.menu("app.settings.organize");
    d.frames(2);
    assert!(d.has("settings.organize.addRule"), "AutoOrganize settings page should render");
    d.click("settings.cancel");
    d.frames(2);
}

#[test]
fn home_and_import_render_maku_start_page_without_artcraft_branding() {
    let mut d = Driver::open(demo_session(), builder());
    for (trigger, expected_mode) in [("header.home", Mode::Home), ("header.mode.import", Mode::Import)] {
        d.click(trigger);
        d.frames(3);
        assert_eq!(d.app().ui.mode, expected_mode);
        assert!(d.has("import.file.open"), "{expected_mode:?} should render import.file.open");
        assert!(d.has("import.file.import"), "{expected_mode:?} should render import.file.import");
        assert!(d.has("import.link.github"), "{expected_mode:?} should render import.link.github");
        assert!(d.has("import.link.reportIssue"), "{expected_mode:?} should render import.link.reportIssue");

        for forbidden in ["header.discord", "import.link.discord", "import.link.website", "import.link.appPage", "home.link.discord"] {
            assert!(d.ids(forbidden).is_empty(), "{expected_mode:?} must not expose {forbidden}");
        }

        let painted: String = painted_texts(&d.harness).iter().map(|t| t.galley.text()).collect::<Vec<_>>().join("\n");
        assert!(painted.contains("Maku Editor"), "{expected_mode:?} footer should show Maku branding");
        assert!(!painted.contains("ArtCraft"), "{expected_mode:?} must not show ArtCraft branding");
        assert!(!painted.contains("Discord"), "{expected_mode:?} must not show Discord branding");
    }
}
