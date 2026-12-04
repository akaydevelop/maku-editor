// Runs in every extension panel before its scripts: the native side CEP gives a panel
// (`window.__adobe_cep__`, `window.cep`, `window.cep_node`), implemented over Electron IPC.
'use strict';

const { ipcRenderer } = require('electron');
const fs = require('fs');
const path = require('path');
const childProcess = require('child_process');
/** invokeSync names already reported as unsupported. */
const unknownSync = new Set();

const arg = process.argv.find((a) => a.startsWith('--cep-extension='));
const info = arg ? JSON.parse(Buffer.from(arg.slice('--cep-extension='.length), 'base64').toString('utf8')) : { id: 'unknown', path: '' };

function sync(name, ...args) {
  const r = ipcRenderer.sendSync('cep-sync', name, args);
  if (!r.ok) throw new Error(r.error);
  return r.value;
}

// ---- events (CSInterface.addEventListener / dispatchEvent) ----
const listeners = new Map(); // type -> [{fn, obj}]
function deliver(event) {
  const list = listeners.get(event.type) || [];
  for (const { fn, obj } of list) {
    try {
      // CEP hands the event with `data` as sent; CSInterface listeners usually parse it themselves.
      fn.call(obj || window, event);
    } catch (e) {
      console.error('[cep] event listener failed', e);
    }
  }
}
ipcRenderer.on('cep-event', (_e, event) => deliver(event));

let scaleHandler = null;
let flyoutMenu = null;

