//! Mod: Maku Editor's start-up splash on Windows. A borderless, per-pixel transparent window shows
//! the obsidian `幕` floating badge animating from the first milliseconds of the process, on its
//! own thread, while the main window's graphics device and the editor start:
//!
//! 1. **Sequential center-out `easeOutExpo` draw (`0.00–0.70 s`):** the obsidian squircle fades in,
//!    its rim splits symmetrically from top-center to bottom-center, and the 8 center-out stroke
//!    groups of `幕` plus the viewfinder corner brackets whip out in crisp sequence.
//! 2. **Loading hold (`0.70 s` → ready):** the rose backlight and viewfinder brackets breathe
//!    softly while the editor finishes starting.
//! 3. **Ready payoff (`0.70 s`):** once [`Splash::finish`] is called (and after the draw sequence
//!    completes), the badge does a crisp `1.08×` `easeOutExpo` scale bump, a soft bottom-left →
//!    upper-right rose glass reflection sweeps across the tile, two `#FF9CB8` outline sheen comets
//!    race along the top and right rims to collide at the upper-right 45° bezel apex, and evoke a
//!    flat `#FF9CB8` four-point sparkle (`✦`) rotating continuously and scaling `0 → 100% → 0%`.
//! 4. **Exit dissolve (`0.22 s`):** rapid `easeOutExpo` fade and subtle scale lift into the live
//!    editor window.
//!
//! The window is a raw Win32 layered window (no second winit event loop: winit allows one per
//! process, and eframe's is created later on the main thread). Frames are drawn in safe software
//! Rust ([`draw_splash_frame`] / [`draw_frame`]) and handed to `UpdateLayeredWindow`.

use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
#[cfg(target_os = "windows")]
use std::time::Instant;

/// The splash closes itself after this long even when the app never says it is ready.
pub const MAX_SHOWN: Duration = Duration::from_secs(20);
/// Minimum draw time before the ready payoff begins so the kanji never cuts off mid-stroke.
#[cfg(target_os = "windows")]
const DRAW_DONE: f32 = 0.72;
/// Duration of the ready payoff (bump + colliding outline sheen + rotating star).
#[cfg(target_os = "windows")]
const PAYOFF_DURATION: f32 = 0.70;
/// Exit dissolve after the payoff finishes.
#[cfg(target_os = "windows")]
const FADE_OUT: f32 = 0.22;
/// Side of the square splash window at 100 % scaling, in pixels.
#[cfg(target_os = "windows")]
const SIDE_96DPI: f32 = 280.0;

/// Primary rose accent (#EC7F94), for viewfinder brackets and ambient glow.
const ACCENT: [f32; 3] = [236.0 / 255.0, 127.0 / 255.0, 148.0 / 255.0];
/// Outline sheen & matched flat star colour (#FF9CB8).
const SHEEN_PINK: [f32; 3] = [1.0, 156.0 / 255.0, 184.0 / 255.0];
/// Static rim colour (#7D5F8D).
const RIM_COLOR: [f32; 3] = [125.0 / 255.0, 95.0 / 255.0, 141.0 / 255.0];
/// Tile background gradient top-left (#2C2132) → bottom-right (#0D0C13).
const BG_TOP: [f32; 3] = [44.0 / 255.0, 33.0 / 255.0, 50.0 / 255.0];
const BG_BOT: [f32; 3] = [13.0 / 255.0, 12.0 / 255.0, 19.0 / 255.0];
/// Backlight radial glow centre colour (#FF6B98).
const GLOW_PINK: [f32; 3] = [1.0, 107.0 / 255.0, 152.0 / 255.0];
/// Kanji gradient stops: top (#FFC8D8) → mid (#F47290) → bottom (#CF2D5F).
const KANJI_TOP: [f32; 3] = [1.0, 200.0 / 255.0, 216.0 / 255.0];
const KANJI_MID: [f32; 3] = [244.0 / 255.0, 114.0 / 255.0, 144.0 / 255.0];
const KANJI_BOT: [f32; 3] = [207.0 / 255.0, 45.0 / 255.0, 95.0 / 255.0];

/// Upper-right 45° rim apex (exact point on `rect(48..976, rx=216)`), where S4 rim comets collide.
const STAR_X: f32 = 912.735;
const STAR_Y: f32 = 111.265;
const STAR_RADIUS: f32 = 112.0;

/// A logo image: width, height and straight (non-premultiplied) RGBA8 pixels.
pub type Logo = (u32, u32, Vec<u8>);

/// The running splash. Dropping it is the same as [`Splash::finish`].
pub struct Splash {
    done: Arc<AtomicBool>,
}

impl Splash {
    /// Shows the splash on a thread of its own. The floating `幕` badge is vector-rendered directly
    /// from frame 0; `logo` is kept in the signature for caller compatibility.
    pub fn show(logo: impl FnOnce() -> Option<Logo> + Send + 'static) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&done);
        let spawned = std::thread::Builder::new().name("splash".into()).spawn(move || {
            let _ = logo;
            #[cfg(target_os = "windows")]
            if let Err(e) = win::run(&flag) {
                log::debug!("start-up splash unavailable: {e}");
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = flag;
            }
        });
        if let Err(e) = spawned {
            log::debug!("start-up splash thread: {e}");
        }
        Self { done }
    }

