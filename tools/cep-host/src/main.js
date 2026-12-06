// CEP host for FilmCraft (personal use): runs Premiere CEP extensions unchanged in Electron
// (Chromium + Node, as CEP is), with a `window.__adobe_cep__` shim and an ExtendScript engine
// whose Premiere DOM drives FilmCraft through its JSON control channel.
'use strict';

const { app, BrowserWindow, ipcMain, shell, dialog, Menu, screen } = require('electron');
const path = require('path');
const fs = require('fs');
const os = require('os');
const crypto = require('crypto');
const { spawn } = require('child_process');
const { Worker } = require('worker_threads');
const { discover } = require('./manifest');
const { FilmCraftClient } = require('./filmcraft');
const owner = require('./owner');

// Started by FilmCraft itself (Window ▸ Extensions): no launcher window, the panels open as
// FilmCraft's own windows, and the host exits with FilmCraft.
const EMBEDDED = !!process.env.CEP_HOST_EMBEDDED;
const FILMCRAFT_PID = Number(process.env.FILMCRAFT_PID || 0);

const HOST_VERSION = '25.0.0';
process.env.ELECTRON_DISABLE_SECURITY_WARNINGS = 'true';
const t0 = Date.now();
// FilmCraft reads our stdout through a pipe; once FilmCraft has gone (closed, crashed or
// restarted) a write fails with EPIPE. That is the host's cue to leave, not an error to show.
let outputClosed = false;
function onOutputGone(err) {
  if (err && err.code !== 'EPIPE' && err.code !== 'ERR_STREAM_DESTROYED' && err.code !== 'EOF') throw err;
  if (outputClosed) return;
  outputClosed = true;
  app.quit();
}
process.stdout.on('error', onOutputGone);
process.stderr.on('error', onOutputGone);
function safeWrite(text) {
  if (outputClosed) return;
  try {
    process.stdout.write(text);
  } catch (e) {
    onOutputGone(e);
  }
}
/** How often each panel console line was seen (see the console-message handler). */
const repeats = new Map();
const log = (...a) => {
  if (outputClosed) return;
  try {
    console.log(`[cep-host +${((Date.now() - t0) / 1000).toFixed(1)}s]`, ...a);
  } catch (e) {
    onOutputGone(e);
  }
};

// ---- FilmCraft connection ----------------------------------------------------------------

/** Connects to a running FilmCraft (FILMCRAFT_CONTROL_PORT + FILMCRAFT_CONTROL_TOKEN), else starts one. */
async function connectFilmCraft() {
  let port = Number(process.env.FILMCRAFT_CONTROL_PORT || 0);
  let token = process.env.FILMCRAFT_CONTROL_TOKEN || '';
  if (!port || !token) {
    port = 9886;
    token = crypto.randomBytes(32).toString('hex');
    const makuExe = path.resolve(__dirname, '../../../target/release/maku-editor.exe');
    const legacyExe = path.resolve(__dirname, '../../../target/release/filmcraft.exe');
    const exe = process.env.FILMCRAFT_EXE || (fs.existsSync(makuExe) ? makuExe : legacyExe);
    const args = ['--control', String(port), ...process.argv.slice(app.isPackaged ? 1 : 2).filter((a) => !a.startsWith('--cep'))];
    log('starting FilmCraft', exe, args.join(' '));
    const child = spawn(exe, args, { env: { ...process.env, FILMCRAFT_CONTROL_TOKEN: token }, stdio: 'inherit' });
    child.on('exit', () => app.quit());
  }
  const client = new FilmCraftClient(port, token);
  for (let i = 0; i < 120; i++) {
    try {
      await client.connect();
      log(`connected to FilmCraft on ${port}`);
      return client;
    } catch {
      await new Promise((r) => setTimeout(r, 500));
    }
  }
  throw new Error(`could not reach FilmCraft on port ${port}`);
}

// ---- ExtendScript engine (one shared engine, as in Premiere) -------------------------------

const RESPONSE_BYTES = 64 * 1024 * 1024;
let engine; // { worker, pending: Map }
let filmcraft;
const panels = new Map(); // extension id -> { ext, win, docked, layout, shown, hasRegion, closingFromHost }
const NL = String.fromCharCode(10);
function emitHost(line) {
  if (EMBEDDED) safeWrite(`${line}${NL}`);
}
function isDockable(ext) {
  const t = String((ext && ext.type) || 'Panel').toLowerCase();
  return t === 'panel' || t === 'dashboard';
}

