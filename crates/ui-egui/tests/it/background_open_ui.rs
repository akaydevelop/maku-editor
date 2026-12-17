//! Mod: a project opened from Home (or at launch) runs on the worker and lands in Edit.

use filmcraft_engine::Session;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::state::Mode;

use crate::support;

#[test]
fn a_project_opened_from_home_loads_off_the_ui_thread_and_shows_edit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("film.fcproj");
    let mut saved = support::demo_session();
    saved.execute("file.saveAs", serde_json::json!({"path": path.to_string_lossy()})).unwrap();
    let mut h = support::build(support::builder(), FilmcraftApp::new(Session::default(), &egui::Context::default()));
    h.step();
    h.state_mut().ui.mode = Mode::Import;

    h.state_mut().open_project_in_background(&path.to_string_lossy());
    // the session went to the worker: the window has a stand-in and keeps drawing
    assert!(h.state().busy(), "the open runs in the background");
    assert!(h.state().session.path.is_none(), "the UI thread holds only the stand-in while it opens");
    h.step();

    h.state_mut().wait_for_background();
    assert!(!h.state().busy());
    assert_eq!(h.state().session.path.as_deref(), Some(&*path.to_string_lossy()), "the opened project came back");
    assert_eq!(h.state().ui.mode, Mode::Edit, "an open from Home shows the editor (dock, Library)");
}

fn tiny_wav(samples: usize) -> Vec<u8> {
    let data_bytes = (samples * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&48_000u32.to_le_bytes());
    out.extend_from_slice(&(48_000u32 * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for _ in 0..samples {
        out.extend_from_slice(&8192i16.to_le_bytes());
    }
    out
}

#[test]
fn background_open_preindexes_active_sequence_media_off_ui_thread() {
    let dir = tempfile::tempdir().unwrap();
    let wav_path = dir.path().join("tone.wav");
    std::fs::write(&wav_path, tiny_wav(4800)).unwrap();

    let proj_path = dir.path().join("with_media.fcproj");
    let mut saved = Session::default();
    let imp = saved.execute("file.import", serde_json::json!({"paths": [wav_path.to_string_lossy()]})).unwrap();
    let media_id = filmcraft_project::ItemId(imp["items"][0].as_u64().unwrap());
    saved.execute("file.newSequence", serde_json::json!({"fromItems": [media_id.0]})).unwrap();
    saved.execute("file.saveAs", serde_json::json!({"path": proj_path.to_string_lossy()})).unwrap();

    let mut h = support::build(support::builder(), FilmcraftApp::new(Session::default(), &egui::Context::default()));
    h.step();
    h.state_mut().open_project_in_background(&proj_path.to_string_lossy());
    assert!(h.state().busy());
    h.step();
    h.state_mut().wait_for_background();
    assert!(!h.state().busy());
    assert!(h.state().session.media.cached(media_id).is_some(), "active sequence media should already be indexed in MediaPool when background open finishes");
    // Drawing the editor (including timeline waveforms) succeeds smoothly without blocking.
    h.step();
}