    /// The app is ready: play the S4 finish payoff, dissolve out and close. Safe to call more than
    /// once.
    pub fn finish(&self) {
        self.done.store(true, Ordering::Relaxed);
    }

    /// A handle that can finish the splash from elsewhere (an egui callback).
    pub fn finisher(&self) -> impl Fn() + Send + Sync + 'static {
        let done = Arc::clone(&self.done);
        move || done.store(true, Ordering::Relaxed)
    }
}

impl Drop for Splash {
    fn drop(&mut self) {
        self.finish();
    }
}

#[inline]
fn seg(t: f32, a: f32, b: f32) -> f32 {
    ((t - a) / (b - a)).clamp(0.0, 1.0)
}

#[inline]
fn expo_out(x: f32, k: f32) -> f32 {
    if x <= 0.0 {
        0.0
    } else if x >= 1.0 {
        1.0
    } else {
        (1.0 - (-k * x).exp2()) / (1.0 - (-k).exp2())
    }
}

#[inline]
fn expo_in(x: f32, k: f32) -> f32 {
    if x <= 0.0 {
        0.0
    } else if x >= 1.0 {
        1.0
    } else {
        ((k * (x - 1.0)).exp2() - (-k).exp2()) / (1.0 - (-k).exp2())
    }
}

#[inline]
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

#[inline]
fn over(dst: &mut [f32; 4], rgb: [f32; 3], alpha: f32) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let inv = 1.0 - a;
    dst[0] = rgb[0] * a + dst[0] * inv;
    dst[1] = rgb[1] * a + dst[1] * inv;
    dst[2] = rgb[2] * a + dst[2] * inv;
    dst[3] = a + dst[3] * inv;
}

/// Signed distance to a rounded rectangle centred at `(512, 512)` with half-size `half` and
/// corner radius `rad` (negative inside, positive outside).
#[inline]
fn sd_rounded_box(x: f32, y: f32, half: f32, rad: f32) -> f32 {
    let qx = (x - 512.0).abs() - (half - rad);
    let qy = (y - 512.0).abs() - (half - rad);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad
}

/// Analytical SDF for the flat four-point sparkle (`✦`) in local rotated coordinates.
#[inline]
fn sd_sparkle(lx: f32, ly: f32, r: f32) -> f32 {
    let ax = lx.abs();
    let ay = ly.abs();
    // Circle centred at (c, c) passing through (0, r) and (r, 0), giving a clean concave ✦ waist.
    let c = 1.12 * r;
    let r_arc = c.hypot(c - r);
    let d_arc = r_arc - (ax - c).hypot(ay - c);
    d_arc.max(ax - r).max(ay - r)
}

#[derive(Clone, Copy)]
struct PolySeg {
    ax: f32,
    ay: f32,
    dx: f32,
    dy: f32,
    inv_len_sq: f32,
    /// Cumulative arc-length start and end along the parent stroke.
    s0: f32,
    s1: f32,
}

struct Stroke {
    segs: Vec<PolySeg>,
    total_len: f32,
    half_width: f32,
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
}

impl Stroke {
    fn from_points(pts: &[[f32; 2]], width: f32) -> Self {
        let mut segs = Vec::with_capacity(pts.len().saturating_sub(1));
        let mut total = 0.0_f32;
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for p in pts {
            min_x = min_x.min(p[0]);
            min_y = min_y.min(p[1]);
            max_x = max_x.max(p[0]);
            max_y = max_y.max(p[1]);
        }
        for w in pts.windows(2) {
            let dx = w[1][0] - w[0][0];
            let dy = w[1][1] - w[0][1];
            let len_sq = dx * dx + dy * dy;
            if len_sq <= 1e-6 {
                continue;
            }
            let len = len_sq.sqrt();
            segs.push(PolySeg { ax: w[0][0], ay: w[0][1], dx, dy, inv_len_sq: 1.0 / len_sq, s0: total, s1: total + len });
            total += len;
        }
        let half_width = width * 0.5;
        Self { segs, total_len: total, half_width, min_x: min_x - half_width, min_y: min_y - half_width, max_x: max_x + half_width, max_y: max_y + half_width }
    }

