//! Clip visibility queries and source spans shared by the Timeline model.
use craft::timeline::TimeRange;
use filmcraft_project::{Sequence, TrackId, TrackItem};
use filmcraft_time::Tick;
/// The name the header of `track` shows: `V<n>` for a video track, `A<n>` for an audio track,
/// counted from 1; `None` for a track the sequence has not.
pub fn track_label(seq: &Sequence, track: TrackId) -> Option<String> {
    if let Some(i) = seq.video_tracks.iter().position(|t| t.id == track) {
        return Some(format!("V{}", i + 1));
    }
    seq.audio_tracks.iter().position(|t| t.id == track).map(|i| format!("A{}", i + 1))
}

// Loaded tracks can be out of order. Index only sorted tracks, retaining long overlaps
// even when a shorter clip that starts after it has already ended.
pub fn prefix_ends(items: &[TrackItem]) -> Option<Vec<Tick>> {
    if !items.is_sorted_by_key(|item| item.start) {
        return None;
    }
    let mut latest = Tick(i64::MIN);
    Some(
        items
            .iter()
            .map(|it| {
                latest = latest.max(it.end());
                latest
            })
            .collect(),
    )
}

// A gesture can move an off-screen clip into view. With no valid index
// the caller checks each clip's displayed range, preserving file order.
pub fn candidates<'a>(items: &'a [TrackItem], ends: Option<&[Tick]>, visible: TimeRange) -> &'a [TrackItem] {
    let Some(ends) = ends else { return items };
    let end = items.partition_point(|it| it.start < visible.end());
    let start = ends.partition_point(|t| *t <= visible.start).min(end);
    &items[start..end]
}

/// The whole media (`media` long) under `it`, on the timeline, when it is shown at `start`. The media before the clip's
/// first frame is its head: the media before `source_in`, or for a reversed clip, which plays from its source out
/// down to its source in, the media after `source_out`.
pub fn media_span(it: &TrackItem, media: Tick, start: Tick) -> Option<TimeRange> {
    let speed = it.speed.abs();
    if !(speed.is_finite() && speed > 0.0) {
        return None;
    }
    let scale = |t: Tick| Tick((t.0 as f64 / speed) as i64);
    let head = if it.reverse { Tick(media.0.saturating_sub(it.source_out().0)) } else { it.source_in };
    Some(TimeRange::new(Tick(start.0.saturating_sub(scale(head).0)), scale(media)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_project::{ClipId, ItemId, Label};

    fn clip(speed: f64, reverse: bool) -> TrackItem {
        TrackItem {
            custom_label_color: None,
            id: ClipId(1),
            item: ItemId(1),
            name: String::new(),
            label: Label::Iris,
            start: Tick(10_000),
            duration: Tick(4_000),
            source_in: Tick(1_000),
            speed,
            reverse,
            enabled: true,
            link: None,
            group: None,
            effects: Vec::new(),
            markers: Vec::new(),
            gain_db: 0.0,
            frame_hold: None,
            scale_to_frame: false,
            essential: None,
            multicam: None,
            time_interpolation: Default::default(),
            maintain_pitch: false,
            hold_filters: false,
            field_options: None,
            source_channels: Vec::new(),
            audio_stream: 0,
            graphic: None,
        }
    }

    #[test]
    fn stationary_query_keeps_visible_clips_on_unsorted_tracks() {
        let items = [(60, 10), (80, 10), (0, 40)].map(|(start, duration)| {
            let mut item = clip(1.0, false);
            item.start = Tick(start);
            item.duration = Tick(duration);
            item
        });
        let visible = TimeRange::new(Tick(20), Tick(10));
        let ends = prefix_ends(&items);
        let shown = candidates(&items, ends.as_deref(), visible)
            .iter()
            .filter(|it| TimeRange::new(it.start, it.duration).overlaps(&visible))
            .map(|it| it.start)
            .collect::<Vec<_>>();
        assert_eq!(shown, [Tick(0)]);
    }

    #[test]
    fn visible_range_keeps_long_overlaps_and_skips_an_expired_prefix() {
        let mut items = Vec::new();
        for (start, duration) in [(0, 100), (5, 5), (10, 3), (110, 10)] {
            let mut item = clip(1.0, false);
            item.start = Tick(start);
            item.duration = Tick(duration);
            items.push(item);
        }
        let ends = prefix_ends(&items).expect("sorted track");
        assert_eq!(ends.partition_point(|t| *t <= Tick(50)), 0);
        assert_eq!(ends.partition_point(|t| *t <= Tick(100)), 3);
    }

    /// The media span's head is the media the clip's first frame is preceded by: before `source_in` forward, after
    /// `source_out` reversed (a reversed clip plays its source out first).
    #[test]
    fn media_span_head_follows_the_play_direction() {
        let media = Tick(20_000);
        // Forward at 100 %: 1 000 of media before the clip (source 1 000..5 000).
        let forward = media_span(&clip(1.0, false), media, Tick(10_000)).unwrap();
        assert_eq!((forward.start, forward.duration), (Tick(9_000), Tick(20_000)));
        // Reversed: the clip starts on source out (5 000), so the 15 000 after it come first.
        let reversed = media_span(&clip(1.0, true), media, Tick(10_000)).unwrap();
        assert_eq!((reversed.start, reversed.duration), (Tick(-5_000), Tick(20_000)));
        // At 200 % the clip uses 8 000 of media (source 1 000..9 000) and the media is half as long on the timeline.
        let fast = media_span(&clip(2.0, true), media, Tick(10_000)).unwrap();
        assert_eq!((fast.start, fast.duration), (Tick(4_500), Tick(10_000)));
        // Either way the clip lies inside its media.
        for span in [forward, reversed, fast] {
            assert!(span.start <= Tick(10_000) && span.start + span.duration >= Tick(14_000));
        }
        assert!(media_span(&clip(f64::NAN, true), media, Tick(10_000)).is_none());
    }
}
