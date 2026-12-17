//! Asset Library panel: the video, audio and image files in folders on this computer as a grid of
//! live previews, to find a clip by eye and put it in the edit at once. The library starts with the
//! home folder (its sub-folders in the sidebar); more folders can be added. A folder is scanned
//! with its sub-folders on a worker thread (hidden and system folders skipped, capped at
//! [`MAX_FILES`]), newest first. Search, a type filter and favourites narrow it; hovering a
//! preview scrubs through the clip.
//!
//! A click selects (Ctrl / Shift add), a double click opens the file in the Source Monitor, the
//! `+` on a card (or Enter) inserts it at the playhead, dragging takes it to the Project panel,
//! the Timeline or a monitor (as the Media Browser does). Imports and edits are engine commands
//! (`mediaBrowser.import`, `mediaBrowser.openInSource`, `timeline.place`); the panel keeps only
//! its view (folders, favourites, filter), saved with the window layout.
//!
//! Automation ids: `assets.folder.<path>`, `assets.addFolder`, `assets.favorites`,
//! `assets.search`, `assets.kind.<all|video|audio|image>`, `assets.subfolders`, `assets.refresh`,
//! `assets.size`, `assets.card.<file name>`, `assets.insert.<file name>`,
//! `assets.star.<file name>`, `assets.importSelected`, `assets.insertSelected`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use egui::{Align2, Color32, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use filmcraft_engine::media_browser::{self as mb, Entry};
use serde_json::{Value, json};

use crate::FilmcraftApp;
use crate::icons::{self, Icon};
use crate::theme::Tokens;

/// The most files one scan lists.
const MAX_FILES: usize = 5000;
/// How deep a scan goes below the chosen folder.
const MAX_DEPTH: usize = 8;
const SIDEBAR_W: f32 = 190.0;
const PROBE_POLL: std::time::Duration = std::time::Duration::from_millis(50);

/// Folder names a scan and the sidebar skip: system, cache and tool folders, never media.
const SKIP: [&str; 12] = [
    "appdata",
    "application data",
    "node_modules",
    "$recycle.bin",
    "system volume information",
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "target",
    "__pycache__",
    "local settings",
];

/// The panel's view, kept between sessions in `<data_dir>/assets_library.json`.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Store {
    /// Library folders (the home folder at first).
    roots: Vec<String>,
    /// The folder shown; `None` with `favorites` shows the favourites.
    current: Option<String>,
    favorites_only: bool,
    favorites: Vec<String>,
    subfolders: bool,
    /// `all` | `video` | `audio` | `image`.
    kind: String,
    size: f32,
    expanded: Vec<String>,
    #[serde(skip)]
    search: String,
    #[serde(skip)]
    selection: Vec<String>,
}

impl Default for Store {
    fn default() -> Self {
        let home = home_dir();
        Self {
            roots: home.iter().cloned().collect(),
            current: home.clone(),
            favorites_only: false,
            favorites: Vec::new(),
            subfolders: true,
            kind: "all".into(),
            size: 150.0,
            expanded: home.into_iter().collect(),
            search: String::new(),
            selection: Vec::new(),
        }
    }
}

fn home_dir() -> Option<String> {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(|h| h.to_string_lossy().into_owned())
}

fn skipped(name: &str) -> bool {
    name.starts_with('.') || name.starts_with('$') || SKIP.contains(&name.to_ascii_lowercase().as_str())
}

/// One scan of a folder (with or without its sub-folders).
#[derive(Default)]
struct Scan {
    entries: Vec<Entry>,
    running: bool,
    truncated: bool,
    error: Option<String>,
}

const MAX_CACHED_SCANS: usize = 16;
const MAX_CACHED_DIRS: usize = 128;

/// Scans by `(folder, subfolders)`, sub-folder names by folder, and cached favorite metadata,
/// shared with background workers so the UI thread never blocks on filesystem I/O.
#[derive(Default)]
struct Shared {
    scans: HashMap<(String, bool), Arc<Mutex<Scan>>>,
    scan_order: Vec<(String, bool)>,
    dirs: HashMap<String, Vec<String>>,
    dirs_loading: std::collections::HashSet<String>,
    dir_order: Vec<String>,
    fav_entries: HashMap<String, Option<Entry>>,
    fav_loading: std::collections::HashSet<String>,
}

type SharedRef = Arc<Mutex<Shared>>;

fn store_id() -> egui::Id {
    egui::Id::unique("asset-library-store")
}

