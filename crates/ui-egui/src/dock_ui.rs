//! FilmCraft's panels in craft-ui's `DockArea`. craft-ui draws the frames, tab strips, panel menus,
//! floating windows and drag previews and owns the gestures; FilmCraft draws the panel bodies, the
//! Timeline's sequence tabs in its group header and the rows of each panel's menu, and maps its
//! control commands onto craft-ui's dock commands.
//!
//! `ui.dock` stays the saved source of truth: the area shows a live `Workspace` that follows it
//! and writes nothing itself, and every change it reports runs through `window.dockAction`.

use std::sync::Arc;

use craft::behavior::DockSide;
use craft::behavior::dock::{Action, Layout, Node, Permissions};
use craft::host::target::WindowKind;
use craft::ui::contract::{Bind, BodyCx, Tracked};
use craft::ui::docking::{
    DividerKind, DockCommands, DockConfig, DockEvent, DockPanels, DockScene, DockSizes, DockSource, DockTo, DragUnit, FloatSpace, GroupAt, HeaderPlace,
    PanelSpec, PanelSpecs, SourceKind, actions, move_actions,
};
use craft::ui::menu::PanelRow;
use craft::ui::patterns::dock::DockArea;
use craft::ui::runtime::commands::CommandScope;
use craft::ui::runtime::windows::ResizeEdge;
use craft::ui::tabs::{DocumentTabsEvent, PanelTabLook};
use egui::{Rect, Sense};
use serde_json::{Value, json};

use crate::dock::{self, LayoutExt as _, PanelKind};
use crate::{FilmcraftApp, panels};

/// The label of the main window's dock area.
pub(crate) const DOCK_KEY: &str = "Panels";

/// `a`/`b` per split level from the root, as in `dock.gutter.<path>`.
fn path_id(path: &[bool]) -> String {
    path.iter().map(|second| if *second { 'b' } else { 'a' }).collect()
}

/// FilmCraft's `window.panel.*` control commands: the docking vocabulary of its control channel.
const PANEL_COMMANDS: [&str; 9] = [
    "window.panel.move",
    "window.panel.float",
    "window.panel.dock",
    "window.panel.activate",
    "window.panel.close",
    "window.panel.closeGroup",
    "window.panel.closeOthers",
    "window.panel.minimize",
    "window.panel.layout",
];

/// Where each docked CEP extension body was drawn this pass, measured in the window that drew it.
fn ext_bodies_id() -> egui::Id {
    egui::Id::unique("filmcraft-dock-extension-bodies")
}

/// A docked CEP extension's body: its rect in FilmCraft's main-window client points, and the rects
/// of popups/menus drawn over it.
#[derive(Clone, Debug)]
struct ExtBody {
    slot: u32,
    rect: Rect,
    occlusions: Vec<Rect>,
}

fn record_extension_body(ctx: &egui::Context, slot: u32, rect: Rect, layer: egui::LayerId) {
    let mut occlusions = Vec::new();
    ctx.memory(|m| {
        let layers: Vec<egui::LayerId> = m.layer_ids().collect();
        let mine = layers.iter().position(|l| *l == layer);
        for (i, other) in layers.iter().enumerate() {
            if mine.is_some_and(|r| i <= r) || !m.areas().is_visible(other) {
                continue;
            }
            if let Some(area) = m.area_rect(other.id) {
                let inter = area.intersect(rect);
                if inter.width() > 0.5 && inter.height() > 0.5 {
                    occlusions.push(inter.translate(-rect.min.to_vec2()));
                }
            }
        }
    });
    let viewport = ctx.viewport_id();
    let offset = if viewport == egui::ViewportId::ROOT {
        egui::Vec2::ZERO
    } else {
        let here = ctx.input(|i| i.viewport().inner_rect);
        let root = ctx.input_for(egui::ViewportId::ROOT, |i| i.viewport().inner_rect);
        match (here, root) {
            (Some(h), Some(r)) => h.min - r.min,
            _ => return,
        }
    };
    let body = ExtBody { slot, rect: rect.translate(offset), occlusions };
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Vec<ExtBody>>(ext_bodies_id()).push(body));
}

/// The panels' specs the dock area reads: each panel's tab title and the kind of OS window it
/// floats in. While no sequence is open the Timeline's tab says so.
#[derive(Clone, Debug, Default, PartialEq, craft::ui::contract::PlainData)]
pub(crate) struct FilmSpecs {
    timeline_title: Option<String>,
    /// Each bin panel's title by its number, "Bin: name" as production titles a bin's window.
    bin_titles: Vec<(u32, String)>,
    /// Each CEP extension panel's title by its FNV-1a slot.
    extension_titles: Vec<(u32, String)>,
    /// The code of the language the titles are in: the dock reads the specs again when it changes.
    language: String,
}

impl PanelSpecs<PanelKind> for FilmSpecs {
    fn spec(&self, panel: &PanelKind) -> PanelSpec {
        let bin_title = |n: u32| self.bin_titles.iter().find(|(held, _)| *held == n).map(|(_, title)| title.clone());
        let ext_title = |slot: u32| self.extension_titles.iter().find(|(held, _)| *held == slot).map(|(_, title)| title.clone());
        let title = match (panel, &self.timeline_title) {
            (PanelKind::Timeline, Some(title)) => title.clone(),
            (PanelKind::Bin(n), _) if let Some(title) = bin_title(*n) => title,
            (PanelKind::Extension(slot), _) if let Some(title) = ext_title(*slot) => title,
            _ => crate::i18n::I18N.t(crate::i18n::lang(), panel.title()).to_string(),
        };
        // The video viewers float as document windows, say on a second display; the other panels
        // are tool windows.
        let kind = match panel {
            PanelKind::Program | PanelKind::Source | PanelKind::ReferenceMonitor | PanelKind::LumetriScopes => WindowKind::Document,
            _ => WindowKind::Tool,
        };
        // A panel the shortcut presets give shortcuts of its own is an instance of its scope: they match while focus
        // is in it, over the application's.
        let scope = filmcraft_engine::shortcuts::PANELS.iter().find(|name| **name == panel.context_name()).map(|name| CommandScope::new(name));
        let spec = PanelSpec::new(title).window_kind(kind).allow_native(true).host_body().command_scope(scope);
        match panel {
            PanelKind::Bin(_) => spec.float_size(crate::dock::bin_float_size()),
            _ => spec,
        }
    }
}

pub(crate) fn route(app: &mut FilmcraftApp, ctx: &egui::Context, id: &str, params: &Value) -> Option<Result<Value, String>> {
    if id == "window.dockAction" {
        return Some((|| {
            let value = params.get("action").cloned().ok_or("missing docking action")?;
            let action = serde_json::from_value(value).map_err(|error| format!("invalid docking action: {error}"))?;
            app.apply_dock(action)?;
            Ok(Value::Null)
        })());
    }
    if matches!(id, "window.dockPanel" | "window.floatPanel" | "window.closePanel") {
        return Some(alias(app, ctx, id, params));
    }
    if PANEL_COMMANDS.contains(&id) {
        return Some(app.run_panel_command(ctx, id, params).map(|()| Value::Null));
    }
    None
}

