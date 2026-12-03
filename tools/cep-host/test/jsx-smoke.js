// Headless check of the ExtendScript engine and Premiere DOM against a live FilmCraft:
// `node test/jsx-smoke.js [script.jsx ...]` starts FilmCraft with the demo project, runs each
// script (or the built-in checks) and prints the results and the engine log.
'use strict';
const path = require('path');
const crypto = require('crypto');
const { spawn } = require('child_process');
const { Worker } = require('worker_threads');
const fs = require('fs');
const { FilmCraftClient } = require('../src/filmcraft');

const PORT = 9887;
async function main() {
  const token = crypto.randomBytes(32).toString('hex');
  const exe = process.env.FILMCRAFT_EXE || path.resolve(__dirname, '../../../target/release/filmcraft.exe');
  const child = spawn(exe, ['--control', String(PORT)], { env: { ...process.env, FILMCRAFT_CONTROL_TOKEN: token }, stdio: 'ignore' });
  const fc = new FilmCraftClient(PORT, token);
  for (let i = 0; ; i++) {
    try { await fc.connect(); break; } catch (e) { if (i > 120) throw e; await new Promise((r) => setTimeout(r, 500)); }
  }
  await fc.request('file.openDemoProject', {});
  const control = new SharedArrayBuffer(8);
  const response = new SharedArrayBuffer(64 << 20);
  const ctl = new Int32Array(control);
  const buf = new Uint8Array(response);
  const w = new Worker(path.join(__dirname, '../src/jsx/worker.js'), { workerData: { control, response, hostVersion: '25.0.0' } });
  const pending = new Map();
  w.on('message', async (m) => {
    if (m.type === 'rpc') {
      if (process.env.DEBUG_RPC && new RegExp(process.env.DEBUG_RPC).test(m.method)) console.log('  rpc', m.method, JSON.stringify(m.params).slice(0, 300));
      let reply;
      try { reply = { ok: true, result: await fc.request(m.method, m.params) }; } catch (e) { reply = { ok: false, error: String(e.message || e) }; }
      const b = Buffer.from(JSON.stringify(reply));
      buf.set(b); Atomics.store(ctl, 1, b.length); Atomics.store(ctl, 0, 1); Atomics.notify(ctl, 0);
    } else if (m.type === 'result') { pending.get(m.id)(m.value); }
    else if (m.type === 'log') console.log('  log:', m.text);
    else console.log('  ', m.type, JSON.stringify(m.event || m.text));
  });
  let id = 0;
  const run = (msg) => new Promise((r) => { const i = ++id; pending.set(i, r); w.postMessage({ ...msg, id: i }); });
  const files = process.argv.slice(2);
  if (files.length) {
    for (const f of files) {
      const [file, expr] = f.split('::');
      console.log('load', file, '->', await run({ type: 'evalFile', file }));
      if (expr) console.log('eval', expr, '->', await run({ type: 'eval', script: expr }));
    }
  } else {
    const checks = fs.readFileSync(path.join(__dirname, 'checks.jsx'), 'utf8').split(/\n(?=\/\/ ---)/);
    for (const c of checks) console.log(c.split('\n')[0], '=>', await run({ type: 'eval', script: c }));
  }
  await fc.request('app.quit', {}).catch(() => {});
  w.terminate(); child.kill(); process.exit(0);
}
main().catch((e) => { console.error(e); process.exit(1); });