function startEngine() {
  const control = new SharedArrayBuffer(8);
  const response = new SharedArrayBuffer(RESPONSE_BYTES);
  const worker = new Worker(path.join(__dirname, 'jsx', 'worker.js'), { workerData: { control, response, hostVersion: HOST_VERSION } });
  const ctl = new Int32Array(control);
  const buf = new Uint8Array(response);
  const pending = new Map();
  worker.on('message', async (m) => {
    if (m.type === 'rpc') {
      // Synchronous call from the engine: answer through the shared buffers.
      let reply;
      try {
        reply = { ok: true, result: await filmcraft.request(m.method, m.params) };
      } catch (e) {
        reply = { ok: false, error: String(e && e.message ? e.message : e) };
      }
      const bytes = Buffer.from(JSON.stringify(reply), 'utf8');
      const n = Math.min(bytes.length, RESPONSE_BYTES);
      buf.set(bytes.subarray(0, n));
      Atomics.store(ctl, 1, n);
      Atomics.store(ctl, 0, 1);
      Atomics.notify(ctl, 0);
    } else if (m.type === 'result') {
      const cb = pending.get(m.id);
      pending.delete(m.id);
      if (cb) cb(m.value);
    } else if (m.type === 'event') {
      // CSXSEvent.dispatch() from ExtendScript
      for (const { win } of panels.values()) if (!win.isDestroyed()) win.webContents.send('cep-event', m.event);
    } else if (m.type === 'log') {
      log('[jsx]', m.text);
    } else if (m.type === 'dialog') {
      dialog.showMessageBox({ type: 'info', title: m.title || 'Script', message: String(m.text) }).catch(() => {});
    }
  });
  worker.on('error', (e) => log('ExtendScript engine error', e));
  let seq = 0;
  engine = {
    worker,
    eval(script, extensionPath) {
      return new Promise((resolve) => {
        const id = ++seq;
        pending.set(id, resolve);
        worker.postMessage({ type: 'eval', id, script, extensionPath });
      });
    },
    loadFile(file, extensionPath) {
      return new Promise((resolve) => {
        const id = ++seq;
        pending.set(id, resolve);
        worker.postMessage({ type: 'evalFile', id, file, extensionPath });
      });
    },
  };
}

// ---- window placement: the extension windows go on the second screen ----------------------

/**
 * Each panel keeps its own browser storage, as under CEP (which keeps one profile per extension in
 * %TEMP%/cep_cache/<HOST>_<version>_<id>). A panel's first run here starts from a copy of the
 * storage it had in Premiere (settings, sign-ins), so it does not start blank; the original is
 * left alone.
 */
function panelPartition(id) {
  const name = `cep-${id.toLowerCase().replace(/[^a-z0-9._-]/g, '_')}`;
  const target = path.join(app.getPath('userData'), 'Partitions', name);
  try {
    if (!fs.existsSync(target)) {
      const cache = path.join(process.env.TEMP || os.tmpdir(), 'cep_cache');
      const ver = (d) => (/^PPRO_([\d.]+)_/.exec(d) || [])[1].split('.').map(Number);
      const newer = (a, b) => {
        const x = ver(a);
        const y = ver(b);
        for (let i = 0; i < Math.max(x.length, y.length); i++) if ((x[i] || 0) !== (y[i] || 0)) return (x[i] || 0) - (y[i] || 0);
        return 0;
      };
      const dirs = fs.existsSync(cache) ? fs.readdirSync(cache).filter((d) => /^PPRO_[\d.]+_/.test(d) && d.slice(d.indexOf('_', 5) + 1) === id) : [];
      const src = dirs.sort(newer).pop();
      if (src) {
        for (const sub of ['Local Storage', 'IndexedDB', 'Session Storage']) {
          const from = path.join(cache, src, sub);
          if (fs.existsSync(from)) fs.cpSync(from, path.join(target, sub), { recursive: true, filter: (f) => path.basename(f) !== 'LOCK' });
        }
        log(`storage of ${id}: started from ${src}`);
      }
    }
  } catch (e) {
    log(`storage of ${id}: ${e.message}`);
  }
  return `persist:${name}`;
}

