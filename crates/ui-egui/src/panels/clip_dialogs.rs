//! Edit, Clip and File menu command forms.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{FieldValue, HostedParamDialog, ParamDialog, ParamResult};
use filmcraft_project::{AudioChannelMap, AudioChannels, ItemKind, TrackKind};
use maku_ui_dialogs::clip_dialogs::{DURATION_ERROR, fields_from_json, finish, format_name, format_of, meta, params_for, prepare_fields};
use serde_json::{Value, json};

use super::command_forms::{self, Accepted, FormOwner};
use crate::FilmcraftApp;

/// What Clip ▸ Rename… renames, with its current name: the selected Project item when the Project
/// panel has focus, else the selected Timeline clip (with its linked partners when they are
/// selected too), else the one selected Project item. None when that is ambiguous or empty.
fn rename_target(app: &FilmcraftApp) -> Option<Value> {
    let s = &app.session;
    let item = || match s.state.project_selection[..] {
        [i] => s.project.item(i).map(|it| json!({"item": i.0, "name": it.name})),
        _ => None,
    };
    if app.ui.focused == crate::dock::PanelKind::Project {
        return item();
    }
    let sel = &s.state.selection;
    let Some(&first) = sel.first() else { return item() };
    let q = s.active_sequence()?;
    let (_, it) = q.find_item(first)?;
    // one clip, or one linked picture and its sound
    let one = sel.len() == 1 || (it.link.is_some() && sel.iter().all(|c| q.find_item(*c).is_some_and(|(_, o)| o.link == it.link)));
    one.then(|| json!({"clips": sel.iter().map(|c| c.0).collect::<Vec<_>>(), "name": it.name}))
}

/// Menu / shortcut entry points without params open a dialog. Returns None for other ids.
pub fn route(app: &mut FilmcraftApp, ctx: &egui::Context, id: &str, params: &Value) -> Option<Result<Value, String>> {
    if params.as_object().is_some_and(|m| !m.is_empty()) {
        return None;
    }
    // Save All on a never-saved project asks where to save, like Save
    if id == "file.saveAll" && app.session.path.is_none() {
        return Some(app.file_dialog(ctx, "file.save", params));
    }
    meta(id)?;
    if id == "clip.rename" && rename_target(app).is_none() {
        let e = tl!("Select one clip (or a linked clip) in the Timeline, or one item in the Project panel, to rename").to_string();
        app.ui.status = e.clone();
        return Some(Err(e));
    }
    if let Err(e) = filmcraft_engine::find_command(id).map_or(Ok(()), |c| (c.enabled)(&app.session)) {
        app.ui.status = e.clone();
        return Some(Err(e));
    }
    let (values, info) = defaults(app, id);
    let (title, key) = meta(id)?;
    let mut fields = fields_from_json(&values);
    prepare_fields(id, &info, &mut fields);
    let command = id.to_owned();
    let form_command = command.clone();
    let form_info = info.clone();
    let form = HostedParamDialog::command(ctx, key, fields, move |fields| {
        // Nest and Rename open with their name ready to type over (production focused it); the others open with
        // nothing focused, as the root says.
        let typed_in = matches!(form_command.as_str(), "clip.nest" | "clip.rename");
        let refused = fields.text(DURATION_ERROR).is_some_and(|text| !text.is_empty());
        ParamDialog::command(key, title, params_for(&form_command, &form_info, fields))
            .ok_enabled(!refused)
            .values(Bind::bound(fields))
            .opens_on_field(typed_in)
            .shaped(command_forms::width(command_forms::CLIP_DIALOG))
    });
    Some(command_forms::open(app, ctx, form, Box::new(Owner { command, info })))
}

