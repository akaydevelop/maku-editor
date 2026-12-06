//! Mod: Notebook panel, FilmCraft's native counterpart of a markdown notes extension. Notes are
//! plain `.md` files, so any text editor (or an agent) can read and change them, in one of two
//! notebooks: General (in FilmCraft's data folder, shared by every project) and Project (a
//! "<project> Notes" folder next to the saved project file).
//!
//! Tabs: Notes (the list and the editor, with buttons for task, bold, italic, link, playhead
//! timecode — Ctrl+Shift+T — and sequence name — Ctrl+Shift+Q), Tasks (every `- [ ]` line of the
//! notebook, ticked off in place) and Links (every link in the notebook). The search box filters
//! all three. Each edit is written to its file at once.
//!
//! Automation ids: `notebook.book.general`, `notebook.book.project`, `notebook.tab.<notes|tasks|
//! links>`, `notebook.search`, `notebook.new`, `notebook.folder`, `notebook.refresh`,
//! `notebook.note.<n>`, `notebook.editor`, `notebook.insert.<task|bold|italic|link|timecode|
//! sequence>`, `notebook.task.<n>`, `notebook.link.<n>`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::text::{CCursor, CCursorRange};
use egui::{Rect, vec2};
use filmcraft_time::{TimeDisplay, format_time};

use crate::FilmcraftApp;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Book {
    #[default]
    General,
    Project,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Tab {
    #[default]
    Notes,
    Tasks,
    Links,
}

/// What the panel remembers between sessions.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Prefs {
    book: Book,
    tab: Tab,
    /// File name of the open note, per notebook.
    open_general: Option<String>,
    open_project: Option<String>,
    show_done: bool,
}

struct Note {
    file: String,
    text: String,
}

impl Note {
    /// The first heading, else the first line, else the file name.
    fn title(&self) -> String {
        let first = self.text.lines().map(str::trim).find(|l| !l.is_empty());
        match first {
            Some(l) => l.trim_start_matches('#').trim().chars().take(60).collect(),
            None => self.file.trim_end_matches(".md").to_string(),
        }
    }
}

#[derive(Default)]
struct Cache {
    dir: Option<PathBuf>,
    notes: Vec<Note>,
    error: Option<String>,
}

type Shared = Arc<Mutex<Cache>>;

const EDITOR: &str = "notebook-editor";

fn general_dir() -> Option<PathBuf> {
    filmcraft_engine::autosave::default_data_dir().map(|d| d.join("Notes"))
}

/// "<folder>/<project name> Notes" for a saved project.
fn project_dir(project: Option<&str>) -> Option<PathBuf> {
    let p = Path::new(project?);
    let stem = p.file_stem()?.to_string_lossy().to_string();
    Some(p.parent()?.join(format!("{stem} Notes")))
}

fn load(dir: &Path) -> Result<Vec<Note>, String> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut notes = Vec::new();
    for e in std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
        let path = e.path();
        if path.extension().is_some_and(|x| x.eq_ignore_ascii_case("md")) {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            notes.push(Note { file: e.file_name().to_string_lossy().to_string(), text });
        }
    }
    notes.sort_by_key(|n| n.file.to_lowercase());
    Ok(notes)
}

fn save(dir: &Path, note: &Note) -> Result<(), String> {
    filmcraft_format::atomic_write(&dir.join(&note.file), note.text.as_bytes()).map_err(|e| e.to_string())
}