    /// Distance from `(px, py)` to the sub-range `[lo, hi]` (in arc-length units) of this stroke.
    #[inline]
    fn dist_range(&self, px: f32, py: f32, lo: f32, hi: f32, pad: f32) -> f32 {
        if hi <= lo || px < self.min_x - pad || px > self.max_x + pad || py < self.min_y - pad || py > self.max_y + pad {
            return f32::INFINITY;
        }
        let mut best_sq = f32::INFINITY;
        for s in &self.segs {
            if s.s1 <= lo {
                continue;
            }
            if s.s0 >= hi {
                break;
            }
            let seg_len = s.s1 - s.s0;
            let t0 = ((lo - s.s0) / seg_len).clamp(0.0, 1.0);
            let t1 = ((hi - s.s0) / seg_len).clamp(0.0, 1.0);
            let proj = ((px - s.ax) * s.dx + (py - s.ay) * s.dy) * s.inv_len_sq;
            let t = proj.clamp(t0, t1);
            let cx = s.ax + s.dx * t;
            let cy = s.ay + s.dy * t;
            let d2 = (px - cx) * (px - cx) + (py - cy) * (py - cy);
            if d2 < best_sq {
                best_sq = d2;
            }
        }
        best_sq.sqrt()
    }
}

fn push_quad(pts: &mut Vec<[f32; 2]>, p0: [f32; 2], p1: [f32; 2], p2: [f32; 2], steps: usize) {
    if pts.is_empty() {
        pts.push(p0);
    }
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let u = 1.0 - t;
        pts.push([u * u * p0[0] + 2.0 * u * t * p1[0] + t * t * p2[0], u * u * p0[1] + 2.0 * u * t * p1[1] + t * t * p2[1]]);
    }
}

fn push_arc(pts: &mut Vec<[f32; 2]>, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, steps: usize) {
    if pts.is_empty() {
        pts.push([cx + r * a0.cos(), cy + r * a0.sin()]);
    }
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        let a = a0 + (a1 - a0) * t;
        pts.push([cx + r * a.cos(), cy + r * a.sin()]);
    }
}

struct BadgeGeometry {
    rim_l: Stroke,
    rim_r: Stroke,
    rim_comet_top: Stroke,
    rim_comet_side: Stroke,
    brackets: [Stroke; 4],
    kanji: [(Stroke, usize); 15],
}

