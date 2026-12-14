//! Mod: fix 1-pixel vertical blur on unmaximized borderless windows on Windows.
//!
//! winit's `WM_NCCALCSIZE` handler for undecorated windows with `MARKER_UNDECORATED_SHADOW`
//! shifts both `rgrc[0].top` and `rgrc[0].bottom` by `+1` when the window is not maximized,
//! keeping `ClientRect.height == WindowRect.height` while pushing `ClientRect.bottom` one pixel
//! past `WindowRect.bottom`. DWM clips the presentation rect to `WindowRect` (`height - 1` rows
//! starting at `WindowRect.top + 1`), while `GetClientRect` / `WM_SIZE` tells `wgpu` DX12 to
//! allocate a `width × height` swapchain (`DXGI_SCALING_STRETCH`). DWM therefore bilinearly
//! downscales `height → height - 1` vertically, peaking at a half-pixel blur across the middle of
//! the window; maximizing bypasses the `+1` shift and restores 1:1 sharpness.
//!
//! This module subclasses the UI thread's resizable top-level windows and, whenever `winit`
//! applies that exact `+1/+1` shift on an unmaximized window, restores `rgrc[0]` to the window
//! rect (`ClientRect == WindowRect`) and extends the DWM frame by 1 px at the bottom edge so
//! Windows keeps the native drop shadow, rounded corners, and accent border without stretching
//! the swapchain.

/// Restores `(top, bottom)` when `winit`'s `MARKER_UNDECORATED_SHADOW` hack shifted both edges
/// down by 1 px on an unmaximized undecorated window (`WM_NCCALCSIZE` returned 0).
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn undo_winit_shadow_shift(orig_top: i32, orig_bottom: i32, top: &mut i32, bottom: &mut i32) -> bool {
    if orig_top.checked_add(1) == Some(*top) && orig_bottom.checked_add(1) == Some(*bottom) {
        *top = orig_top;
        *bottom = orig_bottom;
        true
    } else {
        false
    }
}

/// Ensure every resizable top-level window on the calling thread uses a 1:1 client rect when
/// unmaximized. Returns how many windows were newly subclassed; a no-op off Windows.
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub fn fix_undecorated_windows() -> usize {
    imp::fix_undecorated_windows()
}