/// Toggle only the leading markdown task checkbox (`- [ ]` / `- [x]` / `* [ ]` / `* [x]`), leaving
/// any literal `[ ]` or `[x]` inside the task body untouched.
fn toggle_task_line(line: &str) -> String {
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    let prefix_len = if trimmed.starts_with("- [") || trimmed.starts_with("* [") { 3 } else { return line.to_string() };
    let mark_idx = indent + prefix_len;
    let Some(rest) = line.get(mark_idx..) else { return line.to_string() };
    let mut chars = rest.chars();
    let Some(mark) = chars.next() else { return line.to_string() };
    if chars.next() != Some(']') {
        return line.to_string();
    }
    let next_mark = match mark {
        ' ' => 'x',
        'x' | 'X' => ' ',
        _ => return line.to_string(),
    };
    let after = mark_idx + mark.len_utf8();
    format!("{}{next_mark}{}", &line[..mark_idx], &line[after..])
}

/// A file name not used yet: "Note 1.md", "Note 2.md"…
fn fresh_name(notes: &[Note]) -> String {
    (1..).map(|n| format!("Note {n}.md")).find(|f| !notes.iter().any(|x| x.file.eq_ignore_ascii_case(f))).unwrap_or_else(|| "Note.md".into())
}

/// A task line: (indent + "- [", done, text).
fn task_of(line: &str) -> Option<(bool, &str)> {
    let l = line.trim_start();
    let rest = l.strip_prefix("- [").or_else(|| l.strip_prefix("* ["))?;
    let mut c = rest.chars();
    let mark = c.next()?;
    let tail = c.as_str().strip_prefix("] ")?;
    match mark {
        ' ' => Some((false, tail)),
        'x' | 'X' => Some((true, tail)),
        _ => None,
    }
}

/// Every link in `text`: `[label](url)` and bare http(s) addresses, as (label, url).
fn links_of(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("](") {
        let before = &rest[..i];
        let after = &rest[i + 2..];
        if let (Some(open), Some(close)) = (before.rfind('['), after.find(')')) {
            let url = after[..close].trim();
            if !url.is_empty() {
                out.push((before[open + 1..].to_string(), url.to_string()));
            }
        }
        rest = &rest[i + 2..];
    }
    for word in text.split(|c: char| c.is_whitespace() || c == '(' || c == ')' || c == '<' || c == '>') {
        if (word.starts_with("http://") || word.starts_with("https://")) && !out.iter().any(|(_, u)| u == word) {
            out.push((word.to_string(), word.to_string()));
        }
    }
    out
}

fn byte_of(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map(|(b, _)| b).unwrap_or(s.len())
}

/// A toolbar button's face: a drawn icon, or a letter (B, I).
#[derive(Clone, Copy)]
enum Glyph {
    Icon(crate::icons::Icon),
    Text(&'static str),
}

/// What a toolbar button or shortcut does to the open note at the cursor.
#[derive(Clone, Copy)]
enum Insert {
    Task,
    Bold,
    Italic,
    Link,
    Text,
}

/// Apply `what` to `text` at the editor's cursor (or selection), then put the cursor after it.
fn insert(ctx: &egui::Context, text: &mut String, what: Insert, value: &str) {
    let id = egui::Id::unique(EDITOR);
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let n = text.chars().count();
    let (a, b) = match state.cursor.char_range() {
        Some(r) => (r.primary.index.0.min(r.secondary.index.0).min(n), r.primary.index.0.max(r.secondary.index.0).min(n)),
        None => (n, n),
    };
    let (ba, bb) = (byte_of(text, a), byte_of(text, b));
    let sel = text[ba..bb].to_string();
    let (new, caret) = match what {
        Insert::Task => {
            let line_start = text[..ba].rfind('\n').map(|i| i + 1).unwrap_or(0);
            text.insert_str(line_start, "- [ ] ");
            state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(b + 6))));
            state.store(ctx, id);
            ctx.memory_mut(|m| m.request_focus(id));
            return;
        }
        Insert::Bold => (format!("**{sel}**"), if sel.is_empty() { a + 2 } else { a + sel.chars().count() + 4 }),
        Insert::Italic => (format!("*{sel}*"), if sel.is_empty() { a + 1 } else { a + sel.chars().count() + 2 }),
        Insert::Link => {
            let label = if sel.is_empty() { tl!("link").to_string() } else { sel.clone() };
            let s = format!("[{label}](https://)");
            let caret = a + s.chars().count() - 1;
            (s, caret)
        }
        Insert::Text => (value.to_string(), a + value.chars().count()),
    };
    text.replace_range(ba..bb, &new);
    state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(caret))));
    state.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
}