fn shared(ctx: &egui::Context) -> SharedRef {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<SharedRef>(egui::Id::unique("asset-library-shared")).clone())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The visible sub-folders of `dir`, loaded asynchronously on a background worker and cached
/// until Refresh (bounded LRU).
fn subdirs(ctx: &egui::Context, sh: &SharedRef, dir: &str) -> Vec<String> {
    let mut g = lock(sh);
    if let Some(v) = g.dirs.get(dir) {
        return v.clone();
    }
    if !g.dirs_loading.insert(dir.to_string()) {
        return Vec::new();
    }
    drop(g);
    let sh2 = sh.clone();
    let dir_s = dir.to_string();
    let ctx2 = ctx.clone();
    #[cfg(not(target_arch = "wasm32"))]
    let spawned = std::thread::Builder::new().name("asset-subdirs".into()).spawn(move || {
        let mut v: Vec<String> = std::fs::read_dir(&dir_s)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| !skipped(n))
                    .collect()
            })
            .unwrap_or_default();
        v.sort_by_key(|n| n.to_lowercase());
        let mut g = lock(&sh2);
        g.dirs_loading.remove(&dir_s);
        if g.dirs.len() >= MAX_CACHED_DIRS
            && !g.dirs.contains_key(&dir_s)
            && let Some(oldest) = g.dir_order.first().cloned()
        {
            g.dir_order.remove(0);
            g.dirs.remove(&oldest);
        }
        g.dir_order.retain(|k| k != &dir_s);
        g.dir_order.push(dir_s.clone());
        g.dirs.insert(dir_s, v);
        drop(g);
        ctx2.request_repaint();
    });
    #[cfg(target_arch = "wasm32")]
    let spawned: Result<(), std::io::Error> = Ok(());
    if spawned.is_err() {
        lock(sh).dirs_loading.remove(dir);
    }
    Vec::new()
}

/// Resolves favorite paths' metadata asynchronously so viewing Favorites never blocks the UI thread.
fn favorite_entries(ctx: &egui::Context, sh: &SharedRef, favorites: &[String]) -> (Vec<Entry>, bool) {
    let mut out = Vec::new();
    let mut missing = Vec::new();
    let mut loading = false;
    {
        let mut g = lock(sh);
        for p in favorites {
            if let Some(cached) = g.fav_entries.get(p) {
                if let Some(e) = cached {
                    out.push(e.clone());
                }
            } else if g.fav_loading.contains(p) {
                loading = true;
            } else {
                g.fav_loading.insert(p.clone());
                missing.push(p.clone());
                loading = true;
            }
        }
    }
    if !missing.is_empty() {
        let sh2 = sh.clone();
        let ctx2 = ctx.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let spawned = std::thread::Builder::new().name("asset-favs".into()).spawn(move || {
            let resolved: Vec<(String, Option<Entry>)> = missing
                .into_iter()
                .map(|p| {
                    let entry = Path::new(&p).exists().then(|| entry_for(&p));
                    (p, entry)
                })
                .collect();
            let mut g = lock(&sh2);
            for (p, e) in resolved {
                g.fav_loading.remove(&p);
                g.fav_entries.insert(p, e);
            }
            drop(g);
            ctx2.request_repaint();
        });
        #[cfg(target_arch = "wasm32")]
        let spawned: Result<(), std::io::Error> = Ok(());
        if spawned.is_err() {
            let mut g = lock(sh);
            g.fav_loading.clear();
        }
    }
    (out, loading)
}

/// Walks `dir` for media files (breadth first, newest first at the end).
fn walk(dir: &str, deep: bool, out: &Mutex<Scan>) {
    let mut queue = vec![(dir.to_string(), 0usize)];
    let mut found: Vec<Entry> = Vec::new();
    let mut truncated = false;
    while let Some((d, depth)) = queue.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if deep && depth < MAX_DEPTH && !skipped(&name) {
                    queue.push((e.path().to_string_lossy().into_owned(), depth + 1));
                }
                continue;
            }
            let Some(kind) = mb::kind_of(&name).filter(|k| matches!(*k, "video" | "audio" | "image")) else { continue };
            let md = e.metadata().ok();
            found.push(Entry {
                path: e.path().to_string_lossy().into_owned(),
                name,
                is_dir: false,
                kind,
                size: md.as_ref().map(std::fs::Metadata::len),
                modified: md.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()),
                numbered: false,
            });
            if found.len() >= MAX_FILES {
                truncated = true;
                queue.clear();
                break;
            }
        }
    }
    found.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.name.cmp(&b.name)));
    let mut s = lock(out);
    s.entries = found;
    s.truncated = truncated;
    s.running = false;
}