fn badge_geometry() -> &'static BadgeGeometry {
    static GEOM: std::sync::OnceLock<BadgeGeometry> = std::sync::OnceLock::new();
    GEOM.get_or_init(|| {
        // Split rim left: top-centre (512,48) -> top-left arc -> left -> bottom-left arc -> bottom-centre (512,976)
        let mut rl = vec![[512.0, 48.0], [264.0, 48.0]];
        push_arc(&mut rl, 264.0, 264.0, 216.0, -FRAC_PI_2, -std::f32::consts::PI, 14);
        rl.push([48.0, 760.0]);
        push_arc(&mut rl, 264.0, 760.0, 216.0, std::f32::consts::PI, FRAC_PI_2, 14);
        rl.push([512.0, 976.0]);

        // Split rim right: mirror
        let mut rr = vec![[512.0, 48.0], [760.0, 48.0]];
        push_arc(&mut rr, 760.0, 264.0, 216.0, -FRAC_PI_2, 0.0, 14);
        rr.push([976.0, 760.0]);
        push_arc(&mut rr, 760.0, 760.0, 216.0, 0.0, FRAC_PI_2, 14);
        rr.push([512.0, 976.0]);

        // S4 colliding outline sheen comets meeting dead-on at upper-right 45° apex (912.7, 111.3)
        let mut ct = vec![[264.0, 48.0], [760.0, 48.0]];
        push_arc(&mut ct, 760.0, 264.0, 216.0, -FRAC_PI_2, -std::f32::consts::FRAC_PI_4, 10);
        let mut cs = vec![[976.0, 760.0], [976.0, 264.0]];
        push_arc(&mut cs, 760.0, 264.0, 216.0, 0.0, -std::f32::consts::FRAC_PI_4, 10);

        // Four viewfinder corner brackets
        let bracket = |p0, p1, p2, p3, p4| {
            let mut pts = vec![p0, p1];
            push_quad(&mut pts, p1, p2, p3, 6);
            pts.push(p4);
            Stroke::from_points(&pts, 18.0)
        };
        let brackets = [
            bracket([148.0, 242.0], [148.0, 176.0], [148.0, 148.0], [176.0, 148.0], [242.0, 148.0]),
            bracket([782.0, 148.0], [848.0, 148.0], [876.0, 148.0], [876.0, 176.0], [876.0, 242.0]),
            bracket([876.0, 782.0], [876.0, 848.0], [876.0, 876.0], [848.0, 876.0], [782.0, 876.0]),
            bracket([242.0, 876.0], [176.0, 876.0], [148.0, 876.0], [148.0, 848.0], [148.0, 782.0]),
        ];

        // 8 sequential center-out stroke steps for 幕
        let mut sun_l = vec![[512.0, 318.0], [352.0, 318.0]];
        push_quad(&mut sun_l, [352.0, 318.0], [320.0, 318.0], [320.0, 350.0], 6);
        sun_l.push([320.0, 450.0]);
        push_quad(&mut sun_l, [320.0, 450.0], [320.0, 482.0], [352.0, 482.0], 6);
        sun_l.push([512.0, 482.0]);

        let mut sun_r = vec![[512.0, 318.0], [672.0, 318.0]];
        push_quad(&mut sun_r, [672.0, 318.0], [704.0, 318.0], [704.0, 350.0], 6);
        sun_r.push([704.0, 450.0]);
        push_quad(&mut sun_r, [704.0, 450.0], [704.0, 482.0], [672.0, 482.0], 6);
        sun_r.push([512.0, 482.0]);

        let mut leg_l = Vec::new();
        push_quad(&mut leg_l, [444.0, 556.0], [354.0, 610.0], [242.0, 672.0], 10);
        let mut leg_r = Vec::new();
        push_quad(&mut leg_r, [580.0, 556.0], [670.0, 610.0], [782.0, 672.0], 10);

        let mut cloth_l = vec![[512.0, 648.0], [382.0, 648.0]];
        push_quad(&mut cloth_l, [382.0, 648.0], [358.0, 648.0], [358.0, 672.0], 6);
        cloth_l.push([358.0, 796.0]);

        let mut cloth_r = vec![[512.0, 648.0], [642.0, 648.0]];
        push_quad(&mut cloth_r, [642.0, 648.0], [666.0, 648.0], [666.0, 672.0], 6);
        cloth_r.push([666.0, 796.0]);

        let kanji = [
            // Step 0: 艹 top bar
            (Stroke::from_points(&[[512.0, 241.0], [268.0, 241.0]], 46.0), 0),
            (Stroke::from_points(&[[512.0, 241.0], [756.0, 241.0]], 46.0), 0),
            // Step 1: 艹 ticks
            (Stroke::from_points(&[[385.0, 182.0], [385.0, 268.0]], 44.0), 1),
            (Stroke::from_points(&[[639.0, 182.0], [639.0, 268.0]], 44.0), 1),
            // Step 2: 日 rounded shell
            (Stroke::from_points(&sun_l, 44.0), 2),
            (Stroke::from_points(&sun_r, 44.0), 2),
            // Step 3: 日 inner bar
            (Stroke::from_points(&[[512.0, 400.0], [348.0, 400.0]], 42.0), 3),
            (Stroke::from_points(&[[512.0, 400.0], [676.0, 400.0]], 42.0), 3),
            // Step 4: 大 wide bar
            (Stroke::from_points(&[[512.0, 557.0], [250.0, 557.0]], 46.0), 4),
            (Stroke::from_points(&[[512.0, 557.0], [774.0, 557.0]], 46.0), 4),
            // Step 5: 大 sweeping curtain legs
            (Stroke::from_points(&leg_l, 46.0), 5),
            (Stroke::from_points(&leg_r, 46.0), 5),
            // Step 6: 巾 lower cloth frame
            (Stroke::from_points(&cloth_l, 46.0), 6),
            (Stroke::from_points(&cloth_r, 46.0), 6),
            // Step 7: 巾 central vertical anchor
            (Stroke::from_points(&[[512.0, 606.0], [512.0, 844.0]], 46.0), 7),
        ];

        BadgeGeometry {
            rim_l: Stroke::from_points(&rl, 18.0),
            rim_r: Stroke::from_points(&rr, 18.0),
            rim_comet_top: Stroke::from_points(&ct, 22.0),
            rim_comet_side: Stroke::from_points(&cs, 22.0),
            brackets,
            kanji,
        }
    })
}

/// Sequential center-out stroke windows (`[start, end]` in seconds).
const STEP_WINS: [[f32; 2]; 8] = [[0.03, 0.26], [0.08, 0.28], [0.13, 0.38], [0.20, 0.41], [0.26, 0.47], [0.33, 0.56], [0.40, 0.63], [0.47, 0.70]];

struct FrameState {
    geom: &'static BadgeGeometry,
    center: f32,
    inv_icon: f32,
    aa: f32,
    bg_op: f32,
    rim_p: f32,
    rim_op: f32,
    step_p: [f32; 8],
    step_op: [f32; 8],
    br_p: f32,
    br_op: f32,
    inner_glow_op: f32,
    ambient_glow_op: f32,
    ambient_r: f32,
    sheen_s: f32,
    sheen_op: f32,
    comet_op: f32,
    comet_top: (f32, f32),
    comet_side: (f32, f32),
    star_sin: f32,
    star_cos: f32,
    star_r: f32,
}

