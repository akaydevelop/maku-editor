//! Edit, Clip and File menu command forms.

use craft::behavior::{ColumnKey, ColumnWidth, keyed};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, CollectionEvent, ColumnKind, ColumnSpec, Props as _, Show as _, ShowCollection as _, ShowContainer as _, ToggleColumn};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::Row;
use craft::ui::list::{ListRow, ToggleCell, ToggleState};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamKind};
use craft::ui::runtime::env::UnitKind;
use craft::ui::style::TypeRole;
use craft::ui::table::Table;
use craft::ui::text::NumberField;
use filmcraft_project::AudioChannels;
use serde_json::{Value, json};

/// The field that holds the Speed/Duration dialog's validation error.
pub const DURATION_ERROR: &str = "durationError";

/// Dialog title and automation prefix of a command's dialog.
pub fn meta(command: &str) -> Option<(&'static str, &'static str)> {
    Some(match command {
        "edit.pasteAttributes" => (tl!("Paste Attributes"), "pasteAttributes"),
        "edit.removeAttributes" => (tl!("Remove Attributes"), "removeAttributes"),
        "file.newOfflineFile" => (tl!("New Offline File"), "offlineFile"),
        "clip.nest" => (tl!("Nested Sequence Name"), "nest"),
        "clip.makeSubclip" => (tl!("Make Subclip"), "makeSubclip"),
        "clip.editSubclip" => (tl!("Edit Subclip"), "editSubclip"),
        "clip.audioChannels" => (tl!("Modify Clip: Audio Channels"), "audioChannels"),
        "clip.modifyTimecode" => (tl!("Modify Clip: Timecode"), "timecode"),
        "clip.frameHoldOptions" => (tl!("Frame Hold Options"), "frameHold"),
        "clip.fieldOptions" => (tl!("Field Options"), "fieldOptions"),
        "clip.speedDuration" => (tl!("Clip Speed / Duration"), "speedDuration"),
        "clip.rename" => (tl!("Rename"), "rename"),
        _ => return None,
    })
}

fn intrinsic_video() -> [(&'static str, &'static str); 3] {
    [("motion", tl!("Motion")), ("opacity", tl!("Opacity")), ("timeRemapping", tl!("Time Remapping"))]
}
fn intrinsic_audio() -> [(&'static str, &'static str); 3] {
    [("volume", tl!("Volume")), ("channelVolume", tl!("Channel Volume")), ("panner", tl!("Panner"))]
}
fn formats() -> [(&'static str, &'static str); 4] {
    [("mono", tl!("Mono")), ("stereo", tl!("Stereo")), ("5.1", "5.1"), ("adaptive", tl!("Adaptive"))]
}
fn hold_on() -> [(&'static str, &'static str); 5] {
    [
        ("in", tl!("In Point")),
        ("out", tl!("Out Point")),
        ("playhead", tl!("Playhead")),
        ("sourceTimecode", tl!("Source Timecode")),
        ("sequenceTime", tl!("Sequence Time")),
    ]
}

pub fn format_name(f: AudioChannels) -> &'static str {
    match f {
        AudioChannels::Mono => "mono",
        AudioChannels::Stereo => "stereo",
        AudioChannels::Surround51 => "5.1",
        AudioChannels::Adaptive => "adaptive",
    }
}

pub fn format_of(name: &str) -> AudioChannels {
    match name {
        "mono" => AudioChannels::Mono,
        "5.1" => AudioChannels::Surround51,
        "adaptive" => AudioChannels::Adaptive,
        _ => AudioChannels::Stereo,
    }
}

pub fn fields_from_json(value: &Value) -> DialogFields {
    let mut fields = DialogFields::new();
    if let Some(map) = value.as_object() {
        for (key, value) in map {
            let field = match value {
                Value::Bool(v) => FieldValue::Bool(*v),
                Value::Number(v) if v.as_i64().is_some() => FieldValue::Int(v.as_i64().unwrap_or_default()),
                Value::Number(v) => FieldValue::Number(v.as_f64().unwrap_or_default()),
                Value::String(v) => FieldValue::Text(v.clone()),
                _ => FieldValue::Json(value.clone()),
            };
            fields.set(key.clone(), field);
        }
    }
    fields
}