/// The scan of `dir`, started on a worker the first time (bounded LRU cache).
fn scan(ctx: &egui::Context, sh: &SharedRef, dir: &str, deep: bool) -> Arc<Mutex<Scan>> {
    let key = (dir.to_string(), deep);
    {
        let mut g = lock(sh);
        if let Some(s) = g.scans.get(&key).cloned() {
            g.scan_order.retain(|k| k != &key);
            g.scan_order.push(key);
            return s;
        }
        if g.scans.len() >= MAX_CACHED_SCANS
            && let Some(oldest) = g.scan_order.first().cloned()
        {
            g.scan_order.remove(0);
            g.scans.remove(&oldest);
        }
        let s = Arc::new(Mutex::new(Scan { running: true, ..Scan::default() }));
        g.scan_order.push(key.clone());
        g.scans.insert(key, s.clone());
        drop(g);
        let (job, dir, ctx2) = (s.clone(), dir.to_string(), ctx.clone());
        let spawned = std::thread::Builder::new().name("asset-scan".into()).spawn(move || {
            walk(&dir, deep, &job);
            ctx2.request_repaint();
        });
        if let Err(e) = spawned {
            let mut sg = lock(&s);
            sg.running = false;
            sg.error = Some(e.to_string());
        }
        s
    }
}

fn entry_for(path: &str) -> Entry {
    let name = mb::base_name(path);
    let md = std::fs::metadata(path).ok();
    Entry {
        kind: mb::kind_of(&name).unwrap_or("video"),
        path: path.to_string(),
        name,
        is_dir: false,
        size: md.as_ref().map(std::fs::Metadata::len),
        modified: None,
        numbered: false,
    }
}

fn human_size(b: u64) -> String {
    match b {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / f64::from(1u32 << 30)),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / f64::from(1u32 << 20)),
        b => format!("{} KB", b.div_ceil(1024)),
    }
}

fn run(app: &mut FilmcraftApp, ctx: &egui::Context, cmd: &str, p: Value) -> Option<Value> {
    match crate::menus::invoke(app, ctx, cmd, p) {
        Ok(v) => Some(v),
        Err(e) => {
            app.ui.status = e;
            None
        }
    }
}

/// The project items of `paths`, importing the files not in the project yet.
fn items_for(app: &mut FilmcraftApp, ctx: &egui::Context, paths: &[String]) -> Vec<u64> {
    let mut items: Vec<u64> = Vec::new();
    let fresh: Vec<&String> = paths.iter().filter(|p| mb::item_for_path(&app.session, p).is_none()).collect();
    if !fresh.is_empty()
        && let Some(r) = run(app, ctx, "mediaBrowser.import", json!({"paths": fresh}))
    {
        items.extend(r["items"].as_array().into_iter().flatten().filter_map(Value::as_u64));
    }
    // in the order chosen: the files already in the project are found by path
    let mut out = Vec::new();
    let mut new_iter = items.into_iter();
    for p in paths {
        match mb::item_for_path(&app.session, p) {
            Some(i) => out.push(i.0),
            None => out.extend(new_iter.next()),
        }
    }
    out.dedup();
    out
}

/// Inserts `paths` at the playhead of the open sequence (video and stills on V1, audio on A1)
/// in a single undo step.
fn insert(app: &mut FilmcraftApp, ctx: &egui::Context, paths: &[String]) {
    if app.session.active_sequence().is_none() {
        app.ui.status = tl!("Open a sequence to insert into.").to_string();
        return;
    }
    let audio_only = paths.iter().all(|p| mb::kind_of(&mb::base_name(p)) == Some("audio"));
    app.session.begin_undo_group(Some("Insert Asset".into()));
    let items = items_for(app, ctx, paths);
    let ok = if items.is_empty() {
        false
    } else {
        let track = if audio_only { "A1" } else { "V1" };
        run(app, ctx, "timeline.place", json!({"items": items, "track": track, "insert": true})).is_some()
    };
    let _ = app.session.end_undo_group(!ok);
    if ok {
        app.ui.status = tlf!("Inserted {n} file(s) at the playhead", n = paths.len());
    }
}

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let mut store: Store = crate::panel_store::load(ui.ctx(), app.session.prefs_path.as_deref(), "assets_library.json", store_id());
    let sh = shared(ui.ctx());
    crate::panels::media_browser::finish_drag(app, ui);
    let inner = rect.shrink(6.0);
    let inner = Rect::from_min_size(inner.min, inner.size().max(vec2(0.0, 0.0)));
    let folders_id = egui::Id::unique("assets-show-folders");
    let user_folders = ui.ctx().data(|d| d.get_temp::<Option<bool>>(folders_id)).flatten();
    let mut show_folders = user_folders.unwrap_or(rect.width() >= 420.0);
    let sidebar_w = (inner.width() * 0.34).clamp(96.0, SIDEBAR_W).min((inner.width() - 88.0).max(0.0));
    let draw_sidebar = show_folders && inner.width() >= 180.0 && sidebar_w >= 80.0;
    let (side, main) = if draw_sidebar { inner.split_left_right_at_x(inner.left() + sidebar_w) } else { (Rect::NOTHING, inner) };
    if draw_sidebar {
        let mut s = ui.new_child(egui::UiBuilder::new().max_rect(side).id_salt("assets-side"));
        sidebar(app, &mut s, &sh, &mut store);
        ui.painter().vline(side.right() + 3.0, side.y_range(), Stroke::new(1.0, app.tokens.separator));
    }
    let main_min_x = (main.left() + if draw_sidebar { 8.0 } else { 0.0 }).min(main.right());
    let main = Rect::from_min_max(pos2(main_min_x, main.top()), main.max);
    let mut m = ui.new_child(egui::UiBuilder::new().max_rect(main).id_salt("assets-main"));
    let toggled = browser(app, &mut m, &sh, &mut store, &mut show_folders);
    if toggled {
        ui.ctx().data_mut(|d| d.insert_temp(folders_id, Some(show_folders)));
    }
    crate::panel_store::save(ui.ctx(), app.session.prefs_path.as_deref(), "assets_library.json", store_id(), store);
}