impl FrameState {
    fn eval(side: usize, t: f32, payoff_t: Option<f32>, fade: f32) -> Self {
        let geom = badge_geometry();
        let s = side as f32;
        let bg_op = expo_out(seg(t, 0.0, 0.14), 10.0);
        let rim_p = expo_out(seg(t, 0.01, 0.52), 11.0);
        let rim_op = if rim_p <= 0.004 { 0.0 } else { (rim_p / 0.06).clamp(0.0, 1.0) };

        let mut step_p = [0.0_f32; 8];
        let mut step_op = [0.0_f32; 8];
        for i in 0..8 {
            let p = expo_out(seg(t, STEP_WINS[i][0], STEP_WINS[i][1]), 11.0);
            step_p[i] = p;
            step_op[i] = if p <= 0.004 { 0.0 } else { (p / 0.06).clamp(0.0, 1.0) };
        }

        let load_active = seg(t, 0.70, 0.80) * payoff_t.map_or(1.0, |pt| 1.0 - seg(pt, 0.0, 0.06));
        let breathe = 0.5 + 0.5 * ((t - 0.70).max(0.0) * 7.5).sin();
        let br_p = expo_out(seg(t, 0.48, 0.76), 11.0);
        let br_op = if br_p <= 0.004 { 0.0 } else { br_p * (0.58 + 0.20 * load_active * breathe) };

        let (bump_scale, glow_spike, sheen_s, sheen_op, comet_p, comet_op, star_scale) = payoff_params(payoff_t);
        let badge_scale = bump_scale * (1.0 + 0.04 * (1.0 - fade));
        let inv_icon = 1024.0 / (s * 0.68 * badge_scale);
        let (star_sin, star_cos) = (t * 320.0).to_radians().sin_cos();

        Self {
            geom,
            center: s * 0.5,
            inv_icon,
            aa: inv_icon * 1.15,
            bg_op,
            rim_p,
            rim_op,
            step_p,
            step_op,
            br_p,
            br_op,
            inner_glow_op: (expo_out(seg(t, 0.18, 0.70), 10.0) * (0.70 + 0.18 * load_active * breathe) + glow_spike).clamp(0.0, 1.0),
            ambient_glow_op: (bg_op * (0.14 + 0.06 * load_active * breathe) + glow_spike * 0.16).clamp(0.0, 0.40),
            ambient_r: s * 0.46,
            sheen_s,
            sheen_op,
            comet_op,
            comet_top: comet_window(geom.rim_comet_top.total_len, comet_p),
            comet_side: comet_window(geom.rim_comet_side.total_len, comet_p),
            star_sin,
            star_cos,
            star_r: STAR_RADIUS * star_scale,
        }
    }

    #[inline]
    fn shade(&self, dx: f32, dy: f32) -> [f32; 4] {
        let ix = 512.0 + dx * self.inv_icon;
        let iy = 512.0 + dy * self.inv_icon;
        let aa = self.aa;

        // 1. Soft outer ambient rose glow around the floating badge
        let r_amb = dx.hypot(dy) / self.ambient_r;
        let amb = self.ambient_glow_op * (-r_amb * r_amb * 2.8).exp();
        let mut col = [ACCENT[0] * amb, ACCENT[1] * amb, ACCENT[2] * amb, amb];

        // 2. Obsidian squircle tile body (40..984, half=472, rx=224)
        let tile_cov = ((0.5 * aa - sd_rounded_box(ix, iy, 472.0, 224.0)) / aa).clamp(0.0, 1.0);
        if tile_cov > 0.0 && self.bg_op > 0.0 {
            let gt = (((ix - 120.0) * 780.0 + (iy - 60.0) * 900.0) / (780.0 * 780.0 + 900.0 * 900.0)).clamp(0.0, 1.0);
            let mut tile_rgb = lerp3(BG_TOP, BG_BOT, gt);
            if self.inner_glow_op > 0.0 {
                let rg = ((ix - 512.0).hypot(iy - 492.0) / 430.0).clamp(0.0, 1.0);
                let ga = 0.40 * self.inner_glow_op * (1.0 - rg) * (1.0 - rg);
                for c in 0..3 {
                    tile_rgb[c] = (tile_rgb[c] * (1.0 - ga) + GLOW_PINK[c] * ga).min(1.0);
                }
            }
            over(&mut col, tile_rgb, tile_cov * self.bg_op);
        }

        // 3. Split squircle rim & viewfinder corner brackets
        self.shade_frame_lines(&mut col, ix, iy);
        // 4. Sequential center-out `幕` kanji strokes
        self.shade_kanji(&mut col, ix, iy);
        // 5. S4 payoff: diagonal glass sheen + colliding #FF9CB8 outline comets + flat ✦ star
        self.shade_payoff(&mut col, ix, iy, tile_cov);
        col
    }

    #[inline]
    fn shade_frame_lines(&self, col: &mut [f32; 4], ix: f32, iy: f32) {
        let aa = self.aa;
        if self.rim_op > 0.0 {
            let g = self.geom;
            let d_rim =
                g.rim_l.dist_range(ix, iy, 0.0, g.rim_l.total_len * self.rim_p, aa).min(g.rim_r.dist_range(ix, iy, 0.0, g.rim_r.total_len * self.rim_p, aa));
            let cov = ((g.rim_l.half_width + 0.5 * aa - d_rim) / aa).clamp(0.0, 1.0);
            over(col, RIM_COLOR, cov * self.rim_op);
        }
        if self.br_op > 0.0 {
            let d_br = self.geom.brackets.iter().map(|b| b.dist_range(ix, iy, 0.0, b.total_len * self.br_p, aa)).fold(f32::INFINITY, f32::min);
            let cov = ((self.geom.brackets[0].half_width + 0.5 * aa - d_br) / aa).clamp(0.0, 1.0);
            over(col, ACCENT, cov * self.br_op);
        }
    }

