//! Video Scope settings, level axes and plot data.

use std::sync::Arc;

use craft::imaging::scopes::{HUES, SATURATIONS};
use craft::imaging::ui::{LevelCodes, LevelFrame, LevelScale};
use filmcraft_scopes::{self as sc, Brightness, ColorSpace, ParadeType, Params, Scale, ScopeKind, Signal, Targets, WaveformType};
use serde::{Deserialize, Serialize};

/// Video Scopes settings (the wrench / right-click menu and the footer).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScopesState {
    /// The scopes shown, in layout order.
    pub shown: Vec<ScopeKind>,
    pub waveform_type: WaveformType,
    pub parade_type: ParadeType,
    pub color_space: ColorSpace,
    pub brightness: Brightness,
    /// The bit-depth dropdown: 8 Bit, Float or HDR.
    pub scale: Scale,
    /// Clamp Signal.
    pub clamp: bool,
    /// YUV vectorscope targets (75 % / 100 %).
    pub targets: Targets,
    /// The preset last applied ("" = custom).
    pub preset: String,
}

impl Default for ScopesState {
    fn default() -> Self {
        ScopesState {
            shown: vec![ScopeKind::Parade],
            waveform_type: WaveformType::Rgb,
            parade_type: ParadeType::Rgb,
            color_space: ColorSpace::Auto,
            brightness: Brightness::Normal,
            scale: Scale::Bits8,
            clamp: true,
            targets: Targets::Percent75,
            preset: String::new(),
        }
    }
}

/// A scopes layout preset: (name, scopes, waveform type, parade type, scale, clamp).
pub type ScopePreset = (&'static str, &'static [ScopeKind], WaveformType, ParadeType, Scale, bool);

/// The Presets submenu (our own names).
pub const SCOPE_PRESETS: [ScopePreset; 8] = {
    use ScopeKind::*;
    [
        ("Waveform (RGB)", &[Waveform], WaveformType::Rgb, ParadeType::Rgb, Scale::Bits8, true),
        ("Waveform (Luma)", &[Waveform], WaveformType::Luma, ParadeType::Rgb, Scale::Bits8, true),
        ("Parade (RGB)", &[Parade], WaveformType::Rgb, ParadeType::Rgb, Scale::Bits8, true),
        ("Vectorscope (YUV)", &[VectorscopeYuv], WaveformType::Rgb, ParadeType::Rgb, Scale::Bits8, true),
        ("Vectorscope + Waveform YC", &[VectorscopeYuv, Waveform], WaveformType::Yc, ParadeType::Rgb, Scale::Bits8, true),
        ("Four Scopes (YUV, float, no clamp)", &[VectorscopeYuv, Histogram, Parade, Waveform], WaveformType::Yc, ParadeType::Yuv, Scale::Float, false),
        ("Four Scopes (RGB, 8 bit)", &[VectorscopeYuv, Histogram, Parade, Waveform], WaveformType::Rgb, ParadeType::Rgb, Scale::Bits8, true),
        ("HLS Vectorscope + Histogram", &[VectorscopeHls, Histogram], WaveformType::Rgb, ParadeType::Rgb, Scale::Bits8, true),
    ]
};

impl ScopesState {
    pub fn apply_preset(&mut self, name: &str) -> bool {
        let Some(p) = SCOPE_PRESETS.iter().find(|p| p.0.eq_ignore_ascii_case(name)) else { return false };
        self.shown = p.1.to_vec();
        self.waveform_type = p.2;
        self.parade_type = p.3;
        self.scale = p.4;
        self.clamp = p.5;
        self.preset = p.0.to_string();
        true
    }
    /// Show or hide a scope (the last one cannot be hidden).
    pub fn toggle(&mut self, k: ScopeKind) {
        if let Some(i) = self.shown.iter().position(|x| *x == k) {
            if self.shown.len() > 1 {
                self.shown.remove(i);
            }
        } else {
            // keep the menu's order
            self.shown.push(k);
            self.shown.sort_by_key(|x| ScopeKind::ALL.iter().position(|a| a == x));
        }
        self.preset.clear();
    }
}