fn sidebar(app: &mut FilmcraftApp, ui: &mut egui::Ui, sh: &SharedRef, store: &mut Store) {
    let t = app.tokens;
    let ctx = ui.ctx().clone();
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(tl!("Folders")).color(t.text_dim).size(11.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let add = ui.small_button("+").on_hover_text(tl!("Add a folder to the library"));
            app.auto.add("assets.addFolder", add.rect, tl!("Add Folder"));
            if add.clicked()
                && let Some(pick) = app.hooks.pick_folder.as_mut()
                && let Some(dir) = pick()
                && !store.roots.contains(&dir)
            {
                store.roots.push(dir.clone());
                store.current = Some(dir);
                store.favorites_only = false;
            }
        });
    });
    egui::ScrollArea::vertical().id_salt("assets-tree").auto_shrink([false, false]).show(ui, |ui| {
        let fav = ui.selectable_label(store.favorites_only, format!("★ {} ({})", tl!("Favorites"), store.favorites.len()));
        app.auto.add("assets.favorites", fav.rect, tl!("Favorites"));
        if fav.clicked() {
            store.favorites_only = true;
            store.selection.clear();
        }
        ui.add_space(4.0);
        let roots = store.roots.clone();
        let mut remove = None;
        for root in &roots {
            let r = folder_row(app, ui, sh, store, root, &root_label(root), 0);
            r.context_menu(|ui| {
                if ui.button(tl!("Remove from Library")).clicked() {
                    remove = Some(root.clone());
                    ui.close();
                }
                if ui.button(tl!("Reveal in Finder")).clicked() {
                    let _ = crate::panels::menu_dialogs::open_path(app, &ctx, root, false);
                    ui.close();
                }
            });
        }
        if let Some(r) = remove {
            store.roots.retain(|x| *x != r);
            if store.current.as_deref().is_some_and(|c| c.starts_with(r.as_str())) {
                store.current = store.roots.first().cloned();
            }
        }
        if roots.is_empty() {
            ui.label(egui::RichText::new(tl!("Add a folder with +")).color(t.text_faint).size(11.0));
        }
    });
}

fn root_label(path: &str) -> String {
    if home_dir().as_deref() == Some(path) { format!("🏠 {}", mb::base_name(path)) } else { mb::base_name(path) }
}

/// A folder row with its expander; its sub-folders under it when expanded.
fn folder_row(app: &mut FilmcraftApp, ui: &mut egui::Ui, sh: &SharedRef, store: &mut Store, path: &str, label: &str, depth: usize) -> egui::Response {
    let t = app.tokens;
    let open = store.expanded.iter().any(|p| p == path);
    let selected = !store.favorites_only && store.current.as_deref() == Some(path);
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::click());
    if selected {
        ui.painter().rect_filled(row, 3.0, t.row_selected);
    } else if resp.hovered() {
        ui.painter().rect_filled(row, 3.0, t.hover);
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(row, 3.0, Stroke::new(1.5, t.focus), StrokeKind::Inside);
    }
    let x = row.left() + 4.0 + depth as f32 * 12.0;
    let arrow = Rect::from_center_size(pos2(x + 6.0, row.center().y), vec2(14.0, 18.0));
    let arrow_resp = ui.interact(arrow, egui::Id::unique(("assets-expand", path)), Sense::click());
    // Mod (icon audit): drawn chevrons; the UI fonts have no ▸ / ▾
    icons::paint(ui.painter(), Rect::from_center_size(arrow.center(), vec2(12.0, 12.0)), if open { Icon::ChevronDown } else { Icon::ChevronRight }, t.text_dim);
    icons::paint(ui.painter(), Rect::from_center_size(pos2(x + 22.0, row.center().y), vec2(14.0, 14.0)), Icon::Folder, Color32::from_rgb(237, 150, 58));
    ui.painter().with_clip_rect(row).text(
        pos2(x + 34.0, row.center().y),
        Align2::LEFT_CENTER,
        label,
        Tokens::ui(12.0),
        if selected { t.text } else { t.text_dim },
    );
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::TreeItem, true, selected, label));
    app.auto.add(&format!("assets.folder.{path}"), row, label);
    let toggle = arrow_resp.clicked() || (resp.has_focus() && ui.input(|i| i.key_pressed(if open { egui::Key::ArrowLeft } else { egui::Key::ArrowRight })));
    if toggle {
        if open {
            store.expanded.retain(|p| p != path);
        } else {
            store.expanded.push(path.to_string());
        }
    } else if resp.clicked() {
        store.current = Some(path.to_string());
        store.favorites_only = false;
        store.selection.clear();
    }
    if open {
        for name in subdirs(ui.ctx(), sh, path) {
            let child = mb::join(path, &name);
            folder_row(app, ui, sh, store, &child, &name, depth + 1);
        }
    }
    resp
}

