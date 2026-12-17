//! The header bar (Premiere 26 layout): Home and Import / Edit / Export on the left, the document
//! title centred, the workspace name and quick actions on the right. The menus follow the mode
//! tabs; on macOS the native menu bar carries them as well.
//!
//! Mod (Maku UI/UX Polish — 3C + 4A):
//! - Mode tabs render as a sunken pill group (`8 px` radius) with filled Material icons and a solid
//!   pink active pill (`4 px` nested radius, dark ink) that smoothly animates to show the text
//!   label only for the selected mode, separated from the menu bar by a vertical hairline divider.
//! - Right-side header buttons use filled Material icons with smooth hover transitions, a hairline
//!   divider before integrated window chrome buttons, and an `8 px` vertical tooltip gap.

use std::cell::RefCell;

use craft::behavior::IconId;
use craft::menu::MenuBarUi;
use craft::ui::contract::{BodyCx, ShowContainer as _};
use craft::ui::patterns::dock::{SwitcherActions, SwitcherKind, WorkspaceSwitcher};
use craft::ui::primitives::{IconSpec, paint_icon};
use craft::ui::runtime::commands::CommandRef;
use craft::ui::runtime::env::Env;
use craft::ui::runtime::windows::WindowHost;
use craft::ui::shell::{Frame, Title, TitleBar, TitleCentre};
use craft::ui::style::StyleColor;
use egui::{Color32, CornerRadius, FontFamily, FontId, Id, Order, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use crate::FilmcraftApp;
use crate::state::Mode;

/// The modes in tab order; a tab's key is its index here. Home is the house before them.
const MODES: [Mode; 3] = [Mode::Import, Mode::Edit, Mode::Export];

/// The workspace commands of the switcher's list, after the workspaces themselves. The ids are the
/// automation keys' tails as well (`header.workspaces.<action>`).
const WORKSPACE_ACTIONS: [&str; 4] = ["reset", "saveChanges", "saveAs", "edit"];

/// Tooltip hover delay and grace period (seconds) for Maku header buttons.
const TIP_DELAY: f64 = 0.28;
const TIP_GRACE: f64 = 0.30;
/// Vertical gap (logical pixels) between a header button and its tooltip (`4A`).
const TIP_GAP: f32 = 8.0;

/// The mode a tab names, as its automation key's tail.
fn mode_key(mode: Mode) -> &'static str {
    match mode {
        Mode::Home => "home",
        Mode::Import => "import",
        Mode::Edit => "edit",
        Mode::Export => "export",
    }
}

/// The filled Material icon id for each mode tab (`3C`).
fn mode_icon(mode: Mode) -> &'static str {
    match mode {
        Mode::Home => "home",
        Mode::Import => "import",
        Mode::Edit => "razor",
        Mode::Export => "export",
    }
}

/// The localized display label of a mode tab.
fn mode_label(mode: Mode) -> &'static str {
    match mode {
        Mode::Home => tl!("Home"),
        Mode::Import => tl!("Import"),
        Mode::Edit => tl!("Edit"),
        Mode::Export => tl!("Export"),
    }
}

/// Convert a resolved Craft RGBA token into an egui `Color32`.
fn rgba(c: craft::theme::Rgba) -> Color32 {
    Color32::from_rgba_unmultiplied(c.0[0], c.0[1], c.0[2], c.0[3])
}

/// Linear colour interpolation in sRGB space for smooth hover / active transitions.
fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()), mix(a.a(), b.a()))
}

/// Draws a crisp `1 px` vertical hairline divider (`16 px` tall) between header control groups.
fn header_divider(ui: &mut Ui, env: &Env) {
    let color = rgba(env.tokens.color.line.control_edge);
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, 24.0), Sense::hover());
    let px = 1.0 / ui.ctx().pixels_per_point();
    let x = (rect.center().x / px).round() * px;
    let half_h = 8.0;
    ui.painter().vline(x, (rect.center().y - half_h)..=(rect.center().y + half_h), Stroke::new(1.0, color));
}

