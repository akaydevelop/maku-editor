// An emulation of Premiere's ExtendScript DOM (`app`, `app.project`, sequences, tracks, clips,
// markers, `qe`) over FilmCraft's engine commands. Objects hold ids and read a cached snapshot of
// the project, so they stay valid after edits; the snapshot is dropped on every script run and
// after every edit.
'use strict';

const TICKS = 254016000000;
const DOM_LOG_UNKNOWN = true;

function makePremiere(host) {
  // ---------- snapshot ----------
  let cache = {};
  function invalidate() {
    cache = {};
  }
  const call = (method, params) => host.rpc(method, params || {});
  function exec(command, params) {
    const r = call(command, params);
    invalidate();
    return r;
  }
  const project = () => cache.project || (cache.project = call('project.inspect'));
  const state = () => cache.state || (cache.state = call('state.inspect'));
  function seqSnap(item) {
    cache.seq = cache.seq || {};
    if (!(item in cache.seq)) {
      try {
        cache.seq[item] = call('sequence.inspect', { item });
      } catch (e) {
        cache.seq[item] = null;
      }
    }
    return cache.seq[item];
  }
  /** file.mediaProperties for an item (it needs the item selected: the selection is put back). */
  const mediaInfoCache = new Map(); // kept across runs: media does not change size
  function mediaInfo(item) {
    if (mediaInfoCache.has(item)) return mediaInfoCache.get(item);
    let info = null;
    const before = (state().project_selection || []).slice();
    try {
      call('project.select', { items: [item] });
      info = (call('file.mediaProperties', { items: [item] }) || [])[0] || null;
    } catch (e) {
      host.log(`mediaProperties ${item}: ${e.message}`);
    } finally {
      try {
        call('project.select', { items: before });
      } catch {}
      cache.state = null;
    }
    mediaInfoCache.set(item, info);
    return info;
  }
  function mediaPath(item) {
    if (!cache.media) {
      cache.media = {};
      try {
        for (const m of call('media.status')) cache.media[m.item] = m.path;
      } catch {}
    }
    return cache.media[item] || '';
  }
  /** Walk the project tree: [{node, parentBin, path}] for every bin and item. */
  function nodes() {
    if (cache.nodes) return cache.nodes;
    const out = [];
    const walk = (node, parentBin, path) => {
      for (const c of node.children || []) {
        const p = `${path}\\${c.name}`;
        out.push({ node: c, parentBin, path: p });
        if (c.children) walk(c, c.id, p);
      }
    };
    walk(project().root, 0, `\\${project().name || 'Project'}`);
    return (cache.nodes = out);
  }
  const findItem = (item) => nodes().find((n) => n.node.item === item);
  const findBin = (bin) => nodes().find((n) => n.node.children && n.node.id === bin && n.node.item === undefined);

  function unsupported(what) {
    host.log(`[premiere DOM] not supported by FilmCraft yet: ${what}`);
  }

  /** Wrap a DOM object so reads of members we never wrote are logged (they show what to add). */
  function traced(obj, cls) {
    if (!DOM_LOG_UNKNOWN) return obj;
    return new Proxy(obj, {
      get(t, k, r) {
        if (typeof k === 'string' && !(k in t) && !/^(toJSON|then|constructor|inspect|valueOf|toString|__.*|\d+)$/.test(k)) {
          host.log(`[premiere DOM] ${cls}.${k} is not implemented`);
        }
        return Reflect.get(t, k, r);
      },
    });
  }

  // ---------- Time ----------
  function toTicks(v) {
    if (v instanceof Time) return Number(v.ticks);
    if (v && typeof v === 'object' && 'ticks' in v) return Number(v.ticks);
    if (typeof v === 'string' && /^\d+$/.test(v) && v.length > 9) return Number(v); // a ticks string
    return Math.round(Number(v) * TICKS); // seconds
  }
  class Time {
    constructor() {
      this._t = 0;
    }
    get ticks() {
      return String(this._t);
    }
    set ticks(v) {
      this._t = Math.round(Number(v));
    }
    get seconds() {
      return this._t / TICKS;
    }
    set seconds(v) {
      this._t = Math.round(Number(v) * TICKS);
    }
    getFormatted(frameRate, _format) {
      const fps = frameRate ? TICKS / Number(frameRate.ticks || frameRate._t || TICKS / 30) : 30;
      return timecode(this._t, fps);
    }
    alignToNearestVideoFrame(frameRate) {
      const f = Number(frameRate.ticks);
      if (f) this._t = Math.round(this._t / f) * f;
      return this;
    }
    alignToFrame(frameRate) {
      return this.alignToNearestVideoFrame(frameRate);
    }
    toString() {
      return String(this.seconds);
    }
  }
  const time = (ticks) => {
    const t = new Time();
    t._t = Math.round(Number(ticks) || 0);
    return t;
  };
  function timecode(ticks, fps) {
    const nominal = Math.round(fps);
    let frames = Math.round((ticks / TICKS) * fps);
    const f = frames % nominal;
    frames = Math.floor(frames / nominal);
    const pad = (n) => String(n).padStart(2, '0');
    return `${pad(Math.floor(frames / 3600))}:${pad(Math.floor(frames / 60) % 60)}:${pad(frames % 60)}:${pad(f)}`;
  }
  function parseTimecode(tc, fps) {
    const p = String(tc).split(/[:;.]/).map(Number);
    while (p.length < 4) p.unshift(0);
    const nominal = Math.round(fps);
    const frames = ((p[0] * 60 + p[1]) * 60 + p[2]) * nominal + p[3];
    return Math.round((frames / fps) * TICKS);
  }

  // ---------- collections ----------
  /** An array of the script's realm (see `host.realmArray`). */
  const R = (a) => (host.realmArray ? host.realmArray(a) : a);
  function collection(items, cls, extra) {
    const c = R(items);
    Object.defineProperty(c, 'numItems', { value: items.length });
    Object.defineProperty(c, 'numTracks', { value: items.length });
    Object.defineProperty(c, 'numSequences', { value: items.length });
    if (extra) Object.assign(c, extra);
    return traced(c, cls);
  }

  // ---------- markers ----------
  const MARKER_COLOURS = ['#4fc74f', '#e03c3c', '#a55bd6', '#f08a24', '#e8d23a', '#ffffff', '#3c6ee0', '#3cd0e0'];
  function colourIndex(name) {
    const n = String(name || '').toLowerCase();
    const map = { green: 0, forest: 0, red: 1, rose: 1, purple: 2, violet: 2, lavender: 2, orange: 3, mango: 3, yellow: 4, white: 5, blue: 6, cerulean: 6, iris: 6, cyan: 7, teal: 7, caribbean: 7 };
    return n in map ? map[n] : 0;
  }
  class Marker {
    constructor(seqItem, id) {
      this._seq = seqItem;
      this._id = id;
    }
    get _m() {
      const s = seqSnap(this._seq);
      return (s && s.markers.find((m) => m.id === this._id)) || { name: '', comment: '', start: 0, duration: 0, kind: 'Comment', color: 'Green', url: '' };
    }
    _edit(p) {
      exec('markers.edit', { target: 'program', sequence: this._seq, marker: this._id, ...p });
    }
    get guid() {
      return String(this._id);
    }
    get name() {
      return this._m.name;
    }
    set name(v) {
      this._edit({ name: String(v) });
    }
    get comments() {
      return this._m.comment;
    }
    set comments(v) {
      this._edit({ comment: String(v) });
    }
    get start() {
      return time(this._m.start);
    }
    set start(v) {
      this._edit({ time: toTicks(v) });
    }
    get end() {
      return time(this._m.start + this._m.duration);
    }
    set end(v) {
      const fr = frameTicks(this._seq);
      this._edit({ durationFrames: Math.max(0, Math.round((toTicks(v) - this._m.start) / fr)) });
    }
    get type() {
      return this._m.kind;
    }
    setTypeAsComment() {
      this._edit({ kind: 'comment' });
    }
    setTypeAsChapter() {
      this._edit({ kind: 'chapter' });
    }
    setTypeAsSegmentation() {
      this._edit({ kind: 'segmentation' });
    }
    setTypeAsWebLink(url) {
      this._edit({ kind: 'webLink', url: url || '' });
    }
    getWebLinkURL() {
      return this._m.url;
    }
    getColorByIndex() {
      return colourIndex(this._m.color);
    }
    setColorByIndex(i) {
      this._edit({ color: MARKER_COLOURS[Number(i)] || MARKER_COLOURS[0] });
    }
  }
  function markerCollection(seqItem) {
    const list = () => {
      const s = seqSnap(seqItem);
      return s ? [...s.markers].sort((a, b) => a.start - b.start) : [];
    };
    const mk = (m) => (m ? traced(new Marker(seqItem, m.id), 'Marker') : undefined);
    return traced(
      {
        get numMarkers() {
          return list().length;
        },
        getFirstMarker: () => mk(list()[0]),
        getLastMarker: () => mk(list()[list().length - 1]),
        getNextMarker(m) {
          const l = list();
          const i = l.findIndex((x) => x.id === m._id);
          return mk(l[i + 1]);
        },
        getPrevMarker(m) {
          const l = list();
          const i = l.findIndex((x) => x.id === m._id);
          return i > 0 ? mk(l[i - 1]) : undefined;
        },
        createMarker(seconds) {
          openIfNeeded(seqItem);
          const r = exec('markers.add', { target: 'program', time: Math.round(Number(seconds) * TICKS) });
          return mk({ id: r.marker });
        },
        deleteMarker(m) {
          exec('markers.delete', { target: 'program', sequence: seqItem, marker: m._id });
        },
        [Symbol.iterator]: function* () {
          for (const m of list()) yield mk(m);
        },
      },
      'MarkerCollection',
    );
  }

  // ---------- components (effects) ----------
  /** A parameter value as FilmCraft serialises it (`{"Float":1}`, `{"Vec2":[x,y]}`…) or its debug text. */
  function parseValue(v) {
    if (v && typeof v === 'object' && !Array.isArray(v)) {
      const [kind, x] = Object.entries(v)[0] || [];
      if (kind === 'Vec2') return Array.isArray(x) ? [Number(x[0]), Number(x[1])] : [Number(x.x), Number(x.y)];
      if (kind === 'Color') return Array.isArray(x) ? x.map(Number) : x;
      return x;
    }
    if (typeof v !== 'string') return v;
    let m;
    if ((m = /^Float\((.*)\)$/.exec(v))) return Number(m[1]);
    if ((m = /^Int\((.*)\)$/.exec(v))) return Number(m[1]);
    if ((m = /^Bool\((.*)\)$/.exec(v))) return m[1] === 'true';
    if ((m = /^Vec2\(Vec2 \{ x: (.*), y: (.*) \}\)$/.exec(v))) return [Number(m[1]), Number(m[2])];
    if ((m = /^Choice\((.*)\)$/.exec(v))) return Number(m[1]);
    if ((m = /^(?:String|Text)\("(.*)"\)$/.exec(v))) return m[1];
    return v;
  }
  const pretty = (id) => String(id).replace(/_/g, ' ').replace(/\b\w/g, (c) => c.toUpperCase());

  // Premiere's names for FilmCraft's effects and parameters, so scripts that look effects up by
  // display or match name find them. `invert` marks a checkbox whose sense is the opposite.
  const EFFECT_NAMES = {
    motion: ['Motion', 'AE.ADBE Motion'],
    opacity: ['Opacity', 'AE.ADBE Opacity'],
    transform: ['Transform', 'AE.ADBE Geometry2'],
    time_remapping: ['Time Remapping', 'AE.ADBE Time Remapping'],
    volume: ['Volume', 'Audio Levels'],
    channel_volume: ['Channel Volume', 'ADBE Channel Volume'],
    panner: ['Panner', 'Pan'],
    gaussian_blur: ['Gaussian Blur', 'AE.ADBE Gaussian Blur 2'],
    lumetri: ['Lumetri Color', 'AE.ADBE Lumetri'],
    crop: ['Crop', 'AE.ADBE AECrop'],
  };
  const PARAM_NAMES = {
    motion: { position: ['Position', 'ADBE Position'], scale: ['Scale', 'ADBE Scale'], scale_width: ['Scale Width', 'ADBE Scale Width'], uniform_scale: ['Uniform Scale', 'ADBE Uniform Scale'], rotation: ['Rotation', 'ADBE Rotation'], anchor: ['Anchor Point', 'ADBE Anchor Point'], anti_flicker: ['Anti-flicker Filter', 'ADBE Anti-flicker'] },
    opacity: { opacity: ['Opacity', 'ADBE Opacity'], blend: ['Blend Mode', 'ADBE Blend Mode'] },
    transform: {
      anchor: ['Anchor Point', 'ADBE Geometry2-0001'],
      position: ['Position', 'ADBE Geometry2-0002'],
      uniform_scale: ['Uniform Scale', 'ADBE Geometry2-0011'],
      scale_height: ['Scale Height', 'ADBE Geometry2-0003'],
      scale_width: ['Scale Width', 'ADBE Geometry2-0004'],
      skew: ['Skew', 'ADBE Geometry2-0005'],
      skew_axis: ['Skew Axis', 'ADBE Geometry2-0006'],
      rotation: ['Rotation', 'ADBE Geometry2-0007'],
      opacity: ['Opacity', 'ADBE Geometry2-0008'],
      shutter_override: ["Use Composition's Shutter Angle", 'ADBE Geometry2-0009', 'invert'],
      shutter_angle: ['Shutter Angle', 'ADBE Geometry2-0010'],
    },
    volume: { bypass: ['Bypass', 'ADBE Bypass'], level: ['Level', 'ADBE Level'] },
  };
  const effectNames = (id) => EFFECT_NAMES[id] || [pretty(id), `FC.${id}`];
  const paramNames = (fx, id) => (PARAM_NAMES[fx] && PARAM_NAMES[fx][id]) || [pretty(id), `FC.${fx}.${id}`];
  /** The parameters of an effect in its definition order (Premiere scripts index them). */
  function paramOrder(effect, params) {
    const def = [...effectsOf('Video'), ...effectsOf('Audio')].find((e) => e.id === effect);
    const order = def && def.params ? def.params.filter((p) => p in params) : [];
    return order.concat(Object.keys(params).filter((p) => !order.includes(p)));
  }
  // Premiere's keyframe interpolation codes.
  const INTERP_CODES = { 0: 'linear', 1: 'linear', 2: 'bezier', 3: 'autoBezier', 4: 'hold', 5: 'bezier', 6: 'continuousBezier', 7: 'easeIn', 8: 'easeOut' };
  const INTERP_BACK = { Linear: 0, Hold: 4, Bezier: 5, AutoBezier: 3, ContinuousBezier: 6, EaseIn: 7, EaseOut: 8 };
  let runId = 0;

  class ComponentParam {
    constructor(clip, effectIndex, name, effectId) {
      this._clip = clip;
      this._fx = effectIndex;
      this._name = name;
      this._effect = effectId;
    }
    get _p() {
      const c = findClip(this._clip);
      return (c && c.clip.effects[this._fx] && c.clip.effects[this._fx].params[this._name]) || { value: null, keyframes: 0, keys: [] };
    }
    get displayName() {
      return paramNames(this._effect, this._name)[0];
    }
    get matchName() {
      return paramNames(this._effect, this._name)[1];
    }
    get _inverted() {
      return paramNames(this._effect, this._name)[2] === 'invert';
    }
    _size() {
      const c = findClip(this._clip);
      const st = c ? seqSnap(c.seq).settings : { width: 1920, height: 1080 };
      return [st.width, st.height];
    }
    /** Motion's and Transform's points are normalised to the frame in Premiere's scripting API. */
    get _normalised() {
      return (this._effect === 'motion' || this._effect === 'transform') && (this._name === 'position' || this._name === 'anchor');
    }
    _toPremiere(v) {
      if (this._normalised && Array.isArray(v)) {
        const [w, h] = this._size();
        return R([v[0] / w, v[1] / h]);
      }
      if (Array.isArray(v)) return R(v);
      if (this._inverted && typeof v === 'boolean') return !v;
      return v;
    }
    _fromPremiere(v) {
      if (typeof v === 'string' && /^-?[\d.]+\s*[:,]\s*-?[\d.]+$/.test(v)) v = v.split(/[:,]/).map(Number);
      if (this._normalised && Array.isArray(v)) {
        const [w, h] = this._size();
        return [Number(v[0]) * w, Number(v[1]) * h];
      }
      if (this._inverted) return !(v === true || v === 1 || v === '1' || v === 'true');
      return v;
    }
    _keys() {
      return this._p.keys || [];
    }
    getValue() {
      const p = this._p;
      return this._toPremiere(parseValue(p.json !== undefined ? p.json : p.value));
    }
    getValueAtKey(t) {
      const k = this._keys().find((x) => x.time === toTicks(t));
      return k ? this._toPremiere(parseValue(k.value)) : this.getValue();
    }
    getValueAtTime(t) {
      const keys = this._keys();
      if (!keys.length) return this.getValue();
      const at = toTicks(t);
      const val = (k) => parseValue(k.value);
      if (at <= keys[0].time) return this._toPremiere(val(keys[0]));
      for (let i = 1; i < keys.length; i++) {
        if (at <= keys[i].time) {
          const a = keys[i - 1];
          const b = keys[i];
          const va = val(a);
          const vb = val(b);
          if (a.interp === 'Hold' || typeof va === 'boolean' || typeof va === 'string') return this._toPremiere(va);
          const f = (at - a.time) / (b.time - a.time);
          const mix = (x, y) => x + (y - x) * f;
          return this._toPremiere(Array.isArray(va) ? va.map((x, j) => mix(x, vb[j])) : mix(va, vb));
        }
      }
      return this._toPremiere(val(keys[keys.length - 1]));
    }
    setValue(v, _update) {
      exec('effects.setParam', { clip: this._clip, effect: this._fx, param: this._name, value: this._fromPremiere(v) });
      return 0;
    }
    _setKeys(keys, extra) {
      return exec('effects.setKeys', { clip: this._clip, effect: this._fx, param: this._name, keys, merge: `jsx-run-${runId}`, ...extra });
    }
    setValueAtKey(t, v, _update) {
      this._setKeys([{ mediaTime: toTicks(t), value: this._fromPremiere(v) }]);
      return 0;
    }
    addKey(t) {
      this._setKeys([{ mediaTime: toTicks(t) }]);
      return 0;
    }
    isTimeVarying() {
      return this._keys().length > 0;
    }
    setTimeVarying(on, _update) {
      const animated = this.isTimeVarying();
      if (!on && animated) this._setKeys([], { replace: true });
      // Turning animation on through scripting adds no keyframe; the script's addKey calls do.
      return 0;
    }
    areKeyframesSupported() {
      return true;
    }
    getKeys() {
      const keys = this._keys();
      return keys.length ? R(keys.map((k) => time(k.time))) : null;
    }
    findNearestKey(t, threshold) {
      const at = toTicks(t);
      let best = null;
      for (const k of this._keys()) if (best === null || Math.abs(k.time - at) < Math.abs(best - at)) best = k.time;
      return best !== null && (threshold == null || Math.abs(best - at) <= Number(threshold)) ? time(best) : undefined;
    }
    findNextKey(t) {
      const k = this._keys().find((x) => x.time > toTicks(t));
      return k ? time(k.time) : undefined;
    }
    findPreviousKey(t) {
      const k = [...this._keys()].reverse().find((x) => x.time < toTicks(t));
      return k ? time(k.time) : undefined;
    }
    removeKey(t) {
      exec('effects.deleteKeyframe', { clip: this._clip, effect: this._fx, param: this._name, mediaTime: toTicks(t) });
      return 0;
    }
    removeKeyRange(a, b) {
      const from = toTicks(a);
      const to = toTicks(b);
      const keep = this._keys().filter((k) => k.time < from || k.time > to);
      if (keep.length !== this._keys().length) this._setKeys(keep.map((k) => ({ mediaTime: k.time, value: k.value && parseValue(k.value), interpolation: k.interp })), { replace: true });
      return 0;
    }
    removeAllKeys() {
      if (this.isTimeVarying()) this._setKeys([], { replace: true });
      return 0;
    }
    setInterpolationTypeAtKey(t, type, _update) {
      this._setKeys([{ mediaTime: toTicks(t), interpolation: INTERP_CODES[Number(type)] || 'linear' }]);
      return 0;
    }
    getInterpolationTypeAtKey(t) {
      const k = this._keys().find((x) => x.time === toTicks(t));
      return k ? INTERP_BACK[k.interp] || 0 : 0;
    }
    getColorValue() {
      return this.getValue();
    }
    setColorValue(a, r, g, b, update) {
      const hex = '#' + [r, g, b].map((x) => Number(x).toString(16).padStart(2, '0')).join('');
      return this.setValue(hex, update);
    }
  }
  function components(clipId) {
    const c = findClip(clipId);
    const effects = c ? c.clip.effects : [];
    return collection(
      effects.map((e, i) => {
        const [displayName, matchName] = effectNames(e.effect);
        return traced(
          {
            displayName,
            matchName,
            instanceName: displayName,
            properties: collection(
              paramOrder(e.effect, e.params).map((p) => traced(new ComponentParam(clipId, i, p, e.effect), 'ComponentParam')),
              'ComponentParamCollection',
            ),
            remove() {
              exec('effects.remove', { clip: clipId, index: i });
              return true;
            },
          },
          'Component',
        );
      }),
      'ComponentCollection',
    );
  }

  // ---------- timeline ----------
  function frameTicks(seqItem) {
    const s = seqSnap(seqItem);
    const fr = s ? s.settings.frame_rate : { num: 30, den: 1 };
    return Math.round((TICKS * fr.den) / fr.num);
  }
  /** {seq, kind, trackIndex, track, clip} for a clip id, searched in the open sequences. */
  function findClip(clipId) {
    const seqs = new Set([project().activeSequence, ...(state().open_sequences || [])]);
    for (const s of seqs) {
      const snap = s != null && seqSnap(s);
      if (!snap) continue;
      for (const kind of ['video', 'audio']) {
        for (let t = 0; t < snap[kind].length; t++) {
          const clip = snap[kind][t].items.find((x) => x.clip === clipId);
          if (clip) return { seq: s, kind, trackIndex: t, track: snap[kind][t], clip };
        }
      }
    }
    return null;
  }
  function openIfNeeded(seqItem) {
    if (project().activeSequence !== seqItem) exec('sequence.open', { item: seqItem });
  }

  class TrackItem {
    constructor(clipId) {
      this._id = clipId;
    }
    get _c() {
      const c = findClip(this._id);
      if (!c) throw new Error(`clip ${this._id} is gone`);
      return c;
    }
    get nodeId() {
      return String(this._id);
    }
    get name() {
      return this._c.clip.name;
    }
    set name(v) {
      exec('clip.rename', { clip: this._id, name: String(v) });
    }
    get type() {
      return 1; // a clip (Premiere: 1 clip, 2 empty)
    }
    get mediaType() {
      return this._c.kind === 'video' ? 'Video' : 'Audio';
    }
    get start() {
      return time(this._c.clip.start);
    }
    set start(v) {
      this.move(toTicks(v) - this._c.clip.start);
    }
    get end() {
      return time(this._c.clip.end);
    }
    get inPoint() {
      return time(this._c.clip.sourceIn);
    }
    get outPoint() {
      return time(this._c.clip.sourceOut);
    }
    get duration() {
      return time(this._c.clip.end - this._c.clip.start);
    }
    get disabled() {
      return !this._c.clip.enabled;
    }
    set disabled(v) {
      if (!!v === this._c.clip.enabled) exec('clip.enable', { clips: [this._id] });
    }
    get projectItem() {
      const it = this._c.clip.item;
      return it != null ? projectItem(it) : null;
    }
    get components() {
      return components(this._id);
    }
    get parentTrackIndex() {
      return this._c.trackIndex;
    }
    getSpeed() {
      return this._c.clip.speed;
    }
    isSpeedReversed() {
      return this._c.clip.reverse ? 1 : 0;
    }
    isAdjustmentLayer() {
      return false;
    }
    getMatchName() {
      return this.name;
    }
    getMGTComponent() {
      return null;
    }
    isSelected() {
      const s = seqSnap(this._c.seq);
      return !!s && (s.selection || []).includes(this._id);
    }
    setSelected(on, _updateUI) {
      const s = seqSnap(this._c.seq);
      const sel = new Set(s.selection || []);
      if (on) sel.add(this._id);
      else sel.delete(this._id);
      exec('timeline.select', { clips: [...sel], add: false, linked: false });
    }
    isLinked() {
      return this._c.clip.link != null;
    }
    getLinkedItems() {
      const l = this._c.clip.link;
      return collection(l != null ? [trackItem(l)] : [], 'TrackItemCollection');
    }
    remove(ripple, _alignToVideo) {
      exec('timeline.delete', { clips: [this._id], ripple: !!ripple });
      return 0;
    }
    move(offset) {
      const c = this._c;
      exec('timeline.move', { moves: [{ clip: this._id, track: c.track.id, time: c.clip.start + toTicks(offset) }], insert: false });
      return 0;
    }
    setColorLabel(i) {
      const names = ['violet', 'iris', 'caribbean', 'lavender', 'cerulean', 'forest', 'rose', 'mango', 'purple', 'blue', 'teal', 'magenta', 'tan', 'green', 'brown', 'yellow'];
      exec(`edit.label.${names[Number(i)] || 'violet'}`, { clips: [this._id] });
    }
    getColorLabel() {
      return 0;
    }
    setInPoint(t) {
      unsupported('TrackItem.setInPoint (trim)');
      return t;
    }
    setOutPoint(t) {
      unsupported('TrackItem.setOutPoint (trim)');
      return t;
    }
  }
  const trackItem = (id) => traced(new TrackItem(id), 'TrackItem');

  class Track {
    constructor(seqItem, kind, index) {
      this._seq = seqItem;
      this._kind = kind;
      this._i = index;
    }
    get _t() {
      return seqSnap(this._seq)[this._kind][this._i];
    }
    get id() {
      return this._t.id;
    }
    get name() {
      return this._t.name || `${this._kind === 'video' ? 'Video' : 'Audio'} ${this._i + 1}`;
    }
    set name(v) {
      exec('timeline.setTrack', { track: this._t.id, name: String(v) });
    }
    get mediaType() {
      return this._kind === 'video' ? 'Video' : 'Audio';
    }
    get clips() {
      return collection(
        this._t.items.map((c) => trackItem(c.clip)),
        'TrackItemCollection',
      );
    }
    get transitions() {
      return collection([], 'TransitionCollection');
    }
    isMuted() {
      return !!this._t.muted || this._t.enabled === false;
    }
    setMute(on) {
      exec('timeline.setTrack', this._kind === 'video' ? { track: this._t.id, enabled: !Number(on) } : { track: this._t.id, muted: !!Number(on) });
    }
    isLocked() {
      return !!this._t.locked;
    }
    setLocked(on) {
      exec('timeline.setTrack', { track: this._t.id, locked: !!Number(on) });
    }
    isTargeted() {
      return true;
    }
    setTargeted() {
      return true;
    }
    _place(item, t, insert) {
      openIfNeeded(this._seq);
      const p = { item: item._item, track: this._t.id, time: toTicks(t), insert };
      if (this._kind === 'audio') p.video = false;
      exec('timeline.place', p);
      return true;
    }
    overwriteClip(item, t) {
      return this._place(item, t, false);
    }
    insertClip(item, t) {
      return this._place(item, t, true);
    }
  }

  class Sequence {
    constructor(item) {
      this._item = item;
    }
    get _s() {
      const s = seqSnap(this._item);
      if (!s) throw new Error(`sequence ${this._item} is gone`);
      return s;
    }
    get name() {
      return this._s.name;
    }
    set name(v) {
      exec('clip.rename', { item: this._item, name: String(v) });
    }
    get sequenceID() {
      return String(this._item);
    }
    get id() {
      return this._item;
    }
    get projectItem() {
      return projectItem(this._item);
    }
    get videoTracks() {
      return collection(
        this._s.video.map((_, i) => traced(new Track(this._item, 'video', i), 'Track')),
        'TrackCollection',
      );
    }
    get audioTracks() {
      return collection(
        this._s.audio.map((_, i) => traced(new Track(this._item, 'audio', i), 'Track')),
        'TrackCollection',
      );
    }
    get markers() {
      return markerCollection(this._item);
    }
    get timebase() {
      return String(frameTicks(this._item));
    }
    get zeroPoint() {
      return '0';
    }
    get end() {
      return String(this._s.duration);
    }
    get frameSizeHorizontal() {
      return this._s.settings.width;
    }
    get frameSizeVertical() {
      return this._s.settings.height;
    }
    getPlayerPosition() {
      return time(this._s.playhead);
    }
    setPlayerPosition(ticks) {
      openIfNeeded(this._item);
      exec('playhead.set', { time: toTicks(ticks) });
    }
    getInPoint() {
      return String((this._s.in || 0) / TICKS);
    }
    getOutPoint() {
      return String((this._s.out != null ? this._s.out : this._s.duration) / TICKS);
    }
    getInPointAsTime() {
      return time(this._s.in || 0);
    }
    getOutPointAsTime() {
      return time(this._s.out != null ? this._s.out : this._s.duration);
    }
    setInPoint(t) {
      openIfNeeded(this._item);
      exec('markers.markIn', { target: 'program', time: toTicks(t) });
    }
    setOutPoint(t) {
      openIfNeeded(this._item);
      exec('markers.markOut', { target: 'program', time: toTicks(t) });
    }
    setZeroPoint() {
      unsupported('Sequence.setZeroPoint');
    }
    getSelection() {
      return R((this._s.selection || []).map((c) => trackItem(c)));
    }
    getSettings() {
      const st = this._s.settings;
      return {
        videoFrameWidth: st.width,
        videoFrameHeight: st.height,
        videoFrameRate: time(frameTicks(this._item)),
        videoPixelAspectRatio: `${st.par[0]}:${st.par[1]}`,
        audioSampleRate: time(TICKS / st.sample_rate),
        audioChannelType: 1,
        audioChannelCount: 2,
        maximumBitDepth: st.max_bit_depth,
        maximumRenderQuality: st.max_render_quality,
        compositeLinearColor: false,
        editingMode: '',
        previewFrameWidth: st.width,
        previewFrameHeight: st.height,
        workingColorSpace: st.working_space,
      };
    }
    setSettings() {
      unsupported('Sequence.setSettings');
    }
    isDoneAnalyzingForVideoEffects() {
      return true;
    }
    attachCustomProperty() {}
    getExportFileExtension() {
      return 'mp4';
    }
    exportAsFinalCutProXML(path) {
      openIfNeeded(this._item);
      exec('file.exportFcp7Xml', { path: host.toFs ? host.toFs(path) : path });
      return true;
    }
    clone() {
      unsupported('Sequence.clone');
      return false;
    }
    createSubsequence() {
      unsupported('Sequence.createSubsequence');
      return null;
    }
    insertClip(item, t, v, a) {
      return new Track(this._item, 'video', Number(v) || 0).insertClip(item, t, a);
    }
    overwriteClip(item, t, v, a) {
      return new Track(this._item, 'video', Number(v) || 0).overwriteClip(item, t, a);
    }
    close() {
      return true;
    }
  }
  const sequence = (item) => traced(new Sequence(item), 'Sequence');

  // ---------- project items ----------
  const ProjectItemType = { CLIP: 1, BIN: 2, ROOT: 3, FILE: 4 };
  class ProjectItem {
    // `_item` for a clip/sequence, `_bin` for a bin (0 = root)
    constructor(item, bin) {
      this._item = item;
      this._bin = bin;
    }
    get _n() {
      if (this._bin === 0) return { node: project().root, parentBin: null, path: '\\' };
      return this._bin != null ? findBin(this._bin) : findItem(this._item);
    }
    get name() {
      if (this._bin === 0) return project().name || 'Root';
      const n = this._n;
      return n ? n.node.name : '';
    }
    set name(v) {
      if (this._bin != null) exec('project.renameBin', { bin: this._bin, name: String(v) });
      else exec('clip.rename', { item: this._item, name: String(v) });
    }
    get nodeId() {
      return this._bin != null ? `bin:${this._bin}` : String(this._item);
    }
    get treePath() {
      const n = this._n;
      return n ? n.path : '';
    }
    get type() {
      if (this._bin === 0) return ProjectItemType.ROOT;
      return this._bin != null ? ProjectItemType.BIN : ProjectItemType.CLIP;
    }
    get children() {
      const n = this._n;
      const kids = (n && n.node.children) || [];
      return collection(
        kids.map((k) => (k.children ? projectBin(k.id) : projectItem(k.item))),
        'ProjectItemCollection',
      );
    }
    get videoComponents() {
      return collection([], 'ComponentCollection');
    }
    isSequence() {
      const n = this._n;
      return !!n && n.node.type === 'Sequence';
    }
    isOffline() {
      return false;
    }
    isStill() {
      const n = this._n;
      return !!n && /^(Still|Image|Graphic)/i.test(String(n.node.type || ''));
    }
    getMediaPath() {
      return this._item != null ? mediaPath(this._item) : '';
    }
    canChangeMediaPath() {
      return true;
    }
    changeMediaPath() {
      unsupported('ProjectItem.changeMediaPath');
      return false;
    }
    getInPoint() {
      return time(0);
    }
    getOutPoint() {
      const n = this._n;
      return time(n && n.node.duration ? n.node.duration : 0);
    }
    setInPoint(t, _mediaType) {
      exec('project.setMarks', { item: this._item, in: toTicks(t) });
    }
    setOutPoint(t, _mediaType) {
      exec('project.setMarks', { item: this._item, out: toTicks(t) });
    }
    clearInPoint() {
      exec('project.setMarks', { item: this._item, in: null });
    }
    clearOutPoint() {
      exec('project.setMarks', { item: this._item, out: null });
    }
    createBin(name) {
      const r = exec('file.newBin', { name: String(name), parent: this._bin || undefined });
      return projectBin(r.bin);
    }
    createSmartBin() {
      unsupported('ProjectItem.createSmartBin');
      return null;
    }
    renameBin(name) {
      exec('project.renameBin', { bin: this._bin, name: String(name) });
      return true;
    }
    deleteBin() {
      exec('project.delete', { items: [this._bin] });
      return true;
    }
    moveBin(dest) {
      exec('project.moveToBin', { items: [this._bin != null ? this._bin : this._item], bin: dest._bin || null });
      return true;
    }
    select() {
      return true;
    }
    getMarkers() {
      return traced({ numMarkers: 0, getFirstMarker: () => undefined, getNextMarker: () => undefined, createMarker: () => (unsupported('clip markers on project items'), undefined) }, 'MarkerCollection');
    }
    getProjectMetadata() {
      // Premiere's project-panel columns as XMP; scripts read e.g. the "1920 x 1080" video info.
      if (this._item == null) return '';
      const n = this._n;
      const info = mediaInfo(this._item) || {};
      const v = info.video;
      const esc = (x) => String(x == null ? '' : x).replace(/&/g, '&amp;').replace(/</g, '&lt;');
      const col = (name, value) => `<premierePrivateProjectMetaData:Column.${name}>${esc(value)}</premierePrivateProjectMetaData:Column.${name}>`;
      return [
        '<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:premierePrivateProjectMetaData="http://ns.adobe.com/premierePrivateProjectMetaData/1.0/">',
        col('Intrinsic.Name', n ? n.node.name : ''),
        col('Intrinsic.MediaType', n ? n.node.type : ''),
        col('Intrinsic.FilePath', mediaPath(this._item)),
        v ? col('Intrinsic.VideoInfo', `${v.width} x ${v.height} (${String(v.pixelAspectRatio || '1:1').replace(':', '/')})`) : '',
        v ? col('Intrinsic.MediaTimebase', v.frameRateLabel || v.frameRate) : '',
        info.duration ? col('Intrinsic.MediaDuration', info.duration.timecode) : '',
        info.audio ? col('Intrinsic.AudioInfo', `${info.audio.sampleRate} Hz - ${info.audio.channels === 2 ? 'Stereo' : info.audio.channels + ' ch'}`) : '',
        '</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>',
      ].join('');
    }
    setProjectMetadata() {}
    getXMPMetadata() {
      return '';
    }
    setXMPMetadata() {
      return true;
    }
    getColorLabel() {
      return 0;
    }
    setColorLabel(i) {
      const names = ['violet', 'iris', 'caribbean', 'lavender', 'cerulean', 'forest', 'rose', 'mango', 'purple', 'blue', 'teal', 'magenta', 'tan', 'green', 'brown', 'yellow'];
      exec(`edit.label.${names[Number(i)] || 'violet'}`, { items: [this._item] });
    }
    getFootageInterpretation() {
      return { frameRate: 0, pixelAspectRatio: 1, fieldType: 0, alphaUsage: 0, removePulldown: false };
    }
    setFootageInterpretation() {
      return true;
    }
    isMergedClip() {
      return false;
    }
    isMulticamClip() {
      return false;
    }
    hasProxy() {
      return false;
    }
    refreshMedia() {
      return '';
    }
    findItemsMatchingMediaPath(p) {
      return R(
        nodes()
          .filter((n) => n.node.item != null && mediaPath(n.node.item) === p)
          .map((n) => projectItem(n.node.item)),
      );
    }
  }
  const projectItem = (item) => traced(new ProjectItem(item, null), 'ProjectItem');
  const projectBin = (bin) => traced(new ProjectItem(null, bin), 'ProjectItem');

  // ---------- project and app ----------
  const allSequences = () => nodes().filter((n) => n.node.type === 'Sequence').map((n) => n.node.item);
  const toFs = (p) => (host.toFs ? host.toFs(p) : String(p));

  const proj = traced(
    {
      get name() {
        return project().name;
      },
      get path() {
        return project().path || '';
      },
      get documentID() {
        return 'filmcraft-project';
      },
      get rootItem() {
        return projectBin(0);
      },
      get activeSequence() {
        const a = project().activeSequence;
        return a != null && seqSnap(a) ? sequence(a) : null;
      },
      set activeSequence(s) {
        if (s) exec('sequence.open', { item: s._item });
      },
      get sequences() {
        return collection(allSequences().map(sequence), 'SequenceCollection');
      },
      openSequence(id) {
        exec('sequence.open', { item: Number(id) });
        return true;
      },
      importFiles(paths, _suppressUI, targetBin, _asNumbered) {
        const list = (Array.isArray(paths) ? paths : [paths]).map(toFs);
        const p = { paths: list };
        if (targetBin && targetBin._bin) p.bin = targetBin._bin;
        try {
          exec('file.import', p);
          return true;
        } catch (e) {
          host.log(`importFiles: ${e.message}`);
          return false;
        }
      },
      createNewSequence(name, _id) {
        const r = exec('file.newSequence', { name: String(name) });
        return r && r.item != null ? sequence(r.item) : proj.activeSequence;
      },
      createNewSequenceFromClips(name, items, bin) {
        const r = exec('file.newSequence', { name: String(name), fromItems: items.map((i) => i._item), bin: bin && bin._bin ? bin._bin : undefined });
        return r && r.item != null ? sequence(r.item) : proj.activeSequence;
      },
      deleteSequence(s) {
        exec('project.delete', { items: [s._item] });
        return true;
      },
      getInsertionBin() {
        return projectBin(0);
      },
      save() {
        exec('file.save');
      },
      saveAs(path) {
        exec('file.saveAs', { path: toFs(path) });
        return true;
      },
      closeDocument() {
        return true;
      },
      exportFinalCutProXML(path) {
        exec('file.exportFcp7Xml', { path: toFs(path) });
        return true;
      },
      exportAAF() {
        unsupported('Project.exportAAF');
        return false;
      },
      exportOMF() {
        unsupported('Project.exportOMF');
        return false;
      },
      importMGT() {
        unsupported('Project.importMGT (Motion Graphics templates)');
        return null;
      },
      importSequences(path, ids) {
        // FilmCraft cannot merge another Premiere project's sequences into this one. What scripts
        // import templates for is the synthetic item inside (an adjustment layer of a size): those
        // are made natively, with the template's item names, and the call reports success.
        const made = importTemplateSynthetics(toFs(path), [].concat(ids || []).map(String));
        if (!made) unsupported('Project.importSequences (only adjustment-layer templates are emulated)');
        return made ? 0 : 1;
      },
      importAEComps() {
        unsupported('Project.importAEComps');
        return false;
      },
      getProjectPanelMetadata() {
        return '';
      },
      setProjectPanelMetadata() {},
      addPropertyToProjectMetadataSchema() {
        return true;
      },
      getGraphicsWhiteLuminance() {
        return 100;
      },
      isSharedLocation: false,
      isCloudProject: false,
    },
    'Project',
  );

  const prefs = new Map();
  const binds = new Map(); // app.bind(event, fn)
  let last = null;
  /** Called between scripts: fire the app.bind events whose state changed. */
  function poll() {
    if (!binds.size) return;
    let now;
    try {
      const p = call('project.inspect');
      const st = call('state.inspect');
      now = { seq: p.activeSequence, rev: p.revision, sel: JSON.stringify(st.selection || []), psel: JSON.stringify(st.project_selection || []), path: p.path };
    } catch {
      return;
    }
    const prev = last;
    last = now;
    if (!prev) return;
    const fire = (name, ...args) => {
      for (const fn of binds.get(name) || []) {
        try {
          invalidate();
          fn(...args);
        } catch (e) {
          host.log(`app.bind ${name} handler failed: ${e && e.message}`);
        }
      }
    };
    if (now.seq !== prev.seq) fire('onActiveSequenceChanged');
    if (now.sel !== prev.sel) fire('onActiveSequenceSelectionChanged');
    if (now.rev !== prev.rev) {
      fire('onActiveSequenceStructureChanged');
      fire('onProjectChanged', 'filmcraft-project');
    }
    if (now.psel !== prev.psel) fire('onSourceClipSelectedInProjectPanel', app.getCurrentProjectViewSelection(), app.project.documentID);
    if (now.path !== prev.path) fire('onProjectEndDrop');
  }
  /** For Project.importSequences: makes the adjustment layers the template's sequences `ids` stand
   * for (named as in the template), returns how many. */
  function importTemplateSynthetics(file, ids) {
    let xml;
    try {
      const buf = require('fs').readFileSync(file);
      xml = (buf[0] === 0x1f && buf[1] === 0x8b ? require('zlib').gunzipSync(buf) : buf).toString('utf8');
    } catch (e) {
      host.log(`importSequences: cannot read ${file}: ${e.message}`);
      return 0;
    }
    const layerNames = [...new Set([...xml.matchAll(/<Name>(Adjustment Layer[^<]*)<\/Name>/g)].map((m) => m[1]))].filter((n) => !/^Adjustment Layers\b/.test(n));
    if (!layerNames.length) return 0;
    let made = 0;
    for (const id of ids) {
      const at = xml.indexOf(`<Sequence ObjectUID="${id}"`);
      if (at < 0) continue;
      const nm = /<Name>([^<]*)<\/Name>/.exec(xml.slice(at, at + 400000));
      const size = nm && /(\d+)\s*x\s*(\d+)/.exec(nm[1]);
      const name = (size && layerNames.find((n) => n.endsWith(`_${size[1]}x${size[2]}`))) || layerNames.find((n) => n === 'Adjustment Layer') || layerNames[0];
      const r = exec('file.newAdjustmentLayer', { seconds: 10 });
      if (r && r.item != null) {
        exec('clip.rename', { item: r.item, name });
        made++;
      }
    }
    return made;
  }

  // ---------- menu commands (app.findMenuCommandId / app.executeCommand) ----------
  const LABELS = ['violet', 'iris', 'caribbean', 'lavender', 'cerulean', 'forest', 'rose', 'mango', 'purple', 'blue', 'teal', 'magenta', 'tan', 'green', 'brown', 'yellow'];
  // Premiere menu names and command keys whose FilmCraft label differs.
  const MENU_ALIASES = {
    'nest...': 'clip.nest',
    'nest': 'clip.nest',
    'clip.nestify': 'clip.nest',
    'ripple delete': 'edit.rippleDelete',
    'add edit': 'sequence.addEdit',
    'add edit to all tracks': 'sequence.addEditAllTracks',
    'match frame': 'sequence.matchFrame',
    'render effects in to out': 'sequence.renderEffectsInToOut',
    'enable': 'clip.enable',
    'unlink': 'clip.link',
    'link': 'clip.link',
    'group': 'clip.group',
    'select all': 'edit.selectAll',
    'deselect all': 'timeline.deselectAll',
    'undo': 'edit.undo',
    'redo': 'edit.redo',
    'copy': 'edit.copy',
    'paste': 'edit.paste',
    'paste attributes...': 'edit.pasteAttributes',
    'clear': 'edit.clear',
    'apply video transition': 'sequence.applyVideoTransition',
    'apply audio transition': 'sequence.applyAudioTransition',
    'apply default transitions to selection': 'trim.applyDefaultTransition',
    'add marker': 'markers.add',
    'speed/duration...': 'clip.speedDuration',
  };
  const menuIds = []; // numeric id - 1000 -> FilmCraft command id
  let commandList = null;
  function commands() {
    if (!commandList) {
      try {
        const r = call('engine.commands');
        commandList = Array.isArray(r) ? r : (r && r.commands) || [];
      } catch (e) {
        commandList = [];
      }
    }
    return commandList;
  }
  const norm = (n) => String(n).trim().toLowerCase().replace(/…/g, '...');
  function menuCommandFor(name) {
    const n = norm(name);
    if (MENU_ALIASES[n]) return MENU_ALIASES[n];
    const li = LABELS.indexOf(n);
    if (li >= 0) return `edit.label.${LABELS[li]}`;
    const list = commands();
    const hit = list.find((c) => norm(c.label) === n) || list.find((c) => norm(c.label).replace(/\.\.\.$/, '') === n.replace(/\.\.\.$/, ''));
    return hit ? hit.id : null;
  }
  function findMenuCommandId(name) {
    const id = menuCommandFor(name);
    if (!id) return 0;
    let i = menuIds.indexOf(id);
    if (i < 0) i = menuIds.push(id) - 1;
    return 1000 + i;
  }
  function executeCommand(key) {
    let id = null;
    if (typeof key === 'number' || /^\d+$/.test(String(key))) id = menuIds[Number(key) - 1000] || null;
    else {
      const k = String(key);
      let m;
      if ((m = /^cmd\.sequence\.edit\.label\.(\d+)$/.exec(k))) id = LABELS[Number(m[1])] ? `edit.label.${LABELS[Number(m[1])]}` : null;
      else if (commands().some((c) => c.id === k)) id = k;
      else id = menuCommandFor(k.replace(/^cmd\./, ''));
    }
    if (!id) {
      host.log(`[premiere DOM] app.executeCommand: no FilmCraft command for ${key}`);
      return false;
    }
    try {
      // The engine command runs on the selection without a dialog; frontend-only commands
      // (window, panel) are reached through the menu.
      try {
        exec(id, {});
      } catch (e) {
        if (!/unknown command|not an engine command/i.test(e.message)) throw e;
        exec('ui.menu.invoke', { command: id, params: {} });
      }
      return true;
    } catch (e) {
      host.log(`[premiere DOM] app.executeCommand(${key} -> ${id}): ${e.message}`);
      return false;
    }
  }

  const app = traced(
    {
      version: host.hostVersion || '25.0.0',
      appName: 'Premiere Pro',
      name: 'Premiere Pro',
      locale: 'en_US',
      language: 'en_US',
      uiLocale: 'en_US',
      bind(event, fn) {
        if (!binds.has(event)) binds.set(event, []);
        binds.get(event).push(fn);
        return true;
      },
      unbind(event) {
        binds.delete(event);
        return true;
      },
      build: '0',
      path: '',
      get project() {
        return proj;
      },
      get projects() {
        return collection([proj], 'ProjectCollection', { numProjects: 1 });
      },
      enableQE() {
        api.onEnableQE();
        return true;
      },
      isDocumentOpen: () => true,
      isDocument: () => true,
      openDocument(p) {
        exec('file.open', { path: toFs(p) });
        return true;
      },
      newProject() {
        unsupported('app.newProject');
        return false;
      },
      setSDKEventMessage(text, kind) {
        host.log(`[${kind || 'info'}] ${text}`);
        return true;
      },
      trace: (t) => host.log(t),
      quit() {},
      getPProPrefPath: () => '',
      getPProSystemPrefPath: () => '',
      getAppPrefPath: '',
      getAppSystemPrefPath: '',
      getEnableProxies: () => 0,
      setEnableProxies: () => true,
      setExtensionPersistent: () => {},
      setScratchDiskPath: () => true,
      getWorkspaces: () => R([]),
      findMenuCommandId,
      executeCommand,
      setWorkspace: () => false,
      isEnabledCustomUIinMediaBrowser: () => false,
      getCurrentProjectViewSelection: () => {
        const sel = state().project_selection || [];
        return R(sel.map((id) => (findItem(id) ? projectItem(id) : projectBin(id))));
      },
      properties: {
        doesPropertyExist: (k) => prefs.has(k),
        getProperty: (k) => (prefs.has(k) ? prefs.get(k) : ''),
        setProperty: (k, v) => prefs.set(k, v),
        isPropertyReadOnly: () => false,
        clearProperty: (k) => prefs.delete(k),
      },
      sourceMonitor: {
        openFilePath: (p) => (exec('file.import', { paths: [toFs(p)] }), true),
        openProjectItem: () => true,
        getPosition: () => time(state().source_playhead || 0),
        play: () => true,
        closeClip: () => true,
        closeAllClips: () => true,
      },
      encoder: {
        ENCODE_ENTIRE: 0,
        ENCODE_IN_TO_OUT: 1,
        ENCODE_WORKAREA: 2,
        launchEncoder: () => true,
        startBatch: () => true,
        bind: () => true,
        encodeSequence() {
          unsupported('app.encoder.encodeSequence (use FilmCraft export)');
          return '';
        },
        encodeFile() {
          unsupported('app.encoder.encodeFile');
          return '';
        },
        encodeProjectItem() {
          unsupported('app.encoder.encodeProjectItem');
          return '';
        },
        getExporters: () => [],
      },
      anywhere: null,
      metadata: { getMetadata: () => '', addMarkerToSourceMetadata: () => true },
      production: null,
      userGuid: 'filmcraft',
    },
    'app',
  );

  // ---------- qe (the private "Quality Engineering" DOM) ----------
  function qeTime(ticks, seqItem) {
    const fps = seqItem != null && seqSnap(seqItem) ? seqSnap(seqItem).settings.frame_rate : { num: 30, den: 1 };
    const rate = fps.num / fps.den;
    return {
      ticks: String(ticks),
      secs: ticks / TICKS,
      frames: Math.round((ticks / TICKS) * rate),
      timecode: timecode(ticks, rate),
    };
  }
  function qeSequence(item) {
    const s = () => seqSnap(item);
    const fps = () => s().settings.frame_rate.num / s().settings.frame_rate.den;
    const qeItem = (track, entry) => {
      if (entry.empty) {
        return traced({ type: 'Empty', name: '', start: qeTime(entry.start, item), end: qeTime(entry.end, item), duration: qeTime(entry.end - entry.start, item) }, 'QETrackItem');
      }
      const c = entry.clip;
      return traced(
        {
          type: 'Clip',
          name: c.name,
          start: qeTime(c.start, item),
          end: qeTime(c.end, item),
          duration: qeTime(c.end - c.start, item),
          speed: c.speed,
          reversed: c.reverse,
          mediaType: track.kind === 'video' ? 'Video' : 'Audio',
          getClipPanelProperties: () => '',
          addVideoEffect(fx) {
            exec('effects.apply', { clips: [c.clip], effect: fx.name });
            return true;
          },
          addAudioEffect(fx) {
            exec('effects.apply', { clips: [c.clip], effect: fx.name });
            return true;
          },
          addTransition(fx, atStart, duration) {
            const frames = duration ? Math.round(Number(parseTimecode(duration, fps())) / frameTicks(item)) : undefined;
            exec('sequence.applyVideoTransition', { clip: c.clip, effect: fx ? fx.name : undefined, edge: atStart === false ? 'out' : 'in', frames });
            return true;
          },
          remove(ripple) {
            exec('timeline.delete', { clips: [c.clip], ripple: !!ripple });
            return true;
          },
          setSpeed(speed, _a, reverse, _b, ripple) {
            exec('clip.speedDuration', { clips: [c.clip], speed: Number(speed) * (Number(speed) <= 10 ? 100 : 1), reverse: !!reverse, ripple: !!ripple });
            return true;
          },
          setReverse(on) {
            exec('clip.speedDuration', { clips: [c.clip], speed: c.speed * 100, reverse: !!on, ripple: false });
            return true;
          },
          getComponentAt: (i) => components(c.clip)[i],
          get numComponents() {
            return c.effects.length;
          },
          setName(n) {
            exec('clip.rename', { clip: c.clip, name: String(n) });
          },
          move() {
            unsupported('QETrackItem.move');
            return false;
          },
        },
        'QETrackItem',
      );
    };
    /** Track items with the gaps between clips, as QE lists them. */
    const entries = (t) => {
      const out = [];
      let at = 0;
      for (const c of [...t.items].sort((a, b) => a.start - b.start)) {
        if (c.start > at) out.push({ empty: true, start: at, end: c.start });
        out.push({ clip: c });
        at = c.end;
      }
      return out;
    };
    const qeTrack = (kind, i) => {
      const t = () => s()[kind][i];
      return traced(
        {
          kind,
          get name() {
            return t().name || '';
          },
          get numItems() {
            return entries(t()).length;
          },
          get numComponents() {
            return 0;
          },
          getItemAt(n) {
            const e = entries(t())[n];
            return e ? qeItem({ kind }, e) : traced({ type: 'Empty', name: '' }, 'QETrackItem');
          },
          razor(tc) {
            openIfNeeded(item);
            exec('timeline.razor', { time: parseTimecode(tc, fps()), track: t().id });
            return true;
          },
          isLocked: () => !!t().locked,
          setLock: (on) => exec('timeline.setTrack', { track: t().id, locked: !!on }),
          isMuted: () => !!t().muted,
          setMute: (on) => exec('timeline.setTrack', { track: t().id, muted: !!on }),
        },
        'QETrack',
      );
    };
    return traced(
      {
        get name() {
          return s().name;
        },
        get guid() {
          return String(item);
        },
        get numVideoTracks() {
          return s().video.length;
        },
        get numAudioTracks() {
          return s().audio.length;
        },
        get CTI() {
          return qeTime(s().playhead, item);
        },
        get inPoint() {
          return qeTime(s().in || 0, item);
        },
        get outPoint() {
          return qeTime(s().out != null ? s().out : s().duration, item);
        },
        get workInPoint() {
          return qeTime(0, item);
        },
        get workOutPoint() {
          return qeTime(s().duration, item);
        },
        get videoFrameRate() {
          return fps();
        },
        get editingMode() {
          return '';
        },
        getVideoTrackAt: (i) => qeTrack('video', i),
        getAudioTrackAt: (i) => qeTrack('audio', i),
        razor(tc) {
          openIfNeeded(item);
          exec('timeline.razor', { time: parseTimecode(tc, fps()) });
          return true;
        },
        removeEmptyVideoTracks() {
          unsupported('QESequence.removeEmptyVideoTracks');
        },
        removeEmptyAudioTracks() {
          unsupported('QESequence.removeEmptyAudioTracks');
        },
        addTracks() {
          unsupported('QESequence.addTracks');
        },
        makeCurrent() {
          openIfNeeded(item);
          return true;
        },
        isOpen: () => true,
        getPlayerPosition: () => qeTime(s().playhead, item),
        renderAll() {
          unsupported('QESequence.renderAll');
        },
      },
      'QESequence',
    );
  }
  function effectsOf(kind) {
    cache.fx = cache.fx || {};
    if (!cache.fx[kind]) {
      try {
        cache.fx[kind] = call('effects.list', { kind });
      } catch {
        cache.fx[kind] = [];
      }
    }
    return cache.fx[kind];
  }
  function effectByName(kind, name) {
    const n = String(name).toLowerCase().replace(/^ae\./, '');
    const fx = effectsOf(kind).find((e) => e.name.toLowerCase() === n || e.id === n || effectNames(e.id)[1].toLowerCase().replace(/^ae\./, '') === n);
    if (!fx) host.log(`[premiere DOM] no FilmCraft ${kind} effect named "${name}"`);
    return fx ? traced({ name: fx.name, id: fx.id, matchName: effectNames(fx.id)[1] }, 'QEEffect') : null;
  }
  const qe = traced(
    {
      name: 'qe',
      language: 'en_US',
      project: traced(
        {
          getActiveSequence() {
            const a = project().activeSequence;
            return a != null ? qeSequence(a) : null;
          },
          getSequenceAt(i) {
            const item = allSequences()[i];
            return item != null ? qeSequence(item) : null;
          },
          get numSequences() {
            return allSequences().length;
          },
          get numItems() {
            return nodes().length;
          },
          getVideoEffectByName: (n) => effectByName('Video', n),
          getAudioEffectByName: (n) => effectByName('Audio', n),
          getVideoTransitionByName: (n) => effectByName('VideoTransition', n),
          getAudioTransitionByName: (n) => effectByName('AudioTransition', n),
          getVideoEffectList: () => R(effectsOf('Video').map((e) => e.name)),
          getAudioEffectList: () => R(effectsOf('Audio').map((e) => e.name)),
          getVideoTransitionList: () => R(effectsOf('VideoTransition').map((e) => e.name)),
          getAudioTransitionList: () => R(effectsOf('AudioTransition').map((e) => e.name)),
          undo: () => exec('edit.undo'),
          redo: () => exec('edit.redo'),
          newSequence: (name) => exec('file.newSequence', { name: String(name) }),
          importFiles: (paths) => proj.importFiles(paths),
          save: () => exec('file.save'),
          flushCache: () => invalidate(),
        },
        'QEProject',
      ),
      source: traced({ openFilePath: () => true, clip: null }, 'QESource'),
      startPlayback: () => exec('transport.play'),
      stopPlayback: () => exec('transport.stop'),
      setDebugDatabaseEntry() {},
      getDebugDatabaseEntry: () => '',
      ea: null,
    },
    'qe',
  );

  // Premiere also has a few enums and helpers at global scope.
  const globals = {
    Time,
    ProjectItemType,
    ScratchDiskType: { FirstVideoCaptureFolder: 'firstVideoCaptureFolder', FirstAudioCaptureFolder: 'firstAudioCaptureFolder', FirstVideoPreviewFolder: 'firstVideoPreviewFolder', FirstAudioPreviewFolder: 'firstAudioPreviewFolder', FirstAutoSaveFolder: 'firstAutoSaveFolder', FirstCClibrariesFolder: 'firstCClibrariesFolder', FirstCapsuleMediaFolder: 'firstCapsuleMediaFolder' },
    ProjectItemTypeEx: ProjectItemType,
  };

  const api = { app, qe, globals, invalidate, poll, newRun: () => runId++, onEnableQE: () => {} };
  return api;
}

module.exports = { makePremiere };