/** CEP_DISPLAY=<n> (1-based) picks the screen; default: the primary one. */
function targetDisplay() {
  const all = screen.getAllDisplays();
  const pick = Number(process.env.CEP_DISPLAY || 0);
  if (pick >= 1 && pick <= all.length) return all[pick - 1];
  return screen.getPrimaryDisplay();
}
const placed = []; // rects already used on the target screen, left to right
/** The next free slot on the target screen for a window of this size (columns, then rows). */
function nextSlot(width, height) {
  const area = targetDisplay().workArea;
  const gap = 8;
  let x = area.x + gap;
  let y = area.y + gap;
  for (const r of placed) {
    if (r.x + r.width + gap > x && r.y === y) x = r.x + r.width + gap;
  }
  if (x + width > area.x + area.width) {
    x = area.x + gap;
    y = Math.min(area.y + area.height - height, y + Math.max(...placed.map((r) => r.height), 0) + gap);
  }
  const rect = { x, y, width: Math.min(width, area.width), height: Math.min(height, area.height - gap) };
  placed.push(rect);
  return rect;
}

// ---- panels ----------------------------------------------------------------------------------

function hostEnvironment() {
  const c = (r, g, b) => ({ antialiasLevel: 0, type: 1, color: { red: r, green: g, blue: b, alpha: 255 } });
  return {
    appName: 'PPRO',
    appVersion: HOST_VERSION,
    appLocale: 'en_US',
    appUILocale: 'en_US',
    appId: 'PPRO',
    isAppOnline: true,
    appSkinInfo: {
      baseFontFamily: 'DM Sans',
      baseFontSize: 10,
      appBarBackgroundColor: c(29, 29, 29),
      panelBackgroundColor: c(29, 29, 29),
      appBarBackgroundColorSRGB: c(29, 29, 29),
      panelBackgroundColorSRGB: c(29, 29, 29),
      systemHighlightColor: { red: 46, green: 120, blue: 255, alpha: 255 },
    },
  };
}

// ---- panels as FilmCraft's windows (embedded mode) -----------------------------------------

const boundsFile = () => path.join(app.getPath('userData'), 'panel-bounds.json');
let savedBounds = null;
function panelBounds() {
  if (!savedBounds) {
    try {
      savedBounds = JSON.parse(fs.readFileSync(boundsFile(), 'utf8'));
    } catch {
      savedBounds = {};
    }
  }
  return savedBounds;
}
function rememberBounds(id, rect) {
  panelBounds()[id] = rect;
  try {
    fs.writeFileSync(boundsFile(), JSON.stringify(savedBounds));
  } catch {}
}
/** A saved rect that is still on a screen. */
function onScreen(rect) {
  return !!rect && screen.getAllDisplays().some((d) => {
    const a = d.workArea;
    return rect.x < a.x + a.width - 40 && rect.x + rect.width > a.x + 40 && rect.y >= a.y - 10 && rect.y < a.y + a.height - 40;
  });
}
let ownerHwnd = 0;
function filmcraftWindow() {
  if (!ownerHwnd) ownerHwnd = owner.mainWindowOf(FILMCRAFT_PID);
  return ownerHwnd;
}
let cascade = 0;
/** Where a panel opens: where it was last, else cascaded over FilmCraft's window. */
function embeddedSlot(ext, width, height) {
  const saved = panelBounds()[ext.id];
  if (onScreen(saved)) return saved;
  const r = owner.rectOf(filmcraftWindow());
  if (!r) return nextSlot(width, height);
  const step = 28 * (cascade++ % 8);
  return { x: r.x + Math.max(40, r.width - width - 60) - step, y: r.y + 90 + step, width, height: Math.min(height, r.height - 120) };
}
/** Makes a panel window behave as one of FilmCraft's: owned by its main window, no taskbar button. */
function attachToFilmCraft(ext, win) {
  win.setSkipTaskbar(true);
  const hwnd = filmcraftWindow();
  if (hwnd) owner.setOwner(win, hwnd);
  const save = () => {
    if (!win.isDestroyed() && win.isVisible() && !win.isMinimized()) rememberBounds(ext.id, win.getBounds());
  };
  win.on('moved', save);
  win.on('resized', save);
  win.on('close', save);
}

