//! Home / Start screen (header "Import", also Home):
//! Two-column layout ("Continue working" on the left with visual timeline thumbnails and media/proxy
//! status for recent projects; "Start new" + Media Cache GB limiter on the right) plus a quiet
//! footer for quick test generators and community links.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use egui::{Align2, Color32, Rect, Sense, Stroke, pos2, vec2};
use filmcraft_media::{FrameRequest, MediaKind};
use filmcraft_project::{MediaClip, MediaRef, Project, Sequence};
use filmcraft_time::Tick;
use serde_json::json;

use crate::FilmcraftApp;
use crate::icons::Icon;
use crate::theme::Tokens;

/// Maximum recent projects shown on Home.
const RECENT_ROWS: usize = 5;
/// Largest `.fcproj` file we inspect for Home card thumbnails (keeps Home instant).
const MAX_SUMMARY_BYTES: u64 = 4 * 1024 * 1024;
/// Unproxied movie files larger than this trigger the "large media / no proxy" hint badge.
const LARGE_MEDIA_BYTES: u64 = 250 * 1024 * 1024;
/// Uncached MKV/WebM files larger than this skip cold Home thumbnail decoding until indexed once.
const HOME_THUMB_UNCACHED_MKV_MAX: u64 = 128 * 1024 * 1024;
/// Maximum stored/displayed Home video thumbnail dimensions (16:9, ~40-80 KB as PNG).
const HOME_THUMB_MAX_W: u32 = 480;
const HOME_THUMB_MAX_H: u32 = 270;
/// Quick GB limit presets offered in the Home Media Cache card.
const CACHE_LIMIT_PRESETS_GB: [u32; 5] = [2, 5, 10, 20, 50];

#[derive(Clone, Debug)]
struct TrackPreview {
    audio: bool,
    /// Normalized `(start, end)` clip spans in `0.0..=1.0`.
    spans: Vec<(f32, f32)>,
}

#[derive(Clone, Debug)]
struct PreviewTarget {
    path: String,
    at: Tick,
}

#[derive(Clone, Debug, Default)]
struct ProjectSummary {
    resolution: String,
    sequences: usize,
    media_count: usize,
    clip_count: usize,
    /// `(container_tag, bytes)` of the largest unproxied movie file above [`LARGE_MEDIA_BYTES`].
    large_unproxied: Option<(String, u64)>,
    has_proxies: bool,
    bars: Vec<TrackPreview>,
    preview: Option<PreviewTarget>,
}

#[cfg(not(target_arch = "wasm32"))]
static ACTIVE_THUMB_WORKERS: AtomicUsize = AtomicUsize::new(0);
#[cfg(not(target_arch = "wasm32"))]
const MAX_THUMB_WORKERS: usize = 2;

type FileStamp = Option<(u64, Option<std::time::SystemTime>)>;

enum SummaryState {
    Loading,
    Ready(Instant, FileStamp, Arc<ProjectSummary>),
}

#[derive(Clone, Default)]
struct SummaryCache {
    entries: Arc<Mutex<HashMap<String, SummaryState>>>,
}

enum ThumbEntry {
    Loading,
    Ready(egui::ColorImage),
    Uploaded(egui::TextureHandle),
    Unavailable,
}

#[derive(Clone, Default)]
struct HomeThumbStore {
    entries: Arc<Mutex<HashMap<String, ThumbEntry>>>,
}

#[derive(Default)]
struct CacheStatsInner {
    at: Option<Instant>,
    loading: bool,
    used: u64,
    files: usize,
    limit: u64,
}

#[derive(Clone, Default)]
struct CacheStatsMemo {
    inner: Arc<Mutex<CacheStatsInner>>,
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.0} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn resolve_media_path(proj_dir: Option<&Path>, media: &MediaRef) -> Option<String> {
    let MediaRef::File { path } = media else { return None };
    if path.is_empty() {
        return None;
    }
    let p = Path::new(path);
    if p.is_absolute() { Some(path.clone()) } else { proj_dir.map(|d| d.join(p).to_string_lossy().into_owned()).or_else(|| Some(path.clone())) }
}

fn best_path_for_media(m: &MediaClip, proj_dir: Option<&Path>) -> Option<String> {
    if m.offline {
        return None;
    }
    if let Some(proxy) = &m.proxy
        && let Some(p) = resolve_media_path(proj_dir, proxy)
        && Path::new(&p).is_file()
    {
        return Some(p);
    }
    let p = resolve_media_path(proj_dir, &m.media)?;
    Path::new(&p).is_file().then_some(p)
}

fn pick_preview_target(proj: &Project, best_seq: Option<&Sequence>, proj_dir: Option<&Path>) -> Option<PreviewTarget> {
    if let Some(seq) = best_seq {
        // Prefer an edited Movie clip on the sequence's video tracks (e.g. V1 main footage), then Still.
        for want_kind in [MediaKind::Movie, MediaKind::Still] {
            for track in &seq.video_tracks {
                for clip in &track.items {
                    let Some((_, m, _)) = proj.resolve_media(clip.item) else { continue };
                    if m.info.kind != want_kind {
                        continue;
                    }
                    if let Some(path) = best_path_for_media(m, proj_dir) {
                        let at = if want_kind == MediaKind::Movie { Tick(clip.source_in.0.saturating_add(clip.duration.0 / 10)) } else { Tick::ZERO };
                        return Some(PreviewTarget { path, at });
                    }
                }
            }
        }
    }
    // Fallback: first online file-backed Movie or Still in the project bin.
    for want_kind in [MediaKind::Movie, MediaKind::Still] {
        for item in proj.items.values() {
            let Some(m) = item.as_media() else { continue };
            if m.info.kind != want_kind {
                continue;
            }
            if let Some(path) = best_path_for_media(m, proj_dir) {
                let at = if want_kind == MediaKind::Movie { Tick(m.info.duration.0 / 10) } else { Tick::ZERO };
                return Some(PreviewTarget { path, at });
            }
        }
    }
    None
}

fn summarize_project(proj: &Project, proj_path: &str) -> ProjectSummary {
    let mut s = ProjectSummary::default();
    let mut best_seq = None;
    let mut best_clips = 0usize;
    for item in proj.items.values() {
        if let Some(q) = item.as_sequence() {
            s.sequences += 1;
            let clips: usize = q.all_tracks().map(|t| t.items.len()).sum();
            if best_seq.is_none() || clips > best_clips {
                best_seq = Some(q);
                best_clips = clips;
            }
        } else if let Some(m) = item.as_media() {
            if matches!(m.media, MediaRef::File { .. }) {
                s.media_count += 1;
            }
            if m.proxy.is_some() {
                s.has_proxies = true;
            } else if !m.offline
                && m.info.kind == MediaKind::Movie
                && let MediaRef::File { path } = &m.media
            {
                let size = m.identity.as_ref().map(|i| i.size).or(m.info.file_size).unwrap_or(0);
                if size >= LARGE_MEDIA_BYTES && s.large_unproxied.as_ref().is_none_or(|(_, prev)| size > *prev) {
                    let ext = Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_uppercase()).unwrap_or_else(|| "VIDEO".into());
                    s.large_unproxied = Some((ext, size));
                }
            }
        }
    }
    if let Some(q) = best_seq {
        s.clip_count = best_clips;
        let w = q.settings.width;
        let h = q.settings.height;
        let fps = q.settings.frame_rate.as_f64();
        let fps_str = if (fps - fps.round()).abs() < 0.05 { format!("{:.0}fps", fps.round()) } else { format!("{fps:.2}fps") };
        let res = if w == 1920 && h == 1080 {
            "1080p".to_string()
        } else if w == 3840 && h == 2160 {
            "4K".to_string()
        } else if w == 1280 && h == 720 {
            "720p".to_string()
        } else {
            format!("{w}×{h}")
        };
        s.resolution = format!("{res} · {fps_str}");
        let dur = q.duration().0.max(1) as f64;
        // Up to 2 video tracks + 1 audio track for the mini timeline fallback.
        let mut tracks = Vec::new();
        for t in q.video_tracks.iter().rev().filter(|t| !t.items.is_empty()).take(2) {
            let spans = t
                .items
                .iter()
                .take(40)
                .map(|it| ((it.start.0 as f64 / dur).clamp(0.0, 1.0) as f32, ((it.start.0 + it.duration.0) as f64 / dur).clamp(0.0, 1.0) as f32))
                .collect();
            tracks.push(TrackPreview { audio: false, spans });
        }
        if let Some(t) = q.audio_tracks.iter().find(|t| !t.items.is_empty()) {
            let spans = t
                .items
                .iter()
                .take(40)
                .map(|it| ((it.start.0 as f64 / dur).clamp(0.0, 1.0) as f32, ((it.start.0 + it.duration.0) as f64 / dur).clamp(0.0, 1.0) as f32))
                .collect();
            tracks.push(TrackPreview { audio: true, spans });
        }
        s.bars = tracks;
    }
    s.preview = pick_preview_target(proj, best_seq, Path::new(proj_path).parent());
    s
}