const adobeCep = {
  getHostEnvironment: () => sync('getHostEnvironment'),
  getHostCapabilities: () =>
    JSON.stringify({ EXTENDED_PANEL_MENU: true, EXTENDED_PANEL_ICONS: true, DELEGATE_APE_ENGINE: false, SUPPORT_HTML_EXTENSIONS: true, DISABLE_FLASH_EXTENSIONS: true }),
  getCurrentApiVersion: () => JSON.stringify({ major: 11, minor: 0, micro: 0 }),
  getApplicationID: () => 'PPRO',
  getExtensionId: () => info.id,
  getSystemPath: (kind) => sync('getSystemPath', kind),
  closeExtension: () => sync('closeExtension'),
  evalScript(script, callback) {
    ipcRenderer.invoke('cep-eval', String(script)).then((result) => {
      if (typeof callback === 'function') callback(result);
    });
  },
  addEventListener(type, fn, obj) {
    if (!listeners.has(type)) listeners.set(type, []);
    listeners.get(type).push({ fn, obj });
  },
  removeEventListener(type, fn) {
    const list = listeners.get(type) || [];
    listeners.set(
      type,
      list.filter((l) => l.fn !== fn),
    );
  },
  dispatchEvent(event) {
    const e = typeof event === 'string' ? JSON.parse(event) : { ...event };
    if (!e.extensionId) e.extensionId = info.id;
    ipcRenderer.send('cep-dispatch', e);
  },
  requestOpenExtension: (id, params) => sync('requestOpenExtension', id, params || ''),
  getExtensions: (ids) => sync('getExtensions', ids ? JSON.stringify(ids) : null),
  getNetworkPreferences: () => JSON.stringify({ isProxyEnabled: false, proxyHost: '', proxyPort: 0 }),
  initResourceBundle() {
    // locale/<lang>/messages.properties, else locale/messages.properties
    const base = path.join(info.path, 'locale');
    const files = [path.join(base, 'messages.properties'), path.join(base, 'en_US', 'messages.properties')];
    const out = {};
    for (const f of files) {
      if (!fs.existsSync(f)) continue;
      for (const line of fs.readFileSync(f, 'utf8').split(/\r?\n/)) {
        const m = /^\s*([^#=][^=]*)=(.*)$/.exec(line);
        if (m) out[m[1].trim()] = m[2].trim();
      }
    }
    return JSON.stringify(out);
  },
  dumpInstallationInfo: () => '',
  getScaleFactor: () => window.devicePixelRatio || 1,
  setScaleFactorChangedHandler: (fn) => {
    scaleHandler = fn;
  },
  getMonitorScaleFactor: () => window.devicePixelRatio || 1,
  registerInvalidCertificateCallback: () => {},
  registerKeyEventsInterest: () => true,
  setWindowTitle: (t) => sync('setWindowTitle', t),
  getWindowTitle: () => sync('getWindowTitle'),
  resizeContent: (w, h) => sync('resizeContent', w, h),
  getCurrentImsUserId: () => '',
  isWindowVisible: () => document.visibilityState === 'visible',
  invokeSync(name, args) {
    switch (name) {
      case 'setPanelFlyoutMenu':
        flyoutMenu = args;
        return '';
      case 'updatePanelMenuItem':
      case 'setContextMenu':
      case 'setContextMenuByJSON':
      case 'updateContextMenuItem':
        return '';
      // Mod: Vulcan (messages between Creative Cloud apps). There is no other CC app to reach from
      // FilmCraft, so it answers "none" in the JSON shape callers parse; an empty string made
      // panels such as Libraries throw in a tight loop.
      case 'vulcanGetTargetSpecifiers':
        return '[]';
      case 'vulcanIsAppInstalled':
      case 'vulcanIsAppRunning':
      case 'vulcanLaunchApp':
        return '{"result":false}';
      case 'vulcanGetAppPath':
        return '{"result":""}';
      case 'vulcanAddMessageListener':
      case 'vulcanRemoveMessageListener':
      case 'vulcanDispatchMessage':
        return '{"result":true}';
      case 'getMonitorScaleFactor':
        return String(window.devicePixelRatio || 1);
      case 'isWindowVisible':
        return String(document.visibilityState === 'visible');
      case 'resizeContent': {
        const a = JSON.parse(args || '{}');
        return String(sync('resizeContent', a.width, a.height));
      }
      default:
        // Mod: once per call name; some panels poll these in a tight loop
        if (!unknownSync.has(name)) {
          unknownSync.add(name);
          console.warn('[cep] invokeSync (not supported)', name, args);
        }
        return '';
    }
  },
  invokeAsync(name, args, callback) {
    const r = adobeCep.invokeSync(name, args);
    if (typeof callback === 'function') setTimeout(() => callback(r), 0);
  },
};

// ---- window.cep: files, dialogs, processes, utilities ----
const ERR = { NO_ERROR: 0, ERR_UNKNOWN: 1, ERR_INVALID_PARAMS: 2, ERR_NOT_FOUND: 3, ERR_FILE_EXISTS: 4, ERR_NOT_DIRECTORY: 5, ERR_NOT_FILE: 6 };
const fromError = (e) => (e && e.code === 'ENOENT' ? ERR.ERR_NOT_FOUND : e && e.code === 'EEXIST' ? ERR.ERR_FILE_EXISTS : ERR.ERR_UNKNOWN);
const tryFs = (f) => {
  try {
    return { err: ERR.NO_ERROR, data: f() };
  } catch (e) {
    return { err: fromError(e) };
  }
};
const cep = {
  encoding: { UTF8: 'UTF-8', Base64: 'Base64' },
  fs: {
    ...ERR,
    readFile: (p, enc) => tryFs(() => (enc === 'Base64' ? fs.readFileSync(p).toString('base64') : fs.readFileSync(p, 'utf8'))),
    writeFile: (p, data, enc) => tryFs(() => fs.writeFileSync(p, enc === 'Base64' ? Buffer.from(data, 'base64') : data)),
    makedir: (p) => tryFs(() => fs.mkdirSync(p, { recursive: true })),
    rename: (a, b) => tryFs(() => fs.renameSync(a, b)),
    readdir: (p) => tryFs(() => fs.readdirSync(p)),
    deleteFile: (p) => tryFs(() => fs.unlinkSync(p)),
    chmod: (p, mode) => tryFs(() => fs.chmodSync(p, mode)),
    stat: (p) =>
      tryFs(() => {
        const s = fs.statSync(p);
        return { isFile: () => s.isFile(), isDirectory: () => s.isDirectory(), mtime: s.mtime };
      }),
    showOpenDialog: (multi, dirs, title, initial, types) => ({ err: 0, data: sync('showOpenDialog', multi, dirs, title, initial, types) }),
    showOpenDialogEx: (multi, dirs, title, initial, types) => ({ err: 0, data: sync('showOpenDialog', multi, dirs, title, initial, types) }),
    showSaveDialogEx: (title, initial, types, name) => ({ err: 0, data: sync('showSaveDialog', title, initial, types, name) }),
  },
  process: (() => {
    const procs = new Map();
    let next = 1;
    return {
      ...ERR,
      createProcess(exe, ...args) {
        try {
          const p = childProcess.spawn(exe, args, { windowsHide: true });
          const pid = next++;
          procs.set(pid, { p, out: [], err: [] });
          p.stdout.on('data', (d) => procs.get(pid).out.push(d.toString()));
          p.stderr.on('data', (d) => procs.get(pid).err.push(d.toString()));
          return { err: 0, data: pid };
        } catch (e) {
          return { err: fromError(e) };
        }
      },
      stdout: (pid, cb) => procs.get(pid) && procs.get(pid).p.stdout.on('data', (d) => cb(d.toString())),
      stderr: (pid, cb) => procs.get(pid) && procs.get(pid).p.stderr.on('data', (d) => cb(d.toString())),
      onquit: (pid, cb) => procs.get(pid) && procs.get(pid).p.on('exit', () => cb()),
      isRunning: (pid) => ({ err: 0, data: !!procs.get(pid) && procs.get(pid).p.exitCode === null }),
      terminate: (pid) => (procs.get(pid) && procs.get(pid).p.kill(), { err: 0 }),
      writeStdin: (pid, data) => (procs.get(pid) && procs.get(pid).p.stdin.write(data), { err: 0 }),
      getWorkingDirectory: () => ({ err: 0, data: process.cwd() }),
      waitfor: () => ({ err: 0 }),
    };
  })(),
  util: {
    openURLInDefaultBrowser: (url) => sync('openURLInDefaultBrowser', url),
    registerExtensionUnloadCallback: (cb) => window.addEventListener('beforeunload', cb),
    storeProxyCredentials: () => {},
  },
};

window.__adobe_cep__ = adobeCep;
window.cep = cep;
// Mod: CSInterface's SystemPath names as a global too; some panels use the bare name and only
// worked where another script had defined it.
if (typeof window.SystemPath === 'undefined') {
  window.SystemPath = {
    USER_DATA: 'userData',
    COMMON_FILES: 'commonFiles',
    MY_DOCUMENTS: 'myDocuments',
    APPLICATION: 'application',
    EXTENSION: 'extension',
    HOST_APPLICATION: 'hostApplication',
  };
}
// CEP resolves a panel's relative `require` paths and its node_modules from the extension root.
const Module = require('module');
if (info.path) {
  const resolve = Module._resolveFilename;
  Module._resolveFilename = function (request, parent, ...rest) {
    try {
      return resolve.call(this, request, parent, ...rest);
    } catch (e) {
      // A page's require is relative to its HTML file in Electron; CEP takes the extension root.
      if (e && e.code === 'MODULE_NOT_FOUND' && /^\.\.?[\/]/.test(request)) {
        // Electron resolves a page's relative require against the HTML file. Panels written for
        // CEP also expect the running script's folder and the extension root to work.
        const dirs = [];
        const fromUrl = (u) => {
          try {
            return u && u.startsWith('file:') ? path.dirname(require('url').fileURLToPath(u)) : null;
          } catch {
            return null;
          }
        };
        if (typeof document !== 'undefined') {
          dirs.push(fromUrl(document.currentScript && document.currentScript.src));
          for (const sc of Array.from(document.scripts || [])) dirs.push(fromUrl(sc.src));
        }
        dirs.push(info.path);
        for (const d of dirs.filter(Boolean)) {
          try {
            return resolve.call(this, path.join(d, request), parent, ...rest);
          } catch {}
        }
      }
      // Paths built from `__dirname`: CEP's is the extension root, Electron's the HTML folder.
      if (e && e.code === 'MODULE_NOT_FOUND' && path.isAbsolute(request) && typeof location !== 'undefined') {
        try {
          const pageDir = path.dirname(require('url').fileURLToPath(location.href));
          const rel = path.relative(pageDir, request);
          if (!rel.startsWith('..') && !path.isAbsolute(rel)) return resolve.call(this, path.join(info.path, rel), parent, ...rest);
        } catch {}
      }
      throw e;
    }
  };
}
const rootRequire = info.path ? Module.createRequire(path.join(info.path, 'index.js')) : require;
function cepRequire(id) {
  try {
    return rootRequire(id);
  } catch (e) {
    if (e && e.code === 'MODULE_NOT_FOUND' && typeof pageRequire === 'function' && pageRequire !== cepRequire) return pageRequire(id);
    throw e;
  }
}
Object.assign(cepRequire, { resolve: rootRequire.resolve, cache: rootRequire.cache, main: rootRequire.main });
const pageRequire = typeof window.require === 'function' ? window.require : null;
if (info.node) {
  // Electron puts its own page `require` (relative to the HTML file) back after preload; pin ours.
  try {
    Object.defineProperty(window, 'require', { get: () => cepRequire, set: () => {}, configurable: false });
  } catch {
    window.require = cepRequire;
  }
}
window.cep_node = { global, require: cepRequire, Buffer, process, __dirname: info.path, __filename: '' };

// Uncaught panel errors, with their stacks, go to the host log.
const firstLines = (s) => String(s).split(String.fromCharCode(10)).slice(0, 4).join(' | ');
const report = (kind, err, extra) => ipcRenderer.send('cep-log', `${kind}: ${err && err.stack ? firstLines(err.stack) : String(err)}${extra || ''}`);
window.addEventListener('error', (e) => report('error', e.error || e.message, e.filename ? ` (${e.filename}:${e.lineno})` : ''));
window.addEventListener('unhandledrejection', (e) => report('unhandled rejection', e.reason));
// CEP sets these on the panel's window.
window.__cep_extension_info__ = info;
