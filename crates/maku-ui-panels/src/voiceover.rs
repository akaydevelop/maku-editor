//! Voice-over countdown audio and recording settings form.

use std::collections::HashMap;

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::UnitKind;
use craft::ui::sections::{DialogRole, FooterButton};

/// Countdown cue beeps of the recording in progress, for an output at `sr`: (start sample, tone).
pub fn cues(s: &filmcraft_engine::Session, sr: u32) -> (Vec<i64>, Vec<f32>) {
    match &s.voiceover.rec {
        Some(rec) if s.prefs.voice_over.countdown_sound_cues => {
            let at = filmcraft_engine::voiceover::cue_times(rec.capture_start, rec.record_start).into_iter().map(|t| t.to_units_floor(sr as i64)).collect();
            (at, filmcraft_engine::voiceover::cue_tone(sr))
        }
        _ => (Vec::new(), Vec::new()),
    }
}

/// Add the cue beeps that fall in the output block starting at device sample `cursor`.
pub fn mix_cues(buf: &mut [f32], ch: usize, cursor: i64, cues: &(Vec<i64>, Vec<f32>)) {
    let (at, tone) = cues;
    let ch = ch.max(1);
    let n = (buf.len() / ch) as i64;
    for &c in at {
        let (a, b) = (c.max(cursor), (c + tone.len() as i64).min(cursor + n));
        for i in a..b {
            let x = tone[(i - c) as usize];
            for s in &mut buf[(i - cursor) as usize * ch..(i - cursor + 1) as usize * ch] {
                *s += x;
            }
        }
    }
}

pub fn source_of<'a>(sources: &'a [String], fields: &DialogFields) -> &'a str {
    fields.text("source").and_then(|id| id.parse::<usize>().ok()).and_then(|i| sources.get(i)).map_or("", String::as_str)
}

pub fn settings_form(
    ctx: &egui::Context,
    fields: DialogFields,
    channels: HashMap<String, u16>,
    sources: Vec<String>,
    prefs: filmcraft_engine::voiceover::VoiceOverPrefs,
) -> HostedParamDialog {
    HostedParamDialog::new(ctx, "voiceover", fields, move |fields| {
        let count = channels.get(source_of(&sources, fields)).copied().unwrap_or(1).clamp(1, 64);
        let current = fields.text("input").and_then(|v| v.parse::<u16>().ok()).unwrap_or(0).min(63);
        let sources: Vec<_> = sources
            .iter()
            .enumerate()
            .map(|(i, name)| (i.to_string(), if name.is_empty() { tl!("Default Input").into() } else { name.clone().into() }))
            .collect();
        let inputs = (0..count.max(current + 1)).map(|c| (c.to_string(), tlf!("Channel {n}", n = c + 1).into())).collect();
        ParamDialog::new(
            "voiceover",
            tl!("Voice-Over Record Settings"),
            vec![
                Param::new("name", tl!("Name"), ParamKind::text(prefs.name.clone())),
                Param::new("source", tl!("Source"), ParamKind::choice(sources, Some("0".into()))),
                Param::new("input", tl!("Input"), ParamKind::choice(inputs, Some("0".into()))),
                Param::new("countdown", tl!("Countdown Sound Cues"), ParamKind::bool(prefs.countdown_sound_cues)),
                Param::number("preroll", tl!("Pre-roll"), prefs.preroll_seconds, 0.1, 1).bounds(Some(0.0), Some(60.0)).unit(UnitKind::Seconds),
                Param::number("postroll", tl!("Post-roll"), prefs.postroll_seconds, 0.1, 1).bounds(Some(0.0), Some(60.0)).unit(UnitKind::Seconds),
                Param::read_only_text(
                    "help",
                    "",
                    tl!("Playback starts the pre-roll before the playhead (or the In point); with In/Out marked, recording punches in and out there."),
                )
                .full_width(),
            ],
        )
        .values(Bind::bound(fields))
        // Production's row: Discard take (while recording), Cancel, then the accented OK.
        .extra_buttons(vec![("discard".to_owned(), FooterButton::new(tl!("Discard take"), DialogRole::Other).stays_open(true).start_place(0))])
        .button_places(2, 1)
        .accent_ok(true)
    })
}
