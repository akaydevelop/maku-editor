//! Hosted forms for menu commands.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, ParamDialog, ParamResult};
use filmcraft_project::Label;
use serde_json::{Value, json};

pub(crate) use maku_ui_dialogs::menu_dialogs::meta;
use maku_ui_dialogs::menu_dialogs::{params_for, source_settings_params};

use super::command_forms::{self, Accepted, FormOwner};
use crate::{FilmcraftApp, dock::PanelKind};

fn dialog_command(id: &str) -> Option<&'static str> {
    Some(match id {
        "file.projectSettings.general" | "file.projectSettings.scratchDisks" | "project.ingestSettings" => "project.settings",
        "edit.find" => "edit.find",
        "file.newSearchBin" => "file.newSearchBin",
        "file.mediaProperties" => "file.mediaProperties",
        "clip.editOffline" => "clip.editOffline",
        "clip.sourceSettings" => "clip.sourceSettings",
        "clip.updateMetadata" => "clip.updateMetadata",
        "clip.automateToSequence" => "clip.automateToSequence",
        "clip.sceneEditDetection" => "clip.sceneEditDetection",
        "sequence.normalizeMixTrack" => "sequence.normalizeMixTrack",
        "sequence.simplify" => "sequence.simplify",
        "sequence.transcribe" => "sequence.transcribe",
        "file.saveAsTemplate" => "file.saveAsTemplate",
        "markers.addFlashCue" => "markers.addFlashCue",
        "file.newColorMatte" => "file.newColorMatte",
        "project.matteColor" => "project.matteColor",
        _ => return None,
    })
}

/// Open a menu dialog for an invocation without parameters.
pub fn route(app: &mut FilmcraftApp, ctx: &egui::Context, id: &str, params: &Value, dialogs: bool) -> Option<Result<Value, String>> {
    let bin = if id == "file.newColorMatte" { super::project::bin_only(params) } else { None };
    if !dialogs || !(params.as_object().is_none_or(|m| m.is_empty()) || bin.is_some()) {
        return None;
    }
    let cmd = dialog_command(id)?;
    if let Err(e) = super::menu_commands::enabled(app, id) {
        app.ui.status = e.clone();
        return Some(Err(e));
    }
    match cmd {
        "project.settings" => return Some(super::project_settings::open(app, ctx, id)),
        // Camera raw footage has settings to change (the form below); other footage only says why it has none.
        "clip.sourceSettings" if !app.session.execute(cmd, json!({})).is_ok_and(|info| info["raw"] == true) => {
            super::info_dialogs::open_source_settings(app, ctx);
            return Some(Ok(json!({"dialog": "sourceSettings"})));
        }
        "file.mediaProperties" => {
            return Some(app.session.execute(cmd, json!({})).map_err(|e| e.to_string()).map(|v| {
                super::info_dialogs::open_properties(app, ctx, &v);
                json!({"dialog": "properties"})
            }));
        }
        _ => {}
    }
    let (values, info) = match defaults(app, cmd, bin) {
        Ok(v) => v,
        Err(e) => return Some(Err(e)),
    };
    let (title, key, ok) = meta(cmd)?;
    let mut fields = DialogFields::new();
    if let Some(map) = values.as_object() {
        for (k, v) in map {
            if k == "rows" || k == "bin" || k == "item" || k == "items" {
                continue;
            }
            if k == "color" {
                let c = v.as_str().and_then(filmcraft_color::parse_hex).unwrap_or([0.0, 0.0, 0.0, 1.0]);
                fields.set(k, FieldValue::Color([c[0], c[1], c[2]]));
            } else if let Ok(value) = serde_json::from_value::<FieldValue>(v.clone()) {
                fields.set(k, value);
            }
        }
    }
    if cmd == "edit.find" {
        for n in 0..2 {
            for k in ["column", "operator", "text"] {
                fields.set(format!("row.{n}.{k}"), values["rows"][n][k].as_str().unwrap_or_default());
            }
        }
        fields.set("match", if values["matchAll"] == false { "any" } else { "all" });
        fields.remove("matchAll");
    }
    let build_info = info.clone();
    let form = HostedParamDialog::command(ctx, key, fields, move |fields| {
        let rows = params_for(cmd, &build_info, fields);
        let dialog =
            ParamDialog::command(key, title, rows).ok_label(ok.into()).values(Bind::bound(fields)).shaped(command_forms::width(command_forms::MENU_DIALOG));
        if cmd == "edit.find" { dialog.cancel_label(tl!("Done").into()) } else { dialog }
    });
    Some(command_forms::open(app, ctx, form, Box::new(MenuForm { command: cmd, carried: values })))
}