function createPanelWindow(ext, { docked, hidden, slot }) {
  const partition = panelPartition(ext.id);
  const win = new BrowserWindow({
    ...slot,
    frame: !docked,
    hasShadow: !docked,
    resizable: !docked,
    movable: !docked,
    minimizable: !docked,
    maximizable: !docked,
    fullscreenable: !docked,
    skipTaskbar: EMBEDDED || docked,
    minWidth: docked ? undefined : ext.minWidth || undefined,
    minHeight: docked ? undefined : ext.minHeight || undefined,
    title: ext.menu || ext.id,
    show: !hidden && !docked,
    backgroundColor: '#1d1d1d',
    autoHideMenuBar: true,
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      nodeIntegration: ext.node,
      contextIsolation: false,
      sandbox: false,
      webSecurity: false,
      partition,
      additionalArguments: [`--cep-extension=${Buffer.from(JSON.stringify({ id: ext.id, path: ext.bundlePath, node: ext.node })).toString('base64')}`],
    },
  });
  win.setMenuBarVisibility(false);
  win.webContents.setWindowOpenHandler(({ url }) => {
    shell.openExternal(url);
    return { action: 'deny' };
  });
  const entry = { ext, win, docked: !!docked, layout: null, shown: !hidden && !docked, hasRegion: false, closingFromHost: false };
  panels.set(ext.id, entry);
  if (docked) {
    const hwnd = filmcraftWindow();
    if (hwnd) owner.attachDocked(win, hwnd);
    win.on('focus', () => {
      if (entry.docked) emitHost(`@@cep-focus ${ext.id}`);
    });
  } else if (EMBEDDED && !hidden) {
    attachToFilmCraft(ext, win);
  }
  win.on('closed', () => {
    const cur = panels.get(ext.id);
    if (cur && cur.win === win) {
      panels.delete(ext.id);
      if (entry.docked && !entry.closingFromHost) emitHost(`@@cep-close ${ext.id}`);
      updateOriginTracker();
    }
  });
  const where = {};
  if (ext.mainSearch) where.search = ext.mainSearch;
  if (ext.mainHash) where.hash = ext.mainHash;
  win.loadFile(ext.mainPath, where).catch((e) => log('load failed', ext.id, e.message));
  win.webContents.on('did-finish-load', () => log(`loaded page of ${ext.id}`));
  win.webContents.on('dom-ready', () => log(`dom ready: ${ext.id}`));
  win.webContents.on('did-fail-load', (_e, code, desc, url) => log(`failed to load ${ext.id}: ${desc} ${url}`));
  if (process.env.CEP_DEVTOOLS) win.webContents.openDevTools({ mode: 'detach' });
  win.webContents.on('console-message', (e) => {
    const level = e.level !== undefined ? e.level : 'info';
    if (level === 'warning' || level === 'error' || level >= 2) {
      const line = `[${ext.id}] ${e.message} (${path.basename(String(e.sourceId || ''))}:${e.lineNumber})`;
      // Mod: a panel repeating one message in a loop filled the whole log in seconds; log a message
      // 3 times, then once per 1000 repeats with its count
      const n = (repeats.get(line) || 0) + 1;
      repeats.set(line, n);
      if (n <= 3) log(line);
      else if (n % 1000 === 0) log(`${line} [repeated ${n} times]`);
    }
  });
  // docked panels start hidden until the dock shows them, so they are captured too
  if (process.env.CEP_CAPTURE && (!hidden || docked)) {
    win.webContents.once('dom-ready', () =>
      setTimeout(async () => {
        if (win.isDestroyed()) return;
        log(`capturing ${ext.id}`);
        const img = await Promise.race([win.webContents.capturePage(), new Promise((_, rej) => setTimeout(() => rej(new Error('capture timed out')), 5000))]).catch((e) => {
          log(`capture of ${ext.id} failed: ${e.message}`);
          return null;
        });
        if (!img) return;
        const file = path.join(process.env.CEP_CAPTURE, `${ext.id}.png`);
        require('fs').writeFileSync(file, img.toPNG());
        log(`captured ${file}`);
      }, Number(process.env.CEP_CAPTURE_DELAY || 5000)),
    );
  }
  log(`opened ${ext.id}${docked ? ' (docked)' : hidden ? ' (hidden)' : ''}`);
  return entry;
}