/// The panel named by `params[key]`, if given.
fn panel_param(params: &Value, key: &str) -> Result<Option<PanelKind>, String> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value.as_str().and_then(PanelKind::from_name).map(Some).ok_or_else(|| format!("unknown {key} panel")),
    }
}

/// The side a `zone` names: `center` (or `tab`) joins the anchor's tabs. `left` and `right` are
/// the start and end sides in reading order.
fn side_of(zone: &str) -> Result<DockSide, String> {
    match zone.to_ascii_lowercase().as_str() {
        "center" | "tab" => Ok(DockSide::Center),
        "left" | "start" => Ok(DockSide::Start),
        "right" | "end" => Ok(DockSide::End),
        "top" => Ok(DockSide::Top),
        "bottom" => Ok(DockSide::Bottom),
        _ => Err("unknown docking zone".into()),
    }
}

/// Where `params` dock a panel: into the anchor's tabs (before `before`), beside the anchor on its
/// `zone`, along that edge of the whole workspace without an anchor, else back to the docked
/// layout.
fn destination(params: &Value) -> Result<DockTo<PanelKind>, String> {
    let side = match params.get("zone") {
        None | Some(Value::Null) => None,
        Some(value) => Some(side_of(value.as_str().ok_or("zone must be a string")?)?),
    };
    let before = panel_param(params, "before")?;
    match panel_param(params, "anchor")? {
        Some(anchor) => match side {
            None | Some(DockSide::Center) => Ok(DockTo::tabs(anchor, before)),
            Some(_) if before.is_some() => Err("before applies to the anchor's tabs".into()),
            Some(side) => Ok(DockTo::beside(anchor, side)),
        },
        None if before.is_some() => Err("before needs an anchor panel".into()),
        None => match side {
            None | Some(DockSide::Center) => Ok(DockTo::Docked),
            Some(side) => Ok(DockTo::Edge(side)),
        },
    }
}

/// FilmCraft's own docking commands, as its `window.panel.*` commands. `panel` defaults to the
/// focused panel.
fn alias(app: &mut FilmcraftApp, ctx: &egui::Context, id: &str, params: &Value) -> Result<Value, String> {
    let panel = panel_param(params, "panel")?.unwrap_or(app.ui.focused);
    let mut command = if params.is_object() { params.clone() } else { json!({}) };
    command["panel"] = json!(panel.id());
    match id {
        "window.closePanel" => app.run_panel_command(ctx, "window.panel.close", &command)?,
        "window.floatPanel" => match params.get("rect") {
            None => app.run_panel_command(ctx, "window.panel.float", &command)?,
            Some(value) => {
                let rect = serde_json::from_value::<[f32; 4]>(value.clone()).map_err(|_| "rect must contain four finite numbers")?;
                if !rect.iter().all(|v| v.is_finite()) {
                    return Err("rect must contain four finite numbers".into());
                }
                app.apply_dock(Action::float(panel, dock::rect_of(rect)))?;
            }
        },
        _ => app.run_panel_command(ctx, "window.panel.dock", &command)?,
    }
    Ok(json!({"panel": panel.id()}))
}

/// Keep one docked destination available for dragging floating panels back into the workspace:
/// no move or float may leave the frame tree empty. Closing the last docked panel stays allowed.
fn check_last_docked(before: &Layout<PanelKind>, action: &Action<PanelKind>, after: &Layout<PanelKind>) -> Result<(), String> {
    let closing = matches!(action, Action::Close { .. } | Action::CloseGroup { .. } | Action::CloseWindow { .. } | Action::CloseOthers { .. });
    if !closing && before.root.is_some() && after.root.is_none() {
        return Err("the last docked panel must remain in the workspace".into());
    }
    Ok(())
}

impl FilmcraftApp {
    /// A layout action from the dock area, through the command path the control channel uses.
    fn dock_command(&mut self, ctx: &egui::Context, action: Action<PanelKind>) -> Result<(), String> {
        let value = serde_json::to_value(action).map_err(|error| error.to_string())?;
        crate::menus::invoke(self, ctx, "window.dockAction", json!({"action": value})).map(|_| ())
    }

    /// Run one of FilmCraft's `window.panel.*` commands on the current layout, all or nothing.
    /// Workspaces are FilmCraft's own (Window ▸ Workspaces).
    pub(crate) fn run_panel_command(&mut self, ctx: &egui::Context, id: &str, params: &Value) -> Result<(), String> {
        if id == "window.panel.layout" {
            let value = params.get("action").cloned().ok_or("missing docking action")?;
            let action = serde_json::from_value(value).map_err(|error| format!("invalid docking action: {error}"))?;
            return self.apply_dock(action);
        }
        let panel = panel_param(params, "panel")?.ok_or("missing panel")?;
        // A closed panel reopens through FilmCraft's own path: where it was, floating again if it
        // was closed floating (#1985).
        if id == "window.panel.activate" {
            if !self.ui.dock.contains(&panel) {
                self.show_panel(panel);
                return Ok(());
            }
            return self.apply_dock(Action::activate(panel));
        }
        let command = match id {
            "window.panel.float" if params.get("group").and_then(Value::as_bool) == Some(true) => Some(DockCommands::FloatGroup),
            "window.panel.float" => Some(DockCommands::FloatPanel),
            "window.panel.close" => Some(DockCommands::ClosePanel),
            "window.panel.closeGroup" => Some(DockCommands::CloseGroup),
            "window.panel.closeOthers" => Some(DockCommands::CloseOthers),
            "window.panel.minimize" => match params.get("minimized").and_then(Value::as_bool) {
                Some(minimized) => return self.apply_dock(Action::set_minimized(panel, minimized)),
                None => Some(DockCommands::ToggleMinimized),
            },
            _ => None,
        };
        let fallback;
        let space = match &self.dock_float_space {
            Some(space) => space,
            None => {
                fallback = FloatSpace::new(self.float_bounds(ctx), &DockSizes::of(ctx));
                &fallback
            }
        };
        let permissions = |_: &PanelKind| Permissions::ALL;
        let scene = DockScene::new(&self.ui.dock, space, false, &permissions).floated(self.dock_live.floated());
        let list = match command {
            Some(command) => actions(&scene, command, &panel),
            None => move_actions(&scene, &DragUnit::Panel(panel), destination(params)?),
        }
        .map_err(|error| error.to_string())?;
        self.apply_dock_all(list)
    }

    /// Where floating windows may go: the window's content below the shell's title slot.
    pub(crate) fn float_bounds(&self, ctx: &egui::Context) -> Rect {
        ctx.content_rect()
    }