/// A frame prepared for the scopes.
#[derive(Clone)]
pub struct ScopeFrame {
    pub signal: Arc<Signal>,
    /// Identity of the frame (cache key).
    pub key: u64,
    /// PQ code values of a working-space render (levels in cd/m²).
    pub pq: bool,
    pub space: ColorSpace,
}

/// Scope parameters; `rows` = the levels of a waveform or parade.
fn params(st: &ScopesState, sf: &ScopeFrame, rows: usize) -> Params {
    Params { matrix: sf.space.matrix(), clamp: st.clamp, rows, ..Params::default() }
}

/// Levels on a cd/m² axis: HDR frames, or the HDR scale.
fn nits_axis(st: &ScopesState, sf: &ScopeFrame) -> bool {
    sf.pq || st.scale == Scale::Hdr
}

/// The level axis of `sf` under the settings `st`: cd/m² for HDR, else percent of the signal range.
pub fn level_scale(st: &ScopesState, sf: Option<&ScopeFrame>) -> LevelScale {
    let nits = sf.map_or(st.scale == Scale::Hdr, |sf| nits_axis(st, sf));
    let codes = if st.scale == Scale::Float { LevelCodes::Float } else { LevelCodes::Bits8 };
    let range = Params { clamp: st.clamp, ..Params::default() }.range();
    if nits { LevelScale::nits(10_000.0) } else { LevelScale::percent(range, codes) }
}

/// The frame's signal on the axis the scale asks for (SDR frames on the HDR scale go to PQ).
fn plotted(st: &ScopesState, sf: &ScopeFrame) -> Arc<Signal> {
    if st.scale == Scale::Hdr && !sf.pq { Arc::new(sf.signal.map(|c| c.map(sc::sdr_to_pq))) } else { sf.signal.clone() }
}

/// The levels a waveform or parade is counted in. The plot's height is the framework's, so the
/// counts take the most levels a plot shows and levels are not resampled.
const LEVEL_ROWS: usize = 256;

/// Signal value of the vectorscope's outer ring: saturation 1 of the polar grid.
const RING: f32 = 0.5;

/// The counts of one level scope: channel-major, each channel level-major with columns across.
pub struct Levels {
    counts: Vec<u32>,
    columns: usize,
    levels: usize,
    channels: usize,
    /// The channels overlay across the whole plot (an RGB waveform's traces in their colours).
    overlaid: bool,
}

impl Levels {
    /// The traces of `w`: each its own channel (`separate`, the parade's panels and the RGB
    /// waveform's coloured traces) or added into one (a luma or YC waveform).
    fn of(w: &sc::Waveform, separate: bool) -> Option<Levels> {
        let first = w.traces.first()?;
        let (columns, levels) = (first.cols, first.rows);
        let counts = if separate {
            w.traces.iter().flat_map(|g| g.data.iter().copied()).collect()
        } else {
            let mut sum = vec![0u32; columns * levels];
            for g in &w.traces {
                for (s, c) in sum.iter_mut().zip(&g.data) {
                    *s = s.saturating_add(*c);
                }
            }
            sum
        };
        Some(Levels { counts, columns, levels, channels: if separate { w.traces.len() } else { 1 }, overlaid: false })
    }

    /// A YC waveform's luma and chroma traces over each other in their own tints: Y in the luma tint, C in the blue
    /// (the overlaid frame's fourth and third channels; red and green stay empty).
    fn luma_chroma(w: &sc::Waveform) -> Option<Levels> {
        let (y, c) = (w.trace("Y")?, w.trace("C")?);
        let (columns, levels) = (y.cols, y.rows);
        let cells = columns.checked_mul(levels)?;
        if (c.cols, c.rows) != (columns, levels) || y.data.len() != cells || c.data.len() != cells {
            return None;
        }
        let mut counts = vec![0u32; cells.checked_mul(2)?];
        counts.extend_from_slice(&c.data);
        counts.extend_from_slice(&y.data);
        Some(Levels { counts, columns, levels, channels: 4, overlaid: true })
    }

    pub fn frame(&self, revision: u64) -> LevelFrame<'_> {
        let frame = LevelFrame::new(&self.counts, self.columns, self.levels, self.channels, revision);
        if self.overlaid { frame.overlaid() } else { frame }
    }
}