#[cfg(not(target_arch = "wasm32"))]
fn file_stamp(path: &str) -> FileStamp {
    std::fs::metadata(path).ok().map(|m| (m.len(), m.modified().ok()))
}

#[cfg(not(target_arch = "wasm32"))]
fn project_summary(ctx: &egui::Context, path: &str) -> Arc<ProjectSummary> {
    let cache_id = egui::Id::unique("home.project.summaries");
    let cache = ctx.data_mut(|d| d.get_temp_mut_or_default::<SummaryCache>(cache_id).clone());
    let mut g = cache.entries.lock().unwrap_or_else(|e| e.into_inner());
    match g.get_mut(path) {
        Some(SummaryState::Ready(at, _, s)) if at.elapsed().as_secs() < 5 => return s.clone(),
        Some(SummaryState::Ready(at, stamp, s)) => {
            let prev = s.clone();
            if file_stamp(path) == *stamp {
                *at = Instant::now();
                return prev;
            }
            // Refresh asynchronously in the background while returning the last known summary.
            g.insert(path.to_string(), SummaryState::Loading);
            drop(g);
            spawn_summary_worker(cache.entries, path.to_string(), ctx.clone());
            return prev;
        }
        Some(SummaryState::Loading) => return Arc::new(ProjectSummary::default()),
        None => {}
    }
    if g.len() > 24 {
        g.clear();
    }
    g.insert(path.to_string(), SummaryState::Loading);
    drop(g);
    spawn_summary_worker(cache.entries, path.to_string(), ctx.clone());
    Arc::new(ProjectSummary::default())
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_summary_worker(entries: Arc<Mutex<HashMap<String, SummaryState>>>, path: String, ctx: egui::Context) {
    let entries_err = entries.clone();
    let path_err = path.clone();
    let spawned = std::thread::Builder::new().name("filmcraft-home-summary".into()).spawn(move || {
        let stamp = file_stamp(&path);
        let len = stamp.map_or(0, |(len, _)| len);
        let summary = if len > 0 && len <= MAX_SUMMARY_BYTES {
            std::fs::read(&path)
                .ok()
                .and_then(|b| filmcraft_format::decode(&b).ok())
                .map(|loaded| summarize_project(&loaded.project, &path))
                .unwrap_or_default()
        } else {
            ProjectSummary::default()
        };
        let mut g = entries.lock().unwrap_or_else(|e| e.into_inner());
        g.insert(path, SummaryState::Ready(Instant::now(), stamp, Arc::new(summary)));
        drop(g);
        ctx.request_repaint();
    });
    if spawned.is_err() {
        let mut g = entries_err.lock().unwrap_or_else(|e| e.into_inner());
        g.insert(path_err, SummaryState::Ready(Instant::now(), None, Arc::new(ProjectSummary::default())));
    }
}

#[cfg(target_arch = "wasm32")]
fn project_summary(_ctx: &egui::Context, _path: &str) -> Arc<ProjectSummary> {
    Arc::new(ProjectSummary::default())
}

#[cfg(not(target_arch = "wasm32"))]
fn thumb_disk_key(len: u64, fp: u64) -> String {
    format!("thumb-{len:016x}-{fp:016x}.png")
}

#[cfg(not(target_arch = "wasm32"))]
fn is_huge_uncached_mkv(path: &Path, len: u64, fp: u64) -> bool {
    if len <= HOME_THUMB_UNCACHED_MKV_MAX {
        return false;
    }
    let is_mkv = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mkv") || e.eq_ignore_ascii_case("webm"));
    if !is_mkv {
        return false;
    }
    let (dir, max_bytes) = filmcraft_media::disk_cache::config();
    if max_bytes == 0 {
        return true;
    }
    let Some(dir) = dir else { return true };
    !dir.join("Indexes").join(format!("mkv-{len:016x}-{fp:016x}.fcidx")).is_file()
}

#[cfg(not(target_arch = "wasm32"))]
fn decode_home_thumb(media: &filmcraft_engine::MediaPool, services: &dyn filmcraft_engine::Services, target: &PreviewTarget) -> Option<egui::ColorImage> {
    let p = Path::new(&target.path);
    let (len, fp) = filmcraft_media::disk_cache::file_fingerprint(p)?;
    let disk_key = thumb_disk_key(len, fp);

    // 1. Instant persistent PNG cache hit (< 3 ms, never touches the video container).
    if let Some(png) = filmcraft_media::disk_cache::read_entry("Thumbnails", &disk_key)
        && let Ok(img) = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
    {
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        return Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw()));
    }

    // 2. Avoid triggering a long cold full-MKV scan just for a Home thumbnail.
    if is_huge_uncached_mkv(p, len, fp) {
        return None;
    }

    // 3. Decode a single scaled frame and save a tiny PNG thumbnail in Media Cache (`Thumbnails/`).
    let src = media.probe_file(&target.path, services).ok()?;
    let dur = src.info().duration;
    let preferred = if target.at > Tick::ZERO && target.at < dur {
        target.at
    } else if dur.0 > 0 {
        Tick(dur.0 / 10)
    } else {
        Tick::ZERO
    };
    let frame =
        src.video_frame(FrameRequest { time: preferred, scale: 0.35 }).or_else(|_| src.video_frame(FrameRequest { time: Tick::ZERO, scale: 0.35 })).ok()?;
    let rgba = frame.to_rgba8();
    let img = image::RgbaImage::from_raw(frame.width, frame.height, rgba)?;
    let resized = if frame.width > HOME_THUMB_MAX_W || frame.height > HOME_THUMB_MAX_H {
        let sx = HOME_THUMB_MAX_W as f64 / frame.width.max(1) as f64;
        let sy = HOME_THUMB_MAX_H as f64 / frame.height.max(1) as f64;
        let s = sx.min(sy);
        let nw = ((frame.width as f64 * s).round() as u32).max(1);
        let nh = ((frame.height as f64 * s).round() as u32).max(1);
        image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let mut png = Vec::new();
    if image::DynamicImage::ImageRgba8(resized.clone()).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).is_ok() {
        let _ = filmcraft_media::disk_cache::write_entry("Thumbnails", &disk_key, &png);
    }
    let (w, h) = resized.dimensions();
    Some(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], resized.as_raw()))
}