pub fn prepare_fields(command: &str, info: &Value, fields: &mut DialogFields) {
    if matches!(command, "edit.pasteAttributes" | "edit.removeAttributes") {
        let selected = fields.list("effects").map(|v| v.into_owned()).unwrap_or_default();
        if let Some(effects) = info["effects"].as_array() {
            for effect in effects {
                if let Some(id) = effect[0].as_str() {
                    fields.set(format!("effect.{id}"), selected.iter().any(|v| matches!(v, FieldValue::Text(s) if s == id)));
                }
            }
        }
    }
    if command == "clip.audioChannels" && !info["items"].as_bool().unwrap_or(false) {
        let selected = fields.list("channels").map(|v| v.into_owned()).unwrap_or_default();
        for c in 0..info["channels"].as_u64().unwrap_or(2).max(2) {
            fields.set(format!("channel.{c}"), selected.iter().any(|v| matches!(v, FieldValue::Int(i) if *i == c as i64)));
        }
    }
}

fn bool_row(key: impl Into<String>, label: impl Into<craft::ui::runtime::env::Label>) -> Param {
    Param::new(key, label, ParamKind::bool(false))
}
fn text_row(key: &str, label: &str) -> Param {
    Param::new(key, label.to_owned(), ParamKind::text(""))
}
fn radio(key: &str, label: &str, choices: impl IntoIterator<Item = (String, String)>) -> Param {
    Param::new(key, label.to_owned(), ParamKind::radio(choices.into_iter().map(|(k, l)| (k, l.into())).collect(), None))
}
fn choices<const N: usize>(items: [(&str, &str); N]) -> Vec<(String, String)> {
    items.into_iter().map(|(k, l)| (k.to_owned(), l.to_owned())).collect()
}

fn frames_row(key: &str, label: &str, fps: f64) -> Param {
    let key_owned = key.to_owned();
    let name = label.to_owned();
    Param::custom(key, label.to_owned(), move |ui, fields, cx| {
        let value = Some(fields.int(&key_owned).unwrap_or(0) as f64);
        let mut field = NumberField::new(name.clone(), Bind::given(value)).range(0.0..=(i64::MAX / 4) as f64).unit_kind(UnitKind::Frames).unit(tl!("fr"));
        if let Some(key) = cx.part_key(&key_owned) {
            field = field.automation_key(key);
        }
        let shown = ui.horizontal(|ui| {
            let out = field.show(ui);
            let next = out.edit.events.landed().copied().flatten();
            let n = next.or(value).unwrap_or(0.0) as i64;
            let rate = filmcraft_time::FrameRate::from_f64(if fps.is_finite() && fps > 0.0 { fps } else { 24.0 });
            Text::new(filmcraft_time::format_timecode_frames(n, rate, false)).role(TypeRole::Mono).shade(Shade::Muted).show(ui);
            cx.gesture(&out.edit.events);
            (out.edit.response, next)
        });
        if let Some(value) = shown.inner.1 {
            fields.set(key_owned.clone(), value as i64);
        }
        shown.inner.0
    })
    .on_set(|fields, key, value| {
        let n = value.as_i64().ok_or_else(|| "Expected an integer".to_string())?;
        fields.set(key, n);
        Ok(())
    })
}

fn contains_row() -> Param {
    Param::custom("contains", tl!("Contains:"), |ui, fields, cx| {
        // A check box shows its own text beside its caption only in a row (a field's lone control takes none).
        Row::new()
            .show(ui, |ui, _| {
                for (key, label) in [("video", tl!("Video")), ("audio", tl!("Audio"))] {
                    let value = fields.bool(key).unwrap_or(true);
                    let mut check = Checkbox::new(Bind::given(value)).label(label).id_salt(key);
                    if let Some(key) = cx.part_key(key) {
                        check = check.automation_key(key);
                    }
                    let out = check.show(ui);
                    cx.gesture(&out.events);
                    if let Some(on) = out.value() {
                        fields.set(key, *on);
                    }
                }
            })
            .output
    })
    .companions(["video", "audio"])
}

