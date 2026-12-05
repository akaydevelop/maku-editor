//! Mod: Maku Editor's start-up splash on Windows. A borderless, per-pixel transparent window shows
//! the app logo animating (a pop-in, a soft pulsing pink glow and a turning loading arc) from the
//! first milliseconds of the process, on its own thread, while the main window's graphics device
//! and the editor start. The app calls [`Splash::finish`] once its window has painted; the splash
//! then fades out and closes. It never takes the keyboard focus and closes itself after
//! [`MAX_SHOWN`] whatever happens.
//!
//! The window is a raw Win32 layered window (no second winit event loop: winit allows one per
//! process, and eframe's is created later on the main thread). Frames are drawn in software
//! ([`draw_frame`], safe code) and handed to `UpdateLayeredWindow`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The splash closes itself after this long even when the app never says it is ready.
pub const MAX_SHOWN: Duration = Duration::from_secs(20);
/// Fade-out once the app is ready.
const FADE_OUT: f32 = 0.18;
/// Side of the square splash window at 100 % scaling, in pixels.
const SIDE_96DPI: f32 = 260.0;
/// The accent colour (#EC7F94), for the glow and the loading arc.
const ACCENT: [f32; 3] = [236.0 / 255.0, 127.0 / 255.0, 148.0 / 255.0];

/// A logo image: width, height and straight (non-premultiplied) RGBA8 pixels.
pub type Logo = (u32, u32, Vec<u8>);

/// The running splash. Dropping it is the same as [`Splash::finish`].
pub struct Splash {
    done: Arc<AtomicBool>,
}

impl Splash {
    /// Shows the splash on a thread of its own. `logo` runs on that thread (decoding the image
    /// there keeps it off the start-up path); `None` shows only the glow and the arc.
    pub fn show(logo: impl FnOnce() -> Option<Logo> + Send + 'static) -> Self {
        let done = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&done);
        let spawned = std::thread::Builder::new().name("splash".into()).spawn(move || {
            #[cfg(target_os = "windows")]
            if let Err(e) = win::run(logo, &flag) {
                log::debug!("start-up splash unavailable: {e}");
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = (logo, flag);
            }
        });
        if let Err(e) = spawned {
            log::debug!("start-up splash thread: {e}");
        }
        Self { done }
    }

    /// The app is ready: fade out and close. Safe to call more than once.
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

fn smoothstep(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Ease-out with a little overshoot (the logo "pops" in).
fn ease_out_back(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let c1 = 1.4_f32;
    let c3 = c1 + 1.0;
    1.0 + c3 * (x - 1.0).powi(3) + c1 * (x - 1.0).powi(2)
}

/// Samples a straight-alpha RGBA image bilinearly at (`u`, `v`) in 0..1; returns premultiplied
/// RGBA in 0..1.
fn sample(logo: &Logo, u: f32, v: f32) -> [f32; 4] {
    let (w, h, px) = logo;
    let (w, h) = (*w as usize, *h as usize);
    if w == 0 || h == 0 || px.len() < w * h * 4 || !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
        return [0.0; 4];
    }
    let x = u * w as f32 - 0.5;
    let y = v * h as f32 - 0.5;
    let x0 = x.floor().max(0.0) as usize;
    let y0 = y.floor().max(0.0) as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = (x - x0 as f32).clamp(0.0, 1.0);
    let fy = (y - y0 as f32).clamp(0.0, 1.0);
    let at = |xx: usize, yy: usize| {
        let i = (yy * w + xx) * 4;
        let a = f32::from(px[i + 3]) / 255.0;
        [f32::from(px[i]) / 255.0 * a, f32::from(px[i + 1]) / 255.0 * a, f32::from(px[i + 2]) / 255.0 * a, a]
    };
    let (p00, p10, p01, p11) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    let mut out = [0.0; 4];
    for c in 0..4 {
        let top = p00[c] + (p10[c] - p00[c]) * fx;
        let bottom = p01[c] + (p11[c] - p01[c]) * fx;
        out[c] = top + (bottom - top) * fy;
    }
    out
}