function openDockedPanel(ext) {
  const existing = panels.get(ext.id);
  if (existing && !existing.win.isDestroyed()) {
    if (existing.docked) return existing;
    return existing;
  }
  return createPanelWindow(ext, { docked: true, hidden: true, slot: { width: ext.width || 320, height: ext.height || 480 } });
}

function openPanel(ext, forceShow = false) {
  const existing = panels.get(ext.id);
  if (existing && !existing.win.isDestroyed()) {
    if (existing.docked) {
      emitHost(`@@cep-open ${ext.id}`);
      return existing.win;
    }
    if (!existing.win.isVisible()) {
      const [w, h] = existing.win.getSize();
      existing.win.setBounds(EMBEDDED ? embeddedSlot(ext, w, h) : nextSlot(w, h));
      if (EMBEDDED) attachToFilmCraft(ext, existing.win);
    }
    existing.win.show();
    existing.win.focus();
    return existing.win;
  }
  const hidden = !ext.visible && !forceShow;
  const size = [ext.width || 400, ext.height || 500];
  const slot = hidden ? { width: size[0], height: size[1] } : EMBEDDED ? embeddedSlot(ext, ...size) : nextSlot(...size);
  return createPanelWindow(ext, { docked: false, hidden, slot }).win;
}

// ---- docked panel placement & main-window tracking -------------------------------------------

let lastOrigin = null;
let lastOwnerMin = false;
let originTimer = null;

function applyDockedEntry(entry, origin, ownerMin) {
  if (!entry || !entry.docked || entry.win.isDestroyed()) return;
  const l = entry.layout;
  const wantShow = !!l && !!l.visible && l.w > 4 && l.h > 4 && !!origin && !ownerMin;
  if (wantShow) {
    owner.setPhysicalRect(entry.win, origin.x + l.x, origin.y + l.y, l.w, l.h);
    entry.hasRegion = owner.setClipRegion(entry.win, l.w, l.h, l.occlusions || [], entry.hasRegion);
    if (!entry.shown) {
      owner.setDockedVisible(entry.win, true);
      entry.shown = true;
    }
  } else if (entry.shown) {
    owner.setDockedVisible(entry.win, false);
    entry.shown = false;
  }
}

function hasVisibleDocked() {
  for (const entry of panels.values()) {
    if (entry.docked && !entry.win.isDestroyed() && entry.layout && entry.layout.visible) return true;
  }
  return false;
}

function updateOriginTracker() {
  if (hasVisibleDocked()) {
    if (!originTimer) {
      originTimer = setInterval(() => {
        const hwnd = filmcraftWindow();
        if (!hwnd) return;
        const min = owner.isMinimized(hwnd);
        const orig = min ? null : owner.clientOrigin(hwnd);
        const moved =
          min !== lastOwnerMin ||
          (orig && (!lastOrigin || orig.x !== lastOrigin.x || orig.y !== lastOrigin.y));
        if (moved) {
          lastOwnerMin = min;
          if (orig) lastOrigin = orig;
          for (const entry of panels.values()) {
            if (entry.docked) applyDockedEntry(entry, lastOrigin, lastOwnerMin);
          }
        }
      }, 16);
    }
  } else if (originTimer) {
    clearInterval(originTimer);
    originTimer = null;
  }
}