/// Initial parameters (and display info) of a command's dialog.
fn defaults(app: &FilmcraftApp, id: &str) -> (Value, Value) {
    let s = &app.session;
    match id {
        "edit.pasteAttributes" | "edit.removeAttributes" => {
            // effects offered: the copied clips' (Paste) or the selected clips' (Remove) effects that
            // the command copies or removes (not Essential Sound's, which a ticked box would not remove)
            let mut names: Vec<(String, String)> = Vec::new();
            let mut add = |e: &filmcraft_project::EffectInstance| {
                if let Some(d) = e.def().filter(|_| filmcraft_engine::clip_ops::is_attribute_effect(e))
                    && !names.iter().any(|n| n.0 == d.id)
                {
                    names.push((d.id.to_string(), d.name.to_string()));
                }
            };
            let mut has_v = false;
            let mut has_a = false;
            if id == "edit.pasteAttributes" {
                for (k, _, it) in &s.state.clipboard {
                    has_v |= *k == TrackKind::Video;
                    has_a |= *k == TrackKind::Audio;
                    it.effects.iter().for_each(&mut add);
                }
            } else if let Some(q) = s.active_sequence() {
                for c in &s.state.selection {
                    if let Some((tid, it)) = q.find_item(*c) {
                        let v = q.video_tracks.iter().any(|t| t.id == tid);
                        has_v |= v;
                        has_a |= !v;
                        it.effects.iter().for_each(&mut add);
                    }
                }
            }
            let mut p = json!({"motion": has_v, "opacity": has_v, "timeRemapping": has_v, "volume": has_a, "channelVolume": has_a, "panner": has_a,
                "effects": names.iter().map(|n| n.0.clone()).collect::<Vec<_>>()});
            if id == "edit.pasteAttributes" {
                p["scaleTimes"] = json!(true);
            }
            (p, json!({"video": has_v, "audio": has_a, "effects": names}))
        }
        "file.newOfflineFile" => {
            let st = s.active_sequence().map(|q| q.settings.clone()).unwrap_or_default();
            (
                json!({"fileName": "Offline.mov", "name": "", "tapeName": "", "description": "", "video": true, "audio": true, "width": st.width, "height": st.height,
                    "fps": st.frame_rate.as_f64(), "timecode": "00:00:00:00", "seconds": 10.0}),
                Value::Null,
            )
        }
        "clip.nest" => (json!({"name": filmcraft_engine::commands::next_nested_name(s)}), Value::Null),
        "clip.rename" => (rename_target(app).unwrap_or(Value::Null), Value::Null),
        "clip.makeSubclip" => {
            let d = filmcraft_engine::clip_ops::subclip_defaults(s, &json!({})).unwrap_or_else(|| json!({}));
            (json!({"name": d["name"], "startFrame": d["startFrame"], "endFrame": d["endFrame"], "restrictTrims": true}), json!({"fps": d["fps"]}))
        }
        "clip.editSubclip" => {
            let sub = s.state.project_selection.iter().find_map(|i| s.project.item(*i).filter(|it| matches!(it.kind, ItemKind::Subclip { .. })));
            let Some(it) = sub else { return (json!({}), Value::Null) };
            let ItemKind::Subclip { parent, range, restrict_trims } = &it.kind else { return (json!({}), Value::Null) };
            // the frames clip.editSubclip reads: those of the media the chain of subclips ends in
            let rate = s.project.item_rate(*parent);
            (
                json!({"item": it.id.0, "startFrame": rate.frame_at(range.start), "endFrame": rate.frame_at(range.end()), "restrictTrims": restrict_trims, "convertToMaster": false}),
                json!({"name": it.name, "fps": rate.as_f64()}),
            )
        }
        "clip.audioChannels" => {
            let item = s.state.project_selection.iter().find_map(|i| s.project.item(*i).and_then(|it| it.as_media()).filter(|m| m.info.has_audio()));
            match item {
                Some(m) => {
                    let n = m.info.audio().map_or(2, |a| a.channels) as u16;
                    let map = m.interpret.audio_channels.clone().unwrap_or_else(|| AudioChannelMap::for_format(AudioChannels::Stereo, n));
                    (json!({"format": format_name(map.format), "count": map.clips.len(), "clips": map.clips}), json!({"channels": n, "items": true}))
                }
                None => (json!({"channels": [0, 1]}), json!({"channels": 2, "items": false})),
            }
        }
        "clip.modifyTimecode" => {
            let it = s.state.project_selection.iter().find_map(|i| s.project.item(*i).and_then(|it| Some((it, it.as_media()?))));
            let (tc, tape) = it
                .map(|(it, m)| {
                    let f = m.info.start_timecode.unwrap_or(0);
                    (
                        filmcraft_time::format_timecode_frames(f, m.frame_rate(), m.info.drop_frame_timecode),
                        it.metadata.get("Tape Name").cloned().unwrap_or_default(),
                    )
                })
                .unwrap_or_else(|| ("00:00:00:00".into(), String::new()));
            (json!({"timecode": tc, "tapeName": tape}), Value::Null)
        }
        "clip.frameHoldOptions" => {
            let it = s.active_sequence().and_then(|q| s.state.selection.iter().find_map(|c| q.find_item(*c).map(|x| x.1.clone())));
            let enabled = it.as_ref().is_none_or(|i| i.frame_hold.is_some());
            let hold_filters = it.as_ref().is_some_and(|i| i.hold_filters);
            let tc = it
                .as_ref()
                .map(|i| {
                    // the frames clip.frameHoldOptions reads: a subclip's are its media's
                    let rate = s.project.item_rate(i.item);
                    filmcraft_time::format_timecode_frames(rate.frame_at(i.frame_hold.unwrap_or(i.source_in)), rate, false)
                })
                .unwrap_or_else(|| "00:00:00:00".into());
            (json!({"enabled": enabled, "holdOn": "in", "timecode": tc, "holdFilters": hold_filters}), Value::Null)
        }
        "clip.fieldOptions" => (json!({"reverseFieldDominance": false, "processing": "none"}), Value::Null),
        "clip.speedDuration" => {
            // the first selected clip's current speed; its duration at that speed for the readout
            let q = s.active_sequence();
            let it = q.and_then(|q| s.state.selection.iter().find_map(|c| q.find_item(*c).map(|x| x.1.clone())));
            let fps = q.map(|q| q.settings.frame_rate.as_f64()).unwrap_or(24.0);
            let speed = it.as_ref().map_or(1.0, |i| i.speed);
            let interp = it.as_ref().map_or(filmcraft_project::TimeInterpolation::default(), |i| i.time_interpolation);
            let maintain_pitch = it.as_ref().is_some_and(|i| i.maintain_pitch);
            let rate = filmcraft_time::FrameRate::from_f64(if fps.is_finite() && fps > 0.0 { fps } else { 24.0 });
            let duration = it.as_ref().map_or(0, |i| i.duration.0);
            let duration_text = filmcraft_time::format_timecode_frames(rate.frame_at(filmcraft_time::Tick(duration)).max(1), rate, false);
            (
                json!({"speed": (speed.abs() * 100.0 * 100.0).round() / 100.0, "duration": duration_text, "reverse": speed < 0.0 || it.as_ref().is_some_and(|i| i.reverse), "maintainPitch": maintain_pitch, "ripple": false, "interpolation": interp.name()}),
                // the setting the checkbox starts at: sent on OK only when changed, so a selection whose
                // clips differ keeps each clip's own setting unless the checkbox is used
                json!({"duration": it.as_ref().map_or(0, |i| i.duration.0), "speed": speed.abs(), "fps": fps, "maintainPitch": maintain_pitch}),
            )
        }
        _ => (json!({}), Value::Null),
    }
}

