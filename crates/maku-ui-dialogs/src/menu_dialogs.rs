//! Menu command dialog field definitions.

use craft::ui::contract::{Props as _, Show as _};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::patterns::form_dialogs::{DialogFields, Param, ParamKind};
use craft::ui::runtime::env::UnitKind;
use craft::ui::value_drag::SliderScale;
use filmcraft_project::{FindOp, find::COLUMNS};
use serde_json::{Value, json};

/// Dialog title, automation prefix and OK button text of a command's dialog.
pub fn meta(command: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match command {
        "edit.find" => (tl!("Find"), "find", tl!("Find")),
        "file.newSearchBin" => (tl!("Create Search Bin"), "searchBin", tl!("OK")),
        "project.settings" => (tl!("Project Settings"), "projectSettings", tl!("OK")),
        "file.mediaProperties" => (tl!("Properties"), "properties", tl!("Close")),
        "clip.editOffline" => (tl!("Edit Offline File"), "editOffline", tl!("OK")),
        "clip.sourceSettings" => (tl!("Source Settings"), "sourceSettings", tl!("OK")),
        "clip.updateMetadata" => (tl!("Update Metadata"), "updateMetadata", tl!("OK")),
        "clip.automateToSequence" => (tl!("Automate To Sequence"), "automate", tl!("OK")),
        "clip.sceneEditDetection" => (tl!("Scene Edit Detection"), "sceneDetect", tl!("Analyze")),
        "sequence.normalizeMixTrack" => (tl!("Normalize Mix Track"), "normalizeMix", tl!("OK")),
        "sequence.simplify" => (tl!("Simplify Sequence"), "simplify", tl!("Simplify")),
        "sequence.transcribe" => (tl!("Transcribe Sequence"), "transcribe", tl!("Transcribe")),
        "file.saveAsTemplate" => (tl!("Save as Template"), "saveTemplate", tl!("Save")),
        "markers.addFlashCue" => (tl!("Flash Cue Marker"), "flashCue", tl!("OK")),
        "help.systemCompatibilityReport" => (tl!("System Compatibility Report"), "systemReport", tl!("Close")),
        "file.newColorMatte" => (tl!("New Color Matte"), "colorMatte", tl!("OK")),
        "project.matteColor" => (tl!("Color Matte Color"), "matteColor", tl!("OK")),
        _ => return None,
    })
}

/// The Source Settings form's values for camera raw footage (`clip.sourceSettings`'s description `info`): the item's
/// settings, a custom white balance starting from the file's as-shot one. The form edits the first selected clip only:
/// it shows that clip's values, and applying them to other selected clips would overwrite their own settings.
pub fn source_settings_params(info: &Value) -> Value {
    let st = &info["settings"];
    let pick = |k: &str, fallback: f64| st[k].as_f64().or_else(|| info["asShot"][k].as_f64()).unwrap_or(fallback);
    let text = |k: &str, fallback: &str| st[k].as_str().unwrap_or(fallback).to_owned();
    json!({
        "items": [info["item"]],
        "whiteBalance": text("whiteBalance", "asShot"),
        "temperature": pick("temperature", 6500.0),
        "tint": pick("tint", 0.0),
        "exposure": st["exposure"].as_f64().unwrap_or(0.0),
        "highlights": text("highlights", "clip"),
        "demosaic": text("demosaic", "high"),
        "output": text("output", "sceneLinearRec709"),
    })
}

