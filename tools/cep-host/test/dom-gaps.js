// Lists the Premiere DOM members a set of ExtendScript files uses that premiere.js does not
// define: `node test/dom-gaps.js file.jsx ...` (JSXBIN is decoded first).
'use strict';
const fs = require('fs');
const path = require('path');
const { expandInline } = require('../src/jsx/jsxbin');
const ours = ['premiere.js', 'extendscript.js'].map((f) => fs.readFileSync(path.join(__dirname, '../src/jsx', f), 'utf8')).join('\n');
const known = new Set(ours.match(/\b[A-Za-z_$][\w$]*\b/g));
// JavaScript built-ins and common names that are not Premiere's.
const builtin = new Set(Object.getOwnPropertyNames(Object.prototype).concat(Object.getOwnPropertyNames(Array.prototype), Object.getOwnPropertyNames(String.prototype), Object.getOwnPropertyNames(Number.prototype), Object.getOwnPropertyNames(Math), Object.getOwnPropertyNames(JSON), Object.getOwnPropertyNames(Date.prototype), Object.getOwnPropertyNames(RegExp.prototype), Object.getOwnPropertyNames(Function.prototype), Object.getOwnPropertyNames(Object), Object.getOwnPropertyNames(Array), ['length', 'prototype', 'message', 'line', 'number', 'source', 'fileName', 'stack', 'description']));
const counts = new Map();
for (const f of process.argv.slice(2)) {
  let src = fs.readFileSync(f, 'utf8');
  try { src = expandInline(src); } catch (e) { console.error(f, e.message); continue; }
  // Members a script defines itself (functions, object keys, assignments) are not gaps.
  const own = new Set([...src.matchAll(/(?:function\s+|\.|\b)([A-Za-z_$][\w$]*)\s*(?:=(?!=)|:\s*function|\()/g)].map((m) => m[1]));
  const defined = new Set([...src.matchAll(/\b(?:function|var|let|const)\s+([A-Za-z_$][\w$]*)/g)].map((m) => m[1]).concat([...src.matchAll(/([A-Za-z_$][\w$]*)\s*:/g)].map((m) => m[1])));
  for (const m of src.matchAll(/\.([A-Za-z_$][\w$]*)/g)) {
    const k = m[1];
    if (known.has(k) || builtin.has(k) || defined.has(k)) continue;
    counts.set(k, (counts.get(k) || 0) + 1);
  }
}
console.log([...counts].sort((a, b) => b[1] - a[1]).map(([k, n]) => `${n} ${k}`).join('\n'));
