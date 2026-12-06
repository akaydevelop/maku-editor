use std::sync::atomic::{AtomicBool, Ordering};

use super::layout::Layout;
use super::{Align2, Arc, Color32, FilmcraftApp, ItemId, Rect, Tick, Tokens, TrackItem, pos2, vec2};

/// Small bounded per-instance background pool for waveform scanning so opening a project with many
/// audio clips never spawns unbounded threads or blocks the UI thread, while resetting or closing
/// a project immediately drops queued closures (and their `Arc<MediaPool>` references).
#[cfg(not(target_arch = "wasm32"))]
struct QueuedJob {
    key: Option<super::PeakKey>,
    job: Box<dyn FnOnce() + Send>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct PoolState {
    queue: std::collections::VecDeque<QueuedJob>,
    stop: bool,
}

#[cfg(not(target_arch = "wasm32"))]
struct PoolShared {
    state: std::sync::Mutex<PoolState>,
    cv: std::sync::Condvar,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(super) struct WaveformPool {
    shared: Option<Arc<PoolShared>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl WaveformPool {
    fn ensure_started(&mut self, name: &'static str, workers: usize) -> &Arc<PoolShared> {
        self.shared.get_or_insert_with(|| {
            let shared = Arc::new(PoolShared { state: std::sync::Mutex::new(PoolState::default()), cv: std::sync::Condvar::new() });
            for i in 0..workers {
                let sh = shared.clone();
                let _ = std::thread::Builder::new().name(format!("{name}-{i}")).spawn(move || {
                    loop {
                        let job = {
                            let mut guard = sh.state.lock().unwrap_or_else(|e| e.into_inner());
                            while !guard.stop && guard.queue.is_empty() {
                                guard = sh.cv.wait(guard).unwrap_or_else(|e| e.into_inner());
                            }
                            if guard.stop {
                                break;
                            }
                            guard.queue.pop_front()
                        };
                        if let Some(QueuedJob { job, .. }) = job {
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                        }
                    }
                });
            }
            shared
        })
    }

    fn submit(&mut self, name: &'static str, workers: usize, key: Option<super::PeakKey>, front: bool, job: impl FnOnce() + Send + 'static) {
        let shared = self.ensure_started(name, workers);
        let mut replaced = Vec::new();
        {
            let mut guard = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if guard.stop {
                return;
            }
            if let Some(k) = key {
                let mut i = 0;
                while i < guard.queue.len() {
                    if guard.queue[i].key == Some(k) {
                        if let Some(old) = guard.queue.remove(i) {
                            replaced.push(old);
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            let item = QueuedJob { key, job: Box::new(job) };
            if front {
                guard.queue.push_front(item);
            } else {
                guard.queue.push_back(item);
            }
            shared.cv.notify_one();
        }
        // Drop superseded jobs (and any captured Arc<MediaPool>) outside the mutex.
        drop(replaced);
    }

    /// Purge all not-yet-started jobs so their captured `Arc<MediaPool>` / `Arc<Project>` clones
    /// are dropped immediately on project switch.
    pub(super) fn clear(&self) {
        let Some(shared) = &self.shared else { return };
        let dropped = {
            let mut guard = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut guard.queue)
        };
        drop(dropped);
    }

    /// Purge queued jobs and stop the worker threads.
    pub(super) fn shutdown(&mut self) {
        let Some(shared) = self.shared.take() else { return };
        let dropped = {
            let mut guard = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.stop = true;
            std::mem::take(&mut guard.queue)
        };
        shared.cv.notify_all();
        drop(dropped);
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for WaveformPool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(target_arch = "wasm32")]
#[derive(Default)]
pub(super) struct WaveformPool;

#[cfg(target_arch = "wasm32")]
impl WaveformPool {
    pub(super) fn clear(&self) {}
    pub(super) fn shutdown(&mut self) {}
}

const OVERVIEW_SPP: f64 = 256.0;
const OVERVIEW_SR: f64 = 48_000.0;
/// Padding on each side of the visible zoomed waveform window (2 s at 48 kHz), so small pans and
/// zooms stay inside the cached window without re-decoding.
const DETAIL_PAD_SECS: f64 = 2.0;
/// Cap on one cached high-detail PCM window (16 s at 48 kHz ≈ 3 MiB).
const DETAIL_MAX_SAMPLES: usize = 48_000 * 16;

/// High-resolution PCM samples cached for the currently visible zoomed-in range of an audio stream.
#[derive(Clone)]
pub(super) struct DetailWindow {
    /// First sample index (at `sample_rate`) stored in `samples`.
    pub(super) start: i64,
    /// Sample rate of `samples`.
    pub(super) sample_rate: f64,
    /// Mono samples (channel 0, matching `source_peaks`).
    pub(super) samples: Arc<Vec<f32>>,
    /// Sequence content key for a nested sequence, else `None`.
    pub(super) seq_key: Option<u64>,
}

impl DetailWindow {
    /// Maximum absolute amplitude over `[lo_sec, hi_sec]` when that span lies inside this window,
    /// interpolating smoothly when zoomed past one sample per pixel.
    fn peak_in(&self, lo_sec: f64, hi_sec: f64) -> Option<f32> {
        let len = self.samples.len();
        if len == 0 || self.sample_rate <= 0.0 {
            return None;
        }
        let f0 = lo_sec * self.sample_rate - self.start as f64;
        let f1 = hi_sec * self.sample_rate - self.start as f64;
        if f0 < 0.0 || f1 > len as f64 {
            return None;
        }
        if f1 - f0 < 1.0 {
            let mid = (0.5 * (f0 + f1)).clamp(0.0, (len - 1) as f64);
            let i0 = mid.floor() as usize;
            let i1 = (i0 + 1).min(len - 1);
            let frac = (mid - i0 as f64) as f32;
            let v = self.samples[i0] * (1.0 - frac) + self.samples[i1] * frac;
            return Some(v.abs());
        }
        let i0 = (f0.floor() as usize).min(len - 1);
        let i1 = (f1.ceil() as usize).clamp(i0 + 1, len);
        let mut m = 0f32;
        for &s in &self.samples[i0..i1] {
            m = m.max(s.abs());
        }
        Some(m)
    }
}

/// The height of a clip's waveform for a clip body `body_height` tall: the lower part of a tall clip,
/// under the name strip; the whole clip on a compact track (under 50 points), where a share of it
/// would be too small to read and the name is drawn over the waveform.
pub(super) fn waveform_zone_height(body_height: f32) -> f32 {
    if body_height < 50.0 { (body_height - 2.0).max(8.0) } else { (body_height * 0.42).max(8.0) }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_waveform(
    app: &mut FilmcraftApp,
    ctx: &egui::Context,
    p: &egui::Painter,
    layout: &Layout,
    placed: (Tick, Tick),
    body: Rect,
    it: &TrackItem,
    col: Color32,
) {
    let Some(peaks) = request_peaks(app, ctx, it.item, it.audio_stream) else { return };
    let pkey = (it.item, it.audio_stream);
    let zone_h = waveform_zone_height(body.height());
    let area = Rect::from_min_max(pos2(body.min.x + 1.0, body.max.y - zone_h - 1.0), pos2(body.max.x - 1.0, body.max.y - 1.0));
    let clip = p.clip_rect().intersect(area);
    if clip.width() <= 0.0 {
        return;
    }
    let key = Arc::as_ptr(&peaks) as usize;
    let peak = match app.tl.peak_max.get(&pkey) {
        Some(&(k, v)) if k == key => v,
        _ => {
            let v = peaks.iter().fold(0f32, |m, (a, b)| m.max(a.abs()).max(b.abs()));
            app.tl.peak_max.insert(pkey, (key, v));
            v
        }
    };
    let (placed_start, placed_dur) = placed;
    // Map a screen x to the clip's timeline tick in f64 (avoiding f32 precision loss on long clips).
    let tick_at = |x: f32| -> Tick {
        let elapsed = layout.tick_at(x) - placed_start;
        if placed_dur == it.duration {
            it.start + elapsed
        } else if placed_dur.0 > 0 {
            let frac = elapsed.0 as f64 / placed_dur.0 as f64;
            it.start + Tick((it.duration.0 as f64 * frac) as i64)
        } else {
            it.start
        }
    };
    let x_start = clip.min.x.floor() as i32;
    let x_end = clip.max.x.ceil() as i32;
    let vis_t0 = tick_at(x_start as f32);
    let vis_t1 = tick_at(x_end as f32);
    let vis_s0 = it.source_time_at(vis_t0).seconds();
    let vis_s1 = it.source_time_at(vis_t1).seconds();
    let (vis_lo, vis_hi) = if vis_s0 <= vis_s1 { (vis_s0, vis_s1) } else { (vis_s1, vis_s0) };
    let px_count = (x_end - x_start).max(1) as f64;
    let samples_per_px = ((vis_hi - vis_lo) * OVERVIEW_SR) / px_count;
    // Once zoomed past the 256-sample overview bucket size, pull exact PCM samples for the visible
    // range in the background so the waveform reveals fine detail instead of wide flat steps.
    let detail =
        if samples_per_px < OVERVIEW_SPP && vis_hi > vis_lo { request_detail_samples(app, ctx, it.item, it.audio_stream, vis_lo, vis_hi) } else { None };
    let gain = waveform_display_gain(peak, it.gain_db);
    let dynamic = app.ui.extras.dynamic_waveforms;
    let mut mesh = egui::Mesh::default();
    for x in x_start..x_end {
        let t0 = tick_at(x as f32);
        let t1 = tick_at(x as f32 + 1.0);
        let a = it.source_time_at(t0).seconds();
        let b = it.source_time_at(t1).seconds();
        let (lo_sec, hi_sec) = if a <= b { (a, b) } else { (b, a) };
        let mut m = detail.as_ref().and_then(|win| win.peak_in(lo_sec, hi_sec)).unwrap_or_else(|| {
            let s0 = (lo_sec * OVERVIEW_SR / OVERVIEW_SPP).max(0.0) as usize;
            let s1 = ((hi_sec * OVERVIEW_SR / OVERVIEW_SPP).max(0.0) as usize).max(s0 + 1);
            let mut m = 0f32;
            for (lo, hi) in peaks.iter().skip(s0).take(s1 - s0) {
                m = m.max(lo.abs()).max(hi.abs());
            }
            m
        });
        // as in Premiere, the waveform shows the clip's Volume
        m *= crate::panels::timeline_volume::gain_at(it, t0);
        // View ▸ Dynamic Audio Waveforms (default): logarithmic scale, −48 dB → 0, 0 dB → full;
        // off: linear amplitude
        let h = if dynamic {
            let db = 20.0 * (m * gain).max(1e-5).log10();
            ((db + 48.0) / 48.0).clamp(0.0, 1.0) * area.height()
        } else {
            (m * gain).clamp(0.0, 1.0) * area.height()
        };
        if h > 0.3 {
            mesh.add_colored_rect(Rect::from_min_max(pos2(x as f32, area.max.y - h), pos2(x as f32 + 1.0, area.max.y)), col);
        }
    }
    p.add(mesh);
    // channel label box
    let cb = Rect::from_min_size(pos2(body.min.x + 3.0, body.max.y - 11.0), vec2(8.0, 9.0));
    if body.width() > 30.0 {
        p.rect_filled(cb, 1.0, Color32::from_black_alpha(160));
        p.text(cb.center(), Align2::CENTER_CENTER, "1", Tokens::ui(7.5), Color32::from_rgb(0xd9, 0xd9, 0xd9));
    }
}

/// Request a high-detail PCM window covering `[vis_lo, vis_hi]` (source seconds) for `(item, stream)`.
/// Returns any cached window immediately (even if a background refresh for a new range is in flight).
fn request_detail_samples(app: &mut FilmcraftApp, ctx: &egui::Context, item: ItemId, stream: usize, vis_lo: f64, vis_hi: f64) -> Option<DetailWindow> {
    let is_seq = app.session.project.sequence(item).is_some();
    let pkey = if is_seq { (item, 0) } else { (item, stream) };
    let seq_key = if is_seq {
        let revision = app.session.revision;
        Some(match app.tl.seq_keys_seen.get(&item) {
            Some(&(rev, key)) if rev == revision => key,
            _ => {
                let key = sequence_audio_key(&app.session.project, item);
                app.tl.seq_keys_seen.insert(item, (revision, key));
                key
            }
        })
    } else {
        None
    };
    let have = app.tl.detail_audio.lock().unwrap_or_else(|e| e.into_inner()).get(&pkey).cloned();
    if let Some(ref win) = have
        && win.seq_key == seq_key
    {
        let s0 = (vis_lo * win.sample_rate).floor() as i64;
        let s1 = (vis_hi * win.sample_rate).ceil() as i64;
        if win.start <= s0 && win.start + win.samples.len() as i64 >= s1 {
            return have;
        }
    }
    let sr = if is_seq { app.session.project.sequence(item).map_or(48_000u32, |q| q.settings.sample_rate.max(1)) } else { 48_000u32 };
    let sr_f = sr as f64;
    let vis_span = ((vis_hi - vis_lo) * sr_f).ceil() as usize;
    if vis_span > DETAIL_MAX_SAMPLES {
        return have;
    }
    {
        let mut pend = app.tl.detail_pending.lock().unwrap_or_else(|e| e.into_inner());
        if pend.contains(&pkey) {
            return have;
        }
        pend.push(pkey);
    }
    let pad = (DETAIL_PAD_SECS * sr_f) as i64;
    let req_start = ((vis_lo * sr_f).floor() as i64 - pad).max(0);
    let req_end = (vis_hi * sr_f).ceil() as i64 + pad;
    let req_len = ((req_end - req_start).max(1) as usize).min(DETAIL_MAX_SAMPLES);
    let detail_map = app.tl.detail_audio.clone();
    let pending = app.tl.detail_pending.clone();
    let ctx = ctx.clone();
    if is_seq {
        let project = app.session.project.clone();
        let provider = app.session.media.provider(project.clone(), app.session.services.clone());
        let cancel = app.tl.peaks_cancel.clone();
        let run = move || {
            if !cancel.load(Ordering::Acquire) {
                let samples = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let seq = project.sequence(item)?;
                    let buf = filmcraft_render::audio::mix_sequence(&project, seq, req_start, req_len, &provider);
                    Some(buf.channels.into_iter().next().unwrap_or_default())
                }));
                if let Ok(Some(samples)) = samples
                    && !cancel.load(Ordering::Acquire)
                {
                    detail_map
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(pkey, DetailWindow { start: req_start, sample_rate: sr_f, samples: Arc::new(samples), seq_key });
                    ctx.request_repaint();
                }
            }
            pending.lock().unwrap_or_else(|e| e.into_inner()).retain(|i| *i != pkey);
        };
        #[cfg(not(target_arch = "wasm32"))]
        app.tl.detail_pool.submit("filmcraft-peaks-detail", 1, Some(pkey), true, run);
        #[cfg(target_arch = "wasm32")]
        run();
    } else if app.session.project.resolve_media(item).is_some() {
        // Resolve the media source on the worker thread so opening an uncached multi-GB file
        // never blocks the UI thread.
        let project = app.session.project.clone();
        let pool = app.session.media.clone();
        let services = app.session.services.clone();
        let cancel = app.tl.peaks_cancel.clone();
        let run = move || {
            if !cancel.load(Ordering::Acquire)
                && let Some(src) = pool.source_for(&project, item, &*services)
                && !cancel.load(Ordering::Acquire)
                && let Ok(buf) = src.audio_stream(stream, req_start, req_len, sr)
            {
                let samples = buf.channels.into_iter().next().unwrap_or_default();
                if !cancel.load(Ordering::Acquire) {
                    detail_map
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(pkey, DetailWindow { start: req_start, sample_rate: sr_f, samples: Arc::new(samples), seq_key: None });
                    ctx.request_repaint();
                }
            }
            pending.lock().unwrap_or_else(|e| e.into_inner()).retain(|i| *i != pkey);
        };
        #[cfg(not(target_arch = "wasm32"))]
        app.tl.detail_pool.submit("filmcraft-peaks-detail", 1, Some(pkey), true, run);
        #[cfg(target_arch = "wasm32")]
        run();
    } else {
        pending.lock().unwrap_or_else(|e| e.into_inner()).retain(|i| *i != pkey);
    }
    have
}

/// Display gain for a clip's waveform: clip gain, plus normalisation of the source to full scale
/// so quiet recordings stay readable, but by at most +12 dB, so a near-silent track (room tone at
/// −50 dBFS, a silent film's empty audio stream) does not look like a loud one.
pub(super) fn waveform_display_gain(source_peak: f32, clip_gain_db: f64) -> f32 {
    const MAX_BOOST: f32 = 3.981_072; // +12 dB
    let boost = (1.0 / source_peak.max(1e-9)).min(MAX_BOOST);
    filmcraft_render::audio::db_to_gain(clip_gain_db) * boost
}

/// A key that changes when the sound of sequence `item` does: its audio segments (clips,
/// transitions, mixer state; see `filmcraft_render::preview::audio_segments`) and its length.
fn sequence_audio_key(project: &filmcraft_project::Project, item: ItemId) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for seg in filmcraft_render::preview::audio_segments(project, item) {
        (seg.first_sample, seg.samples, seg.hash).hash(&mut h);
    }
    project.sequence(item).map(|q| (q.duration().0, q.settings.sample_rate)).hash(&mut h);
    h.finish()
}

/// Waveform peaks of a nested sequence's mix, in the same form as a media item's (min, max per
/// 256 samples at 48 kHz). They are mixed in the background, and again whenever the sequence's
/// sound changes; until the new ones are ready the old ones stay on show.
fn request_sequence_peaks(app: &mut FilmcraftApp, ctx: &egui::Context, item: ItemId) -> Option<Arc<Vec<(f32, f32)>>> {
    let revision = app.session.revision;
    let key = match app.tl.seq_keys_seen.get(&item) {
        Some(&(rev, key)) if rev == revision => key,
        _ => {
            let key = sequence_audio_key(&app.session.project, item);
            app.tl.seq_keys_seen.insert(item, (revision, key));
            key
        }
    };
    let pkey = (item, 0);
    let have = app.tl.peaks.lock().unwrap_or_else(|e| e.into_inner()).get(&pkey).cloned();
    let current = app.tl.seq_peak_keys.lock().unwrap_or_else(|e| e.into_inner()).get(&item) == Some(&key);
    if current && have.is_some() {
        return have;
    }
    {
        let mut pend = app.tl.seq_peaks_pending.lock().unwrap_or_else(|e| e.into_inner());
        if pend.get(&item) == Some(&key) {
            return have;
        }
        pend.insert(item, key);
    }
    let item_cancel = Arc::new(AtomicBool::new(false));
    if let Some(prev) = app.tl.seq_peak_cancels.insert(item, item_cancel.clone()) {
        prev.store(true, Ordering::Release);
    }
    let (peaks, keys, pending) = (app.tl.peaks.clone(), app.tl.seq_peak_keys.clone(), app.tl.seq_peaks_pending.clone());
    let project = app.session.project.clone();
    let provider = app.session.media.provider(project.clone(), app.session.services.clone());
    let cancel = app.tl.peaks_cancel.clone();
    let ctx = ctx.clone();
    let run = move || {
        let cancelled = || cancel.load(Ordering::Acquire) || item_cancel.load(Ordering::Acquire);
        // a panic in the mix must not take the app down with it, nor leave the item pending for good
        let mixed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let seq = project.sequence(item)?;
            let sr = seq.settings.sample_rate.max(1);
            // one peak per 256 samples at 48 kHz, whatever the sequence's own rate
            let bucket = ((256u64 * sr as u64) / 48_000).max(1) as usize;
            let total = seq.duration().to_units_floor(sr as i64).max(0).min(MAX_PEAKS.saturating_mul(bucket) as i64) as usize;
            // ~0.67 s chunks so editing a nest or switching projects aborts the obsolete mix promptly
            let chunk = (bucket * 125).max(1);
            let mut out = Vec::with_capacity((total / bucket + 1).min(INITIAL_PEAKS));
            let mut s = 0usize;
            while s < total {
                if cancelled() {
                    return None;
                }
                let n = chunk.min(total - s);
                let buf = filmcraft_render::audio::mix_sequence(&project, seq, s as i64, n, &provider);
                let ch = buf.channels.first()?;
                for c in ch.chunks(bucket) {
                    let (lo, hi) = c.iter().fold((0f32, 0f32), |(l, h), v| (l.min(*v), h.max(*v)));
                    out.push((lo, hi));
                }
                s += n;
            }
            Some(out)
        }));
        if let Ok(Some(out)) = mixed
            && !cancelled()
        {
            peaks.lock().unwrap_or_else(|e| e.into_inner()).insert(pkey, Arc::new(out));
            keys.lock().unwrap_or_else(|e| e.into_inner()).insert(item, key);
            ctx.request_repaint();
        }
        let mut pend = pending.lock().unwrap_or_else(|e| e.into_inner());
        if pend.get(&item) == Some(&key) {
            pend.remove(&item);
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    app.tl.peak_pool.submit("filmcraft-peaks", 2, Some(pkey), true, run);
    #[cfg(target_arch = "wasm32")]
    run();
    have
}

/// Most peaks one waveform keeps (16 Mi pairs, 128 MiB: over 24 hours of audio), and how many it
/// reserves up front. The length comes from the project or the file's header, so it must not
/// size an allocation.
const MAX_PEAKS: usize = 1 << 24;
const INITIAL_PEAKS: usize = 1 << 16;

/// Min/max peaks (one per 256 samples at 48 kHz) of audio stream `stream` of `src`, `dur` long.
#[cfg(test)]
pub(super) fn source_peaks(src: &dyn filmcraft_media::MediaSource, stream: usize, dur: Tick) -> Vec<(f32, f32)> {
    source_peaks_cancelable(src, stream, dur, None).unwrap_or_default()
}

fn source_peaks_cancelable(src: &dyn filmcraft_media::MediaSource, stream: usize, dur: Tick, cancel: Option<&AtomicBool>) -> Option<Vec<(f32, f32)>> {
    let sr = 48_000u32;
    // clamp in i64 before narrowing, and saturate so the limit itself fits a 32-bit usize
    let total = dur.to_units_floor(sr as i64).max(0).min(MAX_PEAKS.saturating_mul(256) as i64) as usize;
    let mut out = Vec::with_capacity((total / 256 + 1).min(INITIAL_PEAKS));
    let chunk = 48_000 * 2;
    let mut s = 0usize;
    while s < total {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            return None;
        }
        let n = chunk.min(total - s);
        match src.audio_stream(stream, s as i64, n, sr) {
            Ok(buf) => {
                let ch = buf.channels.first().cloned().unwrap_or_default();
                for c in ch.chunks(256) {
                    let (lo, hi) = c.iter().fold((0f32, 0f32), |(l, h), v| (l.min(*v), h.max(*v)));
                    out.push((lo, hi));
                }
            }
            Err(_) => break,
        }
        s += n;
    }
    Some(out)
}

#[cfg(any(test, not(target_arch = "wasm32")))]
const PEAKS_CACHE_MAGIC: &[u8; 8] = b"FCPEAK01";

#[cfg(any(test, not(target_arch = "wasm32")))]
fn encode_peaks(peaks: &[(f32, f32)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + peaks.len() * 8);
    out.extend_from_slice(PEAKS_CACHE_MAGIC);
    out.extend_from_slice(&(peaks.len() as u64).to_le_bytes());
    for &(lo, hi) in peaks {
        out.extend_from_slice(&lo.to_le_bytes());
        out.extend_from_slice(&hi.to_le_bytes());
    }
    out
}

#[cfg(any(test, not(target_arch = "wasm32")))]
fn decode_peaks(data: &[u8]) -> Option<Vec<(f32, f32)>> {
    if data.len() < 16 || data.get(..8) != Some(PEAKS_CACHE_MAGIC.as_slice()) {
        return None;
    }
    let count_bytes: [u8; 8] = data.get(8..16)?.try_into().ok()?;
    let count = usize::try_from(u64::from_le_bytes(count_bytes)).ok()?;
    if count > MAX_PEAKS || 16usize.checked_add(count.checked_mul(8)?) != Some(data.len()) {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for chunk in data[16..].as_chunks::<8>().0 {
        let lo = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let hi = f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        if !lo.is_finite() || !hi.is_finite() {
            return None;
        }
        out.push((lo, hi));
    }
    Some(out)
}

#[cfg(not(target_arch = "wasm32"))]
fn peaks_cache_key(project: &filmcraft_project::Project, pool: &filmcraft_engine::MediaPool, item: ItemId, stream: usize) -> Option<String> {
    let (_, media, _) = project.resolve_media(item)?;
    if media.offline {
        return None;
    }
    let filmcraft_project::MediaRef::File { path } = &media.media else { return None };
    let file = pool.follow(path).ok()?;
    let (size, fp) = filmcraft_media::disk_cache::file_fingerprint(std::path::Path::new(&file))?;
    Some(format!("peaks-{size:016x}-{fp:016x}-s{stream}.fcpeaks"))
}

/// Waveform peaks of audio stream `stream` of `item` (a clip's `audio_stream`).
/// Never resolves media on the UI thread: an uncached file (such as a multi-GB MKV) is opened
/// and scanned on the bounded waveform worker pool, then repaints once peaks are ready.
pub(crate) fn request_peaks(app: &mut FilmcraftApp, ctx: &egui::Context, item: ItemId, stream: usize) -> Option<Arc<Vec<(f32, f32)>>> {
    if app.session.project.sequence(item).is_some() {
        return request_sequence_peaks(app, ctx, item);
    }
    let pkey = (item, stream);
    if let Some(p) = app.tl.peaks.lock().unwrap_or_else(|e| e.into_inner()).get(&pkey) {
        return Some(p.clone());
    }
    app.session.project.resolve_media(item)?;
    {
        let mut pend = app.tl.peaks_pending.lock().unwrap_or_else(|e| e.into_inner());
        if pend.contains(&pkey) {
            return None;
        }
        pend.push(pkey);
    }
    let project = app.session.project.clone();
    let pool = app.session.media.clone();
    let services = app.session.services.clone();
    let peaks = app.tl.peaks.clone();
    let pending = app.tl.peaks_pending.clone();
    let cancel = app.tl.peaks_cancel.clone();
    let ctx = ctx.clone();
    let run = move || {
        if !cancel.load(Ordering::Acquire) {
            #[cfg(not(target_arch = "wasm32"))]
            let cache_key = peaks_cache_key(&project, &pool, item, stream);
            #[cfg(not(target_arch = "wasm32"))]
            if !cancel.load(Ordering::Acquire)
                && let Some(ref key) = cache_key
                && let Some(raw) = filmcraft_media::disk_cache::read_entry("Waveforms", key)
                && let Some(cached) = decode_peaks(&raw)
            {
                if !cancel.load(Ordering::Acquire) {
                    peaks.lock().unwrap_or_else(|e| e.into_inner()).insert(pkey, Arc::new(cached));
                    ctx.request_repaint();
                }
                pending.lock().unwrap_or_else(|e| e.into_inner()).retain(|i| *i != pkey);
                return;
            }
            if !cancel.load(Ordering::Acquire)
                && let Some(src) = pool.source_for(&project, item, &*services)
                && !cancel.load(Ordering::Acquire)
            {
                let dur = src.info().duration;
                if let Some(out) = source_peaks_cancelable(&*src, stream, dur, Some(&cancel))
                    && !cancel.load(Ordering::Acquire)
                {
                    #[cfg(not(target_arch = "wasm32"))]
                    if let Some(ref key) = cache_key
                        && !out.is_empty()
                    {
                        let encoded = encode_peaks(&out);
                        let _ = filmcraft_media::disk_cache::write_entry("Waveforms", key, &encoded);
                    }
                    peaks.lock().unwrap_or_else(|e| e.into_inner()).insert(pkey, Arc::new(out));
                    ctx.request_repaint();
                }
            }
        }
        pending.lock().unwrap_or_else(|e| e.into_inner()).retain(|i| *i != pkey);
    };
    #[cfg(not(target_arch = "wasm32"))]
    app.tl.peak_pool.submit("filmcraft-peaks", 2, Some(pkey), false, run);
    #[cfg(target_arch = "wasm32")]
    run();
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_media::Generator;
    use filmcraft_media::generators::GeneratorSource;
    use filmcraft_time::FrameRate;

    #[test]
    fn a_source_claiming_an_absurd_duration_does_not_size_the_peak_buffer() {
        // a color matte has no audio, so the read stops at once; the duration is what must not allocate
        let src = GeneratorSource::new(Generator::ColorMatte { color: [0.0; 4] }, 16, 16, FrameRate::FPS_24, Tick(i64::MAX / 8));
        assert!(source_peaks(&src, 0, Tick(i64::MAX / 8)).len() <= MAX_PEAKS);
    }

    #[test]
    fn detail_window_resolves_individual_samples_inside_one_overview_bucket() {
        // 256 samples inside a single overview bucket: quiet except for one short transient at sample 100..110.
        let mut samples = vec![0.05f32; 256];
        for s in &mut samples[100..110] {
            *s = 0.9;
        }
        let win = DetailWindow { start: 0, sample_rate: 48_000.0, samples: Arc::new(samples), seq_key: None };
        // Before the transient, detail shows the quiet level rather than the 256-sample bucket peak (0.9).
        let quiet = win.peak_in(10.0 / 48_000.0, 20.0 / 48_000.0).unwrap();
        let spike = win.peak_in(100.0 / 48_000.0, 110.0 / 48_000.0).unwrap();
        assert!((quiet - 0.05).abs() < 1e-4, "quiet={quiet}");
        assert!((spike - 0.9).abs() < 1e-4, "spike={spike}");
        // Sub-sample zoom interpolates cleanly inside the window and returns None outside it.
        let sub = win.peak_in(105.1 / 48_000.0, 105.5 / 48_000.0).unwrap();
        assert!((sub - 0.9).abs() < 1e-4, "sub={sub}");
        assert!(win.peak_in(300.0 / 48_000.0, 310.0 / 48_000.0).is_none());
    }

    #[test]
    fn waveform_peak_cache_round_trips_and_rejects_corrupt_data() {
        let sample = vec![(-0.75, 0.8), (-0.1, 0.2), (0.0, 0.0)];
        let bytes = encode_peaks(&sample);
        assert_eq!(decode_peaks(&bytes), Some(sample));
        assert!(decode_peaks(&bytes[..bytes.len() - 1]).is_none());
        let mut bad_magic = bytes.clone();
        bad_magic[0] = b'X';
        assert!(decode_peaks(&bad_magic).is_none());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn waveform_pool_clear_releases_queued_handles_while_worker_is_busy() {
        let mut pool = WaveformPool::default();
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        pool.submit("test-peaks", 1, None, false, move || {
            let _ = started_tx.send(());
            let _ = release_rx.recv_timeout(std::time::Duration::from_secs(5));
        });
        started_rx.recv_timeout(std::time::Duration::from_secs(5)).expect("worker started");

        // Enqueue jobs holding a strong Arc (just like Arc<MediaPool>) behind the busy worker.
        let held = Arc::new(());
        let weak = Arc::downgrade(&held);
        for i in 1..=6u64 {
            let h = held.clone();
            pool.submit("test-peaks", 1, Some((ItemId(i), 0)), false, move || {
                let _keep = h;
            });
        }
        drop(held);
        assert_eq!(weak.strong_count(), 6);

        // Clearing the pool on project switch must release every queued Arc immediately, even
        // while the active worker is still busy.
        pool.clear();
        assert_eq!(weak.strong_count(), 0, "queued closures must be dropped immediately by clear()");

        let _ = release_tx.send(());
        let shared = Arc::downgrade(pool.shared.as_ref().unwrap());
        drop(pool);
        let t0 = std::time::Instant::now();
        while shared.strong_count() > 0 && t0.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(shared.strong_count(), 0, "dropping WaveformPool stops its worker thread");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn waveform_pool_front_priority_and_key_dedup_preempt_stale_jobs() {
        let mut pool = WaveformPool::default();
        let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        pool.submit("test-peaks-prio", 1, None, false, move || {
            let _ = started_tx.send(());
            let _ = release_rx.recv_timeout(std::time::Duration::from_secs(5));
        });
        started_rx.recv_timeout(std::time::Duration::from_secs(5)).expect("worker started");

        let order = Arc::new(std::sync::Mutex::new(Vec::<&'static str>::new()));
        let o1 = order.clone();
        pool.submit("test-peaks-prio", 1, Some((ItemId(1), 0)), false, move || o1.lock().unwrap().push("clip"));
        let o2 = order.clone();
        pool.submit("test-peaks-prio", 1, Some((ItemId(2), 0)), true, move || o2.lock().unwrap().push("nest-old"));
        let o3 = order.clone();
        pool.submit("test-peaks-prio", 1, Some((ItemId(2), 0)), true, move || o3.lock().unwrap().push("nest-new"));

        let _ = release_tx.send(());
        let t0 = std::time::Instant::now();
        while order.lock().unwrap().len() < 2 && t0.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(*order.lock().unwrap(), vec!["nest-new", "clip"]);
    }
}