    pub fn apply_dock(&mut self, action: Action<PanelKind>) -> Result<(), String> {
        self.apply_dock_all(vec![action])
    }

    /// Clicking the Timeline brings the Program monitor to the front of its tab group, as in
    /// Premiere, so the frame being edited is on show (#3653). The focus stays on the Timeline.
    /// Only a tab behind another in a docked group: not when Program is floating, closed, already
    /// in front, in a group the user collapsed (minimized, icon-only column or accordion), or in the
    /// Timeline's own group (fronting it would hide the Timeline).
    fn raise_program_for_timeline(&mut self) {
        let dock = &self.ui.dock;
        if dock.is_visible(PanelKind::Program) || tab_group(dock, PanelKind::Program).is_none_or(|group| group.contains(&PanelKind::Timeline)) {
            return;
        }
        // Program's tab comes to the front without taking the focus from the Timeline.
        let focus = self.dock_focus;
        if let Err(error) = self.apply_dock(Action::activate(PanelKind::Program)) {
            log::warn!("could not bring the Program monitor to the front: {error}");
        }
        self.dock_focus = focus;
    }

    fn apply_dock_all(&mut self, actions: Vec<Action<PanelKind>>) -> Result<(), String> {
        let mut layout = self.ui.dock.clone();
        let mut relocating = false;
        let mut closed_floating = self.ui.closed_floating.clone();
        for action in &actions {
            relocating |= matches!(action, Action::Move { .. } | Action::Float { .. } | Action::MoveGroup { .. } | Action::MoveWindow { .. });
            // a panel closed while floating remembers where; closed while docked, it forgets (#1985)
            for panel in layout.closed_by(action).map_err(|error| error.to_string())? {
                closed_floating.retain(|(p, _)| *p != panel);
                if let Some(window) = layout.floating.iter().find(|window| window.contains(&panel)) {
                    closed_floating.push((panel, dock::array_of(window.rect)));
                }
            }
            let before = layout.clone();
            layout.apply(action.clone()).map_err(|error| error.to_string())?;
            check_last_docked(&before, action, &layout)?;
        }
        self.ui.dock = layout;
        self.ui.closed_floating = closed_floating;
        // As in production, an applied Activate brings its panel forward: for a panel in a
        // floating window the next dock pass raises that window once. A docked panel's tab is
        // already in front. Either way key focus stays where it was: production's raised window
        // put no focus on a control.
        if let Some(panel) = actions.iter().rev().find_map(|action| match action {
            Action::Activate { panel, .. } => Some(*panel),
            _ => None,
        }) && self.ui.dock.floating.iter().any(|window| window.contains(&panel))
        {
            self.dock_raise = Some(panel);
        }
        // The live workspace takes the same actions, so its floating windows keep their ids.
        let _ = Arc::make_mut(&mut self.dock_live).apply_all(actions, false, |_| Permissions::ALL);
        self.sync_live();
        if relocating || self.ui.keys.maximized.is_some_and(|panel| !self.ui.dock.is_docked(panel)) {
            self.ui.keys.maximized = None;
        }
        Ok(())
    }

    /// The open sequences in tab order, as `(project item id, name)`.
    fn open_sequences(&self) -> Vec<(u64, String)> {
        self.session
            .state
            .open_sequences
            .iter()
            .filter_map(|id| {
                self.session
                    .project
                    .item(*id)
                    .filter(|item| matches!(item.kind, filmcraft_project::ItemKind::Sequence(_)))
                    .map(|item| (id.0, item.name.clone()))
            })
            .collect()
    }

    // Mod: split out of `dock_area` to keep its cognitive complexity within the clippy limit
    fn sync_extension_docks(&mut self) {
        // Mod: keep docked CEP extension titles synced and drain extension host events.
        if let Some(host) = &self.extensions {
            let ext_titles: Vec<(u32, String)> = host.panels().into_iter().filter(|p| p.dockable).map(|p| (PanelKind::extension_slot(&p.id), p.name)).collect();
            if self.dock_specs.extension_titles != ext_titles {
                self.dock_specs.edit(|specs| specs.extension_titles = ext_titles);
            }
            let events = host.take_events();
            for ev in events {
                match ev {
                    crate::extensions::ExtensionEvent::Open(id) => {
                        let _ = self.open_extension_panel(&id);
                    }
                    crate::extensions::ExtensionEvent::Focus(id) => {
                        let p = PanelKind::extension(&id);
                        if self.ui.dock.is_docked(p) {
                            self.ui.focused = p;
                        }
                    }
                    crate::extensions::ExtensionEvent::Close(id) => {
                        let _ = self.apply_dock(Action::close(PanelKind::extension(&id)));
                    }
                }
            }
        }
    }