fn defaults(app: &mut FilmcraftApp, cmd: &str, bin: Option<Option<u64>>) -> Result<(Value, Value), String> {
    let shown_bin = bin.unwrap_or_else(|| super::project::shown_bin(app));
    let colors = if cmd == "edit.find" { marker_colors(app) } else { vec![] };
    let s = &mut app.session;
    Ok(match cmd {
        "edit.find" => {
            let timeline = app.ui.focused == PanelKind::Timeline && s.active_sequence().is_some();
            let mut rows = match &s.state.find {
                Some(f) if f.scope == "project" => {
                    f.query.rows.iter().map(|r| json!({"column": r.column, "operator": r.op.name(), "text": r.text})).collect::<Vec<_>>()
                }
                _ => vec![],
            };
            while rows.len() < 2 {
                rows.push(json!({"column": "Name", "operator": "contains", "text": ""}));
            }
            let mut info = custom_columns(s);
            info["markerColors"] = json!(colors);
            (
                json!({"scope": if timeline { "timeline" } else { "project" }, "rows": rows, "matchAll": true, "caseSensitive": false, "in": "all", "markerIn": "all", "markerColor": "", "markerKind": ""}),
                info,
            )
        }
        "file.newSearchBin" => (json!({"name": "", "column": "All", "operator": "contains", "text": app.ui.project_panel.main.search}), custom_columns(s)),
        "clip.editOffline" => {
            let mut p = json!({});
            if let Some(it) = s.state.project_selection.first().copied().and_then(|i| s.project.item(i)) {
                p["item"] = json!(it.id.0);
                p["mediaName"] = json!(it.name);
                for (k, key) in filmcraft_engine::project_tools::OFFLINE_FIELDS {
                    p[k] = json!(it.metadata.get(key).cloned().unwrap_or_default());
                }
            }
            (p, Value::Null)
        }
        "clip.sourceSettings" => {
            let info = s.execute("clip.sourceSettings", json!({})).map_err(|e| e.to_string())?;
            (source_settings_params(&info), info)
        }
        "clip.updateMetadata" => (json!({}), json!({"count": s.state.project_selection.len().max(s.state.selection.len())})),
        "clip.automateToSequence" => (
            json!({"ordering":"sort", "placement":"sequentially", "method":"insert", "overlapFrames":30, "stillFrames":150, "videoTransition":true, "audioTransition":true, "ignoreAudio":false, "ignoreVideo":false}),
            json!({"sequence":s.state.active_sequence.and_then(|q| s.project.item(q)).map(|i| i.name.clone()).unwrap_or_default()}),
        ),
        "clip.sceneEditDetection" => (json!({"applyCuts":true,"createSubclips":false,"generateMarkers":false,"sensitivity":50.0}), Value::Null),
        "sequence.normalizeMixTrack" => (json!({"db":0.0}), Value::Null),
        "sequence.simplify" => (
            json!({"name":s.state.active_sequence.and_then(|q| s.project.item(q)).map(|i| tlf!("{name} (Simplified)", name=i.name)).unwrap_or_default(),"removeDisabled":true,"removeEmptyTracks":true,"closeGaps":false,"moveClipsDown":false,"removeVideoEffects":false,"removeAudioEffects":false,"removeText":false,"keep":"both"}),
            Value::Null,
        ),
        "sequence.transcribe" => (
            json!({"language":"auto","track":"mix","diarize":true}),
            json!({"tracks":s.active_sequence().map(|q| (1..=q.audio_tracks.len()).map(|i| format!("A{i}")).collect::<Vec<_>>()).unwrap_or_default()}),
        ),
        "file.saveAsTemplate" => (json!({"name":s.project.name}), Value::Null),
        "markers.addFlashCue" => (json!({"name":"","comment":""}), Value::Null),
        "file.newColorMatte" => {
            let st = s.active_sequence().map(|q| q.settings.clone()).unwrap_or_default();
            (json!({"color":"#000000","name":"Color Matte","width":st.width,"height":st.height,"seconds":5.0,"bin":shown_bin}), Value::Null)
        }
        "project.matteColor" => {
            let matte = match s.state.project_selection.as_slice() {
                [id] => s.project.item(*id).and_then(|it| match &it.kind {
                    filmcraft_engine::project::ItemKind::Media(m) => match &m.media {
                        filmcraft_engine::project::MediaRef::Generator(filmcraft_media::Generator::ColorMatte { color }) => Some((it.id, *color)),
                        _ => None,
                    },
                    _ => None,
                }),
                _ => None,
            };
            let (id, color) = matte.ok_or("select one Color Matte")?;
            (json!({"item":id.0,"color":filmcraft_color::to_hex(color)}), Value::Null)
        }
        _ => (json!({}), Value::Null),
    })
}