/// What the scope worker counted of one frame for the scopes shown.
pub struct ScopeCounts {
    /// The level axis the counts were made for: they are drawn on it until counts on the new one land.
    pub scale: LevelScale,
    pub waveform: Option<Levels>,
    pub parade: Option<Levels>,
    pub histogram: Option<sc::Histogram>,
    /// The vectorscopes on the hue-major polar grid ([`polar_counts`]).
    pub yuv: Option<Vec<u32>>,
    pub hls: Option<Vec<u32>>,
}

/// Count the scopes `shown` of `sf` (on the scope worker).
pub fn scope_counts(sf: &ScopeFrame, st: &ScopesState, shown: &[ScopeKind]) -> ScopeCounts {
    let p = params(st, sf, LEVEL_ROWS);
    let red = sc::red_angle(p.matrix);
    let levels = plotted(st, sf);
    let mut out = ScopeCounts { scale: level_scale(st, Some(sf)), waveform: None, parade: None, histogram: None, yuv: None, hls: None };
    for k in shown {
        match k {
            // production draws the RGB waveform's R, G and B traces over each other in their colours, and the YC
            // waveform's Y and C traces each in its own
            ScopeKind::Waveform => {
                let w = sc::waveform(&levels, st.waveform_type, &p);
                out.waveform = match st.waveform_type {
                    WaveformType::Rgb => Levels::of(&w, true).map(|l| Levels { overlaid: true, ..l }),
                    WaveformType::Yc => Levels::luma_chroma(&w),
                    _ => Levels::of(&w, false),
                };
            }
            ScopeKind::Parade => out.parade = Levels::of(&sc::parade(&levels, st.parade_type, &p), true),
            ScopeKind::Histogram => out.histogram = Some(sc::histogram(&levels, &p)),
            ScopeKind::VectorscopeYuv => out.yuv = Some(polar_counts(&sc::vectorscope_yuv(&sf.signal, &p), red)),
            ScopeKind::VectorscopeHls => out.hls = Some(polar_counts(&sc::vectorscope_hls(&sf.signal, &p), red)),
        }
    }
    out
}

/// The hue (turns counter-clockwise from the matrix's red at `red_deg`, the framework plot's
/// convention) and saturation (1 on the outer ring) of a chroma point.
pub fn polar(cb: f32, cr: f32, red_deg: f32) -> (f32, f32) {
    (((sc::angle_deg(cb, cr) - red_deg) / 360.0).rem_euclid(1.0), cb.hypot(cr) / RING)
}

