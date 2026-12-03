// The ExtendScript engine: one shared V8 context, as Premiere has one shared ExtendScript
// engine. Scripts reach FilmCraft synchronously: the worker blocks on a shared buffer while the
// main thread performs the control-channel request.
'use strict';

const { parentPort, workerData } = require('worker_threads');
const vm = require('vm');
const fs = require('fs');
const path = require('path');
const { makeEnvironment } = require('./extendscript');
const { makePremiere } = require('./premiere');
const jsxbin = require('./jsxbin');

const ctl = new Int32Array(workerData.control);
const resp = new Uint8Array(workerData.response);
const decoder = new TextDecoder();

function rpc(method, params) {
  Atomics.store(ctl, 0, 0);
  parentPort.postMessage({ type: 'rpc', method, params: params || {} });
  Atomics.wait(ctl, 0, 0);
  const n = Atomics.load(ctl, 1);
  const reply = JSON.parse(decoder.decode(resp.slice(0, n)));
  if (!reply.ok) throw new Error(reply.error);
  return reply.result;
}

const host = {
  rpc,
  log: (text) => parentPort.postMessage({ type: 'log', text: String(text) }),
  dialog: (text, title) => parentPort.postMessage({ type: 'dialog', text: String(text), title }),
  dispatch: (event) => parentPort.postMessage({ type: 'event', event }),
  hostVersion: workerData.hostVersion,
  currentScriptFile: null,
};

const sandbox = {};
const context = vm.createContext(sandbox, { name: 'ExtendScript' });
// Arrays handed to scripts must be the script realm's own, or `x instanceof Array` is false there.
host.realmArray = vm.runInContext('(function (a) { var r = []; for (var i = 0; i < a.length; i++) r.push(a[i]); return r; })', context);
const env = makeEnvironment(host, context);
host.toFs = env.__toFs;
Object.assign(sandbox, env);
const premiere = makePremiere(host);
sandbox.app = premiere.app;
sandbox.qe = undefined; // app.enableQE() defines it
premiere.onEnableQE = () => {
  sandbox.qe = premiere.qe;
};
Object.assign(sandbox, premiere.globals);
sandbox.$.global = sandbox;

/** ExtendScript preprocessor: `#include` / `//@include` inline other files; `#target…` lines go. */
function preprocess(source, file, seen = new Set()) {
  const dir = file ? path.dirname(file) : process.cwd();
  return source.replace(/^[ \t]*(?:#|\/\/@)(include|includepath|target|targetengine|strict|script|engine)\b[^\r\n]*$/gm, (line, kind) => {
    if (kind !== 'include') return '';
    const m = /include\s+["']?([^"'\r\n]+?)["']?\s*;?\s*$/.exec(line);
    if (!m) return '';
    const target = path.resolve(dir, m[1].replace(/^~\//, ''));
    if (seen.has(target) || !fs.existsSync(target)) return '';
    seen.add(target);
    return preprocess(jsxbin.expandInline(fs.readFileSync(target, 'utf8')), target, seen);
  });
}

/** ExtendScript returns the script's last value as a string; an error gives "EvalScript error.". */
function run(source, file) {
  premiere.invalidate();
  premiere.newRun();
  const previous = host.currentScriptFile;
  host.currentScriptFile = file || previous;
  try {
    const code = preprocess(jsxbin.expandInline(source), file);
    const value = vm.runInContext(code, context, { filename: file || 'evalScript', displayErrors: false });
    if (value === undefined || value === null) return value === null ? 'null' : 'undefined';
    return typeof value === 'object' && value.toString === Object.prototype.toString ? '[object Object]' : String(value);
  } catch (e) {
    host.log(`EvalScript error in ${file || 'evalScript'}: ${e && e.stack ? e.stack.split('\n').slice(0, 3).join(' | ') : e}`);
    return 'EvalScript error.';
  } finally {
    host.currentScriptFile = previous;
  }
}
env.$.__run = run;

// Premiere's app.bind() events: watch the project between scripts.
setInterval(() => {
  try {
    premiere.poll();
  } catch {}
}, 1000);

parentPort.on('message', (m) => {
  if (m.type === 'eval') {
    host.currentEval = m.script;
    parentPort.postMessage({ type: 'result', id: m.id, value: run(m.script, null) });
  } else if (m.type === 'evalFile') {
    let value;
    try {
      value = run(fs.readFileSync(m.file, 'utf8'), m.file);
    } catch (e) {
      value = 'EvalScript error.';
      host.log(`cannot read ${m.file}: ${e.message}`);
    }
    parentPort.postMessage({ type: 'result', id: m.id, value });
  }
});