#[cfg(not(target_arch = "wasm32"))]
fn home_video_thumbnail(app: &FilmcraftApp, ctx: &egui::Context, target: &PreviewTarget) -> Option<egui::TextureHandle> {
    let store_id = egui::Id::unique("home.video.thumbs");
    let store = ctx.data_mut(|d| d.get_temp_mut_or_default::<HomeThumbStore>(store_id).clone());
    let key = format!("{}@{}", target.path, target.at.0);
    let mut guard = store.entries.lock().unwrap_or_else(|e| e.into_inner());
    match guard.get(&key) {
        Some(ThumbEntry::Uploaded(tex)) => return Some(tex.clone()),
        Some(ThumbEntry::Loading | ThumbEntry::Unavailable) => return None,
        Some(ThumbEntry::Ready(_)) => {
            if let Some(ThumbEntry::Ready(img)) = guard.remove(&key) {
                let tex = ctx.load_texture(format!("home-thumb-{key}"), img, egui::TextureOptions::LINEAR);
                guard.insert(key, ThumbEntry::Uploaded(tex.clone()));
                return Some(tex);
            }
            return None;
        }
        None => {}
    }
    if ACTIVE_THUMB_WORKERS.load(Ordering::Acquire) >= MAX_THUMB_WORKERS {
        drop(guard);
        ctx.request_repaint_after(std::time::Duration::from_millis(120));
        return None;
    }
    if guard.len() > 24 {
        guard.clear();
    }
    guard.insert(key.clone(), ThumbEntry::Loading);
    drop(guard);

    ACTIVE_THUMB_WORKERS.fetch_add(1, Ordering::AcqRel);
    let entries = store.entries.clone();
    let entries_err = store.entries.clone();
    let key_err = key.clone();
    let media = app.session.media.clone();
    let services = app.session.services.clone();
    let target = target.clone();
    let repaint_ctx = ctx.clone();
    let spawned = std::thread::Builder::new().name("filmcraft-home-thumb".into()).spawn(move || {
        let decoded = decode_home_thumb(&media, &*services, &target);
        let mut g = entries.lock().unwrap_or_else(|e| e.into_inner());
        match decoded {
            Some(img) => {
                g.insert(key, ThumbEntry::Ready(img));
            }
            None => {
                g.insert(key, ThumbEntry::Unavailable);
            }
        }
        drop(g);
        ACTIVE_THUMB_WORKERS.fetch_sub(1, Ordering::AcqRel);
        repaint_ctx.request_repaint();
    });
    if spawned.is_err() {
        ACTIVE_THUMB_WORKERS.fetch_sub(1, Ordering::AcqRel);
        entries_err.lock().unwrap_or_else(|e| e.into_inner()).insert(key_err, ThumbEntry::Unavailable);
    }
    None
}

#[cfg(target_arch = "wasm32")]
fn home_video_thumbnail(_app: &FilmcraftApp, _ctx: &egui::Context, _target: &PreviewTarget) -> Option<egui::TextureHandle> {
    None
}

/// Center-crop (`cover`) UVs so a video thumbnail fills `rect` cleanly without stretching.
fn cover_uv(rect: Rect, tex_size: egui::Vec2) -> Rect {
    if tex_size.x <= 0.0 || tex_size.y <= 0.0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    }
    let rect_aspect = rect.width() / rect.height();
    let tex_aspect = tex_size.x / tex_size.y;
    if tex_aspect > rect_aspect {
        let frac = rect_aspect / tex_aspect;
        let pad = (1.0 - frac) * 0.5;
        Rect::from_min_max(pos2(pad, 0.0), pos2(1.0 - pad, 1.0))
    } else {
        let frac = tex_aspect / rect_aspect;
        let pad = (1.0 - frac) * 0.5;
        Rect::from_min_max(pos2(0.0, pad), pos2(1.0, 1.0 - pad))
    }
}

fn cache_stats_cached(ctx: &egui::Context, limit_gb: u32, force: bool) -> (u64, usize, u64) {
    let id = egui::Id::unique("home.cache.stats");
    let want_limit = (limit_gb as u64).saturating_mul(1_000_000_000);
    let memo = ctx.data_mut(|d| d.get_temp_mut_or_default::<CacheStatsMemo>(id).clone());
    let mut g = memo.inner.lock().unwrap_or_else(|e| e.into_inner());
    let stale = force || g.at.is_none_or(|at| at.elapsed().as_secs() >= 3) || g.limit != want_limit;
    let snapshot = (g.used, g.files, if g.limit > 0 { g.limit } else { want_limit });
    if stale && !g.loading {
        g.loading = true;
        drop(g);
        let inner = memo.inner.clone();
        let ctx2 = ctx.clone();
        #[cfg(not(target_arch = "wasm32"))]
        let spawned = std::thread::Builder::new().name("filmcraft-cache-stats".into()).spawn(move || {
            let (used, files, configured) = filmcraft_media::disk_cache::stats();
            let limit = if configured > 0 { configured } else { want_limit };
            let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
            g.at = Some(Instant::now());
            g.used = used;
            g.files = files;
            g.limit = limit;
            g.loading = false;
            drop(g);
            ctx2.request_repaint();
        });
        #[cfg(target_arch = "wasm32")]
        let spawned: Result<(), std::io::Error> = Ok(());
        if spawned.is_err() {
            memo.inner.lock().unwrap_or_else(|e| e.into_inner()).loading = false;
        }
    }
    snapshot
}

fn invalidate_cache_stats(ctx: &egui::Context) {
    if let Some(memo) = ctx.data(|d| d.get_temp::<CacheStatsMemo>(egui::Id::unique("home.cache.stats"))) {
        let mut g = memo.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.at = None;
    }
}

fn open_recent(app: &mut FilmcraftApp, ctx: &egui::Context, path: &str) {
    if crate::panels::save_prompts::ask_before_open(app, ctx, path, true, Vec::new()).is_some() {
        // the save question opens the project (and shows the editor) once answered
    } else if crate::menus::invoke(app, ctx, "file.open", json!({"path": path})).is_ok() {
        app.ui.mode = crate::state::Mode::Edit;
    }
}

fn start_new_preset(app: &mut FilmcraftApp, ctx: &egui::Context, width: u32, height: u32, fps: f64) {
    let epoch_before = app.session.document_epoch;
    let _ = crate::menus::invoke(app, ctx, "file.newProject", json!({}));
    if app.session.document_epoch != epoch_before {
        let _ = app.session.execute("file.newSequence", json!({"width": width, "height": height, "fps": fps}));
        app.ui.mode = crate::state::Mode::Edit;
    }
}

/// Paint the project preview banner: shows the project's real video frame when available
/// (rounded, center-cropped with a subtle top scrim for pill legibility), falling back cleanly
/// to mini timeline bars while decoding or when a project has no video media yet.
fn paint_project_thumbnail(
    p: &egui::Painter,
    thumb: Rect,
    t: &Tokens,
    summary: &ProjectSummary,
    video_tex: Option<&egui::TextureHandle>,
    accent: Color32,
    compact: bool,
) {
    let radius = if compact { 5.0 } else { 7.0 };
    if let Some(tex) = video_tex {
        let uv = cover_uv(thumb, tex.size_vec2());
        let shape = egui::epaint::RectShape::filled(thumb, radius, Color32::WHITE).with_texture(tex.id(), uv);
        p.add(shape);
        p.rect_stroke(thumb, radius, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
        return;
    }

    let base = if t.kind == crate::theme::ThemeKind::Light { Color32::from_rgb(228, 228, 234) } else { Color32::from_rgb(26, 25, 34) };
    p.rect_filled(thumb, radius, base);
    // Subtle diagonal accent glow in the top-left corner.
    let glow = Rect::from_min_size(thumb.min, vec2(thumb.width() * 0.55, thumb.height() * 0.6));
    p.with_clip_rect(thumb).rect_filled(glow, 6.0, Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 22));

    let pad = if compact { 6.0 } else { 12.0 };
    let bar_h = if compact { 3.5 } else { 6.0 };
    let gap = if compact { 3.0 } else { 5.0 };
    let track_w = (thumb.width() - pad * 2.0).max(8.0);
    let audio_col = Color32::from_rgb(52, 211, 153);
    let vid2_col = Color32::from_rgb(129, 140, 248);

    let bar_count = if summary.bars.is_empty() { 2 } else { summary.bars.len().min(3) };
    let total_h = bar_count as f32 * bar_h + (bar_count.saturating_sub(1)) as f32 * gap;
    let y0 = if compact { thumb.center().y - total_h * 0.5 } else { thumb.max.y - pad - total_h };

    if summary.bars.is_empty() {
        // Fallback neutral preview bars when a project has no clips yet.
        let r0 = Rect::from_min_size(pos2(thumb.min.x + pad, y0), vec2(track_w * 0.72, bar_h));
        let r1 = Rect::from_min_size(pos2(thumb.min.x + pad, y0 + bar_h + gap), vec2(track_w * 0.54, bar_h));
        p.rect_filled(r0, 2.0, Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 150));
        p.rect_filled(r1, 2.0, Color32::from_rgba_unmultiplied(audio_col.r(), audio_col.g(), audio_col.b(), 130));
    } else {
        for (idx, tr) in summary.bars.iter().take(3).enumerate() {
            let y = y0 + idx as f32 * (bar_h + gap);
            let col = if tr.audio {
                audio_col
            } else if idx == 0 {
                accent
            } else {
                vid2_col
            };
            let bg = Rect::from_min_size(pos2(thumb.min.x + pad, y), vec2(track_w, bar_h));
            p.rect_filled(bg, 2.0, Color32::from_white_alpha(10));
            for &(a, b) in &tr.spans {
                let x0 = thumb.min.x + pad + a * track_w;
                let x1 = (thumb.min.x + pad + b * track_w).max(x0 + 2.0).min(thumb.max.x - pad);
                p.rect_filled(Rect::from_min_max(pos2(x0, y), pos2(x1, y + bar_h)), 2.0, col);
            }
        }
    }
    p.rect_stroke(thumb, radius, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
}

