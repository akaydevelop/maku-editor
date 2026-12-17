//! Volume and automation lines of the Timeline.

use filmcraft_project::{ClipId, TrackId};
pub(crate) use maku_ui_audio::LineData;

use crate::FilmcraftApp;
use crate::i18n::{I18N, lang};
use crate::panels::{timeline_automation, timeline_volume};

/// The volume line of clip `clip`: the previewed clip where a running gesture shows it, else the clip of the active
/// sequence. A clip without a Volume effect has no line.
pub(crate) fn clip_line(app: &FilmcraftApp, clip: ClipId) -> Option<LineData> {
    let it = match app.tl.preview.item(clip) {
        Some(it) => it,
        None => app.session.active_sequence()?.find_item(clip)?.1,
    };
    volume_line(app, clip, it)
}

/// The timeline already has the source item. Searching the sequence again for
/// every audio item makes a pass quadratic. A live trim still takes priority.
pub(super) fn item_line(app: &FilmcraftApp, item: &filmcraft_project::TrackItem) -> Option<LineData> {
    volume_line(app, item.id, app.tl.preview.item(item.id).unwrap_or(item))
}

fn volume_line(app: &FilmcraftApp, clip: ClipId, it: &filmcraft_project::TrackItem) -> Option<LineData> {
    let mut line = timeline_volume::clip_line(it)?;
    let preview = &app.tl.preview;
    if !preview.copying()
        && let Some((start, duration, _)) = preview.span(clip)
    {
        line.carry((it.start, it.duration), (start, duration));
    }
    line.name = Some(I18N.t(lang(), "Volume").to_owned());
    Some(line)
}

/// The automation line of audio track `track`: the lane its header's keyframes menu chose, `None` while the track
/// shows clip keyframes.
pub(crate) fn track_line(app: &FilmcraftApp, track: TrackId) -> Option<LineData> {
    let seq = app.session.active_sequence()?;
    let lane = app.ui.timeline.track_lanes.get(&track.0)?;
    let tr = seq.audio_tracks.iter().find(|t| t.id == track)?;
    let label = super::model::track_label(seq, track)?;
    timeline_automation::track_line(tr, lane, &label, seq.duration())
}
