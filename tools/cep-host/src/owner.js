// Ties extension windows to FilmCraft's main window (Windows):
// - Standalone dialogs (`ModalDialog` / `Modeless` / popped-out panels) are owned windows of
//   FilmCraft's HWND, staying above it without a taskbar button.
// - Docked panels (`Panel` / `Dashboard`) are frameless owned tool windows with DWM shadow and
//   Windows 11 rounded corners disabled, positioned in exact physical screen pixels over their
//   FilmCraft dock body rect (`ClientToScreen` + `SetWindowPos`) and clipped with `SetWindowRgn`
//   around any overlapping egui menus, popups, tooltips, or floating panels.
'use strict';

let api = null;
function win32() {
  if (api !== null) return api;
  api = false;
  if (process.platform !== 'win32') return api;
  try {
    const koffi = require('koffi');
    const user32 = koffi.load('user32.dll');
    const gdi32 = koffi.load('gdi32.dll');
    let dwm = null;
    try {
      const dwmapi = koffi.load('dwmapi.dll');
      dwm = {
        DwmSetWindowAttribute: dwmapi.func('int32 __stdcall DwmSetWindowAttribute(intptr hwnd, uint32 attr, _In_ uint32 *val, uint32 size)'),
      };
    } catch {}
    const RECT = koffi.struct('RECT', { left: 'int32', top: 'int32', right: 'int32', bottom: 'int32' });
    const POINT = koffi.struct('POINT', { x: 'int32', y: 'int32' });
    const EnumProc = koffi.proto('bool __stdcall EnumProc(intptr hwnd, intptr lparam)');
    api = {
      koffi,
      EnumProc,
      EnumWindows: user32.func('bool __stdcall EnumWindows(EnumProc *cb, intptr lparam)'),
      GetWindowThreadProcessId: user32.func('uint32 __stdcall GetWindowThreadProcessId(intptr hwnd, _Out_ uint32 *pid)'),
      IsWindowVisible: user32.func('bool __stdcall IsWindowVisible(intptr hwnd)'),
      IsIconic: user32.func('bool __stdcall IsIconic(intptr hwnd)'),
      GetWindow: user32.func('intptr __stdcall GetWindow(intptr hwnd, uint32 cmd)'),
      GetWindowRect: user32.func('bool __stdcall GetWindowRect(intptr hwnd, _Out_ RECT *rect)'),
      GetClientRect: user32.func('bool __stdcall GetClientRect(intptr hwnd, _Out_ RECT *rect)'),
      ClientToScreen: user32.func('bool __stdcall ClientToScreen(intptr hwnd, _Inout_ POINT *pt)'),
      GetWindowLongPtrW: user32.func('intptr __stdcall GetWindowLongPtrW(intptr hwnd, int32 index)'),
      SetWindowLongPtrW: user32.func('intptr __stdcall SetWindowLongPtrW(intptr hwnd, int32 index, intptr value)'),
      SetWindowPos: user32.func('bool __stdcall SetWindowPos(intptr hwnd, intptr insertAfter, int32 x, int32 y, int32 cx, int32 cy, uint32 flags)'),
      ShowWindow: user32.func('bool __stdcall ShowWindow(intptr hwnd, int32 cmdShow)'),
      SetWindowRgn: user32.func('int32 __stdcall SetWindowRgn(intptr hwnd, intptr hrgn, bool redraw)'),
      SetForegroundWindow: user32.func('bool __stdcall SetForegroundWindow(intptr hwnd)'),
      CreateRectRgn: gdi32.func('intptr __stdcall CreateRectRgn(int32 x1, int32 y1, int32 x2, int32 y2)'),
      CombineRgn: gdi32.func('int32 __stdcall CombineRgn(intptr dest, intptr src1, intptr src2, int32 mode)'),
      DeleteObject: gdi32.func('bool __stdcall DeleteObject(intptr obj)'),
      dwm,
      RECT,
      POINT,
    };
  } catch (e) {
    api = false;
  }
  return api;
}

const GW_OWNER = 4;
const GWLP_HWNDPARENT = -8;
const GWL_EXSTYLE = -20;
const WS_EX_TOOLWINDOW = 0x00000080;
const WS_EX_APPWINDOW = 0x00040000;
const SWP_NOZORDER = 0x0004;
const SWP_NOACTIVATE = 0x0010;
const SWP_FRAMECHANGED = 0x0020;
const SWP_NOOWNERZORDER = 0x0200;
const SWP_NOMOVE = 0x0002;
const SWP_NOSIZE = 0x0001;
const SW_HIDE = 0;
const SW_SHOWNOACTIVATE = 4;
const RGN_DIFF = 4;
const DWMWA_NCRENDERING_POLICY = 2;
const DWMNCRP_DISABLED = 1;
const DWMWA_WINDOW_CORNER_PREFERENCE = 33;
const DWMWCP_DONOTROUND = 1;

function hwndOf(win) {
  if (!win || win.isDestroyed()) return 0;
  const buf = win.getNativeWindowHandle();
  return buf.length >= 8 ? Number(buf.readBigUInt64LE(0)) : buf.readUInt32LE(0);
}

/** The visible, unowned top-level window of process `pid` with the largest area (its main window), or 0. */
function mainWindowOf(pid) {
  const w = win32();
  if (!w || !pid) return 0;
  let best = 0;
  let bestArea = 0;
  const cb = w.koffi.register((hwnd) => {
    const out = [0];
    w.GetWindowThreadProcessId(hwnd, out);
    if (out[0] === pid && w.IsWindowVisible(hwnd) && !w.GetWindow(hwnd, GW_OWNER)) {
      const r = {};
      w.GetWindowRect(hwnd, r);
      const area = (r.right - r.left) * (r.bottom - r.top);
      if (area > bestArea) {
        best = hwnd;
        bestArea = area;
      }
    }
    return true;
  }, w.koffi.pointer(w.EnumProc));
  try {
    w.EnumWindows(cb, 0);
  } finally {
    w.koffi.unregister(cb);
  }
  return best;
}

