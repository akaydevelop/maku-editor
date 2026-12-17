//! Cutflow panel: keeps the active sequence's comment markers in step with the Cutflow app on this
//! computer, as its Premiere panel does. About every 1.5 s the panel posts the sequence, its
//! comment markers and the playhead to `http://127.0.0.1:<port>/sync`; Cutflow answers with marker
//! operations (`add` / `upd` / `del`), the review rounds a sequence can be linked to, and the notes
//! of the linked round. Markers change only through `markers.add` / `markers.edit` /
//! `markers.delete`, and a card's timestamp moves the playhead with `playhead.set`.
//!
//! The port and token come from the Cutflow panel's own `config.js` (written by the Cutflow app)
//! in `%APPDATA%\Adobe\CEP\extensions\app.cutflow.premiere`; without it, port 47816 and no token.
//!
//! Automation ids: `cutflow.round`, `cutflow.marker.<id>`, `cutflow.all`, `cutflow.none`,
//! `cutflow.link`, `cutflow.unlink`, `cutflow.filter.<all|todo|done>`, `cutflow.note.<id>.seek`,
//! `cutflow.note.<id>.done`.

use std::collections::BTreeSet;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use egui::{Rect, vec2};
use filmcraft_project::{Label, MarkerKind};
use serde_json::{Value, json};

use crate::MakuPanelHost;

const DEFAULT_PORT: u16 = 47816;
const TICKS: f64 = 254_016_000_000.0;

/// Premiere's marker colour indexes, in order, as the nearest FilmCraft labels.
const COLORS: [Label; 8] = [Label::Green, Label::Rose, Label::Magenta, Label::Mango, Label::Yellow, Label::Lavender, Label::Blue, Label::Teal];

#[derive(Default)]
struct State {
    session: String,
    epoch: u64,
    seq: Option<filmcraft_project::ItemId>,
    next: Option<Instant>,
    pending: Option<Receiver<Result<Value, String>>>,
    /// Markers made from the last answer's `add` operations, reported with the next sync.
    created: Vec<Value>,
    /// Clicks in the panel (link, unlink, toggle), sent with the next sync.
    actions: Vec<Value>,
    /// Sent with the currently in-flight POST; restored on transport error so clicks aren't lost.
    inflight_created: Vec<Value>,
    inflight_actions: Vec<Value>,
    /// None until the first answer; false while Cutflow is closed.
    conn: Option<bool>,
    reply: Option<Value>,
    error: String,
    pick: String,
    skip: BTreeSet<String>,
    filter: Filter,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Filter {
    #[default]
    All,
    Todo,
    Done,
}

type Shared = Arc<Mutex<State>>;

fn shared(ctx: &egui::Context) -> Shared {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Shared>(egui::Id::unique("cutflow-state")).clone())
}