/// The Source Settings rows of camera raw footage: white balance (As Shot or a custom temperature and tint), exposure,
/// demosaic quality, notes on highlights and the output colour space, and Reset to As Shot.
pub fn source_settings_rows(info: &Value) -> Vec<Param> {
    let range = |k: &str, lo: f64, hi: f64| (info["ranges"][k][0].as_f64().unwrap_or(lo), info["ranges"][k][1].as_f64().unwrap_or(hi));
    let (t_lo, t_hi) = range("temperature", 2000.0, 15000.0);
    let (n_lo, n_hi) = range("tint", -150.0, 150.0);
    let (e_lo, e_hi) = range("exposure", -8.0, 8.0);
    let as_shot = info["asShot"]["temperature"].as_f64().zip(info["asShot"]["tint"].as_f64());
    let mut rows = vec![
        Param::read_only_text("pixelFormat", "", info["pixelFormat"].as_str().unwrap_or_default().to_owned()).full_width(),
        Param::section(tl!("White Balance")),
        choice("whiteBalance", tl!("White balance"), &[("asShot", tl!("As Shot")), ("custom", tl!("Custom"))], true),
        Param::number("temperature", tl!("Temperature (K)"), 6500.0, 50.0, 0).bounds(Some(t_lo), Some(t_hi)).visible_when("whiteBalance", "custom"),
        Param::number("tint", tl!("Tint"), 0.0, 1.0, 0).bounds(Some(n_lo), Some(n_hi)).visible_when("whiteBalance", "custom"),
    ];
    if let Some((t, n)) = as_shot {
        rows.push(
            Param::read_only_text("asShotNote", "", tlf!("As shot: {temperature} K, tint {tint}", temperature = t.round(), tint = n.round()))
                .full_width()
                .visible_when("whiteBalance", "asShot"),
        );
    }
    rows.extend([
        Param::section(tl!("Tone")),
        Param::number("exposure", tl!("Exposure (stops)"), 0.0, 0.05, 2).bounds(Some(e_lo), Some(e_hi)),
        Param::read_only_text("highlightsNote", "", tl!("Highlights: clipped (highlight recovery is not available yet)")).full_width(),
        Param::section(tl!("Decode Quality")),
        choice("demosaic", tl!("Demosaic"), &[("high", tl!("High (gradient-corrected)")), ("fast", tl!("Fast (bilinear)"))], true),
        Param::read_only_text("outputNote", "", tl!("Output color space: scene-linear Rec. 709")).full_width(),
        Param::custom("reset", "", move |ui, fields, _| {
            let out = craft::ui::buttons::Button::new(tl!("Reset to As Shot")).automation_key("sourceSettings.reset").show(ui);
            if out.clicks > 0 {
                fields.set("whiteBalance", "asShot");
                fields.set("exposure", 0.0);
                fields.set("demosaic", "high");
                fields.set("highlights", "clip");
                fields.set("output", "sceneLinearRec709");
                if let Some((t, n)) = as_shot {
                    fields.set("temperature", t);
                    fields.set("tint", n);
                }
            }
            out.response
        })
        .full_width(),
    ]);
    rows
}

fn text(key: impl Into<String>, label: &str) -> Param {
    Param::new(key, label.to_owned(), ParamKind::text(""))
}
fn check(key: &str, label: &str) -> Param {
    Param::new(key, label.to_owned(), ParamKind::bool(false))
}
fn choice(key: impl Into<String>, label: &str, options: &[(&str, &str)], radio: bool) -> Param {
    let options = options.iter().map(|(k, label)| ((*k).to_owned(), (*label).to_owned().into())).collect();
    if radio {
        // Production's captioned radio groups stand in a row after their caption.
        Param::new(key, label.to_owned(), ParamKind::radio(options, None)).options_after_caption()
    } else {
        Param::new(key, label.to_owned(), ParamKind::choice(options, None))
    }
}
fn integer(key: &str, label: &str, min: i64, max: i64, unit: UnitKind) -> Param {
    Param::new(key, label.to_owned(), ParamKind::int(Some(min), Some(max), min)).unit(unit)
}