function applyDockSync(sync) {
  if (!sync) return { ok: true };
  if (!commandsReady) {
    pendingSync = sync;
    return { ok: true, queued: true };
  }
  const openSet = new Set(Array.isArray(sync.openIds) ? sync.openIds : []);
  // Close docked panels whose FilmCraft tab was closed.
  for (const [id, entry] of [...panels.entries()]) {
    if (entry.docked && !openSet.has(id)) {
      entry.closingFromHost = true;
      if (!entry.win.isDestroyed()) entry.win.destroy();
      panels.delete(id);
    }
  }
  const hwnd = filmcraftWindow();
  const min = hwnd ? owner.isMinimized(hwnd) : false;
  const orig = hwnd && !min ? owner.clientOrigin(hwnd) : null;
  lastOwnerMin = min;
  if (orig) lastOrigin = orig;
  const items = Array.isArray(sync.panels) ? sync.panels : [];
  for (const p of items) {
    const ext = extensions.find((x) => x.id === p.id);
    if (!ext) continue;
    const existing = panels.get(p.id);
    // If the user explicitly popped this panel out into a floating OS window, leave it standalone.
    if (existing && !existing.docked && !existing.win.isDestroyed()) continue;
    // Lazy-create docked panels only once they become visible (e.g. inactive tab in saved workspace).
    if ((!existing || existing.win.isDestroyed()) && !p.visible) continue;
    const entry = existing && !existing.win.isDestroyed() ? existing : openDockedPanel(ext);
    if (!entry.docked) continue;
    if (hwnd) owner.attachDocked(entry.win, hwnd);
    entry.layout = p;
    applyDockedEntry(entry, lastOrigin, lastOwnerMin);
  }
  if (sync.focusOwner && hwnd) {
    owner.focusWindow(hwnd);
  }
  updateOriginTracker();
  return { ok: true };
}

function setPanelPopout(id, floating) {
  const ext = extensions.find((x) => x.id === id);
  if (!ext) return { ok: false, error: `no extension ${id}` };
  const existing = panels.get(id);
  if (existing && !existing.win.isDestroyed()) {
    if (existing.docked === !floating) return { ok: true };
    existing.closingFromHost = true;
    existing.win.destroy();
    panels.delete(id);
  }
  if (floating) {
    openPanel(ext, true);
  } else {
    openDockedPanel(ext);
  }
  updateOriginTracker();
  return { ok: true };
}

let extensions = [];

function senderExtension(e) {
  for (const { ext, win } of panels.values()) if (!win.isDestroyed() && win.webContents.id === e.sender.id) return ext;
  return null;
}

function registerIpc() {
  ipcMain.on('cep-sync', (e, name, args) => {
    const ext = senderExtension(e);
    try {
      e.returnValue = { ok: true, value: syncCall(name, args, ext, e) };
    } catch (err) {
      e.returnValue = { ok: false, error: String(err.message || err) };
    }
  });
  ipcMain.handle('cep-eval', async (e, script) => {
    const ext = senderExtension(e);
    return engine.eval(script, ext ? ext.bundlePath : '');
  });
  ipcMain.on('cep-log', (e, text) => {
    const ext = senderExtension(e);
    log(`[${ext ? ext.id : 'panel'}] ${text}`);
  });
  ipcMain.on('cep-dispatch', (e, event) => {
    // A panel's CSInterface.dispatchEvent: other panels' listeners hear it.
    for (const { win } of panels.values()) if (!win.isDestroyed() && win.webContents.id !== e.sender.id) win.webContents.send('cep-event', event);
  });
}