    #[inline]
    fn shade_kanji(&self, col: &mut [f32; 4], ix: f32, iy: f32) {
        let aa = self.aa;
        let mut kanji_a = 0.0_f32;
        for (st, step_idx) in &self.geom.kanji {
            let op = self.step_op[*step_idx];
            if op <= 0.0 {
                continue;
            }
            let d = st.dist_range(ix, iy, 0.0, st.total_len * self.step_p[*step_idx], aa);
            kanji_a = kanji_a.max(((st.half_width + 0.5 * aa - d) / aa).clamp(0.0, 1.0) * op);
        }
        if kanji_a > 0.0 {
            let kt = (((ix - 230.0) * 564.0 + (iy - 168.0) * 688.0) / (564.0 * 564.0 + 688.0 * 688.0)).clamp(0.0, 1.0);
            let k_rgb = if kt < 0.48 { lerp3(KANJI_TOP, KANJI_MID, kt / 0.48) } else { lerp3(KANJI_MID, KANJI_BOT, (kt - 0.48) / 0.52) };
            over(col, k_rgb, kanji_a);
        }
    }

    #[inline]
    fn shade_payoff(&self, col: &mut [f32; 4], ix: f32, iy: f32, tile_cov: f32) {
        let aa = self.aa;
        if self.sheen_op > 0.0 && tile_cov > 0.0 {
            let w = (ix - iy) - self.sheen_s;
            let band1 = if (-170.0..=130.0).contains(&w) {
                let u = (w + 170.0) / 300.0;
                let env = if u < 0.58 { u / 0.58 } else { (1.0 - u) / 0.42 };
                env * env * 0.58
            } else {
                0.0
            };
            let band2 = if (146.0..=210.0).contains(&w) { ((w - 146.0) / 8.0).min((210.0 - w) / 8.0).clamp(0.0, 1.0) * 0.42 } else { 0.0 };
            over(col, SHEEN_PINK, band1.max(band2) * self.sheen_op * tile_cov);
        }
        if self.comet_op > 0.0 {
            let g = self.geom;
            let d_c = g.rim_comet_top.dist_range(ix, iy, self.comet_top.0, self.comet_top.1, aa).min(g.rim_comet_side.dist_range(
                ix,
                iy,
                self.comet_side.0,
                self.comet_side.1,
                aa,
            ));
            let cov = ((g.rim_comet_top.half_width + 0.5 * aa - d_c) / aa).clamp(0.0, 1.0);
            over(col, SHEEN_PINK, cov * self.comet_op);
        }
        if self.star_r > aa * 0.5 {
            let sx = ix - STAR_X;
            let sy = iy - STAR_Y;
            if sx.abs() <= self.star_r + aa && sy.abs() <= self.star_r + aa {
                let lx = sx * self.star_cos + sy * self.star_sin;
                let ly = -sx * self.star_sin + sy * self.star_cos;
                let cov = ((0.5 * aa - sd_sparkle(lx, ly, self.star_r)) / aa).clamp(0.0, 1.0);
                over(col, SHEEN_PINK, cov);
            }
        }
    }
}

fn payoff_params(payoff_t: Option<f32>) -> (f32, f32, f32, f32, f32, f32, f32) {
    let Some(pt) = payoff_t else {
        return (1.0, 0.0, -1300.0, 0.0, 0.0, 0.0, 0.0);
    };
    let up = expo_out(seg(pt, 0.0, 0.12), 11.0);
    let dn = expo_out(seg(pt, 0.12, 0.48), 9.0);
    let bump = 1.0 + 0.08 * up * (1.0 - dn);
    let glow_spike = 0.30 * up * (1.0 - dn);

    let su = seg(pt, 0.0, 0.36);
    let sheen_s = -1240.0 + expo_out(su, 3.2) * 2340.0;
    let sheen_op = if su <= 0.002 || su >= 0.998 { 0.0 } else { (su / 0.12).clamp(0.0, 1.0) * ((1.0 - su) / 0.25).clamp(0.0, 1.0) * 0.70 };

    let ru = seg(pt, 0.02, 0.30);
    let comet_p = expo_out(ru, 3.0);
    let comet_op = if ru <= 0.01 { 0.0 } else { (1.0 - expo_out(seg(pt, 0.22, 0.42), 6.0)) * 0.96 };

    let star_scale = expo_out(seg(pt, 0.22, 0.36), 9.0) * (1.0 - expo_in(seg(pt, 0.36, 0.70), 6.5));
    (bump, glow_spike, sheen_s, sheen_op, comet_p, comet_op, star_scale)
}

#[inline]
fn comet_window(total_len: f32, p: f32) -> (f32, f32) {
    let seg_len = total_len * 0.34;
    let hi = p * (total_len + seg_len * 0.3);
    ((hi - seg_len).max(0.0), hi.min(total_len))
}