    pub(crate) fn dock_area(&mut self, ui: &mut egui::Ui, body: Rect) {
        let ctx = ui.ctx().clone();
        let open = self.open_sequences();
        let active = self.session.state.active_sequence.map(|id| id.0);
        // Mod: one open sequence names the Timeline tab itself, with no sequence strip beside it (Maku before the
        // craft-ui merge); the strip shows from two open sequences.
        let timeline_title = (open.len() <= 1).then(|| crate::sequence_tabs::label(&open, active));
        if self.dock_specs.timeline_title != timeline_title {
            self.dock_specs.edit(|specs| specs.timeline_title = timeline_title);
        }
        let bin_titles = panels::project::bin_titles(self);
        if self.dock_specs.bin_titles != bin_titles {
            self.dock_specs.edit(|specs| specs.bin_titles = bin_titles);
        }
        self.sync_extension_docks();
        let language = crate::i18n::code(crate::i18n::lang());
        if self.dock_specs.language != language {
            self.dock_specs.edit(|specs| specs.language = language.to_owned());
        }
        // A bin panel whose bin is gone closes.

        let gone: Vec<PanelKind> = self
            .ui
            .dock
            .panels()
            .into_iter()
            .filter(|panel| matches!(panel, PanelKind::Bin(n) if panels::project::bin_panel_gone(self, *n)))
            .copied()
            .collect();
        for panel in gone {
            if let Err(error) = self.apply_dock(Action::close(panel)) {
                log::warn!("could not close the panel of a bin that is gone: {error}");
            }
        }
        self.sync_live();
        let maximized = self.ui.keys.maximized.filter(|panel| self.ui.dock.is_docked(*panel));
        let workspace = Arc::clone(&self.dock_live);
        let specs = std::mem::replace(&mut self.dock_specs, Tracked::new(FilmSpecs::default()));
        // FilmCraft's window is all groups: drops on all four window edges, Ctrl/Cmd-drag undocks,
        // a release over no target cancels, and a floating window's title bar only moves it. The
        // groups' tabs are FilmCraft's: labels on the panel surface, the shown one underlined, and
        // the panel menu button is production's ≡. The focused panel's group is outlined, as
        // production framed it.
        let config = DockConfig::default()
            .tab_look(PanelTabLook::Underline)
            .panel_menu_icon(craft::behavior::IconId::new("menu"))
            // The three-line mark at the icon size, as production's 12 × 9 hamburger beside the tabs.
            .panel_menu_glyphs(craft::ui::style::GlyphRole::Tool)
            .current_outline(false)
            // Mod (Maku): every group but the focused one sinks a step towards the window's background, and the focused
            // one's header around its shown tab, so the panel in use stands lifted.
            .dim_unfocused(Some(DIM_PERCENT))
            // Production's panel menus opened with Close Panel, Undock Panel and Maximize Frame, then the panel's rows.
            .menu_order(craft::ui::docking::DockMenuOrder::DockFirst)
            .side_edge_zones(true)
            .new_dock_zones(false)
            .maximize_item(true)
            .close_others_item(true)
            .float_on_empty_drop(false)
            .title_bar_docks(false)
            .wheel_selects_tabs(true);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body).id_salt("filmcraft-dock-area"));
        child.set_clip_rect(body.intersect(ui.clip_rect()));
        let focus = self.dock_focus_pass;
        let raise = self.dock_raise_pass;
        let focused = self.ui.focused;
        let mut panels = FilmPanels { app: self, open, active, seq_events: Vec::new(), frames: Vec::new(), seq_tab: None };
        let mut area = DockArea::new(DOCK_KEY, Bind::given(workspace), &specs, &mut panels, config).current_panel(focused);
        if let Some(panel) = maximized {
            area = area.maximized(panel);
        }
        if let Some(panel) = focus {
            area = area.focus(panel);
        }
        if let Some(panel) = raise {
            area = area.raise(panel);
        }
        let output = area.show(&mut child);
        let FilmPanels { seq_events, frames, seq_tab, .. } = panels;
        // A settled header replays without running the sequence tabs: their tab stays where it last showed.
        let seq_tab_id = egui::Id::unique("maku-shown-sequence-tab");
        let seq_tab = match seq_tab {
            Some(tab) => {
                ctx.data_mut(|d| d.insert_temp(seq_tab_id, tab));
                Some(tab)
            }
            None => ctx.data(|d| d.get_temp::<Rect>(seq_tab_id)),
        };
        self.dock_specs = specs;
        self.dock_id = Some(output.response.id);
        self.dock_windows = output.windows;
        if output.float_space.is_some() {
            self.dock_float_space = output.float_space;
        }
        // A press in a group's body or a click on its tab focuses its panel; a panel the app focused
        // itself (Source after `source.open`) keeps the focus otherwise.
        // Key focus that moved into another group without a press (an automation click on a
        // control, the keyboard) focuses that group's panel too.
        let key_focus = output.focused;
        // A focus the app set itself since the last pass (Source after `source.open`) stays: the key focus
        // left behind in another group is not a move to it.
        let focus_id = egui::Id::unique("filmcraft-dock-last-focused");
        // The frame the app last moved it in: a later pass of that frame can still bring key focus that predates the
        // move (a Timeline clip's, from an access click), which must not undo it either.
        let moved_frame_id = egui::Id::unique("filmcraft-dock-app-focus-frame");
        let frame = ctx.cumulative_frame_nr();
        let app_moved_now = ctx.data(|d| d.get_temp::<PanelKind>(focus_id)).is_some_and(|last| last != self.ui.focused);
        if app_moved_now {
            ctx.data_mut(|d| d.insert_temp(moved_frame_id, frame));
        }
        let app_moved_focus = app_moved_now || ctx.data(|d| d.get_temp::<u64>(moved_frame_id)) == Some(frame);
        // Only input moves it: a frame with no event leaves the focus where the app put it. The key focus
        // an access click gives a part arrives in the frame's next pass (a Timeline clip) or in the next
        // frame (a row of a bin panel), neither with events of its own, so the first pass of this frame
        // and of the one before answer for it.
        if ctx.current_pass_index() == 0 {
            let now = ctx.input(|i| !i.events.is_empty());
            self.dock_frame_input = now || self.dock_last_frame_input;
            self.dock_last_frame_input = now;
        }
        let has_input = self.dock_frame_input;
        let moved = key_focus.filter(|panel| !app_moved_focus && has_input && self.dock_key_focus != key_focus && *panel != self.ui.focused);
        // The key focus blinks off for a pass between two frames of the same control: only a group it
        // names is remembered, so it coming back to the same group is no move.
        if key_focus.is_some() {
            self.dock_key_focus = key_focus;
        }
        if let Some(panel) = output.picked.or(output.pressed).or(moved) {
            self.ui.focused = panel;
            if panel == PanelKind::Timeline {
                self.raise_program_for_timeline();
            }
        }
        let focused_now = self.ui.focused;
        ctx.data_mut(|d| d.insert_temp(focus_id, focused_now));
        paint_group_marks(&child, &output.sources, &frames, seq_tab);
        // The fallback delivers a drop once. Keep it until root input drains it, even if
        // another layout pass publishes an empty output before the next root frame.
        self.window_files.extend(output.window_files.into_iter().flat_map(|drop| drop.files));
        if !self.window_files.is_empty() {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
        if let Some(error) = output.error {
            self.ui.status = error.error.to_string();
        }
        for event in output.events {
            match event {
                DockEvent::ToggleMaximize { panel, .. } => {
                    panels::keyboard::toggle_maximize(self, panel);
                }
                // FilmCraft asks for no destination: a panel or group moves by its tab or bar.
                DockEvent::PanelCommand { .. } => self.ui.status = tl!("Drag the tab to move the panel").into(),
                _ => {}
            }
        }
        // The area's actions include the picks its focus request and the user's tab clicks made,
        // already in front: they ask for no new focus, or the request would repeat every pass.
        // A body's requests are the app's own and do.
        let focus = self.dock_focus;
        let taken = output.actions.len();
        for (index, action) in output.actions.into_iter().chain(output.requested).enumerate() {
            for action in self.close_keeping_timeline(action) {
                if let Err(error) = self.dock_command(&ctx, action) {
                    self.ui.status = error;
                }
            }
            if index + 1 == taken {
                self.dock_focus = focus;
            }
        }
        // A press on a sequence tab is no press on the group's body: the Timeline takes the focus.
        if seq_events.iter().any(|event| matches!(event, DocumentTabsEvent::Selected(_) | DocumentTabsEvent::Activated(_))) {
            let _ = self.apply_dock(Action::activate(PanelKind::Timeline));
            self.ui.focused = PanelKind::Timeline;
            self.raise_program_for_timeline();
        }
        crate::sequence_tabs::apply(self, &ctx, seq_events);
    }

    /// Opens a CEP extension panel by its extension id: dockable panels dock inside Maku Editor,
    /// while dialogs open as owned floating windows.
    pub fn open_extension_panel(&mut self, id: &str) -> Result<Value, String> {
        let info = {
            let host = self.extensions.as_ref().ok_or("the CEP extension host is not running")?;
            host.panel_by_id(id)
        };
        if let Some(panel) = &info
            && !panel.dockable
        {
            let host = self.extensions.as_ref().ok_or("the CEP extension host is not running")?;
            return host.open(id);
        }
        let kind = PanelKind::extension(id);
        if let Some(panel) = &info {
            let slot = PanelKind::extension_slot(&panel.id);
            if !self.dock_specs.extension_titles.iter().any(|(s, t)| *s == slot && t == &panel.name) {
                self.dock_specs.edit(|specs| {
                    specs.extension_titles.retain(|(s, _)| *s != slot);
                    specs.extension_titles.push((slot, panel.name.clone()));
                });
            }
        }
        if let Some(host) = &self.extensions
            && host.is_popped_out(id)
        {
            host.set_popped_out(id, false);
        }
        self.ui.mode = crate::state::Mode::Edit;
        self.show_panel(kind);
        self.sync_live();
        Ok(json!({"id": id, "docked": true}))
    }

    /// Syncs every docked CEP extension panel's physical client rect, visibility, and egui
    /// occlusion clip regions to `cep-host` once per frame.
    pub(crate) fn sync_extensions(&mut self, ctx: &egui::Context) {
        let Some(host) = &self.extensions else { return };
        let open_slots: Vec<u32> = self
            .ui
            .dock
            .panels()
            .into_iter()
            .filter_map(|p| match *p {
                PanelKind::Extension(slot) => Some(slot),
                _ => None,
            })
            .collect();
        let in_edit = self.ui.mode == crate::state::Mode::Edit && !self.ui.fullscreen_program;
        let hide_all = !in_edit || self.dialog.is_some() || self.ui.fx_palette.is_some();
        let bodies = ctx.data_mut(|d| d.remove_temp::<Vec<ExtBody>>(ext_bodies_id())).unwrap_or_default();
        let ppp = ctx.pixels_per_point().max(0.5);

        let mut open_ids = Vec::with_capacity(open_slots.len());
        let mut panels = Vec::with_capacity(open_slots.len());
        let mut any_visible = false;

        for slot in open_slots {
            let Some(ext) = host.panel_by_slot(slot) else { continue };
            open_ids.push(ext.id.clone());
            if host.is_popped_out(&ext.id) {
                continue;
            }
            let body = (!hide_all).then(|| bodies.iter().find(|b| b.slot == slot)).flatten();
            if let Some(body) = body
                && body.rect.width() > 6.0
                && body.rect.height() > 6.0
            {
                let rect = body.rect;
                let inset = Rect::from_min_max(
                    egui::pos2(rect.min.x + 1.0, rect.min.y),
                    egui::pos2((rect.max.x - 1.0).max(rect.min.x + 2.0), (rect.max.y - 1.0).max(rect.min.y + 2.0)),
                );
                let x = (inset.min.x * ppp).round() as i32;
                let y = (inset.min.y * ppp).round() as i32;
                let w = (inset.width() * ppp).round().max(1.0) as i32;
                let h = (inset.height() * ppp).round().max(1.0) as i32;
                let shift = inset.min - rect.min;
                let occlusions = body
                    .occlusions
                    .iter()
                    .filter_map(|o| {
                        let o = o.translate(-shift);
                        let ox0 = (o.min.x * ppp).floor().max(0.0) as i32;
                        let oy0 = (o.min.y * ppp).floor().max(0.0) as i32;
                        let ox1 = (o.max.x * ppp).ceil().min(w as f32) as i32;
                        let oy1 = (o.max.y * ppp).ceil().min(h as f32) as i32;
                        (ox1 > ox0 && oy1 > oy0).then_some([ox0, oy0, ox1, oy1])
                    })
                    .collect();
                any_visible = true;
                panels.push(crate::extensions::DockedPanelLayout { id: ext.id, visible: true, x, y, w, h, occlusions });
            } else {
                panels.push(crate::extensions::DockedPanelLayout { id: ext.id, visible: false, x: 0, y: 0, w: 0, h: 0, occlusions: Vec::new() });
            }
        }
        let focus_owner = any_visible && ctx.input(|i| i.pointer.any_pressed());
        host.sync_dock(crate::extensions::DockSyncState { panels, open_ids }, focus_owner);
    }

    /// The Timeline's tabs stand for its open sequences: a close from the dock area (Close Panel,
    /// a group, window or Close Other Panels item) that would remove the Timeline while a sequence
    /// is open closes the active sequence instead, and the Timeline stays. The other panels the
    /// action covers still close.
    fn close_keeping_timeline(&mut self, action: Action<PanelKind>) -> Vec<Action<PanelKind>> {
        if self.session.state.active_sequence.is_none() {
            return vec![action];
        }
        let closed = match self.ui.dock.closed_by(&action) {
            Ok(closed) if closed.contains(&PanelKind::Timeline) => closed,
            _ => return vec![action],
        };
        if let Err(error) = self.session.execute("sequence.close", json!({})) {
            self.ui.status = error.to_string();
        }
        closed.into_iter().filter(|panel| *panel != PanelKind::Timeline).map(Action::close).collect()
    }
}