/// "01:02:03:04" for the playhead of the open sequence.
fn playhead_timecode(app: &FilmcraftApp) -> Option<String> {
    let s = &app.session;
    let q = s.active_sequence()?;
    Some(format_time(s.playhead(), q.settings.frame_rate, q.settings.drop_frame, TimeDisplay::Timecode, i64::from(q.settings.sample_rate)))
}

fn sequence_name(app: &FilmcraftApp) -> Option<String> {
    let s = &app.session;
    s.state.active_sequence.and_then(|i| s.project.item(i)).map(|i| i.name.clone())
}

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    let ctx = ui.ctx().clone();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 6.0))).id_salt("notebook"));
    let ui = &mut child;
    let prefs_key = egui::Id::unique("notebook-prefs");
    let mut prefs: Prefs = crate::panel_store::load(&ctx, app.session.prefs_path.as_deref(), "notebook_prefs.json", prefs_key);
    let cache: Shared = ui.data_mut(|d| d.get_temp_mut_or_default::<Shared>(egui::Id::unique("notebook-cache")).clone());
    let search_id = egui::Id::unique("notebook-search");
    let mut search: String = ui.data_mut(|d| d.get_temp(search_id)).unwrap_or_default();

    let project_path = app.session.path.clone();

    // header: notebook, tabs, search
    ui.horizontal_wrapped(|ui| {
        let r = ui.selectable_label(prefs.book == Book::General, tl!("General")).on_hover_text(tl!("Notes shared by every project"));
        if r.clicked() {
            prefs.book = Book::General;
        }
        app.auto.add("notebook.book.general", r.rect, tl!("General"));
        let r = ui
            .add_enabled(project_path.is_some(), egui::Button::selectable(prefs.book == Book::Project, tl!("Project")))
            .on_hover_text(tl!("Notes kept in a folder next to this project"))
            .on_disabled_hover_text(tl!("Save the project first: its notes go in a folder beside it"));
        if r.clicked() {
            prefs.book = Book::Project;
        }
        app.auto.add("notebook.book.project", r.rect, tl!("Project"));
        ui.separator();
        for (tab, id, label) in [(Tab::Notes, "notes", tl!("Notes")), (Tab::Tasks, "tasks", tl!("Tasks")), (Tab::Links, "links", tl!("Links"))] {
            let r = ui.selectable_label(prefs.tab == tab, label);
            if r.clicked() {
                prefs.tab = tab;
            }
            app.auto.add(&format!("notebook.tab.{id}"), r.rect, label);
        }
    });
    if prefs.book == Book::Project && project_path.is_none() {
        prefs.book = Book::General;
    }
    let dir = match prefs.book {
        Book::General => general_dir(),
        Book::Project => project_dir(project_path.as_deref()),
    };
    let mut open_folder_path: Option<PathBuf> = None;
    let mut open_link_url: Option<String> = None;
    let Ok(mut c) = cache.lock() else { return };
    let mut refresh = c.dir != dir;
    ui.horizontal(|ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut search).desired_width((ui.available_width() - 90.0).max(60.0)).hint_text(tl!("Search notes")));
        app.auto.add("notebook.search", r.rect, tl!("Search notes"));
        let r = crate::icons::button(ui, crate::icons::Icon::Plus, 20.0, false, &t, tl!("New note"));
        if r.clicked()
            && let Some(d) = &dir
        {
            let note = Note { file: fresh_name(&c.notes), text: format!("# {}\n\n", tl!("New note")) };
            match save(d, &note) {
                Ok(()) => {
                    *open_of(&mut prefs) = Some(note.file.clone());
                    prefs.tab = Tab::Notes;
                    refresh = true;
                }
                Err(e) => app.ui.status = e,
            }
        }
        app.auto.add("notebook.new", r.rect, tl!("New note"));
        let r = crate::icons::button(ui, crate::icons::Icon::Folder, 20.0, false, &t, tl!("Open the notes folder"));
        if r.clicked()
            && let Some(d) = &dir
        {
            open_folder_path = Some(d.clone());
        }
        app.auto.add("notebook.folder", r.rect, tl!("Open the notes folder"));
        let r = crate::icons::button(ui, crate::icons::Icon::Reset, 20.0, false, &t, tl!("Read the notes again from disk"));
        if r.clicked() {
            refresh = true;
        }
        app.auto.add("notebook.refresh", r.rect, tl!("Refresh"));
    });
    ui.data_mut(|d| d.insert_temp(search_id, search.clone()));

    if refresh {
        c.dir = dir.clone();
        match dir.as_deref().map(load) {
            Some(Ok(n)) => {
                c.notes = n;
                c.error = None;
            }
            Some(Err(e)) => c.error = Some(e),
            None => c.error = Some(tl!("No folder for this notebook.").to_string()),
        }
    }
    if let Some(e) = &c.error {
        ui.colored_label(t.danger, e);
    }
    let q = search.trim().to_lowercase();
    let matches = |n: &Note| q.is_empty() || n.text.to_lowercase().contains(&q) || n.file.to_lowercase().contains(&q);
    ui.add_space(4.0);

    match prefs.tab {
        Tab::Notes => {
            let open = open_of(&mut prefs).clone();
            let mut pick: Option<String> = None;
            let idx = open.as_ref().and_then(|f| c.notes.iter().position(|n| &n.file == f));
            let wide = ui.available_width() > 420.0;
            // the list: a column when wide, a drop-down when narrow
            let list = |ui: &mut egui::Ui, app: &mut FilmcraftApp, notes: &[Note], pick: &mut Option<String>| {
                for (n, note) in notes.iter().enumerate().filter(|(_, n)| matches(n)) {
                    let r = ui.selectable_label(open.as_deref() == Some(note.file.as_str()), note.title()).on_hover_text(&note.file);
                    if r.clicked() {
                        *pick = Some(note.file.clone());
                    }
                    app.auto.add(&format!("notebook.note.{n}"), r.rect, &note.title());
                }
            };
            if c.notes.is_empty() {
                ui.label(egui::RichText::new(tl!("No notes yet: + makes one.")).color(t.text_dim));
            }
            let mut edited: Option<usize> = None;
            let mut body = |ui: &mut egui::Ui, app: &mut FilmcraftApp, notes: &mut Vec<Note>| {
                let Some(i) = idx else {
                    if !notes.is_empty() {
                        ui.label(egui::RichText::new(tl!("Pick a note.")).color(t.text_dim));
                    }
                    return;
                };
                let mut action: Option<(Insert, String)> = None;
                ui.horizontal_wrapped(|ui| {
                    let mut b = |ui: &mut egui::Ui, app: &mut FilmcraftApp, id: &str, icon: Glyph, hint: &str, what: Insert, value: Option<String>| {
                        let enabled = !matches!(what, Insert::Text) || value.is_some();
                        let r = ui
                            .add_enabled_ui(enabled, |ui| match icon {
                                Glyph::Icon(i) => crate::icons::button(ui, i, 20.0, false, &t, hint),
                                Glyph::Text(s) => ui.add(egui::Button::new(egui::RichText::new(s).strong()).small()).on_hover_text(hint),
                            })
                            .inner;
                        if enabled && r.clicked() {
                            action = Some((what, value.unwrap_or_default()));
                        }
                        app.auto.add(&format!("notebook.insert.{id}"), r.rect, hint);
                    };
                    use crate::icons::Icon;
                    b(ui, app, "task", Glyph::Icon(Icon::Square), tl!("Task"), Insert::Task, None);
                    b(ui, app, "bold", Glyph::Text("B"), tl!("Bold"), Insert::Bold, None);
                    b(ui, app, "italic", Glyph::Text("I"), tl!("Italic"), Insert::Italic, None);
                    b(ui, app, "link", Glyph::Icon(Icon::Link), tl!("Link"), Insert::Link, None);
                    let tc = playhead_timecode(app);
                    b(ui, app, "timecode", Glyph::Icon(Icon::Stopwatch), tl!("Insert the playhead timecode (Ctrl+Shift+T)"), Insert::Text, tc);
                    let sq = sequence_name(app);
                    b(ui, app, "sequence", Glyph::Icon(Icon::Sequence), tl!("Insert the sequence name (Ctrl+Shift+Q)"), Insert::Text, sq);
                });
                // shortcuts, while the editor has the focus
                let id = egui::Id::unique(EDITOR);
                if ui.memory(|m| m.has_focus(id)) {
                    let sc = |k| egui::KeyboardShortcut::new(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, k);
                    if ui.input_mut(|i| i.consume_shortcut(&sc(egui::Key::T))) {
                        action = playhead_timecode(app).map(|v| (Insert::Text, v));
                    }
                    if ui.input_mut(|i| i.consume_shortcut(&sc(egui::Key::Q))) {
                        action = sequence_name(app).map(|v| (Insert::Text, v));
                    }
                }
                let note = &mut notes[i];
                if let Some((what, value)) = action {
                    insert(ui.ctx(), &mut note.text, what, &value);
                    edited = Some(i);
                }
                egui::ScrollArea::vertical().id_salt("notebook-editor-scroll").auto_shrink([false, false]).show(ui, |ui| {
                    let r = ui.add_sized(
                        [ui.available_width(), ui.available_height().max(120.0)],
                        egui::TextEdit::multiline(&mut note.text).id(id).font(egui::TextStyle::Monospace).desired_rows(12),
                    );
                    if r.changed() {
                        edited = Some(i);
                    }
                    let label: String = note.text.chars().take(80).collect();
                    app.auto.add("notebook.editor", r.rect, &label);
                });
            };
            if wide {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(150.0);
                        egui::ScrollArea::vertical()
                            .id_salt("notebook-list")
                            .max_height(ui.available_height())
                            .show(ui, |ui| list(ui, app, &c.notes, &mut pick));
                    });
                    ui.separator();
                    ui.vertical(|ui| body(ui, app, &mut c.notes));
                });
            } else {
                let shown = idx.map(|i| c.notes[i].title()).unwrap_or_else(|| tl!("Pick a note").to_string());
                let r = crate::legacy_dropdown::Dropdown::from_id_salt("notebook-pick")
                    .width(ui.available_width().min(260.0))
                    .selected_text(shown)
                    .show_ui(ui, |ui| list(ui, app, &c.notes, &mut pick));
                app.auto.add("notebook.pick", r.response.rect, tl!("Note"));
                body(ui, app, &mut c.notes);
            }
            if let Some(f) = pick {
                *open_of(&mut prefs) = Some(f);
            }
            if let (Some(i), Some(d)) = (edited, &dir)
                && let Err(e) = save(d, &c.notes[i])
            {
                app.ui.status = e;
            }
        }
        Tab::Tasks => {
            let r = ui.checkbox(&mut prefs.show_done, tl!("Show done"));
            app.auto.add("notebook.showDone", r.rect, tl!("Show done"));
            let mut toggle: Option<(usize, usize)> = None;
            let mut count = 0;
            egui::ScrollArea::vertical().id_salt("notebook-tasks").auto_shrink([false, false]).show(ui, |ui| {
                for (ni, note) in c.notes.iter().enumerate() {
                    let tasks: Vec<(usize, bool, &str)> = note
                        .text
                        .lines()
                        .enumerate()
                        .filter_map(|(li, l)| task_of(l).map(|(d, s)| (li, d, s)))
                        .filter(|(_, d, s)| (prefs.show_done || !d) && (q.is_empty() || s.to_lowercase().contains(&q)))
                        .collect();
                    if tasks.is_empty() {
                        continue;
                    }
                    ui.label(egui::RichText::new(note.title()).strong().size(11.5));
                    for (li, done, s) in tasks {
                        let mut d = done;
                        let r = ui.checkbox(&mut d, s);
                        if r.changed() {
                            toggle = Some((ni, li));
                        }
                        app.auto.add(&format!("notebook.task.{count}"), r.rect, s);
                        count += 1;
                    }
                    ui.add_space(4.0);
                }
                if count == 0 {
                    ui.label(egui::RichText::new(tl!("No tasks. A line starting with \"- [ ]\" in a note is a task.")).color(t.text_dim));
                }
            });
            if let (Some((ni, li)), Some(d)) = (toggle, &dir) {
                let note = &mut c.notes[ni];
                let lines: Vec<String> = note.text.split('\n').enumerate().map(|(i, l)| if i != li { l.to_string() } else { toggle_task_line(l) }).collect();
                note.text = lines.join("\n");
                if let Err(e) = save(d, note) {
                    app.ui.status = e;
                }
            }
        }
        Tab::Links => {
            let mut go: Option<String> = None;
            let mut count = 0;
            egui::ScrollArea::vertical().id_salt("notebook-links").auto_shrink([false, false]).show(ui, |ui| {
                for note in &c.notes {
                    let links: Vec<(String, String)> = links_of(&note.text)
                        .into_iter()
                        .filter(|(l, u)| q.is_empty() || l.to_lowercase().contains(&q) || u.to_lowercase().contains(&q))
                        .collect();
                    if links.is_empty() {
                        continue;
                    }
                    ui.label(egui::RichText::new(note.title()).strong().size(11.5));
                    for (label, url) in links {
                        let r = ui.link(&label).on_hover_text(&url);
                        if r.clicked() {
                            go = Some(url.clone());
                        }
                        app.auto.add(&format!("notebook.link.{count}"), r.rect, &label);
                        count += 1;
                    }
                    ui.add_space(4.0);
                }
                if count == 0 {
                    ui.label(egui::RichText::new(tl!("No links. Write [name](address) or paste an address in a note.")).color(t.text_dim));
                }
            });
            open_link_url = go;
        }
    }
    drop(c);
    if let Some(d) = open_folder_path {
        let _ = std::fs::create_dir_all(&d);
        if let Err(e) = crate::panels::menu_dialogs::open_path(app, &ctx, &d.to_string_lossy(), false) {
            app.ui.status = e;
        }
    }
    if let Some(url) = open_link_url {
        crate::links::open(app, &ctx, &url);
    }
    crate::panel_store::save(&ctx, app.session.prefs_path.as_deref(), "notebook_prefs.json", prefs_key, prefs);
}

fn open_of(p: &mut Prefs) -> &mut Option<String> {
    match p.book {
        Book::General => &mut p.open_general,
        Book::Project => &mut p.open_project,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_and_links_are_found_in_markdown() {
        assert_eq!(task_of("  - [ ] call the composer"), Some((false, "call the composer")));
        assert_eq!(task_of("* [x] grade reel"), Some((true, "grade reel")));
        assert_eq!(task_of("- [?] not a task"), None);
        assert_eq!(task_of("plain line"), None);
        let l = links_of("see [the brief](https://a.example/b) and https://c.example/d.");
        assert!(l.iter().any(|(n, u)| n == "the brief" && u == "https://a.example/b"));
        assert!(l.iter().any(|(_, u)| u.starts_with("https://c.example/d")));
    }
}