/// Draws one frame `t` seconds after the splash appeared, `side` × `side` pixels, into `out` as
/// premultiplied BGRA (what `UpdateLayeredWindow` takes). `fade` scales the whole frame (1 shown,
/// 0 gone).
pub fn draw_frame(out: &mut [u8], side: usize, t: f32, fade: f32, logo: Option<&Logo>) {
    let s = side as f32;
    let c = s / 2.0;
    let appear = smoothstep(t / 0.28) * fade.clamp(0.0, 1.0);
    let scale = 0.78 + 0.22 * ease_out_back(t / 0.5);
    let logo_side = s * 0.56 * scale;
    let glow_r = s * 0.36;
    let pulse = 0.5 + 0.5 * (t * std::f32::consts::TAU / 1.6).sin();
    let glow_a = (0.20 + 0.14 * pulse) * appear;
    // loading arc: a quarter turn of the ring, going round once a second
    let ring_r = s * 0.43;
    let ring_w = (s * 0.012).max(1.5);
    let head = (t * std::f32::consts::TAU) % std::f32::consts::TAU;
    let arc_len = std::f32::consts::FRAC_PI_2;
    let arc_a = smoothstep((t - 0.25) / 0.3) * appear;
    for y in 0..side {
        for x in 0..side {
            let dx = x as f32 + 0.5 - c;
            let dy = y as f32 + 0.5 - c;
            let r = (dx * dx + dy * dy).sqrt();
            // glow behind the logo
            let g = glow_a * (-(r / glow_r).powi(2) * 2.2).exp();
            let mut col = [ACCENT[0] * g, ACCENT[1] * g, ACCENT[2] * g, g];
            // the arc, over the glow
            let ring = (1.0 - ((r - ring_r).abs() - ring_w / 2.0).max(0.0)).clamp(0.0, 1.0);
            if ring > 0.0 && arc_a > 0.0 {
                let ang = dy.atan2(dx).rem_euclid(std::f32::consts::TAU);
                let behind = (head - ang).rem_euclid(std::f32::consts::TAU);
                if behind < arc_len {
                    let a = ring * arc_a * (1.0 - behind / arc_len);
                    for i in 0..3 {
                        col[i] = ACCENT[i] * a + col[i] * (1.0 - a);
                    }
                    col[3] = a + col[3] * (1.0 - a);
                }
            }
            // the logo, over both
            if let Some(logo) = logo {
                let u = (dx / logo_side) + 0.5;
                let v = (dy / logo_side) + 0.5;
                let p = sample(logo, u, v);
                let a = p[3] * appear;
                if a > 0.0 {
                    for i in 0..3 {
                        col[i] = p[i] * appear + col[i] * (1.0 - a);
                    }
                    col[3] = a + col[3] * (1.0 - a);
                }
            }
            let i = (y * side + x) * 4;
            let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            out[i] = to8(col[2]);
            out[i + 1] = to8(col[1]);
            out[i + 2] = to8(col[0]);
            out[i + 3] = to8(col[3]);
        }
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod win {
    use super::{FADE_OUT, Instant, Logo, MAX_SHOWN, Ordering, SIDE_96DPI, draw_frame};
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
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };
    use windows::core::w;

    extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // SAFETY: the default procedure for our own window's messages.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub(super) fn run(logo: impl FnOnce() -> Option<Logo>, done: &AtomicBool) -> Result<(), String> {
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
        // SAFETY: a popup layered window of our own class, never activated.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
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
        let result = animate(hwnd, side, logo, done);
        // SAFETY: our own window, on the thread that made it.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        result
    }

    fn animate(hwnd: HWND, side: i32, logo: impl FnOnce() -> Option<Logo>, done: &AtomicBool) -> Result<(), String> {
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
        // the first frame (glow only) goes up before the logo is decoded
        draw_frame(pixels, n, 0.0, 1.0, None);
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
        let logo = logo();
        let mut finishing: Option<Instant> = None;
        let mut msg = MSG::default();
        loop {
            // SAFETY: pumping this thread's messages.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if finishing.is_none() && (done.load(Ordering::Relaxed) || start.elapsed() > MAX_SHOWN) {
                finishing = Some(Instant::now());
            }
            let fade = finishing.map_or(1.0, |f| 1.0 - f.elapsed().as_secs_f32() / FADE_OUT);
            if fade <= 0.0 {
                break;
            }
            draw_frame(pixels, n, start.elapsed().as_secs_f32(), fade, logo.as_ref());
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

    fn alpha_at(buf: &[u8], side: usize, x: usize, y: usize) -> u8 {
        buf[(y * side + x) * 4 + 3]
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
        assert!(alpha_at(&later, side, c, c) > alpha_at(&early, side, c, c), "the logo appears");
        assert!(gone.iter().skip(3).step_by(4).all(|&a| a == 0), "a finished splash is fully transparent");
        // premultiplied: no channel brighter than its alpha
        for px in later.as_chunks::<4>().0 {
            assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
        }
    }
}