/// FilmCraft's side of the dock area for one pass.
struct FilmPanels<'a> {
    app: &'a mut FilmcraftApp,
    /// The open sequences, `(project item id, name)`, in tab order.
    open: Vec<(u64, String)>,
    /// The active sequence's project item id.
    active: Option<u64>,
    /// What the sequence tabs reported this pass.
    seq_events: Vec<DocumentTabsEvent<u64>>,
    /// The frame (header and body) of each group shown in the main window this pass, by its shown panel, with the
    /// layer it drew on: where the focus outline and the tab marks go.
    frames: Vec<(PanelKind, Rect, egui::LayerId)>,
    /// The shown sequence's tab, while the sequence tabs stand for the Timeline's own tab: the tab the Timeline's
    /// marks go on.
    seq_tab: Option<Rect>,
}

impl FilmPanels<'_> {
    /// The position of the floating window holding `panel` in `ui.dock.floating`.
    fn window_of(&self, panel: &PanelKind) -> Option<usize> {
        self.app.ui.dock.floating.iter().position(|window| window.contains(panel))
    }

    /// The Timeline's rows: what the sequence and the track display offer, each keyed
    /// `panel.menu.Timeline.<part>`.
    fn timeline_rows(&self) -> Vec<PanelRow> {
        let row = |part: &str, command: &str| PanelRow::keyed(part, PanelRow::Command(command.into()));
        let mut rows = vec![
            PanelRow::Separator,
            row("revealSequence", "sequence.revealInProject"),
            row("videoThumbnails", "timeline.videoThumbnails"),
            row("audioWaveforms", "timeline.audioWaveforms"),
            row("videoNames", "timeline.videoNames"),
            row("audioNames", "timeline.audioNames"),
            row("workAreaBar", "sequence.workAreaBar"),
        ];
        // The Timeline's tabs are its open sequences: its closing rows close the active one and keep the
        // panel. Keyed as the dock's closing rows, they head the menu in their place (DockMenuOrder::DockFirst).
        if self.app.session.state.active_sequence.is_some() {
            rows.push(row("close", "sequence.close"));
            rows.push(row("closeOthers", "sequence.closeOthers"));
        }
        rows
    }
}