function syncCall(name, args, ext, e) {
  switch (name) {
    case 'getHostEnvironment':
      return JSON.stringify(hostEnvironment());
    case 'getExtensions': {
      const ids = args && args[0] ? JSON.parse(args[0]) : null;
      return JSON.stringify(
        extensions
          .filter((x) => !ids || ids.includes(x.id))
          .map((x) => ({ id: x.id, name: x.menu || x.id, mainPath: x.mainPath, basePath: x.bundlePath, windowType: x.type, width: x.width, height: x.height, isAutoVisible: x.visible })),
      );
    }
    case 'requestOpenExtension': {
      const target = extensions.find((x) => x.id === args[0]);
      if (target) {
        if (EMBEDDED && isDockable(target)) emitHost(`@@cep-open ${target.id}`);
        else openPanel(target, true);
      }
      return true;
    }
    case 'closeExtension': {
      const w = BrowserWindow.fromWebContents(e.sender);
      if (w) w.close();
      return true;
    }
    case 'setWindowTitle': {
      const w = BrowserWindow.fromWebContents(e.sender);
      if (w) w.setTitle(String(args[0]));
      return true;
    }
    case 'getWindowTitle': {
      const w = BrowserWindow.fromWebContents(e.sender);
      return w ? w.getTitle() : '';
    }
    case 'resizeContent': {
      const entry = ext ? panels.get(ext.id) : null;
      if (entry && entry.docked) return true;
      const w = BrowserWindow.fromWebContents(e.sender);
      if (w) w.setContentSize(Math.max(50, Number(args[0]) | 0), Math.max(50, Number(args[1]) | 0));
      return true;
    }
    case 'showOpenDialog': {
      const [multi, dirs, title, initial, types] = args;
      const props = [dirs ? 'openDirectory' : 'openFile'];
      if (multi) props.push('multiSelections');
      const r = dialog.showOpenDialogSync(BrowserWindow.fromWebContents(e.sender), {
        title: title || undefined,
        defaultPath: initial || undefined,
        properties: props,
        filters: types && types.length ? [{ name: 'Files', extensions: types }] : undefined,
      });
      return r || [];
    }
    case 'showSaveDialog': {
      const [title, initial, types, defaultName] = args;
      const r = dialog.showSaveDialogSync(BrowserWindow.fromWebContents(e.sender), {
        title: title || undefined,
        defaultPath: defaultName ? path.join(initial || app.getPath('documents'), defaultName) : initial || undefined,
        filters: types && types.length ? [{ name: 'Files', extensions: types }] : undefined,
      });
      return r || '';
    }
    case 'openURLInDefaultBrowser':
      shell.openExternal(String(args[0]));
      return true;
    case 'getSystemPath': {
      const kind = args[0];
      const map = {
        userData: app.getPath('appData'),
        commonFiles: process.env.CommonProgramFiles || 'C:/Program Files/Common Files',
        myDocuments: app.getPath('documents'),
        application: path.dirname(process.env.FILMCRAFT_EXE || process.execPath),
        hostApplication: process.env.FILMCRAFT_EXE || process.execPath,
        extension: ext ? ext.bundlePath : '',
      };
      return 'file:///' + String(map[kind] || '').replace(/\\/g, '/').replace(/^\/+/, '');
    }
    default:
      log('unhandled sync call', name, JSON.stringify(args || []).slice(0, 200));
      return null;
  }
}

// ---- launcher ----------------------------------------------------------------------------

function openLauncher() {
  const win = new BrowserWindow({
    ...nextSlot(380, 560),
    title: 'Extensões (CEP) — FilmCraft',
    backgroundColor: '#1d1d1d',
    autoHideMenuBar: true,
    webPreferences: { preload: path.join(__dirname, 'launcher-preload.js'), contextIsolation: true },
  });
  win.setMenuBarVisibility(false);
  win.loadFile(path.join(__dirname, 'launcher.html'));
  return win;
}

app.whenReady().then(async () => {
  Menu.setApplicationMenu(null);
  // Two installed bundles can carry the same extension id; the newest manifest wins, as the one
  // last deployed is the one meant to run.
  const newest = new Map();
  for (const x of discover().filter((e) => e.hosts.includes('PPRO'))) {
    const t = (() => {
      try {
        return fs.statSync(path.join(x.bundlePath, 'CSXS', 'manifest.xml')).mtimeMs;
      } catch {
        return 0;
      }
    })();
    const prev = newest.get(x.id);
    if (!prev || t > prev.t) newest.set(x.id, { x, t });
    if (prev) log(`extension ${x.id} is installed twice; using the newer one`);
  }
  extensions = [...newest.values()].map((v) => v.x);
  log(`found ${extensions.length} Premiere extension panels`);
  registerIpc();
  ipcMain.handle('launcher-list', () =>
    extensions.filter((x) => x.visible || x.type !== 'Custom').map((x) => ({ id: x.id, menu: x.menu || x.id, bundle: path.basename(x.bundlePath), type: x.type })),
  );
  ipcMain.handle('launcher-open', (_e, id) => {
    const ext = extensions.find((x) => x.id === id);
    if (ext) openPanel(ext, true);
  });
  if (EMBEDDED) startCommandServer();
  filmcraft = await connectFilmCraft();
  startEngine();
  // Each bundle's ScriptPath loads into the shared engine before its panels run.
  const loaded = new Set();
  for (const ext of extensions) {
    if (ext.scriptPath && !loaded.has(ext.scriptPath)) {
      loaded.add(ext.scriptPath);
      // Mod: say a host script is missing instead of a bare "EvalScript error."
      const rel = path.relative(ext.bundlePath, ext.scriptPath);
      const fs = require('fs');
      if (!fs.existsSync(ext.scriptPath)) {
        log(`host script ${rel} of ${path.basename(ext.bundlePath)} is missing from its install folder; its panels run without it`);
        continue;
      }
      const r = await engine.loadFile(ext.scriptPath, ext.bundlePath);
      log(`loaded ${path.relative(ext.bundlePath, ext.scriptPath)} of ${path.basename(ext.bundlePath)}: ${String(r).slice(0, 120)}`);
    }
  }
  // Background (invisible, auto-starting) extensions run hidden, as in Premiere.
  for (const ext of extensions) if (ext.startOnLaunch && !ext.visible) openPanel(ext);
  const only = process.argv.find((a) => a.startsWith('--cep-open='));
  if (only) {
    for (const id of only.slice('--cep-open='.length).split(',')) {
      const ext = extensions.find((x) => x.id === id);
      if (!ext) log(`no extension ${id}`);
      else openPanel(ext, true);
    }
  }
  if (EMBEDDED) {
    commandsReady = true;
    for (const id of queuedOpens.splice(0)) openById(id);
    if (pendingSync) {
      const s = pendingSync;
      pendingSync = null;
      applyDockSync(s);
    }
  } else openLauncher();
});