fn browser(app: &mut FilmcraftApp, ui: &mut egui::Ui, sh: &SharedRef, store: &mut Store, show_folders: &mut bool) -> bool {
    let t = app.tokens;
    let ctx = ui.ctx().clone();
    let mut toggled = false;
    // toolbar
    ui.horizontal_wrapped(|ui| {
        let toggle = icons::button(ui, Icon::Folder, 22.0, *show_folders, &t, tl!("Show/hide folders"));
        app.auto.add("assets.toggleFolders", toggle.rect, tl!("Show/hide folders"));
        if toggle.clicked() {
            *show_folders = !*show_folders;
            toggled = true;
        }
        if !*show_folders {
            // no sidebar: pick a library folder here
            let names: Vec<String> = store.roots.clone();
            let shown = store.current.as_deref().map(mb::base_name).unwrap_or_else(|| tl!("Favorites").to_string());
            crate::legacy_dropdown::Dropdown::from_id_salt("assets-root").selected_text(shown).show_ui(ui, |ui| {
                if ui.selectable_label(store.favorites_only, tl!("Favorites")).clicked() {
                    store.favorites_only = true;
                }
                for r in names {
                    if ui.selectable_label(!store.favorites_only && store.current.as_ref() == Some(&r), mb::base_name(&r)).clicked() {
                        store.current = Some(r.clone());
                        store.favorites_only = false;
                    }
                }
            });
        }
        let search_w = (ui.available_width() * 0.45).clamp(90.0, 170.0);
        let s = ui.add(egui::TextEdit::singleline(&mut store.search).hint_text(tl!("Search files")).desired_width(search_w));
        app.auto.add("assets.search", s.rect, tl!("Search files"));
        for (k, label) in [("all", tl!("All")), ("video", tl!("Video")), ("audio", tl!("Audio")), ("image", tl!("Images"))] {
            let r = ui.selectable_label(store.kind == k, label);
            app.auto.add(&format!("assets.kind.{k}"), r.rect, label);
            if r.clicked() {
                store.kind = k.into();
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        let sub = ui.checkbox(&mut store.subfolders, tl!("Include sub-folders"));
        app.auto.add("assets.subfolders", sub.rect, tl!("Include sub-folders"));
        let re = ui.button(tl!("Refresh")).on_hover_text(tl!("Scan the folders again"));
        app.auto.add("assets.refresh", re.rect, tl!("Refresh"));
        if re.clicked() {
            let mut g = lock(sh);
            g.scans.clear();
            g.scan_order.clear();
            g.dirs.clear();
            g.dirs_loading.clear();
            g.dir_order.clear();
            g.fav_entries.clear();
            g.fav_loading.clear();
        }
        ui.spacing_mut().slider_width = (ui.available_width() * 0.35).clamp(64.0, 110.0);
        let sz = ui.add(egui::Slider::new(&mut store.size, 96.0..=280.0).show_value(false)).on_hover_text(tl!("Preview size"));
        app.auto.add("assets.size", sz.rect, tl!("Preview size"));
    });
    ui.add_space(4.0);
    // the files shown
    let (mut entries, running, truncated, error) = if store.favorites_only {
        let (list, loading) = favorite_entries(&ctx, sh, &store.favorites);
        (list, loading, false, None)
    } else if let Some(dir) = store.current.clone() {
        let s = scan(&ctx, sh, &dir, store.subfolders);
        let g = lock(&s);
        (g.entries.clone(), g.running, g.truncated, g.error.clone())
    } else {
        (Vec::new(), false, false, None)
    };
    if running {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    let q = store.search.trim().to_lowercase();
    entries.retain(|e| (store.kind == "all" || e.kind == store.kind) && (q.is_empty() || e.name.to_lowercase().contains(&q)));
    // footer
    let footer_h = 30.0;
    let grid_min = ui.cursor().min;
    let grid_right = ui.max_rect().right().max(grid_min.x);
    let grid_bottom = (ui.max_rect().bottom() - footer_h).max(grid_min.y);
    let grid = Rect::from_min_max(grid_min, pos2(grid_right, grid_bottom));
    if grid.width() >= 1.0 && grid.height() >= 1.0 {
        let mut g = ui.new_child(egui::UiBuilder::new().max_rect(grid).id_salt("assets-grid"));
        g.set_clip_rect(grid.intersect(ui.clip_rect()));
        if entries.is_empty() {
            let msg = if running {
                tl!("Looking for media…").to_string()
            } else if let Some(e) = error {
                e
            } else if store.favorites_only {
                tl!("Star files to keep them here.").to_string()
            } else {
                tl!("No video, audio or image files here.").to_string()
            };
            g.painter().text(grid.center(), Align2::CENTER_CENTER, msg, Tokens::ui(13.0), t.text_dim);
        } else {
            cards(app, &mut g, store, &entries);
        }
    }
    let foot_top = (grid.bottom() + 4.0).min(ui.max_rect().bottom());
    let foot = Rect::from_min_max(pos2(grid.left(), foot_top), pos2(grid_right, ui.max_rect().bottom().max(foot_top)));
    if foot.width() >= 1.0 && foot.height() >= 1.0 {
        let mut f = ui.new_child(egui::UiBuilder::new().max_rect(foot).layout(egui::Layout::left_to_right(egui::Align::Center)).id_salt("assets-foot"));
        let mut count = tlf!("{n} file(s)", n = entries.len());
        if running {
            count.push_str(&format!(" · {}", tl!("scanning…")));
        }
        if truncated {
            count.push_str(&format!(" · {}", tlf!("first {n} shown", n = MAX_FILES)));
        }
        f.add(egui::Label::new(egui::RichText::new(count).color(t.text_faint).size(11.0)).truncate());
        store.selection.retain(|p| entries.iter().any(|e| e.path == *p));
        let n = store.selection.len();
        f.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let ins = ui.add_enabled(n > 0, egui::Button::new(tlf!("Insert ({n})", n = n)));
            app.auto.add("assets.insertSelected", ins.rect, tl!("Insert"));
            let imp = ui.add_enabled(n > 0, egui::Button::new(tlf!("Import ({n})", n = n)));
            app.auto.add("assets.importSelected", imp.rect, tl!("Import"));
            if ins.clicked() {
                let paths = store.selection.clone();
                insert(app, &ctx, &paths);
            }
            if imp.clicked() {
                let paths = store.selection.clone();
                if let Some(r) = run(app, &ctx, "mediaBrowser.import", json!({"paths": paths})) {
                    app.ui.status = tlf!("Imported {n} file(s)", n = r["items"].as_array().map_or(0, Vec::len));
                }
            }
        });
    }
    toggled
}

/// The grid of preview cards (only the rows in view are drawn).
fn cards(app: &mut FilmcraftApp, ui: &mut egui::Ui, store: &mut Store, entries: &[Entry]) {
    let ctx = ui.ctx().clone();
    let avail = (ui.available_width() - 8.0).max(80.0);
    let gap = 8.0_f32;
    let tile_size = store.size.clamp(64.0, 280.0);
    let per_row = ((avail + gap) / (tile_size + gap)).floor().max(1.0) as usize;
    let card_w = ((avail - gap * (per_row as f32 - 1.0)) / per_row as f32).max(72.0);
    let thumb_w = (card_w - 4.0).max(40.0);
    let th_h = thumb_w * 9.0 / 16.0;
    let card_h = th_h + 38.0;
    let row_h = card_h + gap;
    let rows = entries.len().div_ceil(per_row);
    let mut action: Option<(&'static str, Vec<String>)> = None;
    egui::ScrollArea::vertical().id_salt("assets-scroll").auto_shrink([false, false]).show_rows(ui, row_h, rows, |ui, range| {
        for row_i in range {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::hover());
            for (k, e) in entries.iter().skip(row_i * per_row).take(per_row).enumerate() {
                let card = Rect::from_min_size(pos2(row.left() + k as f32 * (card_w + gap), row.top()), vec2(card_w, card_h));
                if let Some(a) = card_ui(app, ui, store, entries, e, card) {
                    action = Some(a);
                }
            }
        }
    });
    let Some((what, paths)) = action else { return };
    match what {
        "insert" => insert(app, &ctx, &paths),
        "import" => {
            run(app, &ctx, "mediaBrowser.import", json!({"paths": paths}));
        }
        "source" => {
            run(app, &ctx, "mediaBrowser.openInSource", json!({"path": paths[0]}));
        }
        "star" => {
            for p in paths {
                if store.favorites.contains(&p) {
                    store.favorites.retain(|x| *x != p);
                } else {
                    store.favorites.push(p);
                }
            }
        }
        "reveal" => {
            let _ = crate::panels::menu_dialogs::open_path(app, &ctx, &paths[0], true);
        }
        _ => {}
    }
}

/// One preview card in `card`; what its buttons, keys or menu asked for.
fn card_ui(app: &mut FilmcraftApp, ui: &mut egui::Ui, store: &mut Store, entries: &[Entry], e: &Entry, card: Rect) -> Option<(&'static str, Vec<String>)> {
    let t = app.tokens;
    let ctx = ui.ctx().clone();
    let thumb_w = (card.width() - 4.0).max(40.0);
    let th_h = thumb_w * 9.0 / 16.0;
    let mut action: Option<(&'static str, Vec<String>)> = None;
    let tr = Rect::from_min_size(card.min + vec2(2.0, 2.0), vec2(thumb_w, th_h));
    let resp = ui.interact(card, egui::Id::unique(("asset-card", &e.path)), Sense::click_and_drag());
    let sel = store.selection.contains(&e.path);
    let fav = store.favorites.contains(&e.path);
    ui.painter().rect_filled(
        card,
        t.radius,
        if sel {
            t.row_selected
        } else if resp.hovered() {
            t.hover
        } else {
            t.control_well
        },
    );
    ui.painter().rect_filled(tr, t.radius * 0.5, Color32::from_gray(12));
    if sel {
        ui.painter().rect_stroke(card, t.radius, Stroke::new(2.0, t.accent), StrokeKind::Inside);
    }
    if resp.has_focus() {
        ui.painter().rect_stroke(card.expand(1.0), t.radius, Stroke::new(2.0, t.focus), StrokeKind::Outside);
    }
    // the preview (hover scrubs)
    let mut drawn = false;
    if matches!(e.kind, "video" | "image") {
        if mb::probe_background(&mut app.session, &e.path).is_none() {
            ctx.request_repaint_after(PROBE_POLL);
        }
        let hot_thumb = e.kind == "video" && (resp.hovered() || ui.rect_contains_pointer(tr));
        let frac = if hot_thumb { ctx.pointer_hover_pos().map_or(0.3, |p| ((p.x - tr.min.x) / tr.width()).clamp(0.0, 1.0)) } else { 0.3 };
        drawn = crate::panels::media_browser::draw_preview(app, ui, &ctx, e, tr, frac);
        if drawn && hot_thumb {
            let x = tr.min.x + tr.width() * frac;
            ui.painter().line_segment([pos2(x, tr.min.y), pos2(x, tr.max.y)], Stroke::new(1.0, t.accent));
        }
    }
    if !drawn {
        let icon = match e.kind {
            "audio" => Icon::Audio,
            "image" => Icon::Image,
            _ => Icon::Film,
        };
        icons::paint(ui.painter(), Rect::from_center_size(tr.center(), vec2(28.0, 28.0)), icon, t.text_faint);
        // Mod: a cloud placeholder (iCloud, OneDrive) gets no preview, so it is not downloaded
        if app.session.browser.cloud_only.contains(&e.path) {
            ui.painter().text(tr.center() + vec2(0.0, 24.0), Align2::CENTER_CENTER, tl!("In the cloud"), Tokens::ui(10.0), t.text_dim);
        }
    }
    // kind badge
    let badge = match e.kind {
        "video" => tl!("Video"),
        "audio" => tl!("Audio"),
        _ => tl!("Image"),
    };
    let bg = ui.painter().layout_no_wrap(badge.to_string(), Tokens::ui(9.5), Color32::WHITE);
    let br = Rect::from_min_size(tr.min + vec2(4.0, 4.0), bg.size() + vec2(8.0, 2.0));
    ui.painter().rect_filled(br, 3.0, Color32::from_black_alpha(170));
    ui.painter().galley(br.min + vec2(4.0, 1.0), bg, Color32::WHITE);
    // name and size
    let text_r = Rect::from_min_max(pos2(card.left() + 6.0, tr.bottom() + 2.0), pos2(card.right() - 6.0, card.bottom()));
    let p = ui.painter().with_clip_rect(text_r);
    p.text(pos2(text_r.left(), tr.bottom() + 12.0), Align2::LEFT_CENTER, &e.name, Tokens::ui(11.5), t.text);
    if let Some(b) = e.size {
        p.text(pos2(text_r.left(), tr.bottom() + 27.0), Align2::LEFT_CENTER, human_size(b), Tokens::ui(10.0), t.text_faint);
    }
    app.auto.add(&format!("assets.card.{}", e.name), card, &e.name);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, sel, &e.name));
    // star and insert buttons, on hover (and on the starred / focused card). Use
    // `rect_contains_pointer` so moving the pointer onto an overlay button never steals hover from
    // the card and causes a 1-frame flicker.
    let card_hot = ui.rect_contains_pointer(card) || resp.hovered() || resp.has_focus();
    let show_tools = card_hot || fav;
    let star_r = Rect::from_min_size(pos2(tr.right() - 26.0, tr.top() + 4.0), vec2(22.0, 22.0));
    if show_tools {
        let star = ui.interact(star_r, egui::Id::unique(("asset-star", &e.path)), Sense::click());
        ui.painter().circle_filled(star_r.center(), 11.0, Color32::from_black_alpha(160));
        ui.painter().text(
            star_r.center(),
            Align2::CENTER_CENTER,
            if fav { "★" } else { "☆" },
            Tokens::ui(13.0),
            if fav { Color32::from_rgb(250, 200, 70) } else { Color32::WHITE },
        );
        let star = star.on_hover_text(if fav { tl!("Remove from Favorites") } else { tl!("Add to Favorites") });
        app.auto.add(&format!("assets.star.{}", e.name), star_r, tl!("Favorite"));
        if star.clicked() {
            action = Some(("star", vec![e.path.clone()]));
        }
    }
    if card_hot {
        let add_r = Rect::from_min_size(pos2(tr.right() - 26.0, tr.bottom() - 26.0), vec2(22.0, 22.0));
        let add = ui.interact(add_r, egui::Id::unique(("asset-add", &e.path)), Sense::click());
        ui.painter().circle_filled(add_r.center(), 11.0, if add.hovered() { t.accent_hover } else { t.accent });
        ui.painter().text(add_r.center(), Align2::CENTER_CENTER, "+", Tokens::semibold(15.0), t.on_accent());
        let add = add.on_hover_text(tl!("Insert at the playhead"));
        app.auto.add(&format!("assets.insert.{}", e.name), add_r, tl!("Insert at the playhead"));
        if add.clicked() {
            action = Some(("insert", vec![e.path.clone()]));
        }
    }
    if action.is_some() {
        return action;
    }
    if resp.clicked() {
        select(ui, store, entries, e, sel);
    }
    if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
        action = Some(("insert", vec![e.path.clone()]));
    }
    if resp.double_clicked() {
        action = Some(("source", vec![e.path.clone()]));
    }
    if resp.drag_started_by(egui::PointerButton::Primary) {
        let paths = if sel { store.selection.clone() } else { vec![e.path.clone()] };
        crate::panels::media_browser::drag_files(app, ui, &paths);
    }
    if let Some(a) = card_menu(&resp, store, e, sel, fav) {
        action = Some(a);
    }
    action
}