impl DockPanels<PanelKind> for FilmPanels<'_> {
    fn body(&mut self, panel: &PanelKind, ui: &mut egui::Ui, _cx: &mut BodyCx<'_>) {
        crate::framework::app_style(ui);
        let rect = ui.max_rect();
        if let PanelKind::Extension(slot) = *panel {
            record_extension_body(ui.ctx(), slot, rect, ui.layer_id());
        }
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(("panel", panel.id())));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        // The Timeline is FilmCraft's document view: Tab stays in egui for it; the edit chords run as commands.
        if *panel == PanelKind::Timeline {
            crate::framework::host_canvas(ui.ctx(), child.scope_id());
        }
        // Mod (Maku): a panel away from the focused one lays its content on sunk panel surfaces, as its group's frame
        // sinks (`DockConfig::dim_unfocused`); its content keeps its own colours. The sink fades with the focus, by the
        // amount the dock's group reads for the same panel.
        // Always inside `with_env`, so the content's widget ids are the same at every amount: a press that lifts the panel
        // does not change them mid-drag or mid-edit. Only the sunk tokens and the base under them depend on the amount.
        let amount = panel_dim(ui.ctx(), *panel);
        let app = &mut *self.app;
        // Mod: each panel body is timed for perf.stats
        let started = app.clock_start.elapsed();
        craft::ui::runtime::env::with_env(
            &mut child,
            |overrides| {
                if amount > 0 {
                    overrides.theme = Some(craft::ui::runtime::env::ThemeScope::new().sunk(amount));
                }
            },
            |ui| {
                if amount == 0 {
                    panels::show(app, ui, *panel, rect);
                    return;
                }
                // Maku's own painting reads the app's colours: the sunk set while this body shows.
                let env = craft::ui::runtime::env::Env::of(ui);
                let sunk_tokens = craft::ui::style::StyleCx::of_env(ui.ctx(), &env).tokens;
                let sunk = crate::theme::Tokens::cached_from_craft(ui.ctx(), sunk_tokens.key(), sunk_tokens);
                let kept = std::mem::replace(&mut app.tokens, sunk);
                // The group's base under the body is the unsunk panel surface: the body lays the sunk one first.
                ui.painter().rect_filled(rect, 0.0, app.tokens.panel_bg);
                panels::show(app, ui, *panel, rect);
                app.tokens = kept;
            },
        );
        let ms = (app.clock_start.elapsed() - started).as_secs_f64() * 1000.0;
        app.ui_timings.panel(panel.id(), ms);
        // The body fills its frame; allocating it lets a floated panel take its full size.
        ui.allocate_rect(rect, Sense::hover());
    }

    /// Records where each group of the main window stands, and leaves the group to the dock.
    fn group_view(&mut self, panels: &[PanelKind], active: usize, ui: &mut egui::Ui, at: GroupAt, _cx: &mut BodyCx<'_>) -> Option<f32> {
        if let (GroupAt::Show(rect), Some(panel)) = (at, panels.get(active))
            && !ui.is_sizing_pass()
            && ui.ctx().viewport_id() == egui::ViewportId::ROOT
        {
            self.frames.push((*panel, rect, ui.layer_id()));
        }
        None
    }

    /// The Timeline's sequence tabs, while it shows more than one, in place of its own tab.
    fn group_header(&mut self, panels: &[PanelKind], active: usize, ui: &mut egui::Ui, _cx: &mut BodyCx<'_>) {
        if panels.get(active) != Some(&PanelKind::Timeline) || self.open.len() <= 1 {
            return;
        }
        let (events, shown) = crate::sequence_tabs::show(ui, self.app, &self.open, self.active);
        // A sizing pass only measures the header: the events and the tab are the shown pass's.
        if !ui.is_sizing_pass() && ui.ctx().viewport_id() == egui::ViewportId::ROOT {
            self.seq_events.extend(events);
            self.seq_tab = shown;
        }
        // The shown sequence's tab stands for the Timeline's: the group lifts it out of its sunk header.
        if let Some(tab) = shown {
            craft::ui::docking::lift_tab(ui.ctx(), tab);
        }
    }

    /// Mod (Maku): the sequence tabs stand for the Timeline's own tab while it shows more than one sequence, so the
    /// group has one tab per sequence and the shown one alone is marked (a single sequence names the tab itself).
    fn header_place(&self, panels: &[PanelKind], active: usize) -> HeaderPlace {
        if panels.get(active) == Some(&PanelKind::Timeline) && self.open.len() > 1 { HeaderPlace::Replaces } else { HeaderPlace::Start }
    }

    fn source_key(&self, source: &SourceKind<PanelKind>) -> Option<Arc<str>> {
        let key = match source {
            SourceKind::Tab(panel) => format!("panel.tab.{}", panel.id()),
            SourceKind::GroupBar(panel) => format!("panel.drag.{}", panel.id()),
            SourceKind::WindowGrip(panel) => format!("panel.float.{}.move", self.window_of(panel)?),
            SourceKind::WindowResize(panel, edge) => {
                let index = self.window_of(panel)?;
                if *edge == ResizeEdge::BottomRight { format!("panel.float.{index}.resize") } else { format!("panel.float.{index}.resize.{edge:?}") }
            }
            SourceKind::Divider(DividerKind::Split(path)) => format!("dock.gutter.{}", path_id(path)),
            SourceKind::Divider(DividerKind::Groups(panel)) => format!("dock.groups.{}", panel.id()),
            SourceKind::Divider(DividerKind::ColumnEdge(panel)) => format!("dock.columnEdge.{}", panel.id()),
            _ => return None,
        };
        Some(key.into())
    }

    fn menu_key(&self, panel: &PanelKind) -> Option<Arc<str>> {
        Some(format!("panel.menu.{}", panel.id()).into())
    }

    /// Production keyed the Project and Media Browser panels' own menu rows `project.menu.<row>` and
    /// `mediaBrowser.menu.<row>`, apart from the button, as production keyed them; the other panels' rows stay under the button's key.
    fn menu_rows_key(&self, panel: &PanelKind) -> Option<Arc<str>> {
        match panel {
            PanelKind::Project => Some("project.menu".into()),
            PanelKind::MediaBrowser => Some("mediaBrowser.menu".into()),
            _ => self.menu_key(panel),
        }
    }

    /// `panel.<id>`: the group showing the panel, what `ui.screenshot {panel}` and scripts find it by.
    fn panel_key(&self, panel: &PanelKind) -> Option<Arc<str>> {
        Some(format!("panel.{}", panel.id()).into())
    }

    fn panel_rows(&mut self, panel: &PanelKind) -> Vec<PanelRow> {
        let app: &FilmcraftApp = self.app;
        let mut rows = vec![PanelRow::Command("window.restoreWorkspace".into())];
        match panel {
            PanelKind::Timeline => rows.extend(self.timeline_rows()),
            PanelKind::History => rows.extend(panels::misc::history_panel_rows()),
            // Help's example monitor has its own Source menu while it shows (#5364).
            PanelKind::Source => rows.extend(panels::monitor::source_panel_rows(panels::script::visible_source(app))),
            PanelKind::LumetriColor => rows.extend(panels::lumetri::panel_rows(app)),
            PanelKind::Project => rows.extend(panels::project::panel_rows(app, panels::project::Panel::Main)),
            PanelKind::Bin(n) => rows.extend(panels::project::panel_rows(app, panels::project::Panel::Bin(*n))),
            PanelKind::MediaBrowser => rows.extend(panels::media_browser::panel_rows(app)),
            _ => {}
        }
        rows
    }

    fn show_dock_menu_command(&self, panel: &PanelKind, command: DockCommands) -> bool {
        !(*panel == PanelKind::Timeline
            && self.app.session.state.active_sequence.is_some()
            && matches!(command, DockCommands::ClosePanel | DockCommands::CloseOthers))
    }
}