fn clips_row(channels: u16) -> Param {
    Param::custom("clips", tl!("Media Source Channels"), move |ui, fields, cx| {
        let value = fields.get("clips").and_then(|v| serde_json::to_value(v).ok()).unwrap_or_else(|| json!([]));
        let mut clips: Vec<Vec<u16>> = serde_json::from_value(value).unwrap_or_default();
        let keys: Vec<usize> = (0..clips.len()).collect();
        let source = keyed(&keys, |key: &usize| *key).with_toggled(|key, column| column.position().is_some_and(|c| clips[*key].contains(&(c as u16))));
        let mut columns = vec![ColumnSpec::new(ColumnKey::new("clip"), "", ColumnWidth::Content)];
        for c in 0..channels {
            // A channel's column is as wide as its header ("Ch. 1"), not a bare toggle's width.
            let header = tlf!("Ch. {n}", n = c + 1);
            columns.push(ColumnSpec::new(ColumnKey::index(c as u32), header, ColumnWidth::Content).kind(ColumnKind::Toggle(ToggleColumn::default())));
        }
        // The dialog's body scrolls; the matrix takes the height of its rows inside it.
        let mut table = Table::new(tl!("Media Source Channels"), columns).natural_height(true);
        if let Some(key) = cx.part_key("clips") {
            table = table.automation_key(key);
        }
        let out = table.show_items(ui, &source, &mut |key, icx| {
            let mut row = ListRow::new(tlf!("Clip {n}", n = *key + 1)).cells(icx.cells()).in_label_column();
            for c in 0..channels {
                let on = clips[*key].contains(&c);
                row = row.toggle(ToggleCell::check(ColumnKey::index(c as u32), ToggleState::of(on), format!("{} {{row}}", tlf!("Ch. {n}", n = c + 1))));
            }
            row
        });
        drop(source);
        for event in &out.events {
            if let CollectionEvent::Toggle(edit) = event
                && let Some(cell) = edit.landed()
                && let Some(c) = cell.column.position()
                && let Some(row) = clips.get_mut(cell.key)
            {
                let c = c as u16;
                row.retain(|x| *x != c);
                if cell.on {
                    row.push(c);
                    row.sort_unstable();
                }
            }
        }
        if out.response.changed() || out.events.iter().any(|e| matches!(e, CollectionEvent::Toggle(_))) {
            fields.set("clips", FieldValue::Json(json!(clips)));
        }
        out.response
    })
}