/// The engine's Cartesian Cb/Cr cells re-binned into the hue-major `HUES × SATURATIONS` grid the
/// framework plot takes. A cell beyond the outer ring counts in the outermost saturation, so every
/// sample stays counted.
fn polar_counts(v: &sc::Vectorscope, red_deg: f32) -> Vec<u32> {
    let mut out = vec![0u32; HUES * SATURATIONS];
    let size = v.size.max(1);
    for (i, &count) in v.data.iter().enumerate().filter(|(_, c)| **c > 0) {
        let [cb, cr] = v.point(i % size, i / size);
        let (hue, saturation) = polar(cb, cr, red_deg);
        let h = (hue * HUES as f32).round() as usize % HUES;
        let s = ((saturation * (SATURATIONS - 1) as f32).round() as usize).min(SATURATIONS - 1);
        if let Some(bin) = out.get_mut(h * SATURATIONS + s) {
            *bin = bin.saturating_add(count);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether `bins` has a count within one bin of (`hue`, `saturation`), hue wrapping.
    fn hit(bins: &[u32], hue: usize, saturation: usize) -> bool {
        (0..HUES).any(|h| {
            let d = h.abs_diff(hue).min(HUES - h.abs_diff(hue));
            d <= 1 && (saturation.saturating_sub(1)..=saturation + 1).any(|s| s < SATURATIONS && bins[h * SATURATIONS + s] > 0)
        })
    }

    fn frame_of(rgb: [f32; 3], pq: bool) -> ScopeFrame {
        ScopeFrame { signal: Arc::new(Signal::from_fn(8, 8, |_, _| rgb)), key: 1, pq, space: ColorSpace::default() }
    }

    /// The YC waveform keeps luma and chroma apart: Y in the luma channel, C in the blue, over each other; Luma and
    /// YC no Chroma stay one channel.
    #[test]
    fn the_yc_waveform_draws_luma_and_chroma_apart() {
        let st = ScopesState { waveform_type: WaveformType::Yc, ..ScopesState::default() };
        let counts = scope_counts(&frame_of([1.0, 0.0, 0.0], false), &st, &[ScopeKind::Waveform]);
        let w = counts.waveform.expect("a waveform");
        assert_eq!((w.channels, w.overlaid), (4, true));
        let cells = w.columns * w.levels;
        let channel = |n: usize| &w.counts[n * cells..(n + 1) * cells];
        assert!(channel(0).iter().chain(channel(1)).all(|c| *c == 0), "red and green stay empty");
        assert!(channel(2).iter().any(|c| *c > 0) && channel(3).iter().any(|c| *c > 0), "chroma and luma each have a trace");
        assert_ne!(channel(2), channel(3), "the chroma trace is not the luma's");
        for kind in [WaveformType::Luma, WaveformType::YcNoChroma] {
            let st = ScopesState { waveform_type: kind, ..ScopesState::default() };
            let w = scope_counts(&frame_of([1.0, 0.0, 0.0], false), &st, &[ScopeKind::Waveform]).waveform.expect("a waveform");
            assert_eq!(w.channels, 1, "{kind:?}");
        }
    }

    /// Counts carry the axis they were made on: SDR counts keep the percent axis after the scale turns to HDR.
    #[test]
    fn counts_keep_the_axis_they_were_made_on() {
        let sdr = ScopesState { scale: Scale::Bits8, ..ScopesState::default() };
        let hdr = ScopesState { scale: Scale::Hdr, ..ScopesState::default() };
        let frame = frame_of([0.5, 0.5, 0.5], false);
        let counts = scope_counts(&frame, &sdr, &[ScopeKind::Waveform]);
        assert_eq!(counts.scale, level_scale(&sdr, Some(&frame)));
        assert_ne!(counts.scale, level_scale(&hdr, Some(&frame)), "the scales differ, so the counts must carry theirs");
    }

    #[test]
    fn a_vectorscope_cell_lands_in_the_polar_bin_of_its_hue_and_radius() {
        let m = sc::Matrix::Bt709;
        let bars = sc::targets(m, 191.0 / 255.0);
        // the six 75 % bars and a neutral grey, one column each
        let colours: Vec<[f32; 3]> = bars.iter().map(|b| b.rgb).chain([[0.5, 0.5, 0.5]]).collect();
        let signal = Signal::from_fn(colours.len(), 4, |x, _| colours[x]);
        let v = sc::vectorscope_yuv(&signal, &Params::default());
        let red = sc::red_angle(m);
        let bins = polar_counts(&v, red);
        assert_eq!(bins.iter().map(|&c| u64::from(c)).sum::<u64>(), u64::from(v.samples), "every sample stays counted");
        // each bar alone: its fullest bin is where its samples land, with no formula of ours
        let mut hues = Vec::new();
        for (i, b) in bars.iter().enumerate() {
            let one = Signal::from_fn(1, 4, |_, _| colours[i]);
            let alone = polar_counts(&sc::vectorscope_yuv(&one, &Params::default()), red);
            let top = (0..alone.len()).max_by_key(|&k| alone[k]).unwrap_or(0);
            let (h, s) = (top / SATURATIONS, top % SATURATIONS);
            assert!(hit(&bins, h, s), "{}: nothing near hue bin {h}, saturation bin {s}", b.name);
            assert!(s > 0, "{} is a colour, off the centre", b.name);
            hues.push(h);
        }
        // red is hue 0; the other bars (Mg, B, Cy, G, Yl) go clockwise from it, hue falling
        assert!(hues[0].min(HUES - hues[0]) <= 1, "red sits at hue 0: {hues:?}");
        assert!(hues[1..].windows(2).all(|w| w[0] > w[1]), "the bars' hues turn the plot's way: {hues:?}");
        assert!((0..HUES).any(|h| bins[h * SATURATIONS] > 0), "the grey lands at saturation 0");
    }
}