/** The screen rect of a window handle ({x, y, width, height}), or null. */
function rectOf(hwnd) {
  const w = win32();
  if (!w || !hwnd) return null;
  const r = {};
  if (!w.GetWindowRect(hwnd, r)) return null;
  return { x: r.left, y: r.top, width: r.right - r.left, height: r.bottom - r.top };
}

/** The physical screen coordinates of the top-left corner of `hwnd`'s client area ({x, y}), or null. */
function clientOrigin(hwnd) {
  const w = win32();
  if (!w || !hwnd) return null;
  const pt = { x: 0, y: 0 };
  if (!w.ClientToScreen(hwnd, pt)) return null;
  return { x: pt.x, y: pt.y };
}

/** Whether `hwnd` is minimized or hidden. */
function isMinimized(hwnd) {
  const w = win32();
  if (!w || !hwnd) return false;
  return !!w.IsIconic(hwnd) || !w.IsWindowVisible(hwnd);
}

/** Makes BrowserWindow `win` an owned window of `ownerHwnd`. */
function setOwner(win, ownerHwnd) {
  const w = win32();
  const hwnd = hwndOf(win);
  if (!w || !ownerHwnd || !hwnd) return false;
  w.SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, ownerHwnd);
  return true;
}

/**
 * Configures a frameless `BrowserWindow` to sit seamlessly inside FilmCraft's dock:
 * owned by `ownerHwnd`, hidden from taskbar & Alt+Tab (`WS_EX_TOOLWINDOW`), no DWM shadow, and
 * square Windows 11 corners.
 */
function attachDocked(win, ownerHwnd) {
  const w = win32();
  const hwnd = hwndOf(win);
  if (!w || !ownerHwnd || !hwnd) return false;
  w.SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, ownerHwnd);
  const ex = BigInt(w.GetWindowLongPtrW(hwnd, GWL_EXSTYLE));
  const nextEx = (ex | BigInt(WS_EX_TOOLWINDOW)) & ~BigInt(WS_EX_APPWINDOW);
  if (nextEx !== ex) {
    w.SetWindowLongPtrW(hwnd, GWL_EXSTYLE, Number(nextEx));
    w.SetWindowPos(hwnd, 0, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
  }
  if (w.dwm) {
    const ncrp = new Uint32Array([DWMNCRP_DISABLED]);
    w.dwm.DwmSetWindowAttribute(hwnd, DWMWA_NCRENDERING_POLICY, ncrp, 4);
    const corner = new Uint32Array([DWMWCP_DONOTROUND]);
    w.dwm.DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, corner, 4);
  }
  return true;
}

/** Positions a docked BrowserWindow in exact physical screen pixels without stealing focus. */
function setPhysicalRect(win, x, y, width, height) {
  const w = win32();
  const hwnd = hwndOf(win);
  if (!w || !hwnd) return false;
  return !!w.SetWindowPos(
    hwnd,
    0,
    x | 0,
    y | 0,
    Math.max(1, width | 0),
    Math.max(1, height | 0),
    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
  );
}

/** Shows (without activating) or hides a docked BrowserWindow. */
function setDockedVisible(win, visible) {
  const w = win32();
  const hwnd = hwndOf(win);
  if (!w || !hwnd) return false;
  w.ShowWindow(hwnd, visible ? SW_SHOWNOACTIVATE : SW_HIDE);
  return true;
}

/**
 * Clips `occlusions` (array of `[x0, y0, x1, y1]` in physical pixels relative to the window's
 * top-left) out of `win` so overlapping egui menus/popups/floating panels render cleanly on top.
 * Returns `true` if a custom region is currently installed.
 */
function setClipRegion(win, width, height, occlusions, hadRegion) {
  const w = win32();
  const hwnd = hwndOf(win);
  if (!w || !hwnd) return false;
  if (!occlusions || occlusions.length === 0) {
    if (hadRegion) w.SetWindowRgn(hwnd, 0, true);
    return false;
  }
  const rgn = w.CreateRectRgn(0, 0, Math.max(1, width | 0), Math.max(1, height | 0));
  if (!rgn) return hadRegion;
  for (const [x0, y0, x1, y1] of occlusions) {
    const hole = w.CreateRectRgn(x0 | 0, y0 | 0, x1 | 0, y1 | 0);
    if (hole) {
      w.CombineRgn(rgn, rgn, hole, RGN_DIFF);
      w.DeleteObject(hole);
    }
  }
  // On success, Windows owns `rgn`; only free it if SetWindowRgn fails.
  if (!w.SetWindowRgn(hwnd, rgn, true)) {
    w.DeleteObject(rgn);
    return hadRegion;
  }
  return true;
}

/** Returns OS keyboard focus to `ownerHwnd` (e.g. when the user clicks back in FilmCraft). */
function focusWindow(ownerHwnd) {
  const w = win32();
  if (!w || !ownerHwnd) return false;
  return !!w.SetForegroundWindow(ownerHwnd);
}

module.exports = {
  mainWindowOf,
  rectOf,
  clientOrigin,
  isMinimized,
  setOwner,
  attachDocked,
  setPhysicalRect,
  setDockedVisible,
  setClipRegion,
  focusWindow,
};
