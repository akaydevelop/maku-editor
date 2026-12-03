// The ExtendScript core environment: `$`, `File`, `Folder`, `ExternalObject`, `CSXSEvent`,
// `alert`/`confirm`/`prompt`, implemented over Node.
'use strict';

const fs = require('fs');
const path = require('path');
const os = require('os');
const { execFileSync } = require('child_process');

/** An ExtendScript path (URI form `/c/dir/f.txt`, `~/x`, `file:///…`, or Windows form) on disk. */
function toFs(p) {
  if (p == null) return '';
  let s = String(p);
  if (/^file:\/\//i.test(s)) s = s.replace(/^file:\/\/\/?/i, '');
  try {
    s = decodeURIComponent(s);
  } catch {}
  if (s === '~' || s.startsWith('~/') || s.startsWith('~\\')) s = path.join(os.homedir(), s.slice(1));
  const drive = /^\/([a-zA-Z])(\/|$)/.exec(s);
  if (drive) s = `${drive[1].toUpperCase()}:/${s.slice(3)}`;
  return path.normalize(s);
}

/** The URI form ExtendScript shows (`/c/Users/x`). */
function toUri(fsPath) {
  const s = fsPath.replace(/\\/g, '/');
  const m = /^([a-zA-Z]):\/?(.*)$/.exec(s);
  return encodeURI(m ? `/${m[1].toLowerCase()}/${m[2]}` : s);
}

function makeEnvironment(host, context) {
  class FsEntry {
    constructor(p) {
      this._path = toFs(p === undefined ? path.join(os.tmpdir(), `es-${Date.now()}`) : p instanceof FsEntry ? p.fsName : p);
      this.error = '';
    }
    get fsName() {
      return this._path;
    }
    get fullName() {
      return toUri(this._path);
    }
    get absoluteURI() {
      return this.fullName;
    }
    get relativeURI() {
      return this.fullName;
    }
    get name() {
      return encodeURI(path.basename(this._path));
    }
    get displayName() {
      return path.basename(this._path);
    }
    get path() {
      return toUri(path.dirname(this._path));
    }
    get parent() {
      return new Folder(path.dirname(this._path));
    }
    get exists() {
      return fs.existsSync(this._path);
    }
    get created() {
      return this.exists ? fs.statSync(this._path).birthtime : null;
    }
    get modified() {
      return this.exists ? fs.statSync(this._path).mtime : null;
    }
    get hidden() {
      return path.basename(this._path).startsWith('.');
    }
    get readonly() {
      return false;
    }
    remove() {
      try {
        fs.rmSync(this._path, { recursive: false });
        return true;
      } catch (e) {
        this.error = e.message;
        return false;
      }
    }
    rename(name) {
      try {
        const to = path.join(path.dirname(this._path), toFs(name).split(/[\\/]/).pop());
        fs.renameSync(this._path, to);
        this._path = to;
        return true;
      } catch (e) {
        this.error = e.message;
        return false;
      }
    }
    toString() {
      return this.fullName;
    }
    execute() {
      try {
        require('child_process').spawn('cmd', ['/c', 'start', '', this._path], { detached: true, windowsHide: true });
        return true;
      } catch {
        return false;
      }
    }
    getRelativeURI(base) {
      return path.relative(toFs(base), this._path).replace(/\\/g, '/');
    }
  }

  class File extends FsEntry {
    constructor(p) {
      super(p);
      this.encoding = 'UTF-8';
      this.lineFeed = 'Windows';
      this._mode = null;
      this._buf = '';
      this._pos = 0;
    }
    get length() {
      return this.exists ? fs.statSync(this._path).size : 0;
    }
    get eof() {
      return this._mode !== 'r' || this._pos >= this._buf.length;
    }
    open(mode = 'r') {
      this._mode = mode[0];
      try {
        if (this._mode === 'r' || this._mode === 'e') {
          if (!this.exists) {
            if (this._mode === 'r') return false;
            fs.writeFileSync(this._path, '');
          }
          this._buf = this.encoding && /binary/i.test(this.encoding) ? fs.readFileSync(this._path, 'latin1') : fs.readFileSync(this._path, 'utf8').replace(/^\uFEFF/, '');
          this._pos = 0;
          this._mode = 'r';
        } else if (this._mode === 'w') {
          fs.mkdirSync(path.dirname(this._path), { recursive: true });
          fs.writeFileSync(this._path, '');
        } else if (this._mode === 'a') {
          fs.mkdirSync(path.dirname(this._path), { recursive: true });
        }
        return true;
      } catch (e) {
        this.error = e.message;
        return false;
      }
    }
    close() {
      this._mode = null;
      return true;
    }
    read(n) {
      if (this._mode !== 'r') this.open('r');
      const s = n === undefined ? this._buf.slice(this._pos) : this._buf.slice(this._pos, this._pos + n);
      this._pos += s.length;
      return s;
    }
    readln() {
      const rest = this._buf.slice(this._pos);
      const m = /\r?\n/.exec(rest);
      const line = m ? rest.slice(0, m.index) : rest;
      this._pos += m ? m.index + m[0].length : rest.length;
      return line;
    }
    readch() {
      return this.read(1);
    }
    write(...parts) {
      const text = parts.join('');
      try {
        fs.appendFileSync(this._path, /binary/i.test(this.encoding || '') ? Buffer.from(text, 'latin1') : text);
        return true;
      } catch (e) {
        this.error = e.message;
        return false;
      }
    }
    writeln(...parts) {
      return this.write(...parts, this.lineFeed === 'Unix' ? '\n' : '\r\n');
    }
    seek(pos) {
      this._pos = pos;
      return true;
    }
    tell() {
      return this._pos;
    }
    copy(target) {
      try {
        fs.copyFileSync(this._path, toFs(target instanceof FsEntry ? target.fsName : target));
        return true;
      } catch (e) {
        this.error = e.message;
        return false;
      }
    }
    resolve() {
      return this;
    }
    static openDialog(prompt, filter, multi) {
      const r = host.rpcDialog ? host.rpcDialog('open', { prompt, multi }) : null;
      return r ? (multi ? r.map((p) => new File(p)) : new File(r[0])) : null;
    }
    static saveDialog() {
      return null;
    }
    static decode(s) {
      return decodeURIComponent(s);
    }
    static encode(s) {
      return encodeURIComponent(s).replace(/%2F/g, '/');
    }
    static isEncodingAvailable() {
      return true;
    }
  }
  File.fs = 'Windows';

  class Folder extends FsEntry {
    create() {
      try {
        fs.mkdirSync(this._path, { recursive: true });
        return true;
      } catch (e) {
        this.error = e.message;
        return false;
      }
    }
    getFiles(mask) {
      if (!this.exists) return [];
      let list = fs.readdirSync(this._path).map((n) => path.join(this._path, n));
      if (typeof mask === 'string' && mask !== '*') {
        const re = new RegExp('^' + mask.replace(/[.+^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*').replace(/\?/g, '.') + '$', 'i');
        list = list.filter((p) => re.test(path.basename(p)));
      }
      const items = list.map((p) => (fs.statSync(p).isDirectory() ? new Folder(p) : new File(p)));
      const out = typeof mask === 'function' ? items.filter((x) => mask(x)) : items;
      return host.realmArray ? host.realmArray(out) : out;
    }
    remove() {
      try {
        fs.rmdirSync(this._path);
        return true;
      } catch (e) {
        this.error = e.message;
        return false;
      }
    }
    static selectDialog() {
      return null;
    }
  }
  Folder.fs = 'Windows';
  Object.defineProperties(Folder, {
    temp: { get: () => new Folder(os.tmpdir()) },
    desktop: { get: () => new Folder(path.join(os.homedir(), 'Desktop')) },
    myDocuments: { get: () => new Folder(path.join(os.homedir(), 'Documents')) },
    userData: { get: () => new Folder(process.env.APPDATA || os.homedir()) },
    appData: { get: () => new Folder(process.env.ProgramData || 'C:/ProgramData') },
    commonFiles: { get: () => new Folder(process.env.CommonProgramFiles || 'C:/Program Files/Common Files') },
    startup: { get: () => new Folder(path.dirname(process.execPath)) },
    system: { get: () => new Folder(process.env.SystemRoot || 'C:/Windows') },
    current: { get: () => new Folder(process.cwd()), set: (f) => process.chdir(toFs(f instanceof FsEntry ? f.fsName : f)) },
    appPackage: { get: () => new Folder(path.dirname(process.execPath)) },
  });
  // ExtendScript lets File()/Folder() be called without `new`.
  const callable = (C) =>
    new Proxy(C, {
      apply: (_t, _this, args) => new C(...args),
    });

  const $ = {
    version: '4.5.5',
    build: 'FilmCraft CEP host',
    os: `Windows/${os.release()}`,
    locale: 'en_US',
    level: 0,
    engineName: 'main',
    global: null,
    // The file of the code asking, as in ExtendScript: a function from host.jsx that a later
    // evalScript calls still sees host.jsx.
    get fileName() {
      const lines = String(new Error().stack).split('\n').slice(2);
      for (const l of lines) {
        const m = /\(?((?:[A-Za-z]:)?[\\/][^():]*?|[A-Za-z]:[^():]*?):\d+:\d+\)?\s*$/.exec(l.trim());
        if (m && !m[1].startsWith(__dirname) && fs.existsSync(m[1])) return toUri(m[1]);
      }
      return host.currentScriptFile && fs.existsSync(host.currentScriptFile) ? toUri(host.currentScriptFile) : '';
    },
    writeln: (...a) => host.log(a.join('')),
    write: (...a) => host.log(a.join('')),
    sleep: (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, Math.max(0, Number(ms) || 0)),
    getenv: (k) => process.env[k] || null,
    setenv: (k, v) => {
      process.env[k] = v;
    },
    evalFile(file) {
      const p = toFs(file instanceof FsEntry ? file.fsName : file);
      return $.__runValue(require('./jsxbin').expandInline(fs.readFileSync(p, 'utf8')), p);
    },
    gc: () => {},
    bp: () => {},
    hiresTimer: 0,
    colorPicker: () => -1,
    screens: [{ left: 0, top: 0, right: 1920, bottom: 1080, primary: true }],
    __run: null,
    __runValue(source, file) {
      const vm = require('vm');
      const prev = host.currentScriptFile;
      host.currentScriptFile = file;
      try {
        return vm.runInContext(source, context, { filename: file });
      } finally {
        host.currentScriptFile = prev;
      }
    },
  };

  function ExternalObject(spec) {
    // PlugPlugExternalObject (needed by CSXSEvent) and other host libraries: accepted, inert.
    this.spec = spec;
  }
  ExternalObject.search = () => true;

  function CSXSEvent(type, scope, data) {
    this.type = type || '';
    this.scope = scope || 'APPLICATION';
    this.appId = 'PPRO';
    this.extensionId = '';
    this.data = data || '';
  }
  CSXSEvent.prototype.dispatch = function () {
    host.dispatch({ type: this.type, scope: this.scope, appId: 'PPRO', extensionId: this.extensionId, data: this.data });
  };

  function msgBox(kind) {
    return (text, title) => {
      host.log(`${kind}: ${text}${host.currentEval ? ` (from evalScript: ${String(host.currentEval).slice(0, 300)})` : ''}`);
      if (kind === 'alert') host.dialog(text, title);
      return kind === 'confirm' ? true : kind === 'prompt' ? null : undefined;
    };
  }

  function XML() {
    throw new Error('E4X XML is not supported by this ExtendScript engine');
  }

  return {
    $,
    File: callable(File),
    Folder: callable(Folder),
    ExternalObject,
    CSXSEvent,
    alert: msgBox('alert'),
    confirm: msgBox('confirm'),
    prompt: msgBox('prompt'),
    XML,
    Socket: function Socket() {
      throw new Error('Socket is not supported');
    },
    __toFs: toFs,
    __execFileSync: execFileSync,
  };
}

module.exports = { makeEnvironment, toFs, toUri };
