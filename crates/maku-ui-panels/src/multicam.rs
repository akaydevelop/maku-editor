//! Multicam synchronization and camera form components.

use std::sync::{Arc, Mutex};

use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Picture, PictureSize, Text};
use craft::ui::layout_components::Row;
use craft::ui::list::{ThumbAspect, ThumbSize};
use craft::ui::patterns::form_dialogs::{Param, ParamKind};
use craft::ui::runtime::env::UnitKind;
use craft::ui::text::TextField;
use egui::{Rect, TextureId, Vec2, pos2};

fn methods() -> [(&'static str, &'static str); 5] {
    [("in", tl!("In Points")), ("out", tl!("Out Points")), ("timecode", tl!("Timecode")), ("marker", tl!("Clip Marker")), ("audio", tl!("Audio"))]
}

fn options(values: &[(&str, &'static str)]) -> Vec<(String, craft::ui::runtime::env::Label)> {
    values.iter().map(|(id, label)| ((*id).into(), (*label).into())).collect()
}

pub fn sync_params(kind: &str, name: &str, names: &[String], selected: usize) -> Vec<Param> {
    let mut rows = Vec::new();
    if kind != "synchronize" {
        rows.push(Param::new("name", if kind == "merge" { tl!("Clip Name") } else { tl!("Sequence Name") }, ParamKind::text(name)));
    }
    // Synchronize names how many timeline clips move; the dialogs that make a clip list the media they take.
    let note = if kind == "synchronize" {
        tlf!("{n} clip(s) selected; the clip on the reference track stays put.", n = selected)
    } else {
        tlf!("{n} clip(s): {names}", n = names.len(), names = names.join(", "))
    };
    rows.push(Param::read_only_text("clips", "", note).full_width());
    // Production's framed group: the title in the frame, the options at its edge, the offset inside it.
    rows.push(Param::framed(tl!("Synchronize Point")));
    rows.push(Param::new("method", tl!("Synchronize Point"), ParamKind::radio(options(&methods()), Some("audio".into()))).stacked_options());
    // Production's Ignore Hours and marker field stand right after their options' labels.
    rows.push(
        Param::new("ignoreHours", tl!("Ignore Hours"), ParamKind::bool(false)).enabled_when("method", "timecode").under_option("timecode").beside_previous(),
    );
    rows.push(
        Param::new("marker", tl!("Clip Marker"), ParamKind::text(""))
            .enabled_when("method", "marker")
            .hint(tl!("first marker"))
            .under_option("marker")
            .beside_previous(),
    );
    rows.push(
        Param::new("offset", if kind == "merge" { tl!("Offset Audio by") } else { tl!("Offset") }, ParamKind::int(Some(-100_000), Some(100_000), 0))
            .unit(UnitKind::Frames)
            .unit_label(tl!("frames")),
    );
    match kind {
        "synchronize" => {
            rows.push(Param::section_end("syncEnd"));
            rows.push(Param::new("track", tl!("Reference track"), ParamKind::text("")).hint(tl!("lowest (V1…)")));
        }
        "merge" => {
            rows.push(Param::section_end("syncEnd"));
            rows.push(Param::new("removeVideoAudio", tl!("Remove Audio from AV Clip"), ParamKind::bool(false)));
        }
        _ => {
            // Production's second, untitled group holds the Audio and Camera Names choices.
            rows.push(Param::framed(""));
            rows.push(
                Param::new(
                    "audio",
                    tl!("Audio"),
                    ParamKind::radio(
                        options(&[("camera1", tl!("Camera 1")), ("all", tl!("All Cameras")), ("switch", tl!("Switch Audio"))]),
                        Some("camera1".into()),
                    ),
                )
                // Production's options stand in one row under their caption, as the first group's title stands over its
                // options, so the three fit one line.
                .options_under_caption(),
            );
            rows.push(
                Param::new(
                    "cameraNames",
                    tl!("Camera Names"),
                    ParamKind::radio(
                        options(&[("clip", tl!("Clip Names")), ("track", tl!("Enumerate Cameras")), ("metadata", tl!("Camera Angle Metadata"))]),
                        Some("clip".into()),
                    ),
                )
                .options_under_caption(),
            );
            rows.push(Param::section_end("namesEnd"));
            rows.push(Param::new("processedBin", tl!("Move source clips to Processed Clips bin"), ParamKind::bool(true)));
        }
    }
    rows
}

pub type Thumbs = Arc<Mutex<Vec<Option<(TextureId, Vec2)>>>>;

pub fn camera_rows(video: &[bool], aspect: ThumbAspect, thumbs: Thumbs) -> Vec<Param> {
    let hint = Param::read_only_text("hint", "", tl!("Cameras shown in the Multi-Camera view (uncheck to hide).")).full_width();
    let cameras = video.iter().copied().enumerate().map(|(a, has_video)| {
        let thumbs = Arc::clone(&thumbs);
        let enabled = format!("enabled.{a}");
        let name = format!("name.{a}");
        let companions = [enabled.clone(), name.clone()];
        Param::custom(format!("camera.{a}"), "", move |ui, fields, cx| {
            Row::new()
                .show(ui, |ui, _| {
                    let mut on = fields.bool(&enabled).unwrap_or(true);
                    let mut check = Checkbox::new(Bind::bound(&mut on)).label(tl!("Enabled"));
                    if let Some(key) = cx.part_key(&enabled) {
                        check = check.automation_key(key);
                    }
                    check.show(ui);
                    fields.set(&enabled, on);
                    let thumb = thumbs.lock().ok().and_then(|v| v.get(a).copied().flatten());
                    let mut picture = Picture::painter(format!("{} {}", tl!("Camera"), a + 1), aspect, move |paint, rect| {
                        if let Some((texture, _)) = thumb {
                            paint.picture(texture, rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), 0.0);
                        } else if !has_video {
                            paint.with_draw(|draw| {
                                draw.text(rect, &craft::ui::primitives::TextRun::new(tl!("Audio")));
                            });
                        }
                    })
                    .extent(PictureSize::Thumb(ThumbSize::Large));
                    if let Some(key) = cx.part_key(&format!("thumb.{a}")) {
                        picture = picture.automation_key(key);
                    }
                    picture.show(ui);
                    Text::new((a + 1).to_string()).show(ui);
                    let mut text = fields.text(&name).unwrap_or("").to_owned();
                    let mut field = TextField::new(format!("{} {}", tl!("Camera"), a + 1), Bind::bound(&mut text));
                    if let Some(key) = cx.part_key(&name) {
                        field = field.automation_key(key);
                    }
                    field.show(ui);
                    fields.set(&name, text);
                })
                .output
        })
        .companions(companions)
        .full_width()
    });
    std::iter::once(hint).chain(cameras).collect()
}