/// The project's custom metadata columns, which Find and Create Search Bin search beside the built-in ones (#2535).
fn custom_columns(s: &filmcraft_engine::Session) -> Value {
    let custom: Vec<String> = filmcraft_engine::project_panel::all_columns(&s.project)
        .into_iter()
        .filter(|c| !filmcraft_engine::project_panel::BUILTIN_COLUMNS.contains(&c.as_str()))
        .collect();
    json!({ "columns": custom })
}

/// The Find dialog's marker colour choices, as `[value, label]` pairs: any colour, the presets, the project palette,
/// then up to 64 more custom colours that markers use without being in the palette (a full palette doesn't hide them).
fn marker_colors(app: &FilmcraftApp) -> Vec<(String, String)> {
    let palette = super::custom_colors::available(app);
    let used = filmcraft_project::find::markers::custom_colors(&app.session.project, &palette, 64);
    let mut out: Vec<(String, String)> = vec![(String::new(), tl!("Any Color").into())];
    // the value is the colour's stable name; the label is translated, as in the marker menu
    out.extend(Label::ALL.iter().map(|c| (c.name().to_string(), crate::i18n::I18N.t(crate::i18n::lang(), c.name()).to_string())));
    out.extend(palette.into_iter().chain(used).map(|c| (c.hex(), super::custom_colors::name(app, c))));
    out
}

struct MenuForm {
    command: &'static str,
    carried: Value,
}

/// Runs the command; `Ok(Some(status))` keeps the dialog open with that status line (Find), `Ok(None)` closes it.
fn run(app: &mut FilmcraftApp, command: &str, mut p: Value) -> Result<Option<String>, String> {
    if command == "markers.addFlashCue" && p["name"].as_str().is_some_and(str::is_empty) {
        p.as_object_mut().map(|m| m.remove("name"));
    }
    if command == "sequence.transcribe" && p["language"] == "auto" {
        p.as_object_mut().map(|m| m.remove("language"));
    }
    // the app transcribes in the background: the Transcript tab and Progress show how far
    if command == "sequence.transcribe" {
        p["wait"] = json!(false);
    }
    // without the speech model, ask to download it first, then transcribe (G19)
    if command == "sequence.transcribe" && crate::panels::speech_model::request(app, command, p.clone()) {
        return Ok(None);
    }
    // the as-shot white balance takes no temperature / tint
    if command == "clip.sourceSettings"
        && p["whiteBalance"] == "asShot"
        && let Some(m) = p.as_object_mut()
    {
        m.remove("temperature");
        m.remove("tint");
    }
    let result = app.session.execute(command, p).map_err(|e| e.to_string())?;
    if command == "edit.find" {
        return Ok(Some(tlf!("Match {n} of {total}", n = result["index"].as_u64().unwrap_or(0) + 1, total = result["matches"].as_u64().unwrap_or(0))));
    }
    if command == "file.saveAsTemplate" {
        app.ui.status = tlf!("Saved template {path}", path = result["path"].as_str().unwrap_or_default());
    }
    // a job only when something needs the model: transcripts all from the media cache are stored already
    if command == "sequence.transcribe" && result["job"].is_u64() {
        app.ui.status = tl!("Transcribing in the background (see the Text panel or Progress)").into();
    }
    if command == "clip.sceneEditDetection" {
        app.ui.status = tl!("Scene Edit Detection: analysing in the background (see Progress)").into();
    }
    Ok(None)
}