/// `colors`: fill, border and text.
fn paint_pill(p: &egui::Painter, at: egui::Pos2, align_right: bool, text: &str, colors: [Color32; 3], mono: bool) -> Rect {
    let [bg, border, fg] = colors;
    let font = if mono { Tokens::mono(10.5) } else { Tokens::ui(10.5) };
    let g = p.layout_no_wrap(text.to_string(), font, fg);
    let size = vec2(g.size().x + 12.0, 20.0);
    let min = if align_right { pos2(at.x - size.x, at.y) } else { at };
    let r = Rect::from_min_size(min, size);
    p.rect(r, 4.0, bg, Stroke::new(1.0, border), egui::StrokeKind::Inside);
    p.galley(pos2(r.min.x + 6.0, r.center().y - g.size().y * 0.5), g, fg);
    r
}

pub fn show(app: &mut FilmcraftApp, ui: &mut egui::Ui, rect: Rect) {
    let t = app.tokens;
    let ctx = ui.ctx().clone();
    let p = ui.painter();
    p.rect_filled(rect, t.radius, t.panel_bg);

    let pad_x = (rect.width() * 0.045).clamp(18.0, 64.0);
    let footer_h = 42.0;
    let max_w = (rect.width() - pad_x * 2.0).clamp(320.0, 1560.0);
    let left_edge = rect.min.x + ((rect.width() - max_w) * 0.5).max(pad_x);
    let avail_h = (rect.max.y - footer_h - rect.min.y).max(200.0);

    let gap = 24.0;
    let right_w = (max_w * 0.30).clamp(310.0, 420.0).min((max_w - gap) * 0.46);
    let left_w = (max_w - right_w - gap).max(240.0);

    // Compute natural content height so columns never stretch into giant empty boxes, and gently
    // center vertically on tall screens.
    let recent_count = app.session.prefs.general.recent_projects.len().min(RECENT_ROWS);
    let hero_h = if recent_count == 0 {
        196.0
    } else if left_w >= 560.0 {
        let thumb_w = (left_w - 36.0) * 0.56;
        (thumb_w * 9.0 / 16.0).clamp(190.0, 290.0) + 24.0
    } else {
        268.0
    };
    let other_rows = recent_count.saturating_sub(1).div_ceil(2) as f32;
    let other_h = if other_rows > 0.0 { 26.0 + other_rows * 66.0 + 16.0 } else { 0.0 };
    let demo_h = 104.0;
    let left_natural = 28.0 + hero_h + other_h + 18.0 + demo_h;
    let right_natural = 28.0 + 98.0 + 10.0 + 64.0 + 10.0 + 64.0 + 16.0 + 114.0;
    let block_h = left_natural.max(right_natural);
    let top_y = rect.min.y + ((avail_h - block_h) * 0.28).clamp(20.0, 120.0);
    let content_bottom = (rect.max.y - footer_h - 8.0).max(top_y + 200.0);

    let left_col = Rect::from_min_max(pos2(left_edge, top_y), pos2(left_edge + left_w, content_bottom));
    let right_col = Rect::from_min_max(pos2(left_col.max.x + gap, top_y), pos2(left_edge + max_w, content_bottom));

    show_continue_column(app, ui, &ctx, left_col, hero_h);
    show_start_column(app, ui, &ctx, right_col);

    let footer = Rect::from_min_max(pos2(left_edge, (rect.max.y - footer_h).max(content_bottom + 4.0)), pos2(left_edge + max_w, rect.max.y - 6.0));
    show_footer(app, ui, &ctx, footer);
}

fn show_continue_column(app: &mut FilmcraftApp, ui: &mut egui::Ui, ctx: &egui::Context, col: Rect, hero_h: f32) {
    let t = app.tokens;
    let p = ui.painter();

    // Clean section header directly on canvas (no giant empty outer cage)
    p.text(pos2(col.min.x, col.min.y + 10.0), Align2::LEFT_CENTER, tl!("CONTINUE WORKING"), Tokens::semibold(11.0), t.text_dim);
    let open_lbl = tl!("Open another…");
    let open_g = p.layout_no_wrap(open_lbl.to_string(), Tokens::ui(12.0), t.text_dim);
    let open_r = Rect::from_min_size(pos2(col.max.x - (open_g.size().x + 14.0), col.min.y - 1.0), vec2(open_g.size().x + 14.0, 22.0));
    let open_resp = ui.interact(open_r, egui::Id::unique("home-open-other"), Sense::click());
    app.auto.add("import.file.open", open_r, open_lbl);
    if open_resp.hovered() {
        p.rect_filled(open_r, 5.0, t.hover);
    }
    p.galley(pos2(open_r.min.x + 7.0, open_r.center().y - open_g.size().y * 0.5), open_g, if open_resp.hovered() { t.text } else { t.text_dim });
    if open_resp.clicked() {
        let _ = crate::menus::invoke(app, ctx, "file.open", json!({}));
    }

    let paths: Vec<String> = app.session.prefs.general.recent_projects.iter().take(RECENT_ROWS).cloned().collect();
    let y = col.min.y + 28.0;

    let (mut y, mut open_target, proxy_target) = if paths.is_empty() {
        (show_no_recent(app, ui, ctx, col, y, hero_h), None, None)
    } else {
        show_hero_card(app, ui, ctx, Rect::from_min_max(pos2(col.min.x, y), col.max), hero_h, &paths[0])
    };
    let (y2, picked) = show_other_recent(app, ui, ctx, col, y, &paths);
    y = y2;
    open_target = open_target.or(picked);
    show_quick_tests(app, ui, ctx, col, y);

    if let Some(path) = open_target {
        open_recent(app, ctx, &path);
    } else if let Some(path) = proxy_target {
        // With unsaved changes the save question comes first; the project then opens as Open Recent does, and its
        // proxies can be made from the Project panel.
        if crate::panels::save_prompts::ask_before_open(app, ctx, &path, true, Vec::new()).is_none() {
            app.open_project_in_background_and_proxy(&path);
        }
    }
}