/// `(port, token)` from the Cutflow panel's `config.js`.
fn config() -> (u16, String) {
    let text = std::env::var_os("APPDATA")
        .map(|d| std::path::PathBuf::from(d).join("Adobe").join("CEP").join("extensions").join("app.cutflow.premiere").join("config.js"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let after = |key: &str| text.find(key).map(|i| &text[i + key.len()..]);
    let port = after("port:")
        .map(|s| s.trim_start().chars().take_while(char::is_ascii_digit).collect::<String>())
        .and_then(|d| d.parse().ok())
        .unwrap_or(DEFAULT_PORT);
    let token = after("token:")
        .and_then(|s| {
            let s = s.trim_start();
            let q = s.chars().next().filter(|c| *c == '"' || *c == '\'')?;
            s[1..].split(q).next().map(str::to_string)
        })
        .unwrap_or_default();
    (port, token)
}

/// One `POST /sync` (HTTP/1.1, `Connection: close`) to Cutflow on this computer.
#[cfg(not(target_arch = "wasm32"))]
fn post(port: u16, body: &str) -> Result<Value, String> {
    use std::io::{Read, Write};
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut sock = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(800)).map_err(|_| String::new())?;
    let _ = sock.set_read_timeout(Some(Duration::from_secs(8)));
    let _ = sock.set_write_timeout(Some(Duration::from_secs(8)));
    let head =
        format!("POST /sync HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    sock.write_all(head.as_bytes()).and_then(|()| sock.write_all(body.as_bytes())).map_err(|_| String::new())?;
    let mut raw = Vec::new();
    sock.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("Cutflow sent no headers")?;
    let head = String::from_utf8_lossy(&raw[..split]).to_ascii_lowercase();
    let mut content = raw[split + 4..].to_vec();
    if head.contains("transfer-encoding: chunked") {
        content = unchunk(&content);
    }
    let status: u16 = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let v: Value = serde_json::from_slice(&content).map_err(|_| tlf!("Cutflow answered {status}", status = status))?;
    if !(200..300).contains(&status) {
        return Err(v["error"].as_str().map_or_else(|| tlf!("Cutflow answered {status}", status = status), str::to_string));
    }
    Ok(v)
}

#[cfg(target_arch = "wasm32")]
fn post(_port: u16, _body: &str) -> Result<Value, String> {
    Err(tl!("Cutflow sync needs the desktop app").to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn unchunk(mut b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(eol) = b.windows(2).position(|w| w == b"\r\n") {
        let size = std::str::from_utf8(&b[..eol]).ok().and_then(|s| usize::from_str_radix(s.split(';').next().unwrap_or("").trim(), 16).ok()).unwrap_or(0);
        let Some(start) = eol.checked_add(2) else { break };
        let Some(end) = start.checked_add(size) else { break };
        if size == 0 || b.len() < end {
            break;
        }
        out.extend_from_slice(&b[start..end]);
        let next = end.checked_add(2).unwrap_or(b.len());
        b = b.get(next..).unwrap_or(&[]);
    }
    out
}

fn secs(t: filmcraft_time::Tick) -> f64 {
    t.0 as f64 / TICKS
}

fn color_index(l: Label) -> usize {
    match l {
        Label::Green | Label::Forest => 0,
        Label::Rose => 1,
        Label::Magenta | Label::Purple | Label::Violet => 2,
        Label::Mango | Label::Tan | Label::Brown => 3,
        Label::Yellow => 4,
        Label::Lavender => 5,
        Label::Blue | Label::Iris | Label::Cerulean => 6,
        Label::Teal | Label::Caribbean => 7,
    }
}

/// The active sequence, its comment markers and the playhead, as the Premiere panel reports them.
fn read(app: &impl MakuPanelHost) -> Value {
    let s = app.session();
    let (Some(seq), Some(id)) = (s.active_sequence(), s.state.active_sequence) else { return json!({"seq": null, "project": s.project.name}) };
    let name = s.project.item(id).map(|i| i.name.clone()).unwrap_or_default();
    let markers: Vec<Value> = seq.markers.iter().filter(|m| m.kind == MarkerKind::Comment).map(marker_json).collect();
    json!({"seq": {"id": id.0.to_string(), "name": name}, "project": s.project.name, "pos": secs(s.playhead()), "markers": markers})
}

fn marker_json(m: &filmcraft_project::Marker) -> Value {
    json!({"g": m.id.0.to_string(), "t": secs(m.start), "e": secs(m.start + m.duration), "n": m.name, "c": m.comment, "k": color_index(m.color)})
}

fn frames(app: &impl MakuPanelHost, from: f64, to: f64) -> Option<i64> {
    let fd = app.session().active_sequence()?.settings.frame_rate.frame_duration().0.max(1) as f64;
    (to > from).then(|| (((to - from) * TICKS) / fd).round() as i64)
}

/// Applies Cutflow's marker operations in one undo step; returns the markers `add` made.
fn apply(app: &mut impl MakuPanelHost, ops: &[Value]) -> (Vec<Value>, String) {
    let mut created = Vec::new();
    let mut error = String::new();
    app.session_mut().begin_undo_group(Some("Cutflow Sync".into()));
    for op in ops {
        let num = |k: &str| op.get(k).and_then(Value::as_f64);
        let color = op.get("k").and_then(Value::as_u64).and_then(|k| COLORS.get(k as usize)).map(|l| l.name());
        let marker = op.get("g").and_then(Value::as_str).and_then(|g| g.parse::<u64>().ok());
        let r = match op["op"].as_str() {
            Some("add") => {
                let t = num("t").unwrap_or(0.0);
                let mut p = json!({"time": (t * TICKS).round() as i64, "name": op["n"].as_str().unwrap_or(""), "comment": op["c"].as_str().unwrap_or("")});
                if let Some(c) = color {
                    p["color"] = json!(c);
                }
                if let Some(f) = num("e").and_then(|e| frames(app, t, e)) {
                    p["durationFrames"] = json!(f);
                }
                app.session_mut().execute("markers.add", p).map(|r| {
                    if let Some(id) = r["marker"].as_u64()
                        && let Some(m) = app.session().active_sequence().and_then(|q| q.markers.iter().find(|m| m.id.0 == id))
                    {
                        let mut o = marker_json(m);
                        o["id"] = op["id"].clone();
                        created.push(o);
                    }
                })
            }
            Some("upd") => {
                let Some(id) = marker else { continue };
                let mut p = json!({"marker": id});
                for (from, to) in [("n", "name"), ("c", "comment")] {
                    if let Some(v) = op.get(from).and_then(Value::as_str) {
                        p[to] = json!(v);
                    }
                }
                if let Some(c) = color {
                    p["color"] = json!(c);
                }
                let start = num("t").or_else(|| app.session().active_sequence()?.markers.iter().find(|m| m.id.0 == id).map(|m| secs(m.start)));
                if let Some(t) = num("t") {
                    p["time"] = json!((t * TICKS).round() as i64);
                }
                if let (Some(t), Some(e)) = (start, num("e").or(num("t"))) {
                    p["durationFrames"] = frames(app, t, e).map_or(Value::Null, |f| json!(f));
                }
                app.session_mut().execute("markers.edit", p).map(|_| ())
            }
            Some("del") => match marker {
                Some(id) => app.session_mut().execute("markers.delete", json!({"marker": id})).map(|_| ()),
                None => continue,
            },
            _ => continue,
        };
        if let Err(e) = r {
            error = e.to_string();
        }
    }
    let _ = app.session_mut().end_undo_group(false);
    (created, error)
}

fn restore_inflight(s: &mut State) {
    if !s.inflight_created.is_empty() {
        let mut prev = std::mem::take(&mut s.inflight_created);
        prev.append(&mut s.created);
        s.created = prev;
    }
    if !s.inflight_actions.is_empty() {
        let mut prev = std::mem::take(&mut s.inflight_actions);
        prev.append(&mut s.actions);
        s.actions = prev;
    }
}

/// Syncs while the panel is in the dock (shown or not), as Cutflow's Premiere panel does.
pub fn poll(app: &mut impl MakuPanelHost, ctx: &egui::Context) {
    let st = shared(ctx);
    let mut s = st.lock().unwrap_or_else(PoisonError::into_inner);
    let cur_epoch = app.session().document_epoch;
    let cur_seq = app.session().state.active_sequence;
    if s.epoch != cur_epoch || s.seq != cur_seq {
        s.epoch = cur_epoch;
        s.seq = cur_seq;
        s.pending = None;
        s.reply = None;
        s.pick.clear();
        s.skip.clear();
        s.created.clear();
        s.actions.clear();
        s.inflight_created.clear();
        s.inflight_actions.clear();
        s.next = None;
    }
    if let Some(got) = s.pending.as_ref().map(Receiver::try_recv) {
        match got {
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            Err(TryRecvError::Disconnected) => {
                s.pending = None;
                restore_inflight(&mut s);
                s.conn = Some(false);
                s.next = Some(Instant::now() + Duration::from_secs(3));
            }
            Ok(Err(e)) => {
                s.pending = None;
                restore_inflight(&mut s);
                s.conn = Some(false);
                s.error = e;
                s.next = Some(Instant::now() + Duration::from_secs(3));
            }
            Ok(Ok(reply)) => {
                s.pending = None;
                s.inflight_created.clear();
                s.inflight_actions.clear();
                s.conn = Some(true);
                s.error.clear();
                let ops = reply["ops"].as_array().cloned().unwrap_or_default();
                let linked = !reply["link"].is_null();
                s.reply = Some(reply);
                drop(s);
                let (created, error) = if ops.is_empty() { (Vec::new(), String::new()) } else { apply(app, &ops) };
                let mut s = st.lock().unwrap_or_else(PoisonError::into_inner);
                s.error = error;
                let soon = !created.is_empty() || !ops.is_empty();
                s.created.extend(created);
                s.next = Some(
                    Instant::now()
                        + Duration::from_millis(if soon {
                            200
                        } else if linked {
                            1500
                        } else {
                            3000
                        }),
                );
                ctx.request_repaint_after(Duration::from_millis(200));
                return;
            }
        }
    }
    if s.pending.is_none() && s.next.is_none_or(|n| Instant::now() >= n) {
        if s.session.is_empty() {
            s.session = format!("maku-{}", std::process::id());
        }
        let mut body = read(app);
        body["session"] = json!(s.session);
        s.inflight_created = std::mem::take(&mut s.created);
        s.inflight_actions = std::mem::take(&mut s.actions);
        body["created"] = json!(s.inflight_created);
        body["actions"] = json!(s.inflight_actions);
        body["preview"] = if s.pick.is_empty() { Value::Null } else { json!(s.pick) };
        let (tx, rx) = channel();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let spawned = std::thread::Builder::new().name("cutflow-sync".into()).spawn(move || {
                let (port, token) = config();
                body["token"] = json!(token);
                let _ = tx.send(post(port, &body.to_string()));
            });
            if spawned.is_err() {
                restore_inflight(&mut s);
                s.next = Some(Instant::now() + Duration::from_secs(3));
                return;
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let (port, token) = config();
            body["token"] = json!(token);
            let _ = tx.send(post(port, &body.to_string()));
        }
        s.pending = Some(rx);
    }
    ctx.request_repaint_after(Duration::from_millis(250));
}

/// Queues a click for the next sync and syncs now.
fn act(st: &Shared, a: Value) {
    let mut s = st.lock().unwrap_or_else(PoisonError::into_inner);
    s.actions.push(a);
    s.next = None;
}

fn mmss(t: f64) -> String {
    let t = t.max(0.0).floor() as i64;
    let (h, m, s) = (t / 3600, t % 3600 / 60, t % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

fn hex(c: &Value, fallback: egui::Color32) -> egui::Color32 {
    c.as_str().and_then(|h| egui::Color32::from_hex(h).ok()).unwrap_or(fallback)
}

/// Note text without markup (Cutflow may send an HTML version too).
fn plain(n: &Value) -> String {
    if let Some(t) = n["text"].as_str() {
        return t.to_string();
    }
    let html = n["html"].as_str().unwrap_or("");
    let mut out = String::new();
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => tag = true,
            '>' => tag = false,
            _ if !tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'")
}

pub fn show(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens();
    let st = shared(ui.ctx());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(10.0, 8.0))).id_salt("cutflow-panel"));
    let ui = &mut child;
    let (conn, reply, error, has_seq) = {
        let s = st.lock().unwrap_or_else(PoisonError::into_inner);
        (s.conn, s.reply.clone(), s.error.clone(), app.session().active_sequence().is_some())
    };
    let linked = reply.as_ref().is_some_and(|r| !r["link"].is_null());
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Cutflow").strong().color(t.text));
        let (dot, state) = match conn {
            Some(false) => (t.text_faint, tl!("Cutflow is closed")),
            None => (t.text_dim, tl!("Connecting…")),
            Some(true) if linked => (t.accent, tl!("Synced")),
            Some(true) => (t.accent, tl!("Connected")),
        };
        let (r, painter) = ui.allocate_painter(vec2(10.0, 10.0), egui::Sense::hover());
        painter.circle_filled(r.rect.center(), 4.0, dot);
        ui.label(egui::RichText::new(state).color(t.text_dim).size(11.0));
    });
    ui.add_space(6.0);
    match (conn, &reply) {
        (Some(false), _) => {
            message(ui, &t, tl!("Open Cutflow"), tl!("The panel syncs with the Cutflow app on this computer. It connects by itself once Cutflow is open."))
        }
        (_, None) | (None, _) => message(ui, &t, tl!("Connecting…"), ""),
        (Some(true), Some(_)) if !has_seq => message(ui, &t, tl!("Open a sequence"), tl!("Revision notes show up as markers on the sequence you link.")),
        (Some(true), Some(r)) if !linked => link_form(app, ui, &st, r),
        (Some(true), Some(r)) => linked_view(app, ui, &st, r),
    }
    if !error.is_empty() {
        ui.add_space(4.0);
        ui.label(egui::RichText::new(error).color(t.hot_text).size(11.0));
    }
}

fn message(ui: &mut egui::Ui, t: &filmcraft_ui_theme::theme::Tokens, title: &str, body: &str) {
    ui.add_space(12.0);
    ui.vertical_centered(|ui| {
        ui.label(egui::RichText::new(title).strong().color(t.text));
        if !body.is_empty() {
            ui.label(egui::RichText::new(body).color(t.text_dim).size(11.0));
        }
    });
}

fn link_form(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, st: &Shared, r: &Value) {
    let t = app.tokens();
    let choices = r["choices"].as_array().cloned().unwrap_or_default();
    if choices.is_empty() {
        message(ui, &t, tl!("No review rounds yet"), tl!("Load a review in Cutflow (Revisions tab), then link it here."));
        return;
    }
    let mut s = st.lock().unwrap_or_else(PoisonError::into_inner);
    if !choices.iter().any(|c| c["id"].as_str() == Some(s.pick.as_str())) {
        s.pick = choices[0]["id"].as_str().unwrap_or_default().to_string();
        s.skip.clear();
        s.next = None;
    }
    let seq_name = app.session().state.active_sequence.and_then(|i| app.session().project.item(i)).map(|i| i.name.clone()).unwrap_or_default();
    ui.label(egui::RichText::new(tl!("This sequence")).color(t.text_dim).size(11.0));
    ui.label(egui::RichText::new(seq_name).color(t.text));
    ui.add_space(4.0);
    ui.label(egui::RichText::new(tl!("Sync it with")).color(t.text_dim).size(11.0));
    let label_of = |c: &Value| {
        let mut l = c["label"].as_str().unwrap_or("").to_string();
        if let Some(other) = c["linked"].as_str() {
            l.push_str(&format!(" ({})", tlf!("linked to {name}", name = other)));
        }
        l
    };
    let current = choices.iter().find(|c| c["id"].as_str() == Some(s.pick.as_str())).map(label_of).unwrap_or_default();
    let combo =
        filmcraft_ui_theme::legacy_dropdown::Dropdown::from_id_salt("cutflow-round").width(ui.available_width()).selected_text(current).show_ui(ui, |ui| {
            for c in &choices {
                let id = c["id"].as_str().unwrap_or_default().to_string();
                if ui.selectable_label(s.pick == id, label_of(c)).clicked() && s.pick != id {
                    s.pick = id;
                    s.skip.clear();
                    s.next = None;
                }
            }
        });
    app.auto_mut().add("cutflow.round", combo.response.rect, tl!("Sync it with"));
    let pv = r["preview"].as_object().filter(|p| p.get("review").and_then(Value::as_str) == Some(s.pick.as_str()));
    ui.add_space(6.0);
    let Some(pv) = pv else {
        ui.label(egui::RichText::new(tl!("Checking the markers on this sequence…")).color(t.text_dim).size(11.0));
        return;
    };
    let matched = pv.get("matched").and_then(Value::as_u64).unwrap_or(0);
    let finished = pv.get("finished").and_then(Value::as_u64).unwrap_or(0);
    if matched > 0 {
        ui.label(egui::RichText::new(tlf!("{n} marker(s) already notes in this round", n = matched)).color(t.text_dim).size(11.0));
    }
    if finished > 0 {
        ui.label(egui::RichText::new(tlf!("{n} marker(s) for finished notes will be removed", n = finished)).color(t.text_dim).size(11.0));
    }
    let fresh = pv.get("fresh").and_then(Value::as_array).cloned().unwrap_or_default();
    if !fresh.is_empty() {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(tl!("Markers to turn into notes")).color(t.text_dim).size(11.0));
            let all = ui.small_button(tl!("All"));
            let none = ui.small_button(tl!("None"));
            app.auto_mut().add("cutflow.all", all.rect, tl!("All"));
            app.auto_mut().add("cutflow.none", none.rect, tl!("None"));
            if all.clicked() {
                s.skip.clear();
            }
            if none.clicked() {
                s.skip = fresh.iter().filter_map(|m| m["g"].as_str().map(str::to_string)).collect();
            }
        });
        egui::ScrollArea::vertical().id_salt("cutflow-fresh").max_height(160.0).show(ui, |ui| {
            for m in &fresh {
                let g = m["g"].as_str().unwrap_or_default().to_string();
                let text = m["c"].as_str().filter(|c| !c.is_empty()).or(m["n"].as_str()).unwrap_or("");
                let mut on = !s.skip.contains(&g);
                let label = format!("{}  {}", mmss(m["t"].as_f64().unwrap_or(0.0)), if text.is_empty() { tl!("No text") } else { text });
                let r = ui.checkbox(&mut on, label);
                app.auto_mut().add(&format!("cutflow.marker.{g}"), r.rect, text);
                if r.changed() {
                    if on {
                        s.skip.remove(&g);
                    } else {
                        s.skip.insert(g);
                    }
                }
            }
        });
        let on = fresh.iter().filter(|m| m["g"].as_str().is_some_and(|g| !s.skip.contains(g))).count();
        ui.label(
            egui::RichText::new(tlf!("{on} of {all} will become notes. The others stay as they are.", on = on, all = fresh.len())).color(t.text_dim).size(11.0),
        );
    }
    ui.add_space(6.0);
    let link = ui.add_sized([ui.available_width(), 26.0], egui::Button::new(tl!("Link")));
    app.auto_mut().add("cutflow.link", link.rect, tl!("Link"));
    let take: Vec<String> = fresh.iter().filter_map(|m| m["g"].as_str()).filter(|g| !s.skip.contains(*g)).map(str::to_string).collect();
    let pick = s.pick.clone();
    drop(s);
    if link.clicked() {
        act(st, json!({"type": "link", "review": pick, "take": take}));
        st.lock().unwrap_or_else(PoisonError::into_inner).skip.clear();
    }
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new(tl!(
            "Open notes become markers. Delete a marker here and the note is done in Cutflow; tick a note in Cutflow and its marker goes away."
        ))
        .color(t.text_faint)
        .size(10.0),
    );
}