pub fn params_for(cmd: &str, info: &Value, fields: &DialogFields) -> Vec<Param> {
    let custom = info["columns"].as_array().into_iter().flatten().filter_map(Value::as_str);
    let columns: Vec<(&str, &str)> = COLUMNS.iter().copied().chain(custom).map(|c| (c, c)).collect();
    let operators: Vec<(&str, &str)> = FindOp::ALL.iter().map(|o| (o.name(), o.label())).collect();
    match cmd {
        "edit.find" => {
            let mut rows = vec![
                choice("scope", tl!("Find in"), &[("project", tl!("Project")), ("timeline", tl!("Timeline")), ("markers", tl!("Markers"))], true),
                Param::custom("scopeDivider", "", |ui, _, _| Divider::horizontal().show(ui)).full_width(),
            ];
            for n in 0..2 {
                rows.push(choice(format!("row.{n}.column"), "", &columns, false).visible_when("scope", "project"));
                rows.push(choice(format!("row.{n}.operator"), "", &operators, false).visible_when("scope", "project").beside_previous());
                // Production's criterion field has no caption; "Find" stays its accessible name. The first is also the
                // timeline's text, which production captioned "Find:".
                let row = text(format!("row.{n}.text"), tl!("Find"));
                let row = if n == 0 { row.hide_caption_when("scope", "project") } else { row.hide_caption().visible_when("scope", "project") };
                rows.push(row.beside_previous());
            }
            // The Markers scope searches every marker of the project: sequences, source clips and timeline clips.
            rows.push(
                choice("markerIn", tl!("Search"), &[("all", tl!("Names and Comments")), ("name", tl!("Names")), ("comment", tl!("Comments"))], true)
                    .visible_when("scope", "markers"),
            );
            let colors: Vec<(&str, &str)> =
                info["markerColors"].as_array().into_iter().flatten().filter_map(|c| Some((c[0].as_str()?, c[1].as_str()?))).collect();
            rows.push(choice("markerColor", tl!("Color"), &colors, false).visible_when("scope", "markers"));
            let kinds = [
                ("", tl!("Any Kind")),
                ("comment", tl!("Comment")),
                ("chapter", tl!("Chapter")),
                ("segmentation", tl!("Segmentation")),
                ("webLink", tl!("Web Link")),
                ("flashCue", tl!("Flash Cue")),
            ];
            rows.push(choice("markerKind", tl!("Kind"), &kinds, false).visible_when("scope", "markers"));
            rows.push(choice("match", tl!("Match"), &[("all", tl!("All")), ("any", tl!("Any"))], true).visible_when("scope", "project"));
            // Beside Match in the Project scope; on a line of its own in the Markers scope, where Match is hidden.
            rows.push(check("caseSensitive", tl!("Case Sensitive")).visible_when_in("scope", ["project", "markers"]).beside_previous());
            rows.push(
                choice("in", tl!("Search"), &[("all", tl!("Clip Names and Markers")), ("clips", tl!("Clip Names")), ("markers", tl!("Markers"))], true)
                    .visible_when("scope", "timeline"),
            );
            rows
        }
        "file.newSearchBin" => vec![
            text("name", tl!("Name")),
            choice("column", tl!("Search"), &columns, false),
            // Production's operator stood on its own line under the column, uncaptioned, at the form's start (an
            // uncaptioned row's place, UncaptionedRows::Start); "Operator" stays its accessible name.
            choice("operator", tl!("Operator"), &operators, false).hide_caption(),
            text("text", tl!("Find")),
        ],
        "clip.editOffline" => [
            ("mediaName", tl!("Media Name")),
            ("tapeName", tl!("Tape Name")),
            ("description", tl!("Description")),
            ("scene", tl!("Scene")),
            ("shot", tl!("Shot/Take")),
            ("logNote", tl!("Log Note")),
        ]
        .iter()
        .map(|(k, l)| text(*k, l))
        .collect(),
        "clip.updateMetadata" => vec![
            Param::content_line("note", tlf!("Write the metadata of the selected clip(s) ({n}) to XMP files next to their media?", n = info["count"])),
            Param::custom("detail", "", |ui, _, _| {
                Text::new(tl!("Existing XMP files written by other applications are left unchanged.")).shade(Shade::Muted).show(ui)
            })
            .full_width(),
        ],
        "clip.automateToSequence" => vec![
            Param::content_line("sequence", tlf!("To {name}", name = info["sequence"].as_str().unwrap_or_default())),
            choice("ordering", tl!("Ordering"), &[("sort", tl!("Sort Order")), ("selection", tl!("Selection Order"))], true),
            choice("placement", tl!("Placement"), &[("sequentially", tl!("Sequentially")), ("unnumberedMarkers", tl!("At Unnumbered Markers"))], true),
            choice("method", tl!("Method"), &[("insert", tl!("Insert Edit")), ("overwrite", tl!("Overwrite Edit"))], true),
            integer("overlapFrames", tl!("Clip Overlap"), 0, 600, UnitKind::Frames),
            integer("stillFrames", tl!("Frames per Still"), 1, 100_000, UnitKind::Frames),
            Param::section(tl!("Transitions")),
            check("audioTransition", tl!("Apply Default Audio Transition")),
            check("videoTransition", tl!("Apply Default Video Transition")),
            Param::section(tl!("Ignore Options")),
            check("ignoreAudio", tl!("Ignore Audio")),
            check("ignoreVideo", tl!("Ignore Video")),
        ],
        "clip.sceneEditDetection" => vec![
            check("applyCuts", tl!("Apply a cut at each detected cut point")),
            check("createSubclips", tl!("Create a bin of subclips from each detected cut point")),
            check("generateMarkers", tl!("Create a clip marker at each detected cut point")),
            Param::new("sensitivity", tl!("Sensitivity"), ParamKind::range(0.0, 100.0, 50.0, SliderScale::Linear)),
        ],
        "sequence.normalizeMixTrack" => {
            vec![Param::number("db", tl!("Normalize Mix Track to"), 0.0, 1.0, 1).bounds(Some(-96.0), Some(24.0)).unit(UnitKind::Decibels)]
        }
        "sequence.simplify" => vec![
            text("name", tl!("Sequence Name")),
            Param::section(tl!("Remove")),
            check("removeDisabled", tl!("Disabled clips")),
            check("removeEmptyTracks", tl!("Empty tracks")),
            check("closeGaps", tl!("Gaps")),
            check("removeVideoEffects", tl!("Video effects")),
            check("removeAudioEffects", tl!("Audio effects")),
            check("removeText", tl!("Text (graphics and captions)")),
            Param::section(tl!("Clips")),
            check("moveClipsDown", tl!("Move clips to the lowest track possible")),
            choice("keep", tl!("Keep"), &[("both", tl!("Video and Audio")), ("video", tl!("Video Only")), ("audio", tl!("Audio Only"))], true),
        ],
        "sequence.transcribe" => {
            let languages = ["auto", "en", "es", "fr", "de", "it", "pt", "ja", "ko", "zh", "nl", "ru"];
            let languages: Vec<_> = languages.iter().map(|s| (*s, *s)).collect();
            let mut tracks = vec![("mix".to_owned(), tl!("Mix").to_owned())];
            tracks.extend(info["tracks"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|t| (t.to_owned(), tlf!("Audio on track {t}", t))));
            let tracks: Vec<_> = tracks.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            vec![
                choice("language", tl!("Language"), &languages, false),
                choice("track", tl!("Audio analysis"), &tracks, false),
                check("diarize", tl!("Recognize when different speakers are talking")),
            ]
        }
        "clip.sourceSettings" => source_settings_rows(info),
        "file.saveAsTemplate" => vec![text("name", tl!("Template Name"))],
        "markers.addFlashCue" => vec![text("name", tl!("Name")), text("comment", tl!("Comments"))],
        "file.newColorMatte" | "project.matteColor" => {
            let c = fields.color("color").unwrap_or([0.0; 3]);
            let mut rows = vec![
                Param::new("color", tl!("Color"), ParamKind::color(Some(c))),
                Param::read_only_text("hex", "", filmcraft_color::to_hex([c[0], c[1], c[2], 1.0])).beside_previous(),
            ];
            if cmd == "file.newColorMatte" {
                rows.extend([
                    text("name", tl!("Name")),
                    integer("width", tl!("Width"), 1, 16384, UnitKind::Pixels),
                    integer("height", tl!("Height"), 1, 16384, UnitKind::Pixels),
                    // By whole seconds, as production's drag moved it ("5 s").
                    Param::number("seconds", tl!("Duration"), 5.0, 1.0, 2).bounds(Some(0.04), Some(36000.0)).unit(UnitKind::Seconds),
                ]);
            }
            rows
        }
        _ => Vec::new(),
    }
}