/// The Home screen card when there are no recent projects; returns the y below it.
fn show_no_recent(app: &mut FilmcraftApp, ui: &mut egui::Ui, ctx: &egui::Context, col: Rect, y: f32, hero_h: f32) -> f32 {
    let t = app.tokens;
    let p = ui.painter();
    let empty = Rect::from_min_size(pos2(col.min.x, y), vec2(col.width(), hero_h.min(col.max.y - y)));
    p.rect(empty, 10.0, t.tl_header_bg, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
    crate::icons::paint(p, Rect::from_center_size(pos2(empty.center().x, empty.min.y + 54.0), vec2(28.0, 28.0)), Icon::Sequence, t.text_dim);
    p.text(pos2(empty.center().x, empty.min.y + 92.0), Align2::CENTER_CENTER, tl!("No recent projects yet"), Tokens::semibold(14.5), t.text);
    p.text(
        pos2(empty.center().x, empty.min.y + 114.0),
        Align2::CENTER_CENTER,
        tl!("Open an existing .fcproj file or start a new project on the right."),
        Tokens::ui(12.0),
        t.text_dim,
    );
    let btn = Rect::from_center_size(pos2(empty.center().x, empty.min.y + 152.0), vec2(160.0, 32.0));
    let resp = ui.interact(btn, egui::Id::unique("home-empty-open"), Sense::click());
    p.rect_filled(btn, 6.0, if resp.hovered() { t.accent_hover } else { t.accent });
    p.text(btn.center(), Align2::CENTER_CENTER, tl!("Open Project…"), Tokens::semibold(12.5), t.on_accent());
    if resp.clicked() {
        let _ = crate::menus::invoke(app, ctx, "file.open", json!({}));
    }
    empty.max.y + 18.0
}

/// The featured card for the most recent project, at the top of `col`: returns the y below it
/// and the project to open or to open with proxies.
fn show_hero_card(
    app: &mut FilmcraftApp,
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    col: Rect,
    hero_h: f32,
    hero_path: &str,
) -> (f32, Option<String>, Option<String>) {
    let t = app.tokens;
    let p = ui.painter();
    let y = col.min.y;
    let mut open_target: Option<String> = None;
    let mut proxy_target: Option<String> = None;
    // ---- Featured hero card for most recent project ----
    let hero_sum = project_summary(ctx, hero_path);
    let hero_tex = hero_sum.preview.as_ref().and_then(|pt| home_video_thumbnail(app, ctx, pt));
    let hero_name = crate::menus::recent_name(hero_path);
    let hero_folder = Path::new(hero_path).parent().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    let actual_hero_h = hero_h.min((col.max.y - y).max(176.0));
    let hero = Rect::from_min_size(pos2(col.min.x, y), vec2(col.width(), actual_hero_h));
    let hero_border = Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 105);
    p.rect(hero, 10.0, t.tl_header_bg, Stroke::new(1.0, hero_border), egui::StrokeKind::Inside);

    let horizontal = hero.width() >= 560.0;
    let (thumb, details) = if horizontal {
        let pad = 12.0;
        let thumb_h = (hero.height() - pad * 2.0).max(120.0);
        let thumb_w = (thumb_h * 16.0 / 9.0).min((hero.width() - pad * 3.0) * 0.58);
        let thumb = Rect::from_min_size(hero.min + vec2(pad, pad), vec2(thumb_w, thumb_h));
        let details = Rect::from_min_max(pos2(thumb.max.x + 16.0, hero.min.y + pad), pos2(hero.max.x - pad, hero.max.y - pad));
        (thumb, details)
    } else {
        let pad = 10.0;
        let thumb_h = 136.0_f32.min(hero.height() * 0.48);
        let thumb = Rect::from_min_size(hero.min + vec2(pad, pad), vec2(hero.width() - pad * 2.0, thumb_h));
        let details = Rect::from_min_max(pos2(hero.min.x + pad, thumb.max.y + 10.0), pos2(hero.max.x - pad, hero.max.y - pad));
        (thumb, details)
    };

    paint_project_thumbnail(p, thumb, &t, &hero_sum, hero_tex.as_ref(), t.accent, false);
    let has_video = hero_tex.is_some();
    let accent_bg = Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 36);
    if horizontal {
        // Keep video frame clean: only resolution pill in bottom-right of thumbnail; "Last opened" sits cleanly above title.
        if !hero_sum.resolution.is_empty() {
            let res_bg = if has_video { Color32::from_rgba_unmultiplied(14, 14, 18, 210) } else { t.control_well };
            let res_fg = if has_video { Color32::from_rgb(235, 235, 240) } else { t.text_dim };
            paint_pill(p, pos2(thumb.max.x - 10.0, thumb.max.y - 29.0), true, &hero_sum.resolution, [res_bg, t.separator, res_fg], true);
        }
        paint_pill(p, details.min, false, tl!("Last opened"), [accent_bg, hero_border, t.text], false);
    } else {
        let pill_bg = if has_video { Color32::from_rgba_unmultiplied(14, 14, 18, 210) } else { accent_bg };
        let pill_fg = if has_video { Color32::WHITE } else { t.text };
        paint_pill(p, thumb.min + vec2(10.0, 9.0), false, tl!("Last opened"), [pill_bg, hero_border, pill_fg], false);
        if !hero_sum.resolution.is_empty() {
            let res_bg = if has_video { Color32::from_rgba_unmultiplied(14, 14, 18, 210) } else { t.control_well };
            let res_fg = if has_video { Color32::from_rgb(235, 235, 240) } else { t.text_dim };
            paint_pill(p, pos2(thumb.max.x - 10.0, thumb.min.y + 9.0), true, &hero_sum.resolution, [res_bg, t.separator, res_fg], true);
        }
    }

    // Hero title + path
    let title_y = if horizontal { details.min.y + 38.0 } else { details.min.y + 8.0 };
    let btn_h = if horizontal { 34.0 } else { 30.0 };
    let clip_meta = p.with_clip_rect(Rect::from_min_max(details.min, pos2(details.max.x, details.max.y - btn_h - 8.0)));
    clip_meta.text(pos2(details.min.x, title_y), Align2::LEFT_CENTER, &hero_name, Tokens::semibold(if horizontal { 18.0 } else { 15.0 }), t.text);
    clip_meta.text(pos2(details.min.x, title_y + if horizontal { 22.0 } else { 18.0 }), Align2::LEFT_CENTER, &hero_folder, Tokens::ui(11.5), t.text_dim);

    // Pills row: sequence/clip count + proxy / large MKV warning badge
    let mut px = details.min.x;
    let py = title_y + if horizontal { 40.0 } else { 32.0 };
    if hero_sum.sequences > 0 {
        let info = tlf!("{s} seq · {c} clips", s = hero_sum.sequences, c = hero_sum.clip_count);
        let r = paint_pill(p, pos2(px, py), false, &info, [t.control_well, t.separator, t.text_dim], false);
        px = r.max.x + 6.0;
    }
    if let Some((ext, sz)) = &hero_sum.large_unproxied {
        let warn = tlf!("{ext} {size} · no proxy", ext = ext, size = format_bytes(*sz));
        let warn_bg = Color32::from_rgba_unmultiplied(245, 158, 11, 34);
        let warn_bd = Color32::from_rgba_unmultiplied(245, 158, 11, 95);
        let max_pill_x = details.max.x;
        let warn_g = p.layout_no_wrap(warn.clone(), Tokens::ui(10.5), Color32::from_rgb(245, 185, 66));
        let (wx, wy) = if px + warn_g.size().x + 12.0 > max_pill_x && px > details.min.x { (details.min.x, py + 26.0) } else { (px, py) };
        paint_pill(p, pos2(wx, wy), false, &warn, [warn_bg, warn_bd, Color32::from_rgb(245, 185, 66)], false);
    } else if hero_sum.has_proxies {
        let ok_bg = Color32::from_rgba_unmultiplied(52, 211, 153, 30);
        let ok_bd = Color32::from_rgba_unmultiplied(52, 211, 153, 80);
        paint_pill(p, pos2(px, py), false, tl!("ProRes Proxy active"), [ok_bg, ok_bd, Color32::from_rgb(94, 234, 212)], false);
    }

    // Bottom button row: "Continue editing" (primary, automation id `import.recent.0`) + "Proxies"
    let btn_y = details.max.y - btn_h;
    let proxy_w = if horizontal { 98.0 } else { 94.0 };
    let open_btn = Rect::from_min_size(pos2(details.min.x, btn_y), vec2((details.width() - proxy_w - 8.0).max(96.0), btn_h));
    let proxy_btn = Rect::from_min_size(pos2(open_btn.max.x + 8.0, btn_y), vec2(proxy_w, btn_h));

    let hero_open_resp = ui.interact(open_btn, egui::Id::unique(("imp-recent", 0usize)), Sense::click()).on_hover_text(hero_path);
    app.auto.add("import.recent.0", open_btn, &hero_name);
    p.rect_filled(open_btn, 6.0, if hero_open_resp.hovered() { t.accent_hover } else { t.accent });
    let play_lbl = tl!("Continue editing");
    let play_g = p.layout_no_wrap(play_lbl.to_string(), Tokens::semibold(12.5), t.on_accent());
    let play_x = open_btn.center().x - (play_g.size().x + 18.0) * 0.5;
    crate::icons::paint(p, Rect::from_center_size(pos2(play_x + 6.0, open_btn.center().y), vec2(12.0, 12.0)), Icon::Play, t.on_accent());
    p.galley(pos2(play_x + 18.0, open_btn.center().y - play_g.size().y * 0.5), play_g, t.on_accent());

    let proxy_resp = ui
        .interact(proxy_btn, egui::Id::unique("home-hero-proxy"), Sense::click())
        .on_hover_text(tl!("Open this project and generate ProRes 422 Proxy files for smoother scrubbing."));
    app.auto.add("import.heroProxy", proxy_btn, tl!("Proxies"));
    p.rect(proxy_btn, 6.0, if proxy_resp.hovered() { t.hover } else { t.control_well }, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
    p.text(proxy_btn.center(), Align2::CENTER_CENTER, tl!("Proxies"), Tokens::semibold(12.0), t.text);

    // Clicking the video thumbnail opens the featured project
    let thumb_resp = ui.interact(thumb, egui::Id::unique("home-hero-thumb"), Sense::click()).on_hover_text(hero_path);

    if hero_open_resp.clicked() || thumb_resp.clicked() {
        open_target = Some(hero_path.to_string());
    } else if proxy_resp.clicked() {
        proxy_target = Some(hero_path.to_string());
    }
    (hero.max.y + 18.0, open_target, proxy_target)
}

