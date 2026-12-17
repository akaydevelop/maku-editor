use std::path::Path;

use filmcraft_project::{ItemKind, MediaClip, MediaRef, Project, TrackItem, TrackKind};

use crate::{ClipId, EngineError, ItemId, Result, Session, Tick};

impl Session {
    pub fn can_render_nest(&self, sequence: ItemId, clip: ClipId) -> bool {
        self.render_nest_source(sequence, clip).is_some()
    }

    /// The source a render job may snapshot for this timeline clip.
    pub fn render_nest_source(&self, sequence: ItemId, clip: ClipId) -> Option<ItemId> {
        renderable_clips(&self.project, sequence, clip).map(|(source, _)| source)
    }

    pub fn can_restore_rendered_nest(&self, sequence: ItemId, clip: ClipId) -> bool {
        replacement_clips(&self.project, sequence, clip, |media| restore_source(&self.project, media)).is_some()
    }

    /// Replace the source with a file rendered from time zero of the nested sequence.
    /// The outer timeline retains its source timing, effects, and clip identities.
    pub fn replace_rendered_nest(&mut self, sequence: ItemId, clip: ClipId, path: &Path) -> Result<()> {
        let (source, clips) =
            renderable_clips(&self.project, sequence, clip).ok_or_else(|| EngineError::Other("Select an unlocked nested sequence clip to render.".into()))?;
        let path = path.to_str().ok_or_else(|| EngineError::Other("The rendered file path is not valid UTF-8.".into()))?.to_owned();
        let (decoded, record) = self.media.open_file_recorded(&path, &*self.services, crate::media_pool::Identify::Required)?;
        let info = decoded.info().clone();
        let name = info.name.clone();
        if clips.iter().any(|(kind, _)| match kind {
            TrackKind::Video => info.video.is_none(),
            TrackKind::Audio => info.audio_streams.is_empty(),
        }) {
            return Err(EngineError::Other("The rendered file is missing a stream required by the nested clips.".into()));
        }

        let label = self.project.item(source).ok_or(EngineError::NoSequence)?.label;
        let ids: Vec<_> = clips.iter().map(|(_, item)| item.id).collect();
        let media = self.edit("Render and Replace", |project, _| {
            let media = project.add_item(
                &name,
                label,
                ItemKind::Media(Box::new(MediaClip {
                    media: MediaRef::File { path: path.clone() },
                    info,
                    interpret: Default::default(),
                    mark_in: None,
                    mark_out: None,
                    markers: Vec::new(),
                    offline: false,
                    proxy: None,
                    proxy_made_from: None,
                    identity: record.identity,
                    last_read: Some(record),
                })),
                None,
            );
            project.item_mut(media).ok_or(EngineError::NoSequence)?.set_rendered_nest_source(source);
            change_source(project, sequence, &ids, media)?;
            Ok(media)
        })?;
        self.media.insert_file(media, &path, decoded);
        Ok(())
    }

    pub fn restore_rendered_nest(&mut self, sequence: ItemId, clip: ClipId) -> Result<()> {
        let (source, clips) = replacement_clips(&self.project, sequence, clip, |media| restore_source(&self.project, media))
            .ok_or_else(|| EngineError::Other("Select an unlocked rendered clip with an available original nested sequence.".into()))?;
        let ids: Vec<_> = clips.iter().map(|(_, item)| item.id).collect();
        self.edit("Restore Unrendered", |project, _| change_source(project, sequence, &ids, source))
    }
}

fn renderable_clips(project: &Project, sequence: ItemId, clip: ClipId) -> Option<(ItemId, Vec<(TrackKind, &TrackItem)>)> {
    let (source, clips) = replacement_clips(project, sequence, clip, |source| (project.sequence(source)?.duration() > Tick::ZERO).then_some(source))?;
    clips.iter().all(|(_, item)| item.multicam.is_none()).then_some((source, clips))
}

fn restore_source(project: &Project, media: ItemId) -> Option<ItemId> {
    let source = project.item(media)?.rendered_nest_source()?;
    project.sequence(source).map(|_| source)
}