#[derive(Clone, Copy, Default)]
struct HeaderTipState {
    since: Option<f64>,
    shown: bool,
    dismissed: bool,
}

#[derive(Clone, Copy, Default)]
struct HeaderTipGrace(Option<f64>);

/// Renders a Maku tooltip card `8 px` below `resp` (`4A`) with smooth fade and hover dwell.
/// Suppressed while pressed, dragging, or while `suppressed` is true (e.g. popup open).
fn header_tooltip(ui: &Ui, env: &Env, resp: &Response, text: &str, suppressed: bool) {
    if text.is_empty() {
        return;
    }
    let ctx = ui.ctx();
    let now = ctx.input(|i| i.time);
    let dragging = ctx.input(|i| i.pointer.any_down());
    let hovered = resp.hovered() || (!resp.enabled() && resp.contains_pointer());
    let state_id = resp.id.with("maku.header.tip.state");
    let grace_id = Id::unique("maku.header.tip.grace");
    let mut state = ctx.data(|d| d.get_temp::<HeaderTipState>(state_id)).unwrap_or_default();
    if !hovered {
        state.dismissed = false;
    } else if resp.is_pointer_button_down_on() || resp.clicked() || suppressed {
        state.dismissed = true;
    }
    let blocked = suppressed || dragging || state.dismissed;
    if hovered && !blocked {
        state.since.get_or_insert(now);
    } else {
        state.since = None;
    }
    let in_grace = ctx.data(|d| d.get_temp::<HeaderTipGrace>(grace_id)).and_then(|g| g.0).is_some_and(|hid| now - hid < TIP_GRACE);
    let due = state.since.map(|since| since + TIP_DELAY);
    let show = hovered && !blocked && due.is_some_and(|due| now >= due || in_grace);
    if let Some(due) = due
        && hovered
        && !blocked
        && !show
        && due > now
    {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64((due - now).max(0.01)));
    }
    if state.shown && !show {
        ctx.data_mut(|d| d.insert_temp(grace_id, HeaderTipGrace(Some(now))));
    }
    state.shown = show;
    if state.shown || state.since.is_some() || state.dismissed {
        ctx.data_mut(|d| d.insert_temp(state_id, state));
    }
    let fade_time = if env.motion.tokens.reduced { 0.0 } else { 0.06 };
    let alpha = ctx.animate_bool_with_time(resp.id.with("maku.header.tip.fade"), show, fade_time);
    if alpha <= 0.01 {
        return;
    }
    let colors = &env.tokens.color;
    let fill = rgba(colors.surface.panel).gamma_multiply(alpha);
    let border = rgba(colors.line.control_edge).gamma_multiply(alpha);
    let ink = rgba(colors.text.normal).gamma_multiply(alpha);
    let font = FontId::new(11.5, FontFamily::Proportional);
    let galley = ctx.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font, ink));
    let pad = vec2(9.0, 4.0);
    let size = galley.size() + pad * 2.0;
    let screen = ctx.content_rect();
    let x = (resp.rect.center().x - size.x * 0.5).clamp(screen.left() + 6.0, (screen.right() - size.x - 6.0).max(screen.left() + 6.0));
    let y = (resp.rect.bottom() + TIP_GAP).min((screen.bottom() - size.y - 6.0).max(screen.top() + 6.0));
    let tip_rect = Rect::from_min_size(pos2(x, y), size);
    egui::Area::new(resp.id.with("maku.header.tip.area")).order(Order::Tooltip).interactable(false).fixed_pos(tip_rect.min).show(ctx, |ui| {
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(8), fill);
        painter.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, border), StrokeKind::Inside);
        painter.galley(pos2(rect.left() + pad.x, rect.center().y - galley.size().y * 0.5), galley, ink);
    });
}

