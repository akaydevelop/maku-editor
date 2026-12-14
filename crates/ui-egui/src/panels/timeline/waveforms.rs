use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use craft::host::queue::{JobQueue, Priority, QueueOptions};
use craft::host::{Host, Wake};
use craft::timeline::ui::ClipFace;
use craft::ui::primitives::ContentPainterCx;
use egui::{Align2, Color32, FontId, Rect, Shape, pos2, vec2};

use filmcraft_project::{ClipId, TrackItem};
use filmcraft_time::Tick;

use super::{FilmcraftApp, ItemId, PeakKey};

const OVERVIEW_SPP: f64 = 256.0;
const OVERVIEW_SR: f64 = 48_000.0;
/// Padding on each side of the visible zoomed waveform window (2 s at 48 kHz), so small pans and
/// zooms stay inside the cached window without re-decoding.
const DETAIL_PAD_SECS: f64 = 2.0;
/// Cap on one cached high-detail PCM window (16 s at 48 kHz ≈ 3 MiB).
const DETAIL_MAX_SAMPLES: usize = 48_000 * 16;
/// Max concurrent cached detail windows across clips (prevents unbounded RAM while letting
/// adjacent jump-cut clips of the same media keep their own windows without thrashing).
const MAX_DETAIL_WINDOWS: usize = 32;

type DetailKey = (ItemId, usize, ClipId);

/// High-resolution PCM samples cached for the currently visible zoomed-in range of an audio clip.
#[derive(Clone)]
pub(super) struct DetailWindow {
    /// First sample index (at `sample_rate`) stored in `samples`.
    start: i64,
    /// Exclusive end sample index that was requested (may exceed `start + samples.len()` at EOF so
    /// short reads near the end of a file don't trigger endless re-decodes).
    req_end: i64,
    /// Sample rate of `samples`.
    sample_rate: f64,
    /// Mono samples (channel 0, matching `source_peaks`).
    samples: Arc<Vec<f32>>,
    /// Sequence content key for a nested sequence, else `None`.
    seq_key: Option<u64>,
}

impl DetailWindow {
    /// Whether this window covers `[lo_sec, hi_sec]` for `seq_key`.
    fn covers(&self, lo_sec: f64, hi_sec: f64, seq_key: Option<u64>) -> bool {
        if self.seq_key != seq_key || self.sample_rate <= 0.0 || self.req_end <= self.start {
            return false;
        }
        let s0 = (lo_sec * self.sample_rate).floor() as i64;
        let s1 = (hi_sec * self.sample_rate).ceil() as i64;
        self.start <= s0 && self.req_end >= s1
    }