/// The other recent projects (a 2-column grid when wide): returns the y below them and the one clicked.
fn show_other_recent(app: &mut FilmcraftApp, ui: &mut egui::Ui, ctx: &egui::Context, col: Rect, mut y: f32, paths: &[String]) -> (f32, Option<String>) {
    let t = app.tokens;
    let p = ui.painter();
    let mut open_target: Option<String> = None;
    // ---- Other recent projects (2-column responsive grid when wide) ----
    if paths.len() > 1 && y + 56.0 <= col.max.y {
        p.text(pos2(col.min.x, y + 6.0), Align2::LEFT_CENTER, tl!("OTHER RECENT"), Tokens::semibold(10.5), t.text_dim);
        y += 22.0;
        let cols = if col.width() >= 580.0 { 2usize } else { 1 };
        let cgap = 10.0;
        let card_w = (col.width() - cgap * (cols as f32 - 1.0)) / cols as f32;
        let row_h = 58.0;
        for (chunk_idx, chunk) in paths[1..].chunks(cols).enumerate() {
            if y + row_h > col.max.y {
                break;
            }
            for (ci, path) in chunk.iter().enumerate() {
                let idx = 1 + chunk_idx * cols + ci;
                let row = Rect::from_min_size(pos2(col.min.x + ci as f32 * (card_w + cgap), y), vec2(card_w, row_h));
                let name = crate::menus::recent_name(path);
                let folder = Path::new(path).parent().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                let sum = project_summary(ctx, path);
                let resp = ui.interact(row, egui::Id::unique(("imp-recent", idx)), Sense::click()).on_hover_text(path.as_str());
                app.auto.add(&format!("import.recent.{idx}"), row, &name);
                p.rect(row, 8.0, if resp.hovered() { t.hover } else { t.tl_header_bg }, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);

                let mini_thumb = Rect::from_min_size(pos2(row.min.x + 8.0, row.min.y + 8.0), vec2(74.0, row_h - 16.0));
                let row_tex = sum.preview.as_ref().and_then(|pt| home_video_thumbnail(app, ctx, pt));
                paint_project_thumbnail(p, mini_thumb, &t, &sum, row_tex.as_ref(), t.accent, true);

                let badge_w = if sum.has_proxies || sum.large_unproxied.is_some() || !sum.resolution.is_empty() { 84.0 } else { 0.0 };
                let text_rect = Rect::from_min_max(pos2(mini_thumb.max.x + 10.0, row.min.y + 4.0), pos2(row.max.x - badge_w - 8.0, row.max.y - 4.0));
                let cp = p.with_clip_rect(text_rect);
                cp.text(pos2(text_rect.min.x, row.center().y - 8.0), Align2::LEFT_CENTER, &name, Tokens::semibold(12.5), t.text);
                cp.text(pos2(text_rect.min.x, row.center().y + 9.0), Align2::LEFT_CENTER, &folder, Tokens::ui(10.5), t.text_dim);

                if sum.has_proxies {
                    let ok_bg = Color32::from_rgba_unmultiplied(52, 211, 153, 28);
                    let ok_bd = Color32::from_rgba_unmultiplied(52, 211, 153, 80);
                    paint_pill(p, pos2(row.max.x - 10.0, row.center().y - 10.0), true, tl!("Proxy"), [ok_bg, ok_bd, Color32::from_rgb(94, 234, 212)], false);
                } else if sum.large_unproxied.is_some() {
                    let warn_bg = Color32::from_rgba_unmultiplied(245, 158, 11, 30);
                    let warn_bd = Color32::from_rgba_unmultiplied(245, 158, 11, 85);
                    paint_pill(
                        p,
                        pos2(row.max.x - 10.0, row.center().y - 10.0),
                        true,
                        tl!("Large media"),
                        [warn_bg, warn_bd, Color32::from_rgb(245, 185, 66)],
                        false,
                    );
                } else if !sum.resolution.is_empty() {
                    paint_pill(p, pos2(row.max.x - 10.0, row.center().y - 10.0), true, &sum.resolution, [t.control_well, t.separator, t.text_dim], true);
                }

                if resp.clicked() {
                    open_target = Some(path.clone());
                }
            }
            y += row_h + 8.0;
        }
        y += 10.0;
    }
    (y, open_target)
}