/// The panels of the docked tab group holding `panel`, if that group shows one tab at a time and
/// is expanded: an accordion, a minimized group or an icon-only dock column gives `None`.
fn tab_group(layout: &Layout<PanelKind>, panel: PanelKind) -> Option<Vec<PanelKind>> {
    fn find(node: &Node<PanelKind>, panel: PanelKind) -> Option<Vec<PanelKind>> {
        match node {
            Node::Tabs { panels, .. } => panels.contains(&panel).then(|| panels.clone()),
            Node::Dock { columns, .. } => columns
                .iter()
                .filter(|column| !column.iconic)
                .flat_map(|column| column.groups.iter())
                .find(|group| !group.minimized && group.panels.contains(&panel))
                .map(|group| group.panels.clone()),
            Node::Split { first, second, .. } => find(first, panel).or_else(|| find(second, panel)),
            _ => None,
        }
    }
    layout.root.as_ref().and_then(|root| find(root, panel))
}

/// How far, in percent, the groups away from the focused panel sink towards the window's background.
const DIM_PERCENT: u8 = 45;

/// How far, in percent, `panel` is sunk now: what the dock settled on for its group (`DockConfig::dim_unfocused`), which
/// fades over 0.2 s as the focus moves between groups and does not move while a tab is picked inside the focused group.
/// Read, never animated here, so the group's frame, its body and Maku's marks over it always agree.
fn panel_dim(ctx: &egui::Context, panel: PanelKind) -> u8 {
    craft::ui::docking::dim_of(ctx, craft::ui::docking::PanelKey::of(&panel))
}

/// Mod (Maku): the marks of the dock's groups, painted over them after the dock area. The focused group is outlined in
/// the accent, the outline rising around its shown tab so tab and body read as one folder; the shown tab of every other
/// group keeps a quiet underline in place of craft's full-strength one.
fn paint_group_marks(ui: &egui::Ui, sources: &[DockSource<PanelKind>], frames: &[(PanelKind, Rect, egui::LayerId)], seq_tab: Option<Rect>) {
    let env = craft::ui::runtime::env::Env::of(ui);
    let tokens = env.tokens.tokens();
    let color = |c| egui::Color32::from(craft::theme::color::Srgba::from(c));
    let (accent, panel_bg, text) = (color(tokens.color.accent.solid), color(tokens.color.surface.panel), color(tokens.color.text.normal));
    // The header of a group sunk `amount` percent: the panel surface with the background laid over it, as the dock sinks it.
    let sunk_at = |amount: u8| {
        let veil = color(tokens.color.surface.background).gamma_multiply(f32::from(amount) / 100.0);
        egui::Color32::from_rgb(blend(panel_bg.r(), veil.r(), veil.a()), blend(panel_bg.g(), veil.g(), veil.a()), blend(panel_bg.b(), veil.b(), veil.a()))
    };
    let ctx = ui.ctx();
    let clip = ui.clip_rect();
    for &(panel, frame, layer) in frames {
        let Some(tab) = sources
            .iter()
            .find_map(|source| match source.kind {
                SourceKind::Tab(p) if p == panel && source.viewport == egui::ViewportId::ROOT && frame.contains(source.rect.center()) => Some(source.rect),
                _ => None,
            })
            // The Timeline's sequence tabs stand for its own tab: the shown sequence's carries the marks.
            .or_else(|| seq_tab.filter(|tab| panel == PanelKind::Timeline && frame.contains(tab.center())))
        else {
            continue;
        };
        let painter = ctx.layer_painter(layer).with_clip_rect(clip.intersect(frame.expand(1.0)));
        // The shown tab keeps the panel's surface in the focused group and sinks with the header elsewhere, fading
        // between the two with the dock's own amount for this panel.
        let amount = panel_dim(ctx, panel);
        let under = sunk_at(amount);
        // How much of the focus mark the group shows: the outline fades in as the group is lifted, the underline out.
        let lifted = 1.0 - f32::from(amount) / f32::from(DIM_PERCENT);
        // craft underlines the shown label just under it: cover that band (below the label, above the tab's foot).
        let band = Rect::from_min_max(egui::pos2(tab.left() + 1.0, tab.center().y + 8.5), egui::pos2(tab.right() - 1.0, tab.bottom() - 0.5));
        if band.is_positive() {
            painter.rect_filled(band, 0.0, under);
        }
        // Mod: at high contrast craft also runs an accent bar along the shown tab's top edge; Maku marks the shown tab
        // with the underline (other groups) or the focus outline (focused group) only.
        let top = Rect::from_min_max(egui::pos2(tab.left(), tab.top()), egui::pos2(tab.right(), tab.top() + 3.0));
        if top.is_positive() {
            painter.rect_filled(top, 0.0, under);
        }
        if amount < DIM_PERCENT {
            paint_connected_outline(&painter, frame, tab, accent.gamma_multiply(lifted), under);
        }
        if amount > 0 {
            let pad = 6.0_f32.min(tab.width() * 0.25);
            let y = tab.bottom() - 1.5;
            if tab.right() - pad > tab.left() + pad {
                painter.line_segment(
                    [egui::pos2(tab.left() + pad, y), egui::pos2(tab.right() - pad, y)],
                    egui::Stroke::new(1.5, text.gamma_multiply(0.45 * (1.0 - lifted))),
                );
            }
        }
    }
}