fn replacement_clips(
    project: &Project,
    sequence: ItemId,
    clip: ClipId,
    source_for: impl FnOnce(ItemId) -> Option<ItemId>,
) -> Option<(ItemId, Vec<(TrackKind, &TrackItem)>)> {
    let sequence = project.sequence(sequence)?;
    let (track, target) = sequence.all_tracks().find_map(|track| track.item(clip).map(|item| (track, item)))?;
    if track.locked {
        return None;
    }
    let source = source_for(target.item)?;
    let Some(link) = target.link else {
        return Some((source, vec![(track.kind, target)]));
    };
    let mut clips = Vec::new();
    for track in sequence.all_tracks() {
        for item in &track.items {
            if item.link == Some(link) && item.item == target.item {
                if track.locked {
                    return None;
                }
                clips.push((track.kind, item));
            }
        }
    }
    Some((source, clips))
}

fn change_source(project: &mut Project, sequence: ItemId, clips: &[ClipId], item: ItemId) -> Result<()> {
    let sequence = project.sequence_mut(sequence).ok_or(EngineError::NoSequence)?;
    for &id in clips {
        let (_, clip) = sequence.find_item_mut(id).ok_or_else(|| EngineError::Other("The selected timeline clip is unavailable.".into()))?;
        clip.item = item;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_media::DemoScene;
    use filmcraft_project::SequenceSettings;
    use filmcraft_time::{FrameRate, TimeRange};
    use std::sync::Arc;

    #[test]
    fn rendered_pair_preserves_outer_edits_and_can_be_restored_after_reload() {
        let rate = FrameRate::FPS_24;
        let settings = SequenceSettings { width: 64, height: 64, frame_rate: rate, ..Default::default() };
        let mut project = Project::new("Rendered nest");
        let outer = project.new_sequence("Outer", settings.clone(), 1, 1, None);
        let inner = project.new_sequence("Inner", settings, 1, 1, None);
        let (footage, _) = crate::demo::demo_project(&crate::MediaPool::default());
        let footage_item = footage.items.values().find(|item| item.has_video() && item.as_media().is_some()).unwrap();
        let footage_id = project.add_item(&footage_item.name, footage_item.label, footage_item.kind.clone(), None);
        let contents = TimeRange::new(Tick::ZERO, rate.tick_of(12));
        let child = project.make_track_item(footage_id, TrackKind::Video, Tick::ZERO, contents, rate).unwrap();
        project.sequence_mut(inner).unwrap().video_tracks[0].items.push(child);
        let trimmed = TimeRange::new(rate.tick_of(2), rate.tick_of(8));
        let mut picture = project.make_track_item(inner, TrackKind::Video, rate.tick_of(18), trimmed, rate).unwrap();
        let mut sound = project.make_track_item(inner, TrackKind::Audio, picture.start, trimmed, rate).unwrap();
        let link = project.alloc_id();
        picture.link = Some(link);
        sound.link = Some(link);
        sound.gain_db = -4.0;
        let timeline = project.sequence_mut(outer).unwrap();
        timeline.video_tracks[0].items.push(picture.clone());
        timeline.audio_tracks[0].items.push(sound.clone());

        let folder = crate::media_test_util::tmp_dir("rendered-nest");
        let path = folder.join("Inner.mov");
        crate::media_test_util::make_movie(&path, DemoScene::CityNight, 64, 64, 12);
        let mut session = Session { project: Arc::new(project), ..Session::default() };
        session.replace_rendered_nest(outer, picture.id, &path).unwrap();
        let after = session.project.sequence(outer).unwrap();
        let media = after.find_item(picture.id).unwrap().1.item;
        assert_ne!(media, inner);
        for original in [&picture, &sound] {
            let mut expected = original.clone();
            expected.item = media;
            assert_eq!(after.find_item(original.id).unwrap().1, &expected);
        }
        assert!(session.undo().is_some());
        assert_eq!(session.project.sequence(outer).unwrap().find_item(picture.id).unwrap().1, &picture);
        assert!(session.redo().is_some());
        let serialized = serde_json::to_vec(&*session.project).unwrap();
        let project = serde_json::from_slice(&serialized).unwrap();
        let mut reopened = Session { project: Arc::new(project), ..Session::default() };
        reopened.restore_rendered_nest(outer, sound.id).unwrap();
        let timeline = reopened.project.sequence(outer).unwrap();
        assert_eq!(timeline.find_item(picture.id).unwrap().1, &picture);
        assert_eq!(timeline.find_item(sound.id).unwrap().1, &sound);
        assert!(reopened.undo().is_some());
        assert!(reopened.can_restore_rendered_nest(outer, picture.id));
        drop(session);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