/// Configuration for a Maku header icon button (`4A`).
struct HeaderIconBtn<'a> {
    icon: &'static str,
    label: &'a str,
    tooltip: &'a str,
    automation_key: &'a str,
    enabled: bool,
    selected: bool,
    suppress_tooltip: bool,
}

/// Paints a single header icon button with Craft's filled Material icon, `8 px` radius (`1A`),
/// smooth hover animation, `8 px` tooltip gap (`4A`), and full automation + AccessKit metadata.
fn header_icon_button(app: &mut FilmcraftApp, ui: &mut Ui, env: &Env, cfg: HeaderIconBtn<'_>) -> Response {
    let colors = &env.tokens.color;
    let size = vec2(26.0, 26.0);
    let resp = ui
        .add_enabled_ui(cfg.enabled, |ui| {
            let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
            let anim_time = if env.motion.tokens.reduced { 0.0 } else { 0.06 };
            let hov = ui.ctx().animate_bool_with_time(resp.id.with("hov"), cfg.enabled && resp.hovered(), anim_time);
            let sel = ui.ctx().animate_bool_with_time(resp.id.with("sel"), cfg.selected, anim_time);
            let bg_hover = rgba(colors.state.hover);
            let bg_sel = rgba(colors.accent.soft);
            let bg = if sel > 0.01 { lerp_color(Color32::TRANSPARENT, bg_sel, sel) } else { lerp_color(Color32::TRANSPARENT, bg_hover, hov) };
            if bg.a() > 0 {
                ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
            }
            if sel > 0.01 {
                ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, rgba(colors.accent.border).gamma_multiply(sel)), StrokeKind::Inside);
            }
            let base_ink = if !cfg.enabled {
                rgba(colors.text.disabled)
            } else if cfg.selected {
                rgba(colors.accent.solid)
            } else {
                lerp_color(rgba(colors.text.muted), rgba(colors.text.normal), hov)
            };
            let icon_rect = Rect::from_center_size(rect.center(), vec2(16.0, 16.0));
            paint_icon(ui.painter(), &env.tokens, env.direction, icon_rect, &IconSpec::svg(IconId::new(cfg.icon)).color(StyleColor(base_ink)));
            resp
        })
        .inner;
    ui.ctx().accesskit_node_builder(resp.id, |node| {
        node.set_role(egui::accesskit::Role::Button);
        node.set_author_id(cfg.automation_key.to_owned());
        node.set_label(cfg.label.to_owned());
        if !cfg.enabled {
            node.set_disabled();
        }
    });
    app.auto.add_response(cfg.automation_key, &resp, cfg.label);
    header_tooltip(ui, env, &resp, cfg.tooltip, cfg.suppress_tooltip);
    resp
}

