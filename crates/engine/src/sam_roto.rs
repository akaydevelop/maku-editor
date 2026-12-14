//! SAM 2.1 for the Roto Matte effect: the segmentation model the renderer and propagation ask
//! (feature `sam2`), and the `roto.modelStatus` / `roto.downloadModel` commands.
//!
//! The model is downloaded on request into `<data dir>/models/sam2.1-hiera-tiny/` and runs in the
//! `maku-sam2` helper process (started on first use, next to the editor's executable), on the GPU
//! through ONNX Runtime's WebGPU provider when it works and on the CPU otherwise. Without the
//! feature or the helper, before the download, or after the helper fails twice, Roto Matte keeps
//! its classic colour matte and `roto.modelStatus` says why.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use filmcraft_segment::catalog;
use serde_json::{Value, json};

use crate::commands::{CommandSpec, bad};
use crate::{EngineError, Result, Session};

/// Whether this build can run SAM 2.1 (the `maku-sam2` helper must also be next to the editor).
pub const AVAILABLE: bool = cfg!(all(feature = "sam2", not(target_arch = "wasm32")));

#[cfg(all(feature = "sam2", not(target_arch = "wasm32")))]
mod model {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex, OnceLock, PoisonError};

    use filmcraft_render::roto::{RotoBrushKind, RotoModel, RotoStroke};
    use filmcraft_segment::client::{Helper, helper_path};
    use filmcraft_segment::{Label, MASK_SIDE, catalog, prompts};

    /// A helper that fails this many times in a row is not started again this session.
    const MAX_FAILURES: u32 = 2;

    #[derive(Default)]
    struct State {
        helper: Option<Helper>,
        device: Option<String>,
        failures: u32,
        error: Option<String>,
    }

    pub struct SamRoto {
        models_dir: PathBuf,
        state: Mutex<State>,
    }

    static INSTANCE: OnceLock<Arc<SamRoto>> = OnceLock::new();

    /// Register the model with the renderer once per process.
    pub fn install() {
        let Some(models_dir) = crate::transcript::models_dir() else { return };
        let mut first = false;
        let m = INSTANCE.get_or_init(|| {
            first = true;
            Arc::new(SamRoto { models_dir, state: Mutex::new(State::default()) })
        });
        if first {
            filmcraft_render::roto::set_model(Some(m.clone() as Arc<dyn RotoModel>));
        }
    }

    /// Whether the helper program is next to the editor.
    pub fn helper_present() -> bool {
        helper_path().is_some()
    }

    /// `(device, error)` of the running helper.
    pub fn runtime() -> (Option<String>, Option<String>) {
        let Some(m) = INSTANCE.get() else { return (None, None) };
        let st = m.state.lock().unwrap_or_else(PoisonError::into_inner);
        (st.device.clone(), st.error.clone())
    }

    /// After a download: forget earlier failures and remake cached mattes.
    pub fn reset() {
        if let Some(m) = INSTANCE.get() {
            *m.state.lock().unwrap_or_else(PoisonError::into_inner) = State::default();
        }
        filmcraft_render::roto::clear_matte_cache();
    }

    impl SamRoto {
        fn fail(st: &mut State, why: String) {
            log::warn!("SAM 2.1: {why}");
            st.helper = None;
            st.failures += 1;
            if st.failures >= MAX_FAILURES {
                st.error = Some(why);
            }
        }
    }

    impl RotoModel for SamRoto {
        fn ready(&self) -> bool {
            helper_present() && catalog::installed(&self.models_dir) && self.state.lock().unwrap_or_else(PoisonError::into_inner).error.is_none()
        }

        fn segment(&self, w: usize, h: usize, rgba8: &[u8], strokes: &[RotoStroke], previous: Option<(usize, usize, &[f32])>) -> Option<(usize, Vec<f32>)> {
            let painted: Vec<prompts::Stroke<'_>> = strokes
                .iter()
                .filter(|s| s.kind != RotoBrushKind::Refine)
                .map(|s| prompts::Stroke { foreground: s.kind == RotoBrushKind::Fg, pts: &s.pts })
                .collect();
            let mut points = prompts::from_strokes(&painted);
            let prev_grid = previous.map(|(pw, ph, a)| prompts::to_mask_grid(pw, ph, a));
            if let Some(g) = &prev_grid {
                let carried = prompts::from_previous(g);
                if carried.is_empty() && points.is_empty() {
                    // The object left the frame and nothing new was painted: stay empty.
                    return Some((MASK_SIDE, vec![0.0; MASK_SIDE * MASK_SIDE]));
                }
                points.extend(carried);
            }
            if !points.iter().any(|p| p.label != Label::Background) {
                return None;
            }
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if st.error.is_some() {
                return None;
            }
            if st.helper.is_none() {
                let exe = helper_path()?;
                let cpu = std::env::var_os("MAKU_SAM2_CPU").is_some();
                match Helper::start(&exe, &self.models_dir, cpu) {
                    Ok(h) => {
                        log::info!("SAM 2.1 helper started on the {}", h.device());
                        st.device = Some(h.device().to_string());
                        st.helper = Some(h);
                    }
                    Err(e) => {
                        Self::fail(&mut st, e.to_string());
                        return None;
                    }
                }
            }
            let helper = st.helper.as_mut()?;
            match helper.segment(w as u32, h as u32, rgba8, &points, prev_grid.as_deref()) {
                Ok(Some(mask)) => {
                    st.failures = 0;
                    Some(mask)
                }
                Ok(None) => Some((MASK_SIDE, vec![0.0; MASK_SIDE * MASK_SIDE])),
                Err(e) => {
                    Self::fail(&mut st, e.to_string());
                    None
                }
            }
        }
    }
}