struct Owner {
    command: String,
    info: Value,
}
impl FormOwner for Owner {
    fn edited(&mut self, _app: &mut FilmcraftApp, form: &mut HostedParamDialog, keys: &[String]) {
        if self.command == "clip.audioChannels" && self.info["items"].as_bool().unwrap_or(false) {
            let n = self.info["channels"].as_u64().unwrap_or(2).max(1) as u16;
            if keys.iter().any(|k| k == "format") {
                let format = form.fields().text("format").unwrap_or("stereo");
                let clips = AudioChannelMap::for_format(format_of(format), n).clips;
                form.set_field("count", FieldValue::Int(clips.len() as i64));
                form.set_field("clips", FieldValue::Json(json!(clips)));
            } else if keys.iter().any(|k| k == "count") {
                let count = form.fields().int("count").unwrap_or(1).clamp(1, n as i64) as usize;
                let value = form.fields().get("clips").and_then(|v| serde_json::to_value(v).ok()).unwrap_or_else(|| json!([]));
                let mut clips: Vec<Vec<u16>> = serde_json::from_value(value).unwrap_or_default();
                while clips.len() < count {
                    clips.push(vec![(clips.len() as u16).min(n - 1)]);
                }
                clips.truncate(count);
                form.set_field("clips", FieldValue::Json(json!(clips)));
            }
        }
        if self.command == "clip.speedDuration" {
            let fps = self.info["fps"].as_f64().unwrap_or(24.0);
            let rate = filmcraft_time::FrameRate::from_f64(if fps.is_finite() && fps > 0.0 { fps } else { 24.0 });
            let span = self.info["duration"].as_i64().unwrap_or(0) as f64 * self.info["speed"].as_f64().unwrap_or(1.0);
            if keys.iter().any(|k| k == "speed") {
                let speed = form.fields().number("speed").unwrap_or(100.0) / 100.0;
                let ticks = filmcraft_time::Tick((span / speed).round() as i64);
                form.set_field("duration", FieldValue::Text(filmcraft_time::format_timecode_frames(rate.frame_at(ticks).max(1), rate, false)));
                form.set_field(DURATION_ERROR, FieldValue::Text(String::new()));
            } else if keys.iter().any(|k| k == "duration") {
                let speed = filmcraft_time::parse_timecode(form.fields().text("duration").unwrap_or_default(), rate, false, 0)
                    .ok()
                    .filter(|f| *f > 0)
                    .map(|f| rate.tick_of(f))
                    .filter(|t| t.0 > 0)
                    .map(|t| span * 100.0 / t.0 as f64);
                if let Some(speed) = speed.filter(|s| s.is_finite() && (0.01..=100000.0).contains(s)) {
                    form.set_field("speed", FieldValue::Number(speed));
                    form.set_field(DURATION_ERROR, FieldValue::Text(String::new()));
                } else {
                    // Production wrote the error on one line under the Duration row, across the dialog, with OK off.
                    form.set_field(DURATION_ERROR, FieldValue::Text(tl!("Enter a positive duration within the supported speed range.").into()));
                }
            }
        }
    }
    fn accept(&mut self, app: &mut FilmcraftApp, ctx: &egui::Context, result: &ParamResult) -> Accepted {
        let value = serde_json::to_value(&result.fields).unwrap_or(Value::Null);
        match app.session.execute(&self.command, finish(&self.command, &value, &self.info)) {
            Ok(_) => {
                result.remember(ctx);
                Accepted::Close
            }
            Err(e) => Accepted::Refused(e.to_string()),
        }
    }
}