/// The quick-test cards (demo project, demo footage, bars and tone).
fn show_quick_tests(app: &mut FilmcraftApp, ui: &mut egui::Ui, ctx: &egui::Context, col: Rect, mut y: f32) {
    let t = app.tokens;
    let p = ui.painter();
    // ---- Quick tests / sample generators as 3 sleek visual cards ----
    if y + 72.0 <= col.max.y {
        let lead = tl!("Quick tests:").trim_end_matches(':');
        p.text(pos2(col.min.x, y + 6.0), Align2::LEFT_CENTER, lead.to_uppercase(), Tokens::semibold(10.5), t.text_dim);
        y += 22.0;
        let demos = [
            (Icon::Sequence, tl!("Demo project"), tl!("A cut sequence with transitions, effects and music"), "file.openDemoProject"),
            (Icon::Film, tl!("Demo footage"), tl!("Six procedural 1080p clips with sound"), "file.importDemoFootage"),
            (Icon::Grid, tl!("Bars and Tone"), tl!("SMPTE HD bars with 1 kHz reference tone"), "file.newBarsAndTone"),
        ];
        let dgap = 10.0;
        let dw = (col.width() - dgap * 2.0) / 3.0;
        let dh = 76.0_f32.min((col.max.y - y).max(56.0));
        for (i, (icon, title, desc, cmd)) in demos.into_iter().enumerate() {
            let r = Rect::from_min_size(pos2(col.min.x + i as f32 * (dw + dgap), y), vec2(dw, dh));
            let resp = ui.interact(r, egui::Id::unique(("imp", cmd)), Sense::click());
            app.auto.add(&format!("import.{cmd}"), r, title);
            p.rect(r, 8.0, if resp.hovered() { t.hover } else { t.tl_header_bg }, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
            let ico_r = Rect::from_min_size(r.min + vec2(11.0, 11.0), vec2(24.0, 24.0));
            p.rect_filled(ico_r, 6.0, t.control_well);
            crate::icons::paint(p, Rect::from_center_size(ico_r.center(), vec2(13.0, 13.0)), icon, if resp.hovered() { t.accent } else { t.text_dim });
            let tc = p.with_clip_rect(r.shrink2(vec2(10.0, 8.0)));
            tc.text(pos2(ico_r.max.x + 8.0, ico_r.center().y), Align2::LEFT_CENTER, title, Tokens::semibold(12.0), t.text);
            if dh >= 64.0 {
                let dg = p.layout(desc.to_string(), Tokens::ui(10.5), t.text_dim, (r.width() - 22.0).max(40.0));
                tc.galley(pos2(r.min.x + 11.0, ico_r.max.y + 6.0), dg, t.text_dim);
            }
            if resp.clicked() {
                let _ = crate::menus::invoke(app, ctx, cmd, json!({}));
                app.ui.mode = crate::state::Mode::Edit;
            }
        }
    }
}

fn show_start_column(app: &mut FilmcraftApp, ui: &mut egui::Ui, ctx: &egui::Context, col: Rect) {
    let t = app.tokens;
    let p = ui.painter();

    p.text(pos2(col.min.x, col.min.y + 10.0), Align2::LEFT_CENTER, tl!("START SOMETHING NEW"), Tokens::semibold(11.0), t.text_dim);
    let mut y = col.min.y + 28.0;

    // ---- Card 1: New Project with quick resolution/fps presets ----
    let new_h = 98.0;
    let new_card = Rect::from_min_size(pos2(col.min.x, y), vec2(col.width(), new_h));
    let new_resp = ui.interact(new_card, egui::Id::unique("home-new-project"), Sense::click());
    p.rect(new_card, 9.0, if new_resp.hovered() { t.hover } else { t.tl_header_bg }, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
    let ico_box = Rect::from_min_size(new_card.min + vec2(12.0, 12.0), vec2(32.0, 32.0));
    p.rect_filled(ico_box, 7.0, Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 36));
    crate::icons::paint(p, Rect::from_center_size(ico_box.center(), vec2(16.0, 16.0)), Icon::Plus, t.accent);
    let tx = ico_box.max.x + 12.0;
    let tc1 = p.with_clip_rect(new_card.shrink2(vec2(10.0, 6.0)));
    tc1.text(pos2(tx, new_card.min.y + 20.0), Align2::LEFT_CENTER, tl!("New Project"), Tokens::semibold(13.5), t.text);
    tc1.text(pos2(tx, new_card.min.y + 38.0), Align2::LEFT_CENTER, tl!("Start an empty timeline with a format preset"), Tokens::ui(11.0), t.text_dim);

    let presets = [
        ("import.new.1080p60", "1080p 60", 1920u32, 1080u32, 60.0f64, true),
        ("import.new.4k60", "4K 60", 3840, 2160, 60.0, false),
        ("import.new.vertical", tl!("Vertical 9:16"), 1080, 1920, 60.0, false),
    ];
    let mut px = tx;
    let py = new_card.min.y + 60.0;
    let mut chosen_preset = None;
    for (aid, label, w, h, fps, primary) in presets {
        let g = p.layout_no_wrap(label.to_string(), Tokens::ui(11.0), t.text);
        let pr = Rect::from_min_size(pos2(px, py), vec2(g.size().x + 16.0, 24.0));
        if pr.max.x > new_card.max.x - 10.0 {
            break;
        }
        let resp = ui.interact(pr, egui::Id::unique(("home-preset", aid)), Sense::click());
        app.auto.add(aid, pr, label);
        let (bg, bd, fg) = if primary || resp.hovered() {
            (
                Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), if resp.hovered() { 64 } else { 36 }),
                Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 120),
                t.text,
            )
        } else {
            (t.control_well, t.separator, t.text_dim)
        };
        p.rect(pr, 5.0, bg, Stroke::new(1.0, bd), egui::StrokeKind::Inside);
        p.galley(pos2(pr.min.x + 8.0, pr.center().y - g.size().y * 0.5), g, fg);
        if resp.clicked() {
            chosen_preset = Some((w, h, fps));
        }
        px = pr.max.x + 6.0;
    }
    if let Some((w, h, fps)) = chosen_preset {
        start_new_preset(app, ctx, w, h, fps);
    } else if new_resp.clicked() {
        start_new_preset(app, ctx, 1920, 1080, 60.0);
    }

    y = new_card.max.y + 10.0;

    // ---- Card 2: Import Media (`import.file.import`) ----
    let row_h = 64.0;
    let imp_card = Rect::from_min_size(pos2(col.min.x, y), vec2(col.width(), row_h));
    let imp_resp = ui.interact(imp_card, egui::Id::unique(("imp", "file.import")), Sense::click());
    app.auto.add("import.file.import", imp_card, tl!("Import Media"));
    p.rect(imp_card, 9.0, if imp_resp.hovered() { t.hover } else { t.tl_header_bg }, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
    let teal = Color32::from_rgb(94, 234, 212);
    let ico2 = Rect::from_min_size(imp_card.min + vec2(12.0, 16.0), vec2(32.0, 32.0));
    p.rect_filled(ico2, 7.0, Color32::from_rgba_unmultiplied(teal.r(), teal.g(), teal.b(), 30));
    crate::icons::paint(p, Rect::from_center_size(ico2.center(), vec2(16.0, 16.0)), Icon::Folder, teal);
    let tc2 = p.with_clip_rect(imp_card.shrink2(vec2(10.0, 6.0)));
    tc2.text(pos2(ico2.max.x + 12.0, imp_card.center().y - 9.0), Align2::LEFT_CENTER, tl!("Import Media"), Tokens::semibold(13.5), t.text);
    tc2.text(
        pos2(ico2.max.x + 12.0, imp_card.center().y + 10.0),
        Align2::LEFT_CENTER,
        tl!("Pick files from disk or drop folders anywhere in the window"),
        Tokens::ui(11.0),
        t.text_dim,
    );
    if imp_resp.clicked() {
        let rev_before = app.session.revision;
        let ok = crate::menus::invoke(app, ctx, "file.import", json!({})).is_ok();
        if ok && (app.heavy.is_some() || app.session.revision != rev_before) {
            app.ui.mode = crate::state::Mode::Edit;
        }
    }

    y = imp_card.max.y + 10.0;

    // ---- Card 3: Import Premiere Pro Project ----
    let pr_card = Rect::from_min_size(pos2(col.min.x, y), vec2(col.width(), row_h));
    let pr_resp = ui.interact(pr_card, egui::Id::unique(("imp", "premiere.import")), Sense::click());
    app.auto.add("import.premiere.import", pr_card, tl!("Import from Premiere Pro"));
    p.rect(pr_card, 9.0, if pr_resp.hovered() { t.hover } else { t.tl_header_bg }, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
    let purple = Color32::from_rgb(167, 139, 250);
    let ico3 = Rect::from_min_size(pr_card.min + vec2(12.0, 16.0), vec2(32.0, 32.0));
    p.rect_filled(ico3, 7.0, Color32::from_rgba_unmultiplied(purple.r(), purple.g(), purple.b(), 36));
    p.text(ico3.center(), Align2::CENTER_CENTER, "Pr", Tokens::semibold(12.5), purple);
    let tc3 = p.with_clip_rect(pr_card.shrink2(vec2(10.0, 6.0)));
    tc3.text(pos2(ico3.max.x + 12.0, pr_card.center().y - 9.0), Align2::LEFT_CENTER, tl!("Import from Premiere Pro"), Tokens::semibold(13.5), t.text);
    tc3.text(
        pos2(ico3.max.x + 12.0, pr_card.center().y + 10.0),
        Align2::LEFT_CENTER,
        tl!("Bring sequences from .prproj, .xml or .fcpxml"),
        Tokens::ui(11.0),
        t.text_dim,
    );
    if pr_resp.clicked() {
        let rev_before = app.session.revision;
        let ok = crate::menus::invoke(app, ctx, "premiere.import", json!({})).is_ok();
        if ok && (app.heavy.is_some() || app.session.revision != rev_before) {
            app.ui.mode = crate::state::Mode::Edit;
        }
    }

    // ---- Card 4: Media Cache GB Limiter stacked right below (no 600px empty void!) ----
    let cache_y = pr_card.max.y + 16.0;
    let cache_h: f32 = 114.0;
    if cache_y + 84.0 <= col.max.y + 4.0 {
        let cache_card = Rect::from_min_size(pos2(col.min.x, cache_y), vec2(col.width(), cache_h.min(col.max.y - cache_y)));
        show_cache_card(app, ui, ctx, cache_card);
    }
}

fn show_cache_card(app: &mut FilmcraftApp, ui: &mut egui::Ui, ctx: &egui::Context, card: Rect) {
    let t = app.tokens;
    let p = ui.painter();
    p.rect(card, 9.0, t.tl_header_bg, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);

    let limit_gb = app.session.prefs.media_cache.max_size_gb;
    let (used, files, limit_bytes) = cache_stats_cached(ctx, limit_gb, false);
    let frac = if limit_bytes > 0 { (used as f64 / limit_bytes as f64).clamp(0.0, 1.0) as f32 } else { 0.0 };
    let near_limit = frac >= 0.80;

    let x0 = card.min.x + 12.0;
    let x1 = card.max.x - 12.0;
    p.text(pos2(x0, card.min.y + 18.0), Align2::LEFT_CENTER, tl!("Media Cache"), Tokens::semibold(12.5), t.text);
    let usage_lbl = if limit_gb > 0 { format!("{} / {} GB ({files})", format_bytes(used), limit_gb) } else { tl!("Cache disabled (0 GB)").to_string() };
    p.text(
        pos2(x1, card.min.y + 18.0),
        Align2::RIGHT_CENTER,
        usage_lbl,
        Tokens::mono(11.0),
        if near_limit { Color32::from_rgb(245, 185, 66) } else { t.text_dim },
    );

    // Usage progress bar with 85% auto-clean threshold marker
    let bar = Rect::from_min_size(pos2(x0, card.min.y + 32.0), vec2((x1 - x0).max(20.0), 7.0));
    p.rect_filled(bar, 3.5, t.control_well);
    if frac > 0.0 {
        let fill_w = (bar.width() * frac).max(5.0);
        let fill_col = if near_limit { Color32::from_rgb(245, 185, 66) } else { t.accent };
        p.rect_filled(Rect::from_min_size(bar.min, vec2(fill_w, bar.height())), 3.5, fill_col);
    }
    let mark_x = bar.min.x + bar.width() * 0.85;
    p.line_segment([pos2(mark_x, bar.min.y - 1.0), pos2(mark_x, bar.max.y + 1.0)], Stroke::new(1.0, t.text_faint));

    p.text(
        pos2(x0, card.min.y + 52.0),
        Align2::LEFT_CENTER,
        tl!("Caches MKV indexes & waveforms; auto-cleans oldest files at 85%."),
        Tokens::ui(10.5),
        t.text_dim,
    );

    // Bottom row: GB limit pills + Clean button
    let row_y = card.max.y - 32.0;
    let clean_lbl = tl!("Clean");
    let clean_g = p.layout_no_wrap(clean_lbl.to_string(), Tokens::ui(11.0), t.text);
    let clean_r = Rect::from_min_size(pos2(x1 - (clean_g.size().x + 16.0), row_y), vec2(clean_g.size().x + 16.0, 22.0));
    let clean_resp = ui.interact(clean_r, egui::Id::unique("home-cache-clean"), Sense::click());
    app.auto.add("import.cache.clean", clean_r, clean_lbl);
    p.rect(clean_r, 5.0, if clean_resp.hovered() { t.hover } else { t.control_well }, Stroke::new(1.0, t.separator), egui::StrokeKind::Inside);
    p.galley(pos2(clean_r.min.x + 8.0, clean_r.center().y - clean_g.size().y * 0.5), clean_g, t.text);
    if clean_resp.clicked() {
        match app.session.execute("mediaCache.clean", json!({"all": true})) {
            Ok(v) => {
                let n = v["removedFiles"].as_u64().unwrap_or(0);
                let b = v["removedBytes"].as_u64().unwrap_or(0);
                app.ui.status = tlf!("Cleaned {n} cache file(s) ({size})", n = n, size = format_bytes(b));
            }
            Err(e) => app.ui.status = e.to_string(),
        }
        invalidate_cache_stats(ctx);
    }

    let mut lx = x0;
    let mut set_gb: Option<u32> = None;
    for gb in CACHE_LIMIT_PRESETS_GB {
        let lbl = format!("{gb} GB");
        let g = p.layout_no_wrap(lbl.clone(), Tokens::mono(10.5), t.text);
        let r = Rect::from_min_size(pos2(lx, row_y), vec2(g.size().x + 12.0, 22.0));
        if r.max.x + 8.0 > clean_r.min.x {
            break;
        }
        let active = limit_gb == gb;
        let resp = ui.interact(r, egui::Id::unique(("home-cache-gb", gb)), Sense::click());
        app.auto.add(&format!("import.cache.limit.{gb}"), r, &lbl);
        let (bg, bd, fg) = if active {
            (
                Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 44),
                Color32::from_rgba_unmultiplied(t.accent.r(), t.accent.g(), t.accent.b(), 140),
                t.text,
            )
        } else {
            (if resp.hovered() { t.hover } else { t.control_well }, t.separator, t.text_dim)
        };
        p.rect(r, 5.0, bg, Stroke::new(1.0, bd), egui::StrokeKind::Inside);
        p.galley(pos2(r.min.x + 6.0, r.center().y - g.size().y * 0.5), g, fg);
        if resp.clicked() {
            set_gb = Some(gb);
        }
        lx = r.max.x + 5.0;
    }
    if let Some(gb) = set_gb {
        let _ = app.session.execute("prefs.set", json!({"values": {"mediaCache.management": "exceedsSize", "mediaCache.maxSizeGb": gb}}));
        app.ui.status = tlf!("Media cache limit set to {gb} GB (auto-cleans at 85%).", gb = gb);
        invalidate_cache_stats(ctx);
    }
}