#[cfg(not(target_os = "windows"))]
pub fn fix_undecorated_windows() -> usize {
    0
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod imp {
    use std::cell::RefCell;
    use std::collections::HashSet;

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Controls::MARGINS;
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumThreadWindows, GWL_STYLE, GetWindowLongW, GetWindowRect, IsZoomed, NCCALCSIZE_PARAMS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOCOPYBITS,
        SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos, WM_DWMCOMPOSITIONCHANGED, WM_NCCALCSIZE, WM_NCDESTROY, WS_THICKFRAME,
    };
    use windows::core::BOOL;

    /// Distinct from `craft-win32`'s subclass ID (`0x4352_5733`).
    const SUBCLASS_ID: usize = 0x4D41_4B55;

    thread_local! {
        static SUBCLASSED: RefCell<HashSet<isize>> = RefCell::new(HashSet::new());
        static SHADOW_APPLIED: RefCell<HashSet<isize>> = RefCell::new(HashSet::new());
    }

    pub(super) fn fix_undecorated_windows() -> usize {
        let mut pending: Vec<HWND> = Vec::new();
        // SAFETY: `enum_proc` receives valid thread-owned HWNDs and writes only to `pending`,
        // which outlives the synchronous `EnumThreadWindows` call.
        unsafe {
            let _ = EnumThreadWindows(GetCurrentThreadId(), Some(enum_proc), LPARAM((&mut pending as *mut Vec<HWND>) as isize));
        }
        let mut installed = 0;
        for hwnd in pending {
            let key = hwnd.0 as isize;
            // SAFETY: `hwnd` belongs to the calling thread and `subclass_proc` has static
            // lifetime; `SUBCLASS_ID` uniquely identifies this hook.
            let ok = unsafe { SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0) }.as_bool();
            if !ok {
                continue;
            }
            SUBCLASSED.with(|set| {
                set.borrow_mut().insert(key);
            });
            installed += 1;
            // If winit already shifted the client rect down by 1 px before this hook attached,
            // trigger a single frame recalculation so our subclass snaps it back to 1:1.
            if has_one_pixel_top_shift(hwnd) {
                // SAFETY: `hwnd` is a live window on this thread; `SWP_FRAMECHANGED` sends
                // `WM_NCCALCSIZE` without moving, resizing or activating the window.
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        0,
                        0,
                        0,
                        0,
                        SWP_FRAMECHANGED | SWP_NOCOPYBITS | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
            }
        }
        installed
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let key = hwnd.0 as isize;
        let already = SUBCLASSED.with(|set| set.borrow().contains(&key));
        if !already {
            // SAFETY: `hwnd` is enumerated by `EnumThreadWindows` for the current thread.
            let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
            if (style & WS_THICKFRAME.0) != 0 {
                // SAFETY: `lparam` is the `&mut Vec<HWND>` passed by `fix_undecorated_windows`.
                let pending = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
                pending.push(hwnd);
            }
        }
        BOOL(1)
    }

    fn has_one_pixel_top_shift(hwnd: HWND) -> bool {
        // SAFETY: `hwnd` is a live window on this thread; both `rect` and `origin` are valid out
        // pointers.
        unsafe {
            if IsZoomed(hwnd).as_bool() {
                return false;
            }
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_err() {
                return false;
            }
            let mut origin = POINT { x: 0, y: 0 };
            if !ClientToScreen(hwnd, &mut origin).as_bool() {
                return false;
            }
            rect.top.checked_add(1) == Some(origin.y) && rect.left == origin.x
        }
    }

    fn apply_dwm_shadow(hwnd: HWND) {
        let margins = MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 0, cyBottomHeight: 1 };
        // SAFETY: `hwnd` is a live window on this thread and `margins` is a valid `MARGINS`.
        let _ = unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) };
    }

    unsafe extern "system" fn subclass_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _uid: usize, _ref_data: usize) -> LRESULT {
        let key = hwnd.0 as isize;
        if msg == WM_NCCALCSIZE && wparam.0 != 0 && lparam.0 != 0 {
            // SAFETY: For `WM_NCCALCSIZE` with `wparam != 0`, Windows guarantees `lparam` points
            // to a writable `NCCALCSIZE_PARAMS` for the duration of the message.
            let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
            let orig_top = params.rgrc[0].top;
            let orig_bottom = params.rgrc[0].bottom;
            // SAFETY: forwards to the next procedure in the subclass chain (`craft-win32` / winit).
            let res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            // SAFETY: `IsZoomed` only queries the window handle.
            let zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
            if res.0 == 0 && !zoomed {
                // SAFETY: `lparam` remains valid after `DefSubclassProc` returns.
                let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
                if super::undo_winit_shadow_shift(orig_top, orig_bottom, &mut params.rgrc[0].top, &mut params.rgrc[0].bottom) {
                    let first = SHADOW_APPLIED.with(|set| set.borrow_mut().insert(key));
                    if first {
                        apply_dwm_shadow(hwnd);
                    }
                }
            }
            return res;
        }
        if msg == WM_DWMCOMPOSITIONCHANGED {
            let had_shadow = SHADOW_APPLIED.with(|set| set.borrow().contains(&key));
            if had_shadow {
                apply_dwm_shadow(hwnd);
            }
        }
        if msg == WM_NCDESTROY {
            SUBCLASSED.with(|set| {
                set.borrow_mut().remove(&key);
            });
            SHADOW_APPLIED.with(|set| {
                set.borrow_mut().remove(&key);
            });
            // SAFETY: removes this subclass before the window is destroyed, then forwards.
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID) };
        }
        // SAFETY: forwards unhandled messages down the subclass chain.
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }
}

#[cfg(test)]
mod tests {
    use super::undo_winit_shadow_shift;

    #[test]
    fn restores_exact_winit_one_pixel_shadow_shift() {
        let (mut top, mut bottom) = (287, 1267);
        assert!(undo_winit_shadow_shift(286, 1266, &mut top, &mut bottom));
        assert_eq!((top, bottom), (286, 1266));
    }

    #[test]
    fn leaves_decorated_and_unshifted_rects_alone() {
        // Decorated window: top pushed down by caption, bottom pulled up by frame.
        let (mut top, mut bottom) = (317, 1258);
        assert!(!undo_winit_shadow_shift(286, 1266, &mut top, &mut bottom));
        assert_eq!((top, bottom), (317, 1258));

        // Fullscreen / already 1:1 undecorated window.
        let (mut top, mut bottom) = (0, 1440);
        assert!(!undo_winit_shadow_shift(0, 1440, &mut top, &mut bottom));
        assert_eq!((top, bottom), (0, 1440));
    }
}
