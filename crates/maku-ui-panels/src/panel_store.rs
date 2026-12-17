//! Durable JSON persistence for Maku's native panels.
//!
//! `eframe` is built without egui's `persistence` feature, so `egui::Memory::get_persisted` resets
//! on every restart. Panels instead cache their state in egui's session memory and mirror changes
//! to `<data_dir>/<file>` via `filmcraft_format::atomic_write` whenever the app has an active
//! persistence directory (`session.prefs_path`). In headless tests (no `prefs_path`) and on
//! `wasm32`, storage stays strictly in-memory so tests never touch the user's real data directory.

use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Load a panel's state: served from egui memory after the first frame, seeded once from
/// `<data_dir>/<file>` when persistence is active.
pub fn load<T>(ctx: &egui::Context, prefs_path: Option<&Path>, file: &str, key: egui::Id) -> T
where
    T: Default + Clone + Send + Sync + DeserializeOwned + 'static,
{
    if let Some(cached) = ctx.data(|d| d.get_temp::<T>(key)) {
        return cached;
    }
    let loaded: T = read_disk(prefs_path, file).unwrap_or_default();
    ctx.data_mut(|d| d.insert_temp(key, loaded.clone()));
    loaded
}

/// Update a panel's cached state and atomically persist it to `<data_dir>/<file>` when it changed.
pub fn save<T>(ctx: &egui::Context, prefs_path: Option<&Path>, file: &str, key: egui::Id, value: T)
where
    T: Clone + PartialEq + Send + Sync + Serialize + 'static,
{
    let changed = ctx.data(|d| d.get_temp::<T>(key).as_ref() != Some(&value));
    if !changed {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(key, value.clone()));
    write_disk(prefs_path, file, &value);
}

#[cfg(not(target_arch = "wasm32"))]
fn read_disk<T: DeserializeOwned>(prefs_path: Option<&Path>, file: &str) -> Option<T> {
    let dir = prefs_path.and_then(Path::parent)?;
    let bytes = std::fs::read(dir.join(file)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(target_arch = "wasm32")]
fn read_disk<T: DeserializeOwned>(_prefs_path: Option<&Path>, _file: &str) -> Option<T> {
    None
}

#[cfg(not(target_arch = "wasm32"))]
fn write_disk<T: Serialize>(prefs_path: Option<&Path>, file: &str, value: &T) {
    let Some(dir) = prefs_path.and_then(Path::parent) else { return };
    if let Err(e) = std::fs::create_dir_all(dir) {
        log::warn!("panel_store: failed to create {}: {e}", dir.display());
        return;
    }
    let Ok(bytes) = serde_json::to_vec_pretty(value) else { return };
    if let Err(e) = filmcraft_format::atomic_write(&dir.join(file), &bytes) {
        log::warn!("panel_store: failed to save {file}: {e}");
    }
}

#[cfg(target_arch = "wasm32")]
fn write_disk<T: Serialize>(_prefs_path: Option<&Path>, _file: &str, _value: &T) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
    struct Sample {
        count: u32,
        name: String,
    }

    #[test]
    fn round_trips_across_contexts() {
        let dir = std::env::temp_dir().join(format!("maku-panel-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let prefs = dir.join("preferences.json");
        let key = egui::Id::unique("panel-store-test");

        let ctx1 = egui::Context::default();
        let mut s: Sample = load(&ctx1, Some(&prefs), "sample.json", key);
        assert_eq!(s, Sample::default());
        s.count = 7;
        s.name = "snappy".into();
        save(&ctx1, Some(&prefs), "sample.json", key, s.clone());

        let ctx2 = egui::Context::default();
        let reloaded: Sample = load(&ctx2, Some(&prefs), "sample.json", key);
        assert_eq!(reloaded, s);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