/// Draws one frame `t` seconds after the splash appeared, `side` × `side` pixels, into `out` as
/// premultiplied BGRA (what `UpdateLayeredWindow` takes). `fade` scales the whole frame (1 shown,
/// 0 gone).
pub fn draw_frame(out: &mut [u8], side: usize, t: f32, fade: f32, _logo: Option<&Logo>) {
    draw_splash_frame(out, side, t, None, fade);
}

/// Draws one frame with optional S4 ready-payoff elapsed time `payoff_t` (`Some(0.0..=0.70)` once
/// the app signals ready and the initial draw has completed).
pub fn draw_splash_frame(out: &mut [u8], side: usize, t: f32, payoff_t: Option<f32>, fade: f32) {
    let fade = fade.clamp(0.0, 1.0);
    if fade <= 0.0 || side == 0 {
        out.fill(0);
        return;
    }
    let state = FrameState::eval(side, t, payoff_t, fade);
    let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    for py in 0..side {
        let dy = py as f32 + 0.5 - state.center;
        let row = py * side * 4;
        for px in 0..side {
            let col = state.shade(px as f32 + 0.5 - state.center, dy);
            let i = row + px * 4;
            let a8 = to8(col[3] * fade);
            out[i] = to8(col[2] * fade).min(a8);
            out[i + 1] = to8(col[1] * fade).min(a8);
            out[i + 2] = to8(col[0] * fade).min(a8);
            out[i + 3] = a8;
        }
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win {
    use super::{DRAW_DONE, FADE_OUT, Instant, MAX_SHOWN, Ordering, PAYOFF_DURATION, SIDE_96DPI, draw_splash_frame, expo_out};
    use std::sync::atomic::AtomicBool;
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDC, HGDIOBJ, ReleaseDC, SelectObject,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, SetThreadDpiAwarenessContext};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetSystemMetrics, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SM_CXSCREEN,
        SM_CYSCREEN, SW_SHOWNOACTIVATE, ShowWindow, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };
    use windows::core::w;

    extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // SAFETY: the default procedure for our own window's messages.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub(super) fn run(done: &AtomicBool) -> Result<(), String> {
        // SAFETY: per-thread DPI awareness for this thread's own window only; the process-wide
        // setting stays winit's to make.
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        // SAFETY: plain query.
        let dpi = unsafe { GetDpiForSystem() }.max(96);
        let side = (SIDE_96DPI * dpi as f32 / 96.0).round() as i32;
        // SAFETY: plain queries.
        let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        // SAFETY: the module handle of this executable.
        let instance = unsafe { GetModuleHandleW(None) }.map_err(|e| e.to_string())?;
        let class = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: instance.into(), lpszClassName: w!("MakuEditorSplash"), ..Default::default() };
        // SAFETY: registering our own class (fails harmlessly when already registered).
        unsafe { RegisterClassW(&class) };
        // SAFETY: a click-through popup layered window of our own class, never activated.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                w!("MakuEditorSplash"),
                w!("Maku Editor"),
                WS_POPUP,
                (sw - side) / 2,
                (sh - side) / 2,
                side,
                side,
                None,
                None,
                Some(instance.into()),
                None,
            )
        }
        .map_err(|e| e.to_string())?;
        let result = animate(hwnd, side, done);
        // SAFETY: our own window, on the thread that made it.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        result
    }

    fn animate(hwnd: HWND, side: i32, done: &AtomicBool) -> Result<(), String> {
        let n = side as usize;
        let header = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: side,
            biHeight: -side, // top-down rows
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        // SAFETY: the screen DC, released below.
        let screen = unsafe { GetDC(None) };
        // SAFETY: a memory DC compatible with the screen, deleted below.
        let mem = unsafe { CreateCompatibleDC(Some(screen)) };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: a 32-bit top-down DIB of side × side pixels; `bits` points at its pixels.
        let bitmap = unsafe { CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut bits, None, 0) }.map_err(|e| e.to_string());
        let bitmap = match bitmap {
            Ok(b) if !bits.is_null() => b,
            Ok(b) => {
                // SAFETY: releasing what was created above.
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(b.0));
                    let _ = DeleteDC(mem);
                    ReleaseDC(None, screen);
                }
                return Err("no pixels for the splash".into());
            }
            Err(e) => {
                // SAFETY: releasing what was created above.
                unsafe {
                    let _ = DeleteDC(mem);
                    ReleaseDC(None, screen);
                }
                return Err(e);
            }
        };
        // SAFETY: selecting our bitmap into our DC; the previous object is put back below.
        let old = unsafe { SelectObject(mem, HGDIOBJ(bitmap.0)) };
        // SAFETY: the DIB's pixel memory, n × n × 4 bytes, alive until DeleteObject below and
        // written only by this thread.
        let pixels: &mut [u8] = unsafe { std::slice::from_raw_parts_mut(bits.cast::<u8>(), n * n * 4) };

        let start = Instant::now();
        draw_splash_frame(pixels, n, 0.0, None, 1.0);
        let present = |hwnd: HWND| {
            let size = SIZE { cx: side, cy: side };
            let origin = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            // SAFETY: our window, our DC holding our bitmap, and stack values that outlive the call.
            unsafe { UpdateLayeredWindow(hwnd, Some(screen), None, Some(&size), Some(mem), Some(&origin), COLORREF(0), Some(&blend), ULW_ALPHA) }
        };
        let _ = present(hwnd);
        // SAFETY: showing our own window without activating it.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }

        let mut payoff_start: Option<f32> = None;
        let mut msg = MSG::default();
        loop {
            // SAFETY: pumping this thread's messages.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            let elapsed = start.elapsed();
            let t = elapsed.as_secs_f32();
            if payoff_start.is_none() && (done.load(Ordering::Relaxed) || elapsed > MAX_SHOWN) {
                payoff_start = Some(t.max(DRAW_DONE));
            }
            let payoff_t = payoff_start.and_then(|ps| (t >= ps).then_some(t - ps));
            let fade = match payoff_t {
                Some(pt) if pt >= PAYOFF_DURATION => {
                    let ex = ((pt - PAYOFF_DURATION) / FADE_OUT).clamp(0.0, 1.0);
                    1.0 - expo_out(ex, 9.0)
                }
                _ => 1.0,
            };
            if fade <= 0.002 {
                break;
            }
            draw_splash_frame(pixels, n, t, payoff_t, fade);
            let _ = present(hwnd);
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        // SAFETY: putting back the DC's original object and releasing what was created above.
        unsafe {
            SelectObject(mem, old);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel_at(buf: &[u8], side: usize, x: usize, y: usize) -> [u8; 4] {
        let i = (y * side + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    fn alpha_at(buf: &[u8], side: usize, x: usize, y: usize) -> u8 {
        pixel_at(buf, side, x, y)[3]
    }

    #[test]
    fn the_logo_fades_in_and_the_frame_fades_out() {
        let side = 64;
        let logo: Logo = (2, 2, vec![255; 16]);
        let mut early = vec![0; side * side * 4];
        let mut later = vec![0; side * side * 4];
        let mut gone = vec![0; side * side * 4];
        draw_frame(&mut early, side, 0.0, 1.0, Some(&logo));
        draw_frame(&mut later, side, 1.0, 1.0, Some(&logo));
        draw_frame(&mut gone, side, 1.0, 0.0, Some(&logo));
        let c = side / 2;
        assert!(alpha_at(&later, side, c, c) > alpha_at(&early, side, c, c), "the badge appears");
        assert!(gone.iter().skip(3).step_by(4).all(|&a| a == 0), "a finished splash is fully transparent");
        // premultiplied: no channel brighter than its alpha
        for px in later.as_chunks::<4>().0 {
            assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
        }
    }

    #[test]
    fn s4_payoff_evokes_matched_pink_star_at_rim_apex() {
        let side = 160;
        let mut before = vec![0; side * side * 4];
        let mut peak = vec![0; side * side * 4];
        let mut after = vec![0; side * side * 4];
        draw_splash_frame(&mut before, side, 1.0, Some(0.05), 1.0);
        draw_splash_frame(&mut peak, side, 1.35, Some(0.36), 1.0);
        draw_splash_frame(&mut after, side, 1.75, Some(0.70), 1.0);

        // Locate the upper-right rim apex pixel at peak (including scale bump at pt=0.36).
        let up = expo_out(seg(0.36, 0.0, 0.12), 11.0);
        let dn = expo_out(seg(0.36, 0.12, 0.48), 9.0);
        let bump = 1.0 + 0.08 * up * (1.0 - dn);
        let icon_side = side as f32 * 0.68 * bump;
        let sx = (side as f32 * 0.5 + (STAR_X - 512.0) / 1024.0 * icon_side).round() as usize;
        let sy = (side as f32 * 0.5 + (STAR_Y - 512.0) / 1024.0 * icon_side).round() as usize;

        let p_before = pixel_at(&before, side, sx, sy);
        let p_peak = pixel_at(&peak, side, sx, sy);
        let p_after = pixel_at(&after, side, sx, sy);
        // Premultiplied BGRA at peak should match #FF9CB8 (R=255, G=156, B=184, A=255).
        assert!(p_peak[2] >= 245 && p_peak[1] >= 145 && p_peak[0] >= 170 && p_peak[3] >= 245, "expected #FF9CB8 star at rim apex, got BGRA {p_peak:?}");
        assert!(p_peak[2] > p_before[2] + 60, "star brightens at payoff peak vs pre-peak {p_before:?}");
        assert!(p_after[2] < p_peak[2] - 60, "star returns to 0% after payoff completes {p_after:?}");
        for px in peak.as_chunks::<4>().0 {
            assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3], "premultiplied invariant");
        }
    }
}