impl FormOwner for MenuForm {
    fn accept(&mut self, app: &mut FilmcraftApp, ctx: &egui::Context, result: &ParamResult) -> Accepted {
        let fields = &result.fields;
        let mut p = serde_json::to_value(fields).unwrap_or_else(|_| json!({}));
        if self.command == "edit.find" {
            let timeline = fields.text("scope") == Some("timeline");
            p = if timeline {
                // The timeline scope shows only the text and where to look: the hidden project rows' column,
                // operator and case (kept from an earlier project Find) do not apply.
                json!({"scope": "timeline", "rows": [{"text": fields.text("row.0.text").unwrap_or_default()}], "in": fields.text("in").unwrap_or("all")})
            } else if fields.text("scope") == Some("markers") {
                // The Markers scope shows no operator or second row: the hidden project rows' do not apply.
                json!({
                    "scope": "markers",
                    "rows": [{"text": fields.text("row.0.text").unwrap_or_default()}],
                    "in": fields.text("markerIn").unwrap_or("all"),
                    "color": fields.text("markerColor").unwrap_or_default(),
                    "kind": fields.text("markerKind").unwrap_or_default(),
                    "caseSensitive": fields.bool("caseSensitive").unwrap_or(false),
                })
            } else {
                let mut rows: Vec<_> = (0..2)
                    .map(|n| {
                        json!({
                            "column": fields.text(&format!("row.{n}.column")).unwrap_or("Name"),
                            "operator": fields.text(&format!("row.{n}.operator")).unwrap_or("contains"),
                            "text": fields.text(&format!("row.{n}.text")).unwrap_or_default(),
                        })
                    })
                    .collect();
                // The form shows two criteria; a saved query's further ones go back unchanged.
                rows.extend(self.carried["rows"].as_array().into_iter().flatten().skip(2).cloned());
                json!({"scope": "project", "rows": rows, "matchAll": fields.text("match") != Some("any"), "caseSensitive": fields.bool("caseSensitive").unwrap_or(false), "in": fields.text("in").unwrap_or("all")})
            };
        }
        if let Some(color) = fields.color("color") {
            p["color"] = json!(filmcraft_color::to_hex([color[0], color[1], color[2], 1.0]));
        }
        for key in ["item", "items", "bin"] {
            if let Some(v) = self.carried.get(key) {
                p[key] = v.clone();
            }
        }
        match run(app, self.command, p) {
            Ok(Some(status)) => {
                result.remember(ctx);
                Accepted::KeepOpen(status)
            }
            Ok(None) => {
                result.remember(ctx);
                Accepted::Close
            }
            Err(e) => Accepted::Refused(e),
        }
    }
}

/// Mod: opens `path` in its default app, or shows it in the file manager (`reveal`), for the
/// Maku panels (Assets, Notebook).
pub(crate) fn open_path(_app: &mut FilmcraftApp, ctx: &egui::Context, path: &str, reveal: bool) -> Result<(), String> {
    use craft::ui::runtime::open::{OpenRequest, request_open};
    let p = std::path::PathBuf::from(path);
    if !p.exists() {
        return Err(tlf!("Not found: {path}", path = path).to_string());
    }
    request_open(ctx, if reveal { OpenRequest::Reveal(p) } else { OpenRequest::File(p) });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_with_a_menu_dialog_can_be_bound() {
        crate::panels::clip_dialogs::tests::assert_dialog_commands_bindable("menu_dialogs::meta", |id| meta(id).is_some(), &["project.matteColor"]);
    }
}