/// `dst` with the premultiplied channel `src` of coverage `alpha` laid over it.
fn blend(dst: u8, src: u8, alpha: u8) -> u8 {
    let out = u16::from(src) + u16::from(dst) * (255 - u16::from(alpha)) / 255;
    u8::try_from(out.min(255)).unwrap_or(u8::MAX)
}

/// The focused group's outline: round 4 pt corners on the body, a seam along the foot of the header broken where the
/// shown tab stands, concave 4 pt fillets rising into the tab and round 4 pt corners on the tab's top.
fn paint_connected_outline(painter: &egui::Painter, frame: Rect, tab: Rect, col: egui::Color32, panel_bg: egui::Color32) {
    use std::f32::consts::{FRAC_PI_2, PI};
    let stroke = egui::Stroke::new(1.25, col);
    let (l, r, t_y, b) = (frame.left() + 0.5, frame.right() - 0.5, frame.top() + 0.5, frame.bottom() - 0.5);
    let seam_y = tab.bottom().clamp(t_y + 6.0, b - 6.0);
    let tab_l = tab.left().clamp(l, r - 8.0);
    let tab_r = tab.right().clamp(tab_l + 8.0, r);
    let (tab_h, body_h) = ((seam_y - t_y).max(2.0), (b - seam_y).max(2.0));
    let r_top = 4.0_f32.min(tab_h * 0.45).min((tab_r - tab_l) * 0.25);
    let r_out = 4.0_f32.min(body_h * 0.45).min((r - l) * 0.25);
    let (left_span, right_span) = ((tab_l - l).max(0.0), (r - tab_r).max(0.0));
    let r_bl = if left_span >= 4.0 { 4.0_f32.min(left_span * 0.45).min(tab_h * 0.45) } else { 0.0 };
    let r_br = if right_span >= 4.0 { 4.0_f32.min(right_span * 0.45).min(tab_h * 0.45) } else { 0.0 };
    let r_tl_body = if left_span >= r_bl + 4.0 { r_out.min((left_span - r_bl) * 0.5) } else { 0.0 };
    let r_tr_body = if right_span >= r_br + 4.0 { r_out.min((right_span - r_br) * 0.5) } else { 0.0 };
    // The tab opens into the body: no rule under it.
    if tab_r - tab_l > 2.0 {
        painter.line_segment([egui::pos2(tab_l + 1.0, seam_y), egui::pos2(tab_r - 1.0, seam_y)], egui::Stroke::new(2.0, panel_bg));
    }
    let arc = |pts: &mut Vec<egui::Pos2>, cx: f32, cy: f32, rad: f32, a0: f32, a1: f32| {
        if rad <= 0.2 {
            return;
        }
        const STEPS: usize = 6;
        for i in 0..=STEPS {
            let a = a0 + (a1 - a0) * (i as f32 / STEPS as f32);
            pts.push(egui::pos2(cx + rad * a.cos(), cy + rad * a.sin()));
        }
    };
    let mut pts = Vec::with_capacity(64);
    arc(&mut pts, l + r_out, b - r_out, r_out, FRAC_PI_2, PI);
    if r_tl_body > 0.2 {
        arc(&mut pts, l + r_tl_body, seam_y + r_tl_body, r_tl_body, PI, 1.5 * PI);
    } else if left_span > 0.5 {
        pts.push(egui::pos2(l, seam_y));
    }
    if r_bl > 0.2 {
        arc(&mut pts, tab_l - r_bl, seam_y - r_bl, r_bl, FRAC_PI_2, 0.0);
    } else if left_span > 0.5 {
        pts.push(egui::pos2(tab_l, seam_y));
    }
    arc(&mut pts, tab_l + r_top, t_y + r_top, r_top, PI, 1.5 * PI);
    arc(&mut pts, tab_r - r_top, t_y + r_top, r_top, 1.5 * PI, 2.0 * PI);
    if r_br > 0.2 {
        arc(&mut pts, tab_r + r_br, seam_y - r_br, r_br, PI, FRAC_PI_2);
    } else if right_span > 0.5 {
        pts.push(egui::pos2(tab_r, seam_y));
    }
    if r_tr_body > 0.2 {
        arc(&mut pts, r - r_tr_body, seam_y + r_tr_body, r_tr_body, 1.5 * PI, 2.0 * PI);
    } else if right_span > 0.5 {
        pts.push(egui::pos2(r, seam_y));
    }
    arc(&mut pts, r - r_out, b - r_out, r_out, 0.0, FRAC_PI_2);
    if let Some(&first) = pts.first() {
        pts.push(first);
    }
    painter.add(egui::Shape::line(pts, stroke));
}

#[cfg(test)]
mod tests {
    use craft::behavior::dock::{Action, DockEdge, Node, SplitSize, Target};
    use craft::behavior::flow::Axis;

    use super::tab_group;
    use crate::dock::{Layout, PanelKind};

    /// The Timeline beside a dock column holding Properties and Program, that group minimized or
    /// the column collapsed to icons as asked.
    fn beside_dock(minimized: bool, iconic: bool) -> Layout {
        let group = Node::tabs(vec![PanelKind::Properties, PanelKind::Program], 0);
        let root = Node::split(Axis::X, SplitSize::Ratio(0.5), Node::tabs(vec![PanelKind::Timeline], 0), group);
        let mut layout = Layout::new(Some(root), Vec::new());
        layout.apply(Action::move_group(PanelKind::Program, Target::new_dock(DockEdge::End))).unwrap();
        if minimized {
            layout.apply(Action::set_minimized(PanelKind::Program, true)).unwrap();
        }
        if iconic {
            layout.apply(Action::set_iconic(PanelKind::Program, true)).unwrap();
        }
        layout
    }

    /// #3653: Program is fronted only from an expanded group that shows one tab at a time, so a
    /// Timeline click never expands what the user collapsed.
    #[test]
    fn program_is_fronted_only_from_an_expanded_tab_group() {
        assert_eq!(tab_group(&beside_dock(false, false), PanelKind::Program), Some(vec![PanelKind::Properties, PanelKind::Program]));
        assert_eq!(tab_group(&beside_dock(true, false), PanelKind::Program), None, "a minimized group");
        assert_eq!(tab_group(&beside_dock(false, true), PanelKind::Program), None, "an icon-only column");
        let accordion: Layout = serde_json::from_value(serde_json::json!({"root": {"Stack": {"entries": [
            {"panel": "Properties", "open": false, "height": null}, {"panel": "Program", "open": false, "height": null}]}}, "floating": []}))
        .unwrap();
        assert_eq!(tab_group(&accordion, PanelKind::Program), None, "an accordion");
    }
}
