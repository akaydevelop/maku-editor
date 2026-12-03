// Binary ExtendScript (JSXBIN): turned back into source by the external `jsxer` decompiler
// (run as a separate program; its code is not part of this tool), cached by content hash.
'use strict';

const fs = require('fs');
const os = require('os');
const path = require('path');
const crypto = require('crypto');
const { execFileSync } = require('child_process');

const ROOT = path.join(process.env.LOCALAPPDATA || os.tmpdir(), 'filmcraft-cep-host');
const CACHE = path.join(ROOT, 'jsxbin-cache');
const JSXER = process.env.JSXER_EXE || path.join(ROOT, 'jsxer', 'release', 'jsxer.exe');

const isJsxbin = (text) => /^\s*@JSXBIN@/.test(text);

/** jsxer's output for a blob (`unblind`: rename symbols an obfuscator mangled), cached. */
function decompile(text, hash, unblind) {
  const cached = path.join(CACHE, `${hash}${unblind ? '.unblind' : ''}.jsx`);
  if (fs.existsSync(cached)) return fs.readFileSync(cached, 'utf8');
  if (!fs.existsSync(JSXER)) throw new Error(`JSXBIN needs the jsxer decompiler at ${JSXER} (or set JSXER_EXE)`);
  fs.mkdirSync(CACHE, { recursive: true });
  const input = path.join(CACHE, `${hash}.jsxbin`);
  fs.writeFileSync(input, text);
  try {
    execFileSync(JSXER, [input, '-o', cached, ...(unblind ? ['-b'] : [])], { windowsHide: true, timeout: 120000, stdio: 'pipe' });
  } finally {
    fs.rmSync(input, { force: true });
  }
  if (!fs.existsSync(cached)) throw new Error('jsxer produced no output');
  return fs.readFileSync(cached, 'utf8');
}

const parses = (src) => {
  try {
    new (require('vm').Script)(src);
    return true;
  } catch {
    return false;
  }
};

/** Source for a JSXBIN blob, or throws with why it could not be decoded. Obfuscated (JsxBlind)
 * scripts decompile to names JavaScript cannot parse; those are decoded again with renaming. */
function decode(blob) {
  const text = blob.trim();
  const hash = crypto.createHash('sha1').update(text).digest('hex');
  const plain = decompile(text, hash, false);
  if (parses(plain)) return plain;
  const renamed = decompile(text, hash, true);
  if (parses(renamed)) return renamed;
  const repaired = restoreOperators(renamed, plain);
  return parses(repaired) ? repaired : plain;
}

const escapeRe = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
const OPERATOR = /^(?:[<>=!&|+\-*/%^~]{1,4}|in|instanceof)$/;

/**
 * The renaming decode also renames obfuscated operator symbols (`I symbol_177 n` for `I <= n`).
 * The plain decode keeps operators intact but not names, so each symbol used between two
 * operands is looked up there: a line using it, with the other renamed names as wildcards.
 */
function restoreOperators(renamed, plain) {
  const used = new Set();
  for (const m of renamed.matchAll(/[\w\])'"] (symbol_\d+) [\w(!\-'"[]/g)) used.add(m[1]);
  // A name that also appears anywhere else (declared, called, a member) is a variable.
  for (const sym of [...used]) {
    const all = renamed.match(new RegExp(`\\b${sym}\\b`, 'g')).length;
    const between = (renamed.match(new RegExp(`[\\w\\])'"] ${sym} [\\w(!\\-'"[]`, 'g')) || []).length;
    if (all !== between) used.delete(sym);
  }
  const plainLines = plain.split(/\r?\n/);
  let out = renamed;
  for (const sym of used) {
    let op = null;
    for (const line of renamed.split(/\r?\n/)) {
      if (!line.includes(` ${sym} `)) continue;
      const parts = line.trim().split(/(symbol_\d+)/);
      const re = new RegExp(
        '^' +
          parts
            .map((p) => (p === sym ? '(\\S+?)' : /^symbol_\d+$/.test(p) ? '[\\s\\S]+?' : escapeRe(p)))
            .join('') +
          '$',
      );
      for (const pl of plainLines) {
        const m = re.exec(pl.trim());
        if (m && OPERATOR.test(m[1])) {
          op = m[1];
          break;
        }
      }
      if (op) break;
    }
    if (op) out = out.replace(new RegExp(`\\b${sym}\\b`, 'g'), op);
  }
  return out;
}

/** Replaces `eval("@JSXBIN@…")` (a common way to ship one) with the decoded source. */
function expandInline(source) {
  if (source.indexOf('@JSXBIN@') < 0) return source;
  if (isJsxbin(source)) return decode(source);
  return source.replace(/\beval\s*\(\s*(["'])(@JSXBIN@[\s\S]*?)\1\s*\)\s*;?/g, (_m, _q, blob) => decode(blob.replace(/\\\r?\n/g, '').replace(/\\(.)/g, '$1')) + '\n');
}

module.exports = { isJsxbin, decode, expandInline, restoreOperators };