/// The parameters sent on OK (dialog-only fields dropped or converted).
#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Asserts that every undoable engine command that `opens` says opens a dialog of `table` (run
    /// with no parameters) can be bound to a key, unless `except` names it with a reason (#2024).
    /// The registry is walked instead of listing ids, so a command added to the table later is
    /// checked as well. Non-undoable commands (views such as Properties) stay out of the shortcut
    /// editor by design, so they are not checked.
    pub(crate) fn assert_dialog_commands_bindable(table: &str, opens: impl Fn(&str) -> bool, except: &[&str]) {
        let bindable = filmcraft_engine::Session::default().shortcuts.commands();
        let checked: Vec<&str> =
            filmcraft_engine::command_specs().iter().filter(|c| c.journal && opens(c.id) && !except.contains(&c.id)).map(|c| c.id).collect();
        assert!(!checked.is_empty(), "{table}: no command was checked");
        let missing: Vec<&str> = checked.into_iter().filter(|id| !bindable.iter().any(|b| b.id == *id)).collect();
        assert!(
            missing.is_empty(),
            "{table}: {missing:?} open their dialog when run without parameters, so they must be bindable (mark the parameters the engine defaults as optional)"
        );
        for id in except {
            assert!(opens(id), "{table}: {id} is excepted but no longer opens a dialog here");
        }
    }

    #[test]
    fn every_command_with_a_clip_dialog_can_be_bound() {
        assert_dialog_commands_bindable("clip_dialogs::meta", |id| meta(id).is_some(), &[]);
    }
}