    /// Maximum absolute amplitude over `[lo_sec, hi_sec]` when that span lies inside this window,
    /// interpolating smoothly when zoomed past one sample per pixel.
    fn peak_in(&self, lo_sec: f64, hi_sec: f64) -> Option<f32> {
        if self.sample_rate <= 0.0 || self.req_end <= self.start {
            return None;
        }
        let f0 = lo_sec * self.sample_rate - self.start as f64;
        let f1 = hi_sec * self.sample_rate - self.start as f64;
        let span = (self.req_end - self.start) as f64;
        if f0 < 0.0 || f1 > span {
            return None;
        }
        let len = self.samples.len();
        if len == 0 || f0 >= len as f64 {
            return Some(0.0);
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

/// A job queue on the context host's job runner, built by the pump (`ready`) because the painter, which only submits
/// through `&self`, has no `&mut` to build it with. A job repaints through its own [`Repaint`], so no context is kept.
pub(super) struct Lane<K, R> {
    queue: OnceLock<JobQueue<K, R>>,
}

impl<K, R> Default for Lane<K, R> {
    fn default() -> Self {
        Lane { queue: OnceLock::new() }
    }
}

/// Repaints its context when a job drops it, which the job does as it ends.
pub(super) struct Repaint(egui::Context);

impl Repaint {
    /// A guard that repaints `ctx`.
    pub(super) fn of(ctx: &egui::Context) -> Self {
        Repaint(ctx.clone())
    }
}

impl Drop for Repaint {
    fn drop(&mut self) {
        self.0.request_repaint();
    }
}

impl<K: Clone + Eq + std::hash::Hash + Send + 'static, R: Send + 'static> Lane<K, R> {
    /// The queue, built now from the host of `ctx` if it was not; `None` while the context has no host.
    pub(super) fn ready(&self, ctx: &egui::Context) -> Option<&JobQueue<K, R>> {
        if let Some(queue) = self.queue.get() {
            return Some(queue);
        }
        let host = Host::try_of_ctx(ctx)?;
        Some(self.queue.get_or_init(|| JobQueue::new(host.jobs_shared().clone(), Wake::new(|| {}), QueueOptions::default())))
    }

    /// The queue, once a pump has built it.
    pub(super) fn existing(&self) -> Option<&JobQueue<K, R>> {
        self.queue.get()
    }

    /// Whether nothing waits, runs or has finished unread.
    pub(super) fn idle(&self) -> bool {
        self.existing().is_none_or(|q| {
            let c = q.counts();
            c.queued + c.running + c.finished == 0
        })
    }
}

/// One cached peak list with the largest peak in it, found once when the list arrives: scanning the whole list per clip
/// per frame cost more than drawing.
pub(super) struct Peaks {
    list: Arc<Vec<(f32, f32)>>,
    max: f32,
}

/// What a peak job made. `from` is the content key of a nested sequence's sound the list was mixed from.
struct Made {
    list: Vec<(f32, f32)>,
    from: Option<u64>,
}

/// On-disk header magic for cached `.fcpeaks` waveform files.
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

/// The cached waveform peaks of the Timeline's clips.
#[derive(Default)]
pub struct PeakCache {
    shown: HashMap<PeakKey, Peaks>,
    /// The content key each nested sequence's shown peaks were mixed from.
    made_from: HashMap<ItemId, u64>,
    /// The content key of each nested sequence's sound, with the session revision it was worked out for: working it
    /// out walks the whole sequence, so it is kept until the revision changes.
    seen: Mutex<HashMap<ItemId, (u64, u64)>>,
    lane: Lane<PeakKey, Option<Made>>,
    /// Mod: high-resolution PCM windows cached per `(item, stream, clip)` when zoomed past 256 samples/px,
    /// paired with a monotonic stamp for bounded eviction.
    detail_shown: HashMap<DetailKey, (u64, DetailWindow)>,
    detail_clock: u64,
    detail_lane: Lane<DetailKey, Option<DetailWindow>>,
    /// Incremented whenever new overview peaks or high-detail PCM windows arrive, so the Timeline replay
    /// cache invalidates immediately on arrival.
    revision: u64,
}

impl PeakCache {
    /// Mod: whether an overview or detail peak job waits, runs or has finished unread (`replay` then draws in full).
    pub(super) fn busy(&self) -> bool {
        !self.lane.idle() || !self.detail_lane.idle()
    }

    /// Mod: monotonic counter bumped whenever newly decoded peaks or detail samples land in the cache.
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    /// The cached peak list of `key`.
    pub fn get(&self, key: PeakKey) -> Option<Arc<Vec<(f32, f32)>>> {
        self.shown.get(&key).map(|p| p.list.clone())
    }

    /// Drops one item's peaks, and the jobs still making them: those waiting or running, and those that finished but
    /// were not taken yet, which the next pump would otherwise put back on show.
    pub fn forget(&mut self, item: ItemId) {
        let PeakCache { shown, made_from, seen, lane, detail_shown, detail_clock, detail_lane, revision } = self;
        if let Some(queue) = lane.existing() {
            queue.reprioritize(|key, priority| (key.0 != item).then_some(priority));
            while let Some(done) = queue.try_recv() {
                if done.key.0 != item {
                    take(shown, made_from, revision, done.key, done.result);
                }
            }
        }
        if let Some(queue) = detail_lane.existing() {
            queue.reprioritize(|key, priority| (key.0 != item).then_some(priority));
            while let Some(done) = queue.try_recv() {
                if done.key.0 != item {
                    take_detail(detail_shown, detail_clock, revision, done.key, done.result);
                }
            }
        }
        shown.retain(|key, _| key.0 != item);
        detail_shown.retain(|key, _| key.0 != item);
        made_from.remove(&item);
        seen.get_mut().unwrap_or_else(|e| e.into_inner()).remove(&item);
        *revision = revision.wrapping_add(1);
    }

    /// Drops every cached peak list. Jobs still running finish into the dropped queue and are discarded.
    pub fn clear(&mut self) {
        *self = PeakCache::default();
    }

    /// The peaks of audio stream `stream` of `item`, submitting the job that makes them when none shows or runs. `ctx`
    /// is what a finished job wakes.
    pub(super) fn request(&self, app: &FilmcraftApp, ctx: Option<&egui::Context>, item: ItemId, stream: usize) -> Option<Arc<Vec<(f32, f32)>>> {
        self.peaks_for(app, ctx, item, stream).map(|p| p.list.clone())
    }

    /// [`request`](Self::request) with the list's largest peak, for the painter.
    pub(super) fn peaks_for(&self, app: &FilmcraftApp, ctx: Option<&egui::Context>, item: ItemId, stream: usize) -> Option<&Peaks> {
        if app.session.project.sequence(item).is_some() {
            return self.request_sequence(app, ctx, item);
        }
        let key = (item, stream);
        if let Some(p) = self.shown.get(&key) {
            return Some(p);
        }
        let queue = self.lane.existing()?;
        if queue.contains(&key) {
            return None;
        }
        // No source: try again on a later pass instead of leaving the item pending forever.
        let src = app.session.source(item)?;
        let dur = src.info().duration;
        #[cfg(not(target_arch = "wasm32"))]
        let cache_key = peaks_cache_key(&app.session.project, &app.session.media, item, stream);
        let wake = ctx.map(Repaint::of);
        queue.submit(key, Priority::VISIBLE, move |_| {
            let _wake = wake;
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(ref key) = cache_key
                && let Some(raw) = filmcraft_media::disk_cache::read_entry("Waveforms", key)
                && let Some(cached) = decode_peaks(&raw)
            {
                return Some(Made { list: cached, from: None });
            }
            let list = source_peaks(&*src, stream, dur);
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(ref key) = cache_key
                && !list.is_empty()
            {
                let encoded = encode_peaks(&list);
                let _ = filmcraft_media::disk_cache::write_entry("Waveforms", key, &encoded);
            }
            Some(Made { list, from: None })
        });
        None
    }

    /// Peaks of a nested sequence's mix, in the same form as a media item's. They are mixed in the background, and again
    /// whenever the sequence's sound changes; until the new ones are ready the old ones stay on show.
    fn request_sequence(&self, app: &FilmcraftApp, ctx: Option<&egui::Context>, item: ItemId) -> Option<&Peaks> {
        let revision = app.session.revision;
        let content = {
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            match seen.get(&item) {
                Some(&(rev, key)) if rev == revision => key,
                _ => {
                    let key = sequence_audio_key(&app.session.project, item);
                    seen.insert(item, (revision, key));
                    key
                }
            }
        };
        let key = (item, 0);
        let have = self.shown.get(&key);
        if have.is_some() && self.made_from.get(&item) == Some(&content) {
            return have;
        }
        let Some(queue) = self.lane.existing() else { return have };
        if queue.contains(&key) {
            return have;
        }
        let project = app.session.project.clone();
        let provider = app.session.media.provider(project.clone(), app.session.services.clone());
        let wake = ctx.map(Repaint::of);
        queue.submit(key, Priority::VISIBLE, move |_| {
            let _wake = wake;
            let seq = project.sequence(item)?;
            let sr = seq.settings.sample_rate.max(1);
            let samples = seq.duration().to_units_floor(i64::from(sr)).max(0);
            let list = grid_peaks(sr, samples, |start, n| {
                let buf = filmcraft_render::audio::mix_sequence(&project, seq, start, n, &provider);
                buf.channels.into_iter().next()
            })?;
            Some(Made { list, from: Some(content) })
        });
        have
    }

    /// Mod: returns a cached high-detail PCM window covering `[vis_lo, vis_hi]` (source seconds)
    /// for `(item, stream, clip)`, or schedules a background decode on `detail_lane` while keeping
    /// any overlapping cached window visible so zoomed-in waveforms never blink or show flat stairs.
    pub(super) fn detail_for(
        &self,
        app: &FilmcraftApp,
        ctx: Option<&egui::Context>,
        item: ItemId,
        stream: usize,
        clip: ClipId,
        vis_lo: f64,
        vis_hi: f64,
    ) -> Option<&DetailWindow> {
        let is_seq = app.session.project.sequence(item).is_some();
        let effective_stream = if is_seq { 0 } else { stream };
        let seq_key = if is_seq {
            let revision = app.session.revision;
            let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
            Some(match seen.get(&item) {
                Some(&(rev, key)) if rev == revision => key,
                _ => {
                    let key = sequence_audio_key(&app.session.project, item);
                    seen.insert(item, (revision, key));
                    key
                }
            })
        } else {
            None
        };
        let key: DetailKey = (item, effective_stream, clip);
        let own = self.detail_shown.get(&key).map(|(_, w)| w);
        if let Some(win) = own
            && win.covers(vis_lo, vis_hi, seq_key)
        {
            return Some(win);
        }
        // Adjacent clips split from the same media often share a contiguous time range: reuse any
        // already-cached window for `(item, effective_stream)` that covers `[vis_lo, vis_hi]`.
        if let Some((_, win)) = self
            .detail_shown
            .iter()
            .find(|((it, st, _), (_, w))| *it == item && *st == effective_stream && w.covers(vis_lo, vis_hi, seq_key))
            .map(|(_, entry)| entry)
        {
            return Some(win);
        }
        let sr = if is_seq { app.session.project.sequence(item).map_or(48_000u32, |q| q.settings.sample_rate.max(1)) } else { 48_000u32 };
        let sr_f = f64::from(sr);
        let vis_span = ((vis_hi - vis_lo) * sr_f).ceil().max(0.0) as usize;
        if vis_span > DETAIL_MAX_SAMPLES {
            return own;
        }
        let Some(queue) = self.detail_lane.existing() else { return own };
        if queue.contains(&key) {
            return own;
        }
        let pad = (DETAIL_PAD_SECS * sr_f) as i64;
        let req_start = ((vis_lo * sr_f).floor() as i64 - pad).max(0);
        let req_end = (vis_hi * sr_f).ceil() as i64 + pad;
        let req_len = ((req_end - req_start).max(1) as usize).min(DETAIL_MAX_SAMPLES);
        let covered_end = req_start + req_len as i64;
        let wake = ctx.map(Repaint::of);
        if is_seq {
            let project = app.session.project.clone();
            let provider = app.session.media.provider(project.clone(), app.session.services.clone());
            queue.submit(key, Priority::VISIBLE, move |_| {
                let _wake = wake;
                let seq = project.sequence(item)?;
                let buf = filmcraft_render::audio::mix_sequence(&project, seq, req_start, req_len, &provider);
                let samples = buf.channels.into_iter().next().unwrap_or_default();
                Some(DetailWindow { start: req_start, req_end: covered_end, sample_rate: sr_f, samples: Arc::new(samples), seq_key })
            });
        } else if let Some(src) = app.session.source(item) {
            queue.submit(key, Priority::VISIBLE, move |_| {
                let _wake = wake;
                let buf = src.audio_stream(stream, req_start, req_len, sr).ok()?;
                let samples = buf.channels.into_iter().next().unwrap_or_default();
                Some(DetailWindow { start: req_start, req_end: covered_end, sample_rate: sr_f, samples: Arc::new(samples), seq_key: None })
            });
        }
        own
    }
}

/// Takes the finished peak and detail-waveform jobs into the cache; once per pass before the Timeline is shown (`clips::pump`).
pub(super) fn pump_peaks(app: &mut FilmcraftApp, ctx: &egui::Context) {
    let PeakCache { shown, made_from, lane, detail_shown, detail_clock, detail_lane, revision, .. } = &mut app.tl.peaks;
    if let Some(queue) = lane.ready(ctx) {
        // without threads (wasm32) the queue runs nothing by itself: one job a pass
        #[cfg(target_arch = "wasm32")]
        queue.run_inline(1);
        while let Some(done) = queue.try_recv() {
            take(shown, made_from, revision, done.key, done.result);
        }
    }
    if let Some(queue) = detail_lane.ready(ctx) {
        #[cfg(target_arch = "wasm32")]
        queue.run_inline(1);
        while let Some(done) = queue.try_recv() {
            take_detail(detail_shown, detail_clock, revision, done.key, done.result);
        }
    }
}

/// Puts a finished peak job's list on show.
fn take(shown: &mut HashMap<PeakKey, Peaks>, made_from: &mut HashMap<ItemId, u64>, revision: &mut u64, key: PeakKey, made: Option<Made>) {
    let Some(made) = made else { return };
    let max = made.list.iter().fold(0f32, |m, (a, b)| m.max(a.abs()).max(b.abs()));
    shown.insert(key, Peaks { list: Arc::new(made.list), max });
    if let Some(from) = made.from {
        made_from.insert(key.0, from);
    }
    *revision = revision.wrapping_add(1);
}

/// Puts a finished high-detail PCM window into the bounded detail cache.
fn take_detail(
    detail_shown: &mut HashMap<DetailKey, (u64, DetailWindow)>,
    detail_clock: &mut u64,
    revision: &mut u64,
    key: DetailKey,
    win: Option<DetailWindow>,
) {
    let Some(win) = win else { return };
    *detail_clock = detail_clock.wrapping_add(1);
    detail_shown.insert(key, (*detail_clock, win));
    while detail_shown.len() > MAX_DETAIL_WINDOWS {
        if let Some(oldest) = detail_shown.iter().min_by_key(|(_, (stamp, _))| *stamp).map(|(&k, _)| k) {
            detail_shown.remove(&oldest);
        } else {
            break;
        }
    }
    *revision = revision.wrapping_add(1);
}

/// Paints the waveform of `it` in the picture of `face`, inside `visible`: the lower part of the clip under the name
/// band, rectified, one column a point. As in Premiere it shows the clip's Volume. `dynamic` is View ▸ Dynamic Audio
/// Waveforms: a logarithmic scale (−48 dB to 0, 0 dB full) instead of the linear one.
/// Mod: when zoomed past the 256-sample overview bucket size, pulls exact 48 kHz PCM samples for the visible range
/// in the background so the waveform shows fine detail instead of wide flat steps.
pub(super) fn paint(app: &FilmcraftApp, cx: &ContentPainterCx<'_>, face: &ClipFace, visible: Rect, it: &TrackItem, peaks: &Peaks, dynamic: bool) {
    let body = face.picture;
    let area = Rect::from_min_max(pos2(body.min.x + 1.0, body.min.y), pos2(body.max.x - 1.0, body.max.y - 1.0));
    let shown = visible.intersect(area);
    if shown.width() <= 0.0 || shown.height() <= 0.0 {
        return;
    }
    let fill = face.fill.0;
    let col = Color32::from_rgb(fill.r() / 2, fill.g() / 2, fill.b() / 2);
    let gain = waveform_display_gain(peaks.max, it.gain_db);
    let volume = crate::panels::timeline_volume::waveform_gain(it);
    let mut mesh = egui::Mesh::default();
    let dur_px = f64::from(body.width()).max(1.0);
    let body_min_x = f64::from(body.min.x);
    let tick_at = |x: f64| -> Tick {
        let frac = (x - body_min_x) / dur_px;
        it.start + Tick((it.duration.0 as f64 * frac) as i64)
    };
    let x_start = shown.min.x.floor() as i32;
    let x_end = shown.max.x.ceil() as i32;
    let vis_s0 = it.source_time_at(tick_at(f64::from(x_start))).seconds();
    let vis_s1 = it.source_time_at(tick_at(f64::from(x_end))).seconds();
    let (vis_lo, vis_hi) = if vis_s0 <= vis_s1 { (vis_s0, vis_s1) } else { (vis_s1, vis_s0) };
    let px_count = (x_end - x_start).max(1) as f64;
    let samples_per_px = ((vis_hi - vis_lo) * OVERVIEW_SR) / px_count;
    let detail = if samples_per_px < OVERVIEW_SPP && vis_hi > vis_lo {
        app.tl.peaks.detail_for(app, Some(cx.painter.ctx()), it.item, it.audio_stream, it.id, vis_lo, vis_hi)
    } else {
        None
    };
    for x in x_start..x_end {
        let t0 = tick_at(f64::from(x));
        let t1 = tick_at(f64::from(x) + 1.0);
        let a = it.source_time_at(t0).seconds();
        let b = it.source_time_at(t1).seconds();
        let (lo_sec, hi_sec) = if a <= b { (a, b) } else { (b, a) };
        let mut m = detail.as_ref().and_then(|win| win.peak_in(lo_sec, hi_sec)).unwrap_or_else(|| {
            let s0 = (lo_sec * OVERVIEW_SR / OVERVIEW_SPP).max(0.0) as usize;
            let s1 = ((hi_sec * OVERVIEW_SR / OVERVIEW_SPP).max(0.0) as usize).max(s0 + 1);
            let mut m = 0f32;
            for (lo, hi) in peaks.list.iter().skip(s0).take(s1 - s0) {
                m = m.max(lo.abs()).max(hi.abs());
            }
            m
        });
        m *= volume(t0);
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
    cx.data_shapes([Shape::from(mesh)]);
    // channel label box
    let cb = Rect::from_min_size(pos2(body.min.x + 3.0, body.max.y - 11.0), vec2(8.0, 9.0));
    if body.width() > 30.0 {
        cx.data_shapes([Shape::rect_filled(cb, 1.0, Color32::from_black_alpha(160))]);
        cx.painter.text(cb.center(), Align2::CENTER_CENTER, "1", FontId::proportional(7.5), cx.ink());
    }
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

/// Most peaks one waveform keeps (16 Mi pairs, 128 MiB: over 24 hours of audio), and how many it
/// reserves up front. The length comes from the project or the file's header, so it must not
/// size an allocation.
const MAX_PEAKS: usize = 1 << 24;
const INITIAL_PEAKS: usize = 1 << 16;

/// Min/max peaks of `samples` samples at `sr`, `read(start, n)` giving `n` of them from `start`, on the grid media peaks
/// use: one per 256 samples at 48 kHz, whatever the rate. Peak `k` holds the samples from `k·256·sr/48000` to the next
/// peak's, so a painter that reads 256/48000 s a peak finds a sound where it is at 44.1 kHz too, not later and later.
/// `None` when a read fails.
fn grid_peaks(sr: u32, samples: i64, mut read: impl FnMut(i64, usize) -> Option<Vec<f32>>) -> Option<Vec<(f32, f32)>> {
    let sr = u64::from(sr.max(1));
    let edge = |k: u64| k.saturating_mul(256).saturating_mul(sr) / 48_000;
    let total = u64::try_from(samples).unwrap_or(0).min(edge(MAX_PEAKS as u64));
    let chunk = edge(750).max(1);
    let mut out = Vec::with_capacity(usize::try_from(total / edge(1).max(1) + 1).unwrap_or(0).min(INITIAL_PEAKS));
    let (mut peak, mut next, mut at) = ((0f32, 0f32), edge(1).max(1), 0u64);
    while at < total {
        let n = usize::try_from(chunk.min(total - at)).ok()?;
        // a short read is silence where it falls short
        let block = read(i64::try_from(at).ok()?, n)?;
        for v in block.into_iter().chain(std::iter::repeat(0.0)).take(n) {
            while at >= next {
                out.push(peak);
                peak = (0.0, 0.0);
                next = edge(out.len() as u64 + 1).max(next + 1);
            }
            peak = (peak.0.min(v), peak.1.max(v));
            at += 1;
        }
    }
    if total > 0 {
        out.push(peak);
    }
    Some(out)
}

/// Min/max peaks (one per 256 samples at 48 kHz) of audio stream `stream` of `src`, `dur` long.
pub(super) fn source_peaks(src: &dyn filmcraft_media::MediaSource, stream: usize, dur: Tick) -> Vec<(f32, f32)> {
    let sr = 48_000u32;
    // clamp in i64 before narrowing, and saturate so the limit itself fits a 32-bit usize
    let total = dur.to_units_floor(sr as i64).max(0).min(MAX_PEAKS.saturating_mul(256) as i64) as usize;
    let mut out = Vec::with_capacity((total / 256 + 1).min(INITIAL_PEAKS));
    let chunk = 48_000 * 4;
    let mut s = 0usize;
    while s < total {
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
    out
}

/// Waveform peaks of audio stream `stream` of `item` (a clip's `audio_stream`), submitting the job that makes them when
/// none shows or runs, for a panel other than the Timeline (the monitors' waveforms). It pumps the peak queue first, as
/// the Timeline does before it draws: with the Timeline hidden nothing else builds the queue or takes its results.
pub(crate) fn request_peaks(app: &mut FilmcraftApp, ctx: &egui::Context, item: ItemId, stream: usize) -> Option<Arc<Vec<(f32, f32)>>> {
    pump_peaks(app, ctx);
    app.tl.peaks.request(app, Some(ctx), item, stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use filmcraft_media::Generator;
    use filmcraft_media::generators::GeneratorSource;
    use filmcraft_time::{FrameRate, TICKS_PER_SECOND};

    #[test]
    fn a_source_claiming_an_absurd_duration_does_not_size_the_peak_buffer() {
        // a color matte has no audio, so the read stops at once; the duration is what must not allocate
        let src = GeneratorSource::new(Generator::ColorMatte { color: [0.0; 4] }, 16, 16, FrameRate::FPS_24, Tick(i64::MAX / 8));
        assert!(source_peaks(&src, 0, Tick(i64::MAX / 8)).len() <= MAX_PEAKS);
    }

    /// A source whose audio streams are different constants (0.1 for stream 0, 0.5 for stream 1).
    struct TwoStreams(filmcraft_media::MediaInfo);

    impl filmcraft_media::MediaSource for TwoStreams {
        fn info(&self) -> &filmcraft_media::MediaInfo {
            &self.0
        }
        fn video_frame(&self, _req: filmcraft_media::FrameRequest) -> filmcraft_media::Result<Arc<filmcraft_frame::VideoFrame>> {
            Err(filmcraft_media::MediaError::NoStream("video"))
        }
        fn audio(&self, _start: i64, frames: usize, sample_rate: u32) -> filmcraft_media::Result<filmcraft_frame::AudioBuffer> {
            Ok(filmcraft_frame::AudioBuffer { sample_rate, channels: vec![vec![0.1; frames]] })
        }
        fn audio_stream(&self, stream: usize, start: i64, frames: usize, sample_rate: u32) -> filmcraft_media::Result<filmcraft_frame::AudioBuffer> {
            match stream {
                0 => self.audio(start, frames, sample_rate),
                1 => Ok(filmcraft_frame::AudioBuffer { sample_rate, channels: vec![vec![0.5; frames]] }),
                _ => Err(filmcraft_media::MediaError::NoStream("audio")),
            }
        }
    }

    #[test]
    fn each_audio_stream_gets_its_own_waveform_peaks() {
        let info = filmcraft_media::MediaInfo {
            name: "two.mkv".into(),
            kind: filmcraft_media::MediaKind::Movie,
            duration: Tick(TICKS_PER_SECOND),
            video: None,
            audio_streams: Vec::new(),
            container: "mkv".into(),
            start_timecode: None,
            drop_frame_timecode: false,
            file_size: None,
        };
        let src = TwoStreams(info);
        let first = source_peaks(&src, 0, Tick(TICKS_PER_SECOND));
        let second = source_peaks(&src, 1, Tick(TICKS_PER_SECOND));
        assert!(!first.is_empty() && first.len() == second.len());
        assert!(first.iter().all(|&(_, hi)| (hi - 0.1).abs() < 1e-6), "stream 0 is the quiet one");
        assert!(second.iter().all(|&(_, hi)| (hi - 0.5).abs() < 1e-6), "stream 1 is its own audio, not stream 0 again");
        assert!(source_peaks(&src, 2, Tick(TICKS_PER_SECOND)).is_empty(), "a missing stream has no peaks");
    }

    /// Forgetting an item's peaks (Generate Audio Waveform) also drops a result that finished but was not taken yet,
    /// so the next pump does not put the old peaks back; other items' results still arrive.
    #[test]
    fn forget_drops_a_finished_result_not_yet_taken() {
        let ctx = egui::Context::default();
        // jobs run as they are submitted, so both have finished before the forget
        craft::host::Host::builder(craft::host::AppInfo { id: "filmcraft", name: "FilmCraft", version: "0" })
            .jobs(Arc::new(craft::host::InlineJobs))
            .install(&ctx);
        let mut cache = PeakCache::default();
        let (old, other) = ((ItemId(7), 0), (ItemId(8), 0));
        {
            let queue = cache.lane.ready(&ctx).expect("a queue on the context's host");
            for key in [old, other] {
                queue.submit(key, Priority::VISIBLE, |_| Some(Made { list: vec![(-0.5, 0.5)], from: None }));
            }
        }
        cache.forget(old.0);
        let PeakCache { shown, made_from, lane, revision, .. } = &mut cache;
        if let Some(queue) = lane.existing() {
            while let Some(done) = queue.try_recv() {
                take(shown, made_from, revision, done.key, done.result);
            }
        }
        assert!(cache.get(old).is_none(), "the forgotten item's finished result is gone");
        assert!(cache.get(other).is_some(), "another item's result is kept");
    }

    #[test]
    fn detail_window_resolves_individual_samples_inside_one_overview_bucket() {
        let mut samples = vec![0.05f32; 256];
        for s in &mut samples[100..110] {
            *s = 0.9;
        }
        let win = DetailWindow { start: 0, req_end: 256, sample_rate: 48_000.0, samples: Arc::new(samples), seq_key: None };
        let quiet = win.peak_in(0.0, 50.0 / 48_000.0).expect("quiet sub-range");
        let loud = win.peak_in(100.0 / 48_000.0, 110.0 / 48_000.0).expect("transient sub-range");
        assert!(quiet < 0.1, "quiet region stays low: {quiet}");
        assert!(loud > 0.85, "transient inside the 256-sample bucket stands out: {loud}");
        // Sub-sample zoom interpolates between adjacent samples instead of snapping to flat blocks.
        let sub = win.peak_in(99.4 / 48_000.0, 99.6 / 48_000.0).expect("sub-sample");
        assert!(sub > 0.2 && sub < 0.8, "sub-sample interpolates smoothly: {sub}");
        assert!(win.peak_in(300.0 / 48_000.0, 310.0 / 48_000.0).is_none(), "out of window returns None");
    }

    #[test]
    fn detail_cache_serves_jump_cut_clips_independently_and_bumps_revision() {
        let mut cache = PeakCache::default();
        let rev0 = cache.revision();
        let win_a = DetailWindow { start: 0, req_end: 48_000, sample_rate: 48_000.0, samples: Arc::new(vec![0.2; 48_000]), seq_key: None };
        let win_b = DetailWindow { start: 48_000 * 100, req_end: 48_000 * 102, sample_rate: 48_000.0, samples: Arc::new(vec![0.8; 48_000]), seq_key: None };
        take_detail(&mut cache.detail_shown, &mut cache.detail_clock, &mut cache.revision, (ItemId(1), 0, ClipId(10)), Some(win_a));
        take_detail(&mut cache.detail_shown, &mut cache.detail_clock, &mut cache.revision, (ItemId(1), 0, ClipId(20)), Some(win_b));
        assert_eq!(cache.revision(), rev0 + 2);
        assert!(cache.detail_shown[&(ItemId(1), 0, ClipId(10))].1.covers(0.1, 0.5, None));
        assert!(cache.detail_shown[&(ItemId(1), 0, ClipId(20))].1.covers(100.1, 101.5, None), "EOF short read covers requested range");
        assert_eq!(cache.detail_shown[&(ItemId(1), 0, ClipId(20))].1.peak_in(101.1, 101.2), Some(0.0), "past EOF returns silence");
        cache.forget(ItemId(1));
        assert!(cache.detail_shown.is_empty());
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

    /// A nested sequence's peaks sit on the 48 kHz grid the painter reads at any rate: a click a minute in lands in
    /// the peak a minute in at 44.1 kHz as at 48 kHz.
    #[test]
    fn nested_peaks_keep_a_sound_in_place_at_44_1_khz() {
        for sr in [44_100u32, 48_000] {
            let click = i64::from(sr) * 60;
            let peaks =
                grid_peaks(sr, i64::from(sr) * 61, |start, n| Some((start..start + n as i64).map(|i| if i == click { 1.0 } else { 0.0 }).collect())).unwrap();
            let at = peaks.iter().position(|(_, hi)| *hi > 0.5).expect("the click has a peak");
            assert_eq!(at, 60 * 48_000 / 256, "at {sr} Hz the click is a minute in");
            assert_eq!(peaks.len(), (61 * 48_000_usize).div_ceil(256), "61 s of peaks at {sr} Hz");
        }
    }

    #[test]
    fn a_nested_sequences_peak_key_changes_with_its_sound_and_not_without() {
        let mut s = filmcraft_engine::Session::default();
        s.execute("file.openDemoProject", serde_json::json!({})).unwrap();
        let seq_id = s.state.active_sequence.expect("the demo has an active sequence");
        let before = sequence_audio_key(&s.project, seq_id);
        assert_eq!(sequence_audio_key(&s.project, seq_id), before, "the same sequence keeps its key");
        let mut project = (*s.project).clone();
        let clip = project.sequence_mut(seq_id).and_then(|q| q.audio_tracks.iter_mut().flat_map(|t| &mut t.items).next()).expect("the demo has an audio clip");
        clip.start += Tick(TICKS_PER_SECOND);
        assert_ne!(sequence_audio_key(&project, seq_id), before, "moving a sound is a new sound");
    }
}