/// A click on a card: select it (Ctrl toggles it, Shift selects the run from the first selected).
fn select(ui: &egui::Ui, store: &mut Store, entries: &[Entry], e: &Entry, sel: bool) {
    let m = ui.input(|i| i.modifiers);
    if m.command {
        if sel {
            store.selection.retain(|p| *p != e.path);
        } else {
            store.selection.push(e.path.clone());
        }
    } else if m.shift && !store.selection.is_empty() {
        let a = entries.iter().position(|x| store.selection.first() == Some(&x.path)).unwrap_or(0);
        let b = entries.iter().position(|x| x.path == e.path).unwrap_or(0);
        store.selection = entries[a.min(b)..=a.max(b)].iter().map(|x| x.path.clone()).collect();
    } else {
        store.selection = vec![e.path.clone()];
    }
}

/// A card's right-click menu; what was chosen.
fn card_menu(resp: &egui::Response, store: &Store, e: &Entry, sel: bool, fav: bool) -> Option<(&'static str, Vec<String>)> {
    let mut action = None;
    resp.context_menu(|ui| {
        let paths = if sel { store.selection.clone() } else { vec![e.path.clone()] };
        let items: [(&'static str, &str, Vec<String>); 5] = [
            ("insert", tl!("Insert at the playhead"), paths.clone()),
            ("import", tl!("Import"), paths),
            ("source", tl!("Open In Source Monitor"), vec![e.path.clone()]),
            ("star", if fav { tl!("Remove from Favorites") } else { tl!("Add to Favorites") }, vec![e.path.clone()]),
            ("reveal", tl!("Reveal in Finder"), vec![e.path.clone()]),
        ];
        for (what, label, p) in items {
            if ui.button(label).clicked() {
                action = Some((what, p));
                ui.close();
            }
        }
    });
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scan_finds_media_in_sub_folders_but_not_in_hidden_or_system_ones() {
        let root = std::env::temp_dir().join(format!("fc-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["clips/day1", ".cache", "AppData/Local"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        for f in ["a.mp4", "clips/day1/b.wav", "clips/notes.txt", ".cache/c.mp4", "AppData/Local/d.png"] {
            std::fs::write(root.join(f), b"x").unwrap();
        }
        let out = Mutex::new(Scan::default());
        walk(&root.to_string_lossy(), true, &out);
        let mut names: Vec<String> = lock(&out).entries.iter().map(|e| e.name.clone()).collect();
        names.sort();
        assert_eq!(names, ["a.mp4", "b.wav"]);
        let shallow = Mutex::new(Scan::default());
        walk(&root.to_string_lossy(), false, &shallow);
        assert_eq!(lock(&shallow).entries.len(), 1, "without sub-folders only the folder's own files");
        let _ = std::fs::remove_dir_all(&root);
    }
}