/// Register SAM 2.1 with the renderer (no-op without the `sam2` feature).
pub fn install() {
    #[cfg(all(feature = "sam2", not(target_arch = "wasm32")))]
    model::install();
}

fn helper_present() -> bool {
    #[cfg(all(feature = "sam2", not(target_arch = "wasm32")))]
    return model::helper_present();
    #[cfg(not(all(feature = "sam2", not(target_arch = "wasm32"))))]
    false
}

fn spec(id: &'static str, label: &'static str, params: &'static str, run: fn(&mut Session, &Value) -> Result<Value>, journal: bool) -> CommandSpec {
    CommandSpec { id, label, menu: &[], shortcut: None, params, enabled: |_| Ok(()), run, journal, named: crate::commands::NamedKeys::NONE }
}

pub(crate) fn commands() -> Vec<CommandSpec> {
    vec![
        spec("roto.modelStatus", "Roto Matte Model Status", "{}", status, false),
        spec("roto.downloadModel", "Download Roto Matte Model", r#"{"wait":bool?}"#, download, false),
    ]
}

/// What Roto Matte segments with now.
pub fn status_json() -> Value {
    let dir = crate::transcript::models_dir();
    let installed = dir.as_deref().is_some_and(catalog::installed);
    #[cfg(all(feature = "sam2", not(target_arch = "wasm32")))]
    let (device, error) = model::runtime();
    #[cfg(not(all(feature = "sam2", not(target_arch = "wasm32"))))]
    let (device, error): (Option<String>, Option<String>) = (None, None);
    let available = AVAILABLE && helper_present();
    let engine = if available && installed && error.is_none() { "sam2" } else { "classic" };
    json!({
        "model": catalog::PACKAGE_NAME,
        "license": catalog::LICENSE,
        "source": catalog::SOURCE,
        "available": available,
        "installed": installed,
        "bytes": catalog::total_bytes(),
        "missingBytes": dir.as_deref().map_or(catalog::total_bytes(), catalog::missing_bytes),
        "engine": engine,
        "device": device,
        "error": error,
    })
}

fn status(_: &mut Session, _: &Value) -> Result<Value> {
    Ok(status_json())
}

fn download(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "roto.downloadModel";
    if !AVAILABLE {
        return Err(bad(cmd, "SAM 2.1 is not available in this build (built without the `sam2` feature)"));
    }
    if !helper_present() {
        return Err(bad(cmd, "SAM 2.1 needs the maku-sam2 helper next to the editor, and it is missing"));
    }
    let dir = crate::transcript::models_dir().ok_or_else(|| bad(cmd, "no data directory for models"))?;
    if catalog::installed(&dir) {
        return Ok(json!({"job": null, "installed": true}));
    }
    if s.jobs.iter().any(|j| j.label.starts_with("Downloading SAM") && !j.progress.finished.load(Ordering::Relaxed)) {
        return Err(bad(cmd, "the model is already downloading"));
    }
    let id = s.jobs.iter().map(|j| j.id).max().unwrap_or(0) + 1;
    let job = crate::Job {
        id,
        label: format!("Downloading {}", catalog::PACKAGE_NAME),
        kind: Default::default(),
        progress: Default::default(),
        result: Default::default(),
    };
    job.progress.total.store(catalog::missing_bytes(&dir), Ordering::Relaxed);
    let (prog, res) = (job.progress.clone(), job.result.clone());
    let run = move || {
        let t0 = web_time::Instant::now();
        let r = fetch(&dir, &prog);
        #[cfg(all(feature = "sam2", not(target_arch = "wasm32")))]
        if r.is_ok() {
            model::reset();
        }
        let secs = t0.elapsed().as_secs_f64();
        *prog.status.lock().unwrap_or_else(PoisonError::into_inner) = match &r {
            Ok(()) => format!("{} installed", catalog::PACKAGE_NAME),
            Err(e) => e.clone(),
        };
        if let Err(e) = &r {
            *prog.error.lock().unwrap_or_else(PoisonError::into_inner) = Some(e.clone());
        }
        prog.finished.store(true, Ordering::Relaxed);
        *res.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(r.map(|()| filmcraft_export::Report { path: String::new(), frames: 0, seconds: secs, bytes: 0, render_fps: 0.0, ..Default::default() }));
    };
    let run = crate::export_tools::guard_job(job.progress.clone(), job.result.clone(), run);
    s.jobs.push(job);
    if p.get("wait").and_then(Value::as_bool).unwrap_or(false) || cfg!(target_arch = "wasm32") {
        run();
    } else {
        std::thread::Builder::new().name("maku-sam2-download".into()).spawn(run).map_err(|e| EngineError::Other(e.to_string()))?;
    }
    Ok(json!({"job": id, "installed": false}))
}

#[cfg(all(feature = "sam2", not(target_arch = "wasm32")))]
fn fetch(dir: &std::path::Path, prog: &filmcraft_export::Progress) -> std::result::Result<(), String> {
    let files: Vec<filmcraft_speech::models::ModelFile> =
        catalog::FILES.iter().map(|f| filmcraft_speech::models::ModelFile { name: f.name, url: f.url, sha256: f.sha256, size: f.size }).collect();
    let mut progress = |done: u64, total: u64, file: &str| {
        prog.done.store(done, Ordering::Relaxed);
        prog.total.store(total, Ordering::Relaxed);
        *prog.status.lock().unwrap_or_else(PoisonError::into_inner) = format!("Downloading {file}");
        !prog.cancel.load(Ordering::Relaxed)
    };
    filmcraft_speech::models::download_files(&catalog::package_dir(dir), &files, &mut progress).map_err(|e| e.to_string())
}

#[cfg(not(all(feature = "sam2", not(target_arch = "wasm32"))))]
fn fetch(_: &std::path::Path, _: &filmcraft_export::Progress) -> std::result::Result<(), String> {
    Err("SAM 2.1 is not available in this build".into())
}