pub fn params_for(command: &str, info: &Value, fields: &DialogFields) -> Vec<Param> {
    let mut p = Vec::new();
    match command {
        "edit.pasteAttributes" | "edit.removeAttributes" => {
            if command == "edit.removeAttributes" {
                // A note over the rows, keyed `removeAttributes.hint`.
                p.push(Param::read_only_text("hint", "", tl!("Ticked attributes are removed from the selected clips.")));
            }
            let has_video = info["video"].as_bool().unwrap_or(true);
            let has_audio = info["audio"].as_bool().unwrap_or(true);
            p.push(Param::section(tl!("Video Attributes")));
            for (k, l) in intrinsic_video() {
                let row = bool_row(k, l);
                p.push(if has_video { row } else { row.disabled() });
            }
            p.push(Param::section(tl!("Audio Attributes")));
            for (k, l) in intrinsic_audio() {
                let row = bool_row(k, l);
                p.push(if has_audio { row } else { row.disabled() });
            }
            p.push(Param::section(tl!("Effects")));
            let effects = info["effects"].as_array().cloned().unwrap_or_default();
            if effects.is_empty() {
                p.push(Param::read_only_text("noEffects", "", tl!("No effects")));
            }
            for effect in effects {
                if let (Some(id), Some(name)) = (effect[0].as_str(), effect[1].as_str()) {
                    p.push(bool_row(format!("effect.{id}"), crate::t(name).to_owned()));
                }
            }
            if command == "edit.pasteAttributes" {
                p.push(Param::separator("scaleTimesRule"));
                p.push(bool_row("scaleTimes", tl!("Scale Attribute Times")));
            }
        }
        "file.newOfflineFile" => {
            for (k, l) in [("fileName", tl!("File Name:")), ("name", tl!("Clip Name:")), ("tapeName", tl!("Tape Name:")), ("description", tl!("Description:"))]
            {
                p.push(text_row(k, l));
            }
            p.push(contains_row());
            for (k, l) in [("width", tl!("Width:")), ("height", tl!("Height:"))] {
                p.push(Param::new(k, l, ParamKind::int(Some(16), Some(16384), 1920)).unit(UnitKind::Pixels).enabled_when("video", true));
            }
            p.push(
                Param::number("fps", tl!("Frame Rate:"), 24.0, 1.0, 3)
                    .bounds(Some(1.0), Some(240.0))
                    .unit(UnitKind::FramesPerSecond)
                    .enabled_when("video", true),
            );
            p.push(text_row("timecode", tl!("Media Start:")));
            // Production's duration moved by whole seconds (its drag's default speed), so it read "10 s".
            p.push(Param::number("seconds", tl!("Duration:"), 10.0, 1.0, 2).bounds(Some(0.05), Some(86400.0)).unit(UnitKind::Seconds));
        }
        "clip.nest" | "clip.rename" => p.push(text_row("name", tl!("Name:")).select_on_focus()),
        "clip.makeSubclip" | "clip.editSubclip" => {
            if command == "clip.makeSubclip" {
                p.push(text_row("name", tl!("Name:")));
            } else {
                p.push(Param::read_only_text("subclip", tl!("Subclip:"), info["name"].as_str().unwrap_or_default().to_owned()));
            }
            let fps = info["fps"].as_f64().unwrap_or(24.0);
            p.push(frames_row("startFrame", tl!("Start:"), fps));
            p.push(frames_row("endFrame", tl!("End:"), fps));
            p.push(bool_row("restrictTrims", tl!("Restrict Trims To Subclip Boundaries")));
            if command == "clip.editSubclip" {
                p.push(bool_row("convertToMaster", tl!("Convert to Master Clip")));
            }
        }
        "clip.audioChannels" => {
            let n = info["channels"].as_u64().unwrap_or(2).max(1) as u16;
            if info["items"].as_bool().unwrap_or(false) {
                p.push(radio("format", tl!("Clip Channel Format:"), choices(formats())).options_after_caption());
                p.push(Param::new("count", tl!("Number of Audio Clips:"), ParamKind::int(Some(1), Some(n as i64), 1)));
                // Production headed the matrix and set it under the heading, across the form.
                p.push(Param::section(tl!("Media Source Channels")));
                p.push(clips_row(n).full_width());
            } else {
                p.push(Param::read_only_text("channelsHint", "", tl!("Source channels the selected audio clips play:")));
                for c in 0..n.max(2) {
                    let row = bool_row(format!("channel.{c}"), tlf!("Ch. {n}", n = c + 1));
                    p.push(if c == 0 { row } else { row.beside_previous() });
                }
            }
        }
        "clip.modifyTimecode" => {
            p.push(text_row("timecode", tl!("Set Timecode:")));
            p.push(text_row("tapeName", tl!("Tape Name:")));
            p.push(bool_row("reset", tl!("Use the file's timecode")));
        }
        "clip.frameHoldOptions" => {
            p.push(bool_row("enabled", tl!("Hold On")));
            p.push(radio("holdOn", "", choices(hold_on())).enabled_when("enabled", true));
            p.push(text_row("timecode", tl!("Timecode:")).visible_when_in("holdOn", ["sourceTimecode", "sequenceTime"]).enabled_when("enabled", true));
            p.push(bool_row("holdFilters", tl!("Hold Filters")).enabled_when("enabled", true));
        }
        "clip.fieldOptions" => {
            p.push(bool_row("reverseFieldDominance", tl!("Reverse Field Dominance")));
            p.push(radio(
                "processing",
                tl!("Processing Options"),
                choices([("none", tl!("None")), ("alwaysDeinterlace", tl!("Always Deinterlace")), ("flickerRemoval", tl!("Flicker Removal"))]),
            ));
        }
        "clip.speedDuration" => {
            p.push(Param::number("speed", tl!("Speed:"), 100.0, 1.0, 2).bounds(Some(0.01), Some(100000.0)).unit(UnitKind::Percent));
            p.push(text_row("duration", tl!("Duration:")));
            // Production wrote why a duration is refused on one line under its row, across the dialog.
            if fields.text(DURATION_ERROR).is_some_and(|text| !text.is_empty()) {
                p.push(
                    Param::custom(DURATION_ERROR, "", |ui, fields, _| {
                        let text = fields.text(DURATION_ERROR).unwrap_or_default().to_owned();
                        Text::new(text).tone(craft::theme::variant::Tone::Bad).automation_key("speedDuration.error").show(ui)
                    })
                    .full_width(),
                );
            }
            for (k, l) in
                [("reverse", tl!("Reverse Speed")), ("maintainPitch", tl!("Maintain Audio Pitch")), ("ripple", tl!("Ripple Edit, Shifting Trailing Clips"))]
            {
                p.push(bool_row(k, l));
            }
            p.push(radio(
                "interpolation",
                tl!("Time Interpolation"),
                filmcraft_project::TimeInterpolation::ALL.into_iter().map(|m| (m.name().to_owned(), crate::t(m.label()).to_string())),
            ));
        }
        _ => {}
    }
    p
}