fn linked_view(app: &mut impl MakuPanelHost, ui: &mut egui::Ui, st: &Shared, r: &Value) {
    let t = app.tokens();
    let l = &r["link"];
    let notes = r["notes"].as_array().cloned().unwrap_or_default();
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(egui::RichText::new(l["project"].as_str().unwrap_or("")).strong().color(t.text));
            ui.label(egui::RichText::new(l["review"].as_str().unwrap_or("")).color(t.text_dim).size(11.0));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let b = ui.button(tl!("Unlink")).on_hover_text(tl!("Stop syncing this sequence (markers stay)"));
            app.auto_mut().add("cutflow.unlink", b.rect, tl!("Unlink"));
            if b.clicked() {
                act(st, json!({"type": "unlink"}));
            }
        });
    });
    let (done, total) = (l["done"].as_u64().unwrap_or(0), l["total"].as_u64().unwrap_or(0));
    let frac = if total > 0 { done as f32 / total as f32 } else { 0.0 };
    ui.add(egui::ProgressBar::new(frac).desired_height(6.0).fill(t.accent));
    ui.label(egui::RichText::new(format!("{done}/{total} · {}%", (frac * 100.0).round())).color(t.text_dim).size(11.0));
    ui.add_space(4.0);
    let mut filter = st.lock().unwrap_or_else(PoisonError::into_inner).filter;
    let todo = notes.iter().filter(|n| !n["done"].as_bool().unwrap_or(false)).count();
    ui.horizontal(|ui| {
        for (f, id, label, n) in
            [(Filter::All, "all", tl!("All"), notes.len()), (Filter::Todo, "todo", tl!("To do"), todo), (Filter::Done, "done", tl!("Done"), notes.len() - todo)]
        {
            let b = ui.selectable_label(filter == f, format!("{label} {n}"));
            app.auto_mut().add(&format!("cutflow.filter.{id}"), b.rect, label);
            if b.clicked() {
                filter = f;
            }
        }
    });
    st.lock().unwrap_or_else(PoisonError::into_inner).filter = filter;
    let pos = secs(app.session().playhead());
    let visible: Vec<&Value> = notes
        .iter()
        .filter(|n| {
            let d = n["done"].as_bool().unwrap_or(false);
            filter == Filter::All || (filter == Filter::Done) == d
        })
        .collect();
    if visible.is_empty() {
        let msg = if filter == Filter::Todo && !notes.is_empty() { tl!("Every note is done.") } else { tl!("Nothing here.") };
        message(ui, &t, msg, "");
        return;
    }
    let mut seek: Option<f64> = None;
    egui::ScrollArea::vertical().id_salt("cutflow-notes").auto_shrink([false, false]).show(ui, |ui| {
        for n in visible {
            let id = n["id"].as_str().map(str::to_string).or_else(|| n["id"].as_u64().map(|v| v.to_string())).unwrap_or_default();
            let done = n["done"].as_bool().unwrap_or(false);
            let start = n["t"].as_f64();
            let end = n["e"].as_f64();
            let now = !done && start.is_some_and(|s| pos >= s - 0.3 && pos <= end.unwrap_or(s + 3.0) + 0.3);
            let color = hex(&n["c"], t.accent);
            let frame = egui::Frame::new()
                .fill(if now { t.row_selected } else { t.control_well })
                .stroke(egui::Stroke::new(1.0, if now { t.accent } else { t.separator }))
                .corner_radius(6.0)
                .inner_margin(6.0);
            frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let mut tick = done;
                    let c = ui.checkbox(&mut tick, "").on_hover_text(if done { tl!("Reopen") } else { tl!("Done — removes the marker") });
                    app.auto_mut().add(&format!("cutflow.note.{id}.done"), c.rect, &plain(n));
                    if c.changed() {
                        act(st, json!({"type": "toggle", "id": n["id"].clone()}));
                    }
                    let (r, painter) = ui.allocate_painter(vec2(4.0, 16.0), egui::Sense::hover());
                    painter.rect_filled(r.rect, 2.0, color);
                    if let Some(s) = start {
                        let range = match end.filter(|e| (*e - s).abs() > f64::EPSILON) {
                            Some(e) => format!("{}–{}", mmss(s), mmss(e)),
                            None => mmss(s),
                        };
                        let b = ui.small_button(range).on_hover_text(tl!("Move the playhead here"));
                        app.auto_mut().add(&format!("cutflow.note.{id}.seek"), b.rect, tl!("Move the playhead here"));
                        if b.clicked() {
                            seek = Some(s);
                        }
                    }
                    for cat in n["cats"].as_array().into_iter().flatten() {
                        ui.label(egui::RichText::new(cat["n"].as_str().unwrap_or("")).color(hex(&cat["c"], t.text_dim)).size(10.0));
                    }
                });
                let text = plain(n);
                let rich = egui::RichText::new(text).color(if done { t.text_faint } else { t.text });
                ui.label(if done { rich.strikethrough() } else { rich });
                if let Some(extra) = n["notes"].as_str().filter(|x| !x.is_empty()) {
                    ui.label(egui::RichText::new(extra).color(t.text_dim).size(11.0));
                }
            });
            ui.add_space(4.0);
        }
    });
    if let Some(s) = seek
        && let Err(e) = app.session_mut().execute("playhead.set", json!({"seconds": s}))
    {
        st.lock().unwrap_or_else(PoisonError::into_inner).error = tlf!("Couldn't move the playhead: {e}", e = e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_label_maps_to_a_premiere_colour_that_maps_back_to_a_label_of_the_same_index() {
        for l in Label::ALL {
            let i = color_index(l);
            assert_eq!(color_index(COLORS[i]), i, "{l:?}");
        }
    }

    #[test]
    fn chunked_bodies_are_joined() {
        assert_eq!(unchunk(b"4\r\n{\"a\"\r\n3\r\n:1}\r\n0\r\n\r\n"), b"{\"a\":1}");
    }
}