// ---- commands from FilmCraft (embedded mode) -------------------------------------------------

let commandsReady = false;
let pendingSync = null;
const queuedOpens = [];
/** The panels a user opens (the launcher's list): visible panels and modal/modeless dialogs. */
const userPanels = () =>
  extensions.filter((x) => x.visible || x.type !== 'Custom').map((x) => ({ id: x.id, name: x.menu || x.id, type: x.type || 'Panel' }));
function openById(id) {
  const ext = extensions.find((x) => x.id === id);
  if (!ext) return { ok: false, error: `no extension ${id}` };
  // Scripts are still loading: open as soon as they are.
  if (!commandsReady) {
    queuedOpens.push(id);
    return { ok: true, queued: true };
  }
  openPanel(ext, true);
  return { ok: true };
}
/**
 * A localhost JSON-lines server FilmCraft sends commands to (`{"token", "open": id}`,
 * `{"token", "sync": { panels, openIds, focusOwner }}`, `{"token", "reload": id}`,
 * `{"token", "devtools": id}`, `{"token", "popout": id, "floating": bool}`, `{"token", "list": true}`);
 * its port and the panel list go to stdout as one `@@cep-host {…}` line.
 */
function startCommandServer() {
  const token = process.env.FILMCRAFT_CONTROL_TOKEN || '';
  const server = require('net').createServer((sock) => {
    let buf = '';
    sock.setEncoding('utf8');
    sock.on('data', (chunk) => {
      buf += chunk;
      let i;
      while ((i = buf.indexOf(NL)) >= 0) {
        const line = buf.slice(0, i);
        buf = buf.slice(i + 1);
        let reply;
        try {
          const m = JSON.parse(line);
          if (!token || m.token !== token) reply = { ok: false, error: 'bad token' };
          else if (m.sync) reply = applyDockSync(m.sync);
          else if (m.open) reply = openById(String(m.open));
          else if (m.reload) {
            const entry = panels.get(String(m.reload));
            if (entry && !entry.win.isDestroyed()) entry.win.webContents.reload();
            reply = { ok: true };
          } else if (m.devtools) {
            const entry = panels.get(String(m.devtools));
            if (entry && !entry.win.isDestroyed()) entry.win.webContents.openDevTools({ mode: 'detach' });
            reply = { ok: true };
          } else if (m.popout) reply = setPanelPopout(String(m.popout), !!m.floating);
          else if (m.list) reply = { ok: true, panels: userPanels() };
          else reply = { ok: false, error: 'unknown command' };
        } catch (e) {
          reply = { ok: false, error: String(e.message || e) };
        }
        sock.write(JSON.stringify(reply) + NL);
      }
    });
    sock.on('error', () => {});
  });
  server.listen(0, '127.0.0.1', () => {
    safeWrite(`@@cep-host ${JSON.stringify({ port: server.address().port, panels: userPanels() })}${NL}`);
  });
  // FilmCraft gone (closed or crashed): close the panels with it.
  if (FILMCRAFT_PID) {
    setInterval(() => {
      try {
        process.kill(FILMCRAFT_PID, 0);
      } catch {
        app.quit();
      }
    }, 2000);
  }
}

app.on('window-all-closed', () => {});