/// Mod (`3C` + selected-only label): sunken mode pill group (`Import / Edit / Export`) with filled
/// Material icons; only the active mode smoothly expands into a solid pink pill showing its text
/// label in dark ink (`#1A0F12`), while inactive modes show icon-only with hover tooltips.
fn mode_pills(app: &mut FilmcraftApp, ui: &mut Ui, env: &Env, project_open: bool) {
    let colors = &env.tokens.color;
    let pill_bg = rgba(colors.surface.sunken);
    let pill_border = rgba(colors.line.border);
    let accent_fill = rgba(colors.accent.solid);
    let accent_ink = rgba(colors.text.on_strong);
    let hover_fill = rgba(colors.state.hover);
    let muted_ink = rgba(colors.text.muted);
    let normal_ink = rgba(colors.text.normal);
    let disabled_ink = rgba(colors.text.disabled);
    let anim_time = if env.motion.tokens.reduced { 0.0 } else { 0.10 };
    let hov_time = if env.motion.tokens.reduced { 0.0 } else { 0.05 };
    let font = FontId::new(12.0, FontFamily::Name("semibold".into()));

    let mut picked: Option<Mode> = None;
    egui::Frame::new().fill(pill_bg).stroke(Stroke::new(1.0, pill_border)).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::same(2)).show(
        ui,
        |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                for mode in MODES {
                    let key_tail = mode_key(mode);
                    let auto_key = format!("header.mode.{key_tail}");
                    let label = mode_label(mode);
                    let selected = project_open && app.ui.mode == mode;
                    let sel_t = ui.ctx().animate_bool_with_time(Id::unique(("maku.header.mode.sel", key_tail)), selected, anim_time);
                    let galley = ui.painter().layout_no_wrap(label.to_owned(), font.clone(), accent_ink);
                    let icon_size = 14.0;
                    let pad_x = 7.0;
                    let gap = 5.0;
                    let label_w = if sel_t > 0.002 { (gap + galley.size().x) * sel_t } else { 0.0 };
                    let btn_size = vec2((pad_x * 2.0 + icon_size + label_w).round(), 20.0);

                    let resp = ui
                        .add_enabled_ui(project_open, |ui| {
                            let (rect, resp) = ui.allocate_exact_size(btn_size, Sense::click());
                            let hov_t = ui.ctx().animate_bool_with_time(
                                Id::unique(("maku.header.mode.hov", key_tail)),
                                project_open && resp.hovered() && !selected,
                                hov_time,
                            );
                            let idle_bg = lerp_color(Color32::TRANSPARENT, hover_fill, hov_t);
                            let bg = lerp_color(idle_bg, accent_fill, sel_t);
                            if bg.a() > 0 {
                                ui.painter().rect_filled(rect, CornerRadius::same(4), bg);
                            }
                            let idle_ink = if !project_open { disabled_ink } else { lerp_color(muted_ink, normal_ink, hov_t) };
                            let ink = lerp_color(idle_ink, accent_ink, sel_t);
                            let icon_center = pos2(rect.left() + pad_x + icon_size * 0.5, rect.center().y);
                            let icon_rect = Rect::from_center_size(icon_center, Vec2::splat(icon_size));
                            paint_icon(
                                ui.painter(),
                                &env.tokens,
                                env.direction,
                                icon_rect,
                                &IconSpec::svg(IconId::new(mode_icon(mode))).color(StyleColor(ink)),
                            );
                            if sel_t > 0.02 {
                                let clipped = ui.painter().with_clip_rect(rect.shrink2(vec2(2.0, 0.0)));
                                let text_ink = ink.gamma_multiply(sel_t);
                                let text_pos = pos2(icon_rect.right() + gap, rect.center().y - galley.size().y * 0.5);
                                clipped.galley(text_pos, galley, text_ink);
                            }
                            resp
                        })
                        .inner;

                    ui.ctx().accesskit_node_builder(resp.id, |node| {
                        node.set_role(egui::accesskit::Role::Tab);
                        node.set_author_id(auto_key.clone());
                        node.set_label(label.to_owned());
                        node.set_selected(selected);
                        if !project_open {
                            node.set_disabled();
                        }
                    });
                    app.auto.add_response(&auto_key, &resp, label);

                    // Unselected tabs (or disabled tabs with no project) show their tooltip 8 px below.
                    let tip = if !project_open {
                        Some(needs_project(label))
                    } else if !selected {
                        Some(label.to_owned())
                    } else {
                        None
                    };
                    if let Some(tip) = tip {
                        header_tooltip(ui, env, &resp, &tip, false);
                    }
                    if project_open && resp.clicked() {
                        picked = Some(mode);
                    }
                }
            });
        },
    );
    if let Some(mode) = picked {
        // `set_mode` stops the transports before Export, which only previews.
        app.set_mode(mode);
    }
}