fn show_footer(app: &mut FilmcraftApp, ui: &mut egui::Ui, ctx: &egui::Context, footer: Rect) {
    let t = app.tokens;
    let p = ui.painter();
    p.line_segment([pos2(footer.min.x, footer.min.y), pos2(footer.max.x, footer.min.y)], Stroke::new(1.0, t.separator));
    let cy = footer.center().y + 2.0;

    // Left: crisp Maku 幕 badge + Maku Editor — a FilmCraft fork by AKayEditora
    let icon_rect = Rect::from_center_size(pos2(footer.min.x + 9.0, cy), vec2(18.0, 18.0));
    crate::brand::paint_maku_icon(p, ctx, icon_rect);
    let name_end = p.text(pos2(icon_rect.max.x + 7.0, cy), Align2::LEFT_CENTER, crate::os_window::name(), Tokens::semibold(11.5), t.text).max.x;
    let sub_text = format!("· {}", tl!("a FilmCraft fork by AKayEditora"));
    let brand_end = p.text(pos2(name_end + 6.0, cy), Align2::LEFT_CENTER, sub_text, Tokens::ui(11.0), t.text_faint).max.x;

    // Right: the project links (`import.link.*`)
    let mut rx = footer.max.x;
    for (id, label, url) in crate::links::ALL.iter().rev() {
        let label = crate::i18n::t(label);
        let g = p.layout_no_wrap(label.to_string(), Tokens::ui(11.5), t.text_dim);
        let w = g.size().x + 14.0;
        let r = Rect::from_min_size(pos2(rx - w, cy - 11.0), vec2(w, 22.0));
        if r.min.x < brand_end + 12.0 {
            break;
        }
        let resp = ui.interact(r, egui::Id::unique(("imp-link", *id)), Sense::click()).on_hover_text(*url);
        app.auto.add(&format!("import.link.{}", id.trim_start_matches("help.")), r, label);
        if resp.hovered() {
            p.rect_filled(r, 4.0, t.hover);
        }
        p.galley(pos2(r.min.x + 7.0, cy - g.size().y * 0.5), g, if resp.hovered() { t.text } else { t.text_dim });
        if resp.clicked() {
            crate::links::open(app, ctx, url);
        }
        rx = r.min.x - 4.0;
    }
}