pub fn finish(command: &str, fields: &Value, info: &Value) -> Value {
    let mut p = fields.clone();
    match command {
        "edit.pasteAttributes" | "edit.removeAttributes" => {
            if let Some(m) = p.as_object_mut() {
                let keys: Vec<String> = m.keys().filter(|key| key.starts_with("effect.")).cloned().collect();
                if !keys.is_empty() {
                    let effects: Vec<String> = keys
                        .into_iter()
                        .filter_map(|key| {
                            let selected = m.remove(&key).and_then(|value| value.as_bool()).unwrap_or(false);
                            selected.then(|| key["effect.".len()..].to_string())
                        })
                        .collect();
                    m.insert("effects".into(), json!(effects));
                }
            }
        }
        "clip.audioChannels" => {
            if let Some(m) = p.as_object_mut() {
                let mut channels: Vec<(usize, bool)> =
                    m.keys().filter_map(|key| key.strip_prefix("channel.")?.parse().ok().map(|index| (index, false))).collect();
                if !channels.is_empty() {
                    for (index, selected) in &mut channels {
                        *selected = m.remove(&format!("channel.{index}")).and_then(|value| value.as_bool()).unwrap_or(false);
                    }
                    channels.sort_unstable_by_key(|(index, _)| *index);
                    m.insert("channels".into(), json!(channels.into_iter().filter_map(|(index, selected)| selected.then_some(index)).collect::<Vec<_>>()));
                }
                m.remove("count");
            }
        }
        "clip.speedDuration" => {
            if let Some(m) = p.as_object_mut() {
                m.remove("duration");
                m.remove(DURATION_ERROR);
                // Maintain Audio Pitch is sent only when the checkbox changed: left out, every
                // selected clip keeps its own setting
                if m.get("maintainPitch") == info.get("maintainPitch") {
                    m.remove("maintainPitch");
                }
            }
        }
        "file.newOfflineFile" if p["name"].as_str().is_some_and(str::is_empty) => {
            p.as_object_mut().map(|m| m.remove("name"));
        }
        "clip.modifyTimecode" if p["reset"].as_bool() == Some(true) => {
            p.as_object_mut().map(|m| m.remove("timecode"));
        }
        // the timecode field only applies to Source Timecode / Sequence Time
        "clip.frameHoldOptions" if !matches!(p["holdOn"].as_str(), Some("sourceTimecode" | "sequenceTime")) => {
            p.as_object_mut().map(|m| m.remove("timecode"));
        }
        _ => {}
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speed/Duration seeds Maintain Audio Pitch from the first selected clip; pressing OK without
    /// touching it must not overwrite the other clips' settings (#1684).
    #[test]
    fn speed_duration_sends_maintain_pitch_only_when_the_checkbox_changed() {
        use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue};

        let mut fields = DialogFields::from_pairs([
            ("speed", FieldValue::Number(200.0)),
            ("duration", FieldValue::Text("00:00:05:00".into())),
            ("reverse", FieldValue::Bool(false)),
            ("maintainPitch", FieldValue::Bool(false)),
            ("ripple", FieldValue::Bool(false)),
        ]);
        let mut info = json!({"maintainPitch": false});
        let p = finish("clip.speedDuration", &serde_json::to_value(&fields).unwrap(), &info);
        assert!(p.get("maintainPitch").is_none(), "unchanged: left out, {p}");
        assert!(p.get("duration").is_none());
        assert_eq!(p["speed"], json!(200.0));
        fields.set("maintainPitch", true);
        assert_eq!(finish("clip.speedDuration", &serde_json::to_value(&fields).unwrap(), &info)["maintainPitch"], json!(true), "turned on: sent");
        info["maintainPitch"] = json!(true);
        fields.set("maintainPitch", false);
        assert_eq!(finish("clip.speedDuration", &serde_json::to_value(&fields).unwrap(), &info)["maintainPitch"], json!(false), "turned off: sent");
        // filled without the dialog's defaults (an agent's `ui.set`): sent as given
        info = Value::Null;
        assert_eq!(finish("clip.speedDuration", &serde_json::to_value(&fields).unwrap(), &info)["maintainPitch"], json!(false));
    }
}