/// Draws the header in the title slot: Home, the mode tabs and the menus at the start, the
/// document title in the gap, then the workspace switcher with its commands (Reset to
/// Saved Layout, Save Changes to this Workspace, Save as New Workspace…, Edit Workspaces…) and the
/// quick actions at the end. A move band and the window's caption buttons are the title bar's.
///
/// With no project open (the launch screen) the bar keeps every control, Progress only while a job runs:
/// switching workspaces (their Reset, Save and Edit commands act on a project's layout), Appearance Mode and Full
/// screen work, and the mode tabs, Quick Export, Search and Volume, which act on a project, show disabled with a
/// tooltip that says to open or create one. On Home no mode tab is the shown one.
pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, _cx: &mut BodyCx<'_>) {
    let title = Title::new(app.document_title());
    let project_open = app.project_open();
    let home = app.ui.mode == Mode::Home;
    let show_menu_bar = app.ui.show_menu_bar;
    let env = Env::of(ui);
    // The start and the end of the bar run one after the other inside one bar pass, never nested,
    // and both edit the app.
    let app = RefCell::new(app);
    // The project title shows under a native window frame too, as production's header always
    // showed it.
    // Production centred the title in the room between the menus and the end controls, not on the window.
    // Its popups (the workspace list, Quick Export) open under the bar, as production's hung from the bar's bottom edge.
    let row_layout = if env.direction.is_rtl() { egui::Layout::right_to_left(egui::Align::Center) } else { egui::Layout::left_to_right(egui::Align::Center) };
    let bar = TitleBar::new().title_when_native().title_centre(TitleCentre::Gap).popups_below().show_titled(
        ui,
        title,
        |ui, cx| {
            let mut guard = app.borrow_mut();
            let app: &mut FilmcraftApp = &mut guard;
            ui.with_layout(row_layout, |ui| {
                ui.set_min_height(cx.rect.height());
                let house = header_icon_button(
                    app,
                    ui,
                    &env,
                    HeaderIconBtn {
                        icon: "home",
                        label: tl!("Home"),
                        tooltip: tl!("Home"),
                        automation_key: "header.home",
                        enabled: true,
                        selected: home,
                        suppress_tooltip: false,
                    },
                );
                if house.clicked() {
                    app.ui.mode = Mode::Home;
                }
                mode_pills(app, ui, &env, project_open);
                if show_menu_bar {
                    header_divider(ui, &env);
                    MenuBarUi::new(&app.menu_bar).show(ui);
                }
            });
        },
        |ui, cx| {
            let mut guard = app.borrow_mut();
            let app: &mut FilmcraftApp = &mut guard;
            let ctx = ui.ctx().clone();
            ui.with_layout(row_layout, |ui| {
                ui.set_min_height(cx.rect.height());
                let rows: Vec<CommandRef> = WORKSPACE_ACTIONS.iter().map(|action| CommandRef::new(format!("window.workspace.{action}"))).collect();
                // The workspace lays out the editor's panels; picked on Home, it is the layout the editor opens in.
                let switched = WorkspaceSwitcher::new(&app.workspaces)
                    // The name with the workspaces glyph after it, one face that opens the list.
                    .kind(SwitcherKind::CapsMark)
                    // The header's list shows Reset, Save Changes, Save as New and Edit under the names.
                    .actions(SwitcherActions::Inline)
                    .commands(rows)
                    .automation_keys("header.workspaceName", "header.workspaces")
                    .show(ui)
                    .switched;
                if let Some(name) = switched {
                    app.set_workspace(&name);
                }
                // Appearance Mode: click for the next one (Auto, Light, Dark); the icon shows the current one.
                let (icon, mode) = match app.theme.shown().mode {
                    Some(craft::theme::ModeChoice::System) => ("monitor", tl!("Sync with system")),
                    Some(craft::theme::ModeChoice::Light) => ("sun", tl!("Light")),
                    _ => ("moon", tl!("Dark")),
                };
                let tip = format!("{}: {mode}", tl!("Appearance Mode"));
                let appearance = header_icon_button(
                    app,
                    ui,
                    &env,
                    HeaderIconBtn {
                        icon,
                        label: &tip,
                        tooltip: &tip,
                        automation_key: "header.appearance",
                        enabled: true,
                        selected: false,
                        suppress_tooltip: false,
                    },
                );
                let _ = craft::ui::menu::Menu::context(tl!("Appearance Mode"), &appearance)
                    .show(ui, |ui, _| crate::panels::settings::appearance_context_menu(app, ui));
                if appearance.clicked() {
                    crate::panels::settings::cycle_appearance(app, &ctx);
                }
                quick_actions(app, ui, &env, project_open);
                let full = header_icon_button(
                    app,
                    ui,
                    &env,
                    HeaderIconBtn {
                        icon: "maximize_2",
                        label: tl!("Full screen"),
                        tooltip: tl!("Full screen"),
                        automation_key: "header.fullscreen",
                        enabled: true,
                        selected: false,
                        suppress_tooltip: false,
                    },
                );
                if full.clicked() {
                    let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
                }
                // Mod (`4A`): separate quick actions from integrated window caption buttons (`— □ ✕`) when shown.
                let is_fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                if !is_fullscreen && matches!(WindowHost::of(&ctx).frame(), Frame::Integrated(_)) {
                    header_divider(ui, &env);
                }
            });
        },
    );
    // The bar only reports its Close button. The close goes the way of File ▸ Exit, so unsaved changes ask first (#5683).
    if bar.close_requested {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

/// The tooltip of a control that acts on a project while none is open.
fn needs_project(name: &str) -> String {
    tlf!("{name}: open or create a project first", name = name)
}

/// The quick actions: Quick Export, Progress, Search and Volume. With no project open, Quick Export, Search and Volume
/// show disabled and say why, and Progress shows only while a job runs.
fn quick_actions(app: &mut FilmcraftApp, ui: &mut egui::Ui, env: &Env, project_open: bool) {
    let tip = |name: &str| if project_open { name.to_string() } else { needs_project(name) };
    let quick_open = app.ui.export.quick_open && project_open;
    let quick_tip = tip(tl!("Quick Export"));
    let quick = header_icon_button(
        app,
        ui,
        env,
        HeaderIconBtn {
            icon: "export",
            label: tl!("Quick Export"),
            tooltip: &quick_tip,
            automation_key: "header.quickExport",
            enabled: project_open,
            selected: quick_open,
            suppress_tooltip: quick_open,
        },
    );
    if project_open {
        crate::panels::export_mode::quick_export(app, ui, &quick);
    }
    if project_open || app.background_job_running() {
        progress_button(app, ui, env);
    }
    let search_tip = tip(tl!("Search"));
    let search = header_icon_button(
        app,
        ui,
        env,
        HeaderIconBtn {
            icon: "search",
            label: tl!("Search"),
            tooltip: &search_tip,
            automation_key: "header.search",
            enabled: project_open,
            selected: false,
            suppress_tooltip: false,
        },
    );
    if project_open && search.clicked() {
        // The Effects panel is the editor's: from Home or another page, the editor shows it.
        app.set_mode(Mode::Edit);
        app.show_panel(crate::dock::PanelKind::Effects);
    }
    let volume_tip = tip(tl!("Volume"));
    let volume = header_icon_button(
        app,
        ui,
        env,
        HeaderIconBtn {
            icon: "volume",
            label: tl!("Volume"),
            tooltip: &volume_tip,
            automation_key: "header.volume",
            enabled: project_open,
            selected: false,
            suppress_tooltip: false,
        },
    );
    if project_open && volume.clicked() {
        app.ui.status = tl!("Master volume: use the Audio Track Mixer").into();
    }
}

/// Progress: the Export page, where the queue's jobs show.
fn progress_button(app: &mut FilmcraftApp, ui: &mut egui::Ui, env: &Env) {
    let progress = header_icon_button(
        app,
        ui,
        env,
        HeaderIconBtn {
            icon: "bell",
            label: tl!("Progress"),
            tooltip: tl!("Progress"),
            automation_key: "header.notifications",
            enabled: true,
            selected: false,
            suppress_tooltip: false,
        },
    );
    if progress.clicked() {
        app.set_mode(Mode::Export);
    }
}
