// Finds installed CEP extensions and reads their CSXS/manifest.xml.
'use strict';

const fs = require('fs');
const path = require('path');
const os = require('os');

function roots() {
  const list = [
    path.join(process.env['ProgramFiles(x86)'] || 'C:/Program Files (x86)', 'Common Files/Adobe/CEP/extensions'),
    path.join(process.env.ProgramFiles || 'C:/Program Files', 'Common Files/Adobe/CEP/extensions'),
    path.join(process.env.APPDATA || path.join(os.homedir(), 'AppData/Roaming'), 'Adobe/CEP/extensions'),
  ];
  if (process.env.CEP_EXTENSION_DIRS) list.push(...process.env.CEP_EXTENSION_DIRS.split(';'));
  return [...new Set(list)].filter((d) => fs.existsSync(d));
}

const tag = (xml, name) => {
  const m = new RegExp(`<${name}(?:\\s[^>]*)?>([\\s\\S]*?)</${name}>`, 'i').exec(xml);
  return m ? m[1].trim() : null;
};
const num = (v) => (v == null ? null : Number(v) || null);

// Mod: bundles FilmCraft does not load. The user has their own tools for these (an extension
// settings dialog, a spell checker, the Creative Cloud Libraries panel and its Home and
// New Document screens), and they did not work reliably in the host. Matched on the bundle's
// folder name, case-insensitively.
const REMOVED_BUNDLES = [
  /^knights_of_the_editing_table\.excalibur$/i,
  /^knights_of_the_editing_table\.spell_?book$/i,
  /^CC_LIBRARIES_PANEL_EXTENSION_/i,
  /^com\.adobe\.ccx\.(start|fnft)-/i,
];

/** Every extension of every bundle: one entry per `<Extension Id>` of the DispatchInfoList. */
function discover() {
  const out = [];
  for (const root of roots()) {
    for (const name of fs.readdirSync(root)) {
      if (REMOVED_BUNDLES.some((re) => re.test(name))) continue;
      const bundlePath = path.join(root, name);
      const manifest = path.join(bundlePath, 'CSXS', 'manifest.xml');
      if (!fs.existsSync(manifest)) continue;
      const xml = fs.readFileSync(manifest, 'utf8');
      const hosts = [...xml.matchAll(/<Host\s+Name="([A-Z]+)"/gi)].map((m) => m[1].toUpperCase());
      const dispatch = tag(xml, 'DispatchInfoList') || '';
      for (const m of dispatch.matchAll(/<Extension\s+Id="([^"]+)"[^>]*>([\s\S]*?)<\/Extension>/gi)) {
        const [, id, body] = m;
        const resources = tag(body, 'Resources') || '';
        const mainPath = tag(resources, 'MainPath');
        if (!mainPath) continue;
        const scriptPath = tag(resources, 'ScriptPath');
        const cef = tag(resources, 'CEFCommandLine') || '';
        const ui = tag(body, 'UI') || '';
        const geometry = tag(ui, 'Geometry') || '';
        const size = tag(geometry, 'Size') || '';
        const min = tag(geometry, 'MinSize') || '';
        const lifecycle = tag(body, 'Lifecycle') || '';
        out.push({
          id,
          bundle: name,
          bundlePath,
          hosts,
          // Mod: a MainPath may carry a query or fragment ("index.html?v=2"); keep it apart from the file
          mainPath: path.resolve(bundlePath, mainPath.split(/[?#]/)[0]),
          mainSearch: (mainPath.match(/\?([^#]*)/) || [])[1] || '',
          mainHash: (mainPath.match(/#(.*)$/) || [])[1] || '',
          scriptPath: scriptPath ? path.resolve(bundlePath, scriptPath) : null,
          node: /--enable-nodejs/.test(cef),
          type: tag(ui, 'Type') || 'Panel',
          menu: localized(bundlePath, (tag(ui, 'Menu') || '').replace(/<[^>]+>/g, '').trim()) || null,
          width: num(tag(size, 'Width')),
          height: num(tag(size, 'Height')),
          minWidth: num(tag(min, 'Width')),
          minHeight: num(tag(min, 'Height')),
          visible: !/<AutoVisible>\s*false/i.test(lifecycle),
          startOnLaunch: /<StartOn>/i.test(lifecycle),
        });
      }
    }
  }
  return out;
}

/**
 * A manifest string, with a `%KEY` resolved as CEP does: from the bundle's
 * `locale/en_US/messages.properties`, else `locale/messages.properties`.
 */
function localized(bundlePath, text) {
  const m = /^%(.+)$/.exec(text || '');
  if (!m) return text;
  for (const file of [path.join(bundlePath, 'locale', 'en_US', 'messages.properties'), path.join(bundlePath, 'locale', 'messages.properties')]) {
    try {
      for (const line of fs.readFileSync(file, 'utf8').split(String.fromCharCode(10))) {
        const i = line.indexOf('=');
        if (i > 0 && line.slice(0, i).trim() === m[1]) return line.slice(i + 1).trim();
      }
    } catch {}
  }
  return text;
}

module.exports = { discover };
