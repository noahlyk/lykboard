// The lykboard vendor HID protocol (firmware/common/src/protocol.rs) and the calibration flow
// (firmware/calib/src/main.rs `calibrate`), without any browser API: the page gives it a transport, node gives it a mock.
// All numbers come from K (the golden constants the Rust test writes, plus the CLI's timings); nothing is written twice.
// firmware/tools/check-webhid.js runs this exact text against the Rust golden bytes.
'use strict';

function makeLib(K) {
  const C = K.cmd;
  const N = K.report_len;
  const u16 = (b, o) => b[o] | (b[o + 1] << 8);
  const u32 = (b, o) => (b[o] | (b[o + 1] << 8) | (b[o + 2] << 16) | (b[o + 3] << 24)) >>> 0;

  // ---- requests: byte 0 = command, then the arguments, zero padded to one report
  function req(c, ...args) {
    const b = new Uint8Array(N);
    b[0] = c;
    args.forEach((v, i) => { b[1 + i] = v; });
    return b;
  }
  const enc = {
    info: () => req(C.INFO),
    keyStatus: (first) => req(C.KEY_STATUS, first),
    calRest: () => req(C.CAL_REST),
    calPress: () => req(C.CAL_PRESS),
    calProgress: () => req(C.CAL_PROGRESS),
    calSave: (partial) => req(C.CAL_SAVE, partial ? 1 : 0),
    calAbort: () => req(C.CAL_ABORT),
    profileInfo: () => req(C.PROFILE_INFO),
    getProfile: (slot, first) => req(C.GET_PROFILE, slot, first),
    getSocd: (slot, pair) => req(C.GET_SOCD, slot, pair),
    getExtras: (slot) => req(C.GET_EXTRAS, slot),
    saveProfile: (slot) => req(C.SAVE_PROFILE, slot),
    // Request::SetKeyParams: slot, field mask, the 13 parameter bytes, then the bitmap of the keys
    setKeyParams: (slot, mask, p, keyList) => {
      const b = req(C.SET_KEY_PARAMS, slot, mask);
      const put16 = (o, v) => { b[o] = v & 255; b[o + 1] = v >> 8; };
      put16(3, p.actuation); put16(5, p.release_point); put16(7, p.rt_press); put16(9, p.rt_release);
      put16(11, p.top_deadzone); put16(13, p.bottom_deadzone);
      b[15] = p.rapid_trigger ? 1 : 0;
      for (const k of keyList) b[3 + K.key_params_len + (k >> 3)] |= 1 << (k & 7);
      return b;
    },
    setSocd: (slot, pair, c) => {
      const b = req(C.SET_SOCD, slot, pair, c.key_a, c.key_b, c.mode);
      b[6] = c.hysteresis & 255; b[7] = c.hysteresis >> 8;
      return b;
    },
    setExtras: (slot, mode, wasd, tap) => {
      const b = req(C.SET_EXTRAS, slot, mode, wasd[0], wasd[1], wasd[2], wasd[3]);
      b[7] = tap & 255; b[8] = tap >> 8;
      return b;
    },
  };

  // ---- answers: byte 0 = the command answered, byte 1 = status, then the payload (Response::decode)
  function decode(request, b) {
    if (b.length < N || b[0] !== request) return null;
    if (b[1] >= K.status_names.length) return null;
    if (b[1] !== 0) return { type: 'ack', cmd: b[0], status: b[1], detail: u16(b, 2) };
    switch (b[0]) {
      case C.INFO: {
        let v = '';
        for (let i = 32; i < 56 && b[i] !== 0; i++) v += String.fromCharCode(b[i]);
        return {
          type: 'info', protocol: b[2], num_keys: b[3], num_mux: b[4], page_error: b[5],
          table_hash: u32(b, 6), scan_ns_calc: u32(b, 10), scan_ns_measured: u32(b, 14),
          actuation: u16(b, 18), rt_press: u16(b, 20), rt_release: u16(b, 22),
          rapid_trigger: b[24] !== 0, scan_errors: u32(b, 25), version: v,
        };
      }
      case C.KEY_STATUS: {
        const count = b[3];
        if (count > K.keys_per_status) return null;
        const keys = [];
        for (let n = 0; n < count; n++) {
          const o = 4 + n * K.key_status_entry;
          keys.push({
            raw: u16(b, o), distance: u16(b, o + 2), rest: u16(b, o + 4), bottom: u16(b, o + 6),
            noise: u16(b, o + 8), noise_bottom: u16(b, o + 10), flags: b[o + 12],
          });
        }
        return { type: 'key_status', first: b[2], count, keys };
      }
      case C.CAL_PROGRESS: {
        const done = [];
        for (let k = 0; k < K.num_keys; k++) if (b[12 + (k >> 3)] & (1 << (k & 7))) done.push(k);
        return {
          type: 'progress', phase: b[2], rest_samples: u32(b, 4), rest_target: u32(b, 8),
          keys_done: b[3], done,
        };
      }
      case C.PROFILE_INFO:
        return {
          type: 'profile_info', protocol: b[2], slots: b[3], active: b[4], boot: b[5],
          num_keys: b[6], max_pairs: b[7], page_error: b[8], key_params_len: b[9],
        };
      case C.GET_PROFILE: {
        const count = b[4];
        if (count > K.keys_per_profile_read) return null;
        const keys = [];
        for (let n = 0; n < K.keys_per_profile_read; n++) {
          const o = 5 + n * K.key_params_len;
          if (b[o + 12] & ~1) return null; // reserved flag bits
          keys.push({
            actuation: u16(b, o), release_point: u16(b, o + 2), rapid_trigger: (b[o + 12] & 1) !== 0,
            rt_press: u16(b, o + 4), rt_release: u16(b, o + 6),
            top_deadzone: u16(b, o + 8), bottom_deadzone: u16(b, o + 10),
          });
        }
        return { type: 'profile_keys', slot: b[2], first: b[3], count, keys };
      }
      case C.GET_SOCD:
        return { type: 'socd', slot: b[2], pair: b[3], key_a: b[4], key_b: b[5], mode: b[6], hysteresis: u16(b, 8) };
      case C.GET_EXTRAS:
        return { type: 'extras', slot: b[2], mode: b[3], wasd: [b[4], b[5], b[6], b[7]], tap_hold: u16(b, 8) };
      default:
        // a command without a payload: only the status matters
        return { type: 'ack', cmd: b[0], status: 0, detail: u16(b, 2) };
    }
  }

  const isEvent = (b) => b.length > 0 && b[0] >= K.events_first && b[0] <= K.events_last;
  const statusName = (s) => K.status_names[s] || ('status ' + s);

  // ---- the board: one request at a time, over a transport { send(Uint8Array), onReport(cb) }
  class Board {
    constructor(transport, opts) {
      this.t = transport;
      this.timeoutMs = (opts && opts.timeoutMs) || 5000;
      this.queue = [];
      this.waiter = null;
      this.chain = Promise.resolve();
      transport.onReport((data) => {
        const r = Uint8Array.from(data);
        if (this.waiter) { const w = this.waiter; this.waiter = null; w(r); } else this.queue.push(r);
      });
    }
    // Next report, or null after `ms`.
    next(ms) {
      if (this.queue.length) return Promise.resolve(this.queue.shift());
      return new Promise((resolve) => {
        const timer = setTimeout(() => { this.waiter = null; resolve(null); }, ms);
        this.waiter = (r) => { clearTimeout(timer); resolve(r); };
      });
    }
    // Sends one request and returns the first report that answers it. Events the board sends on its own and
    // answers to other commands are skipped, as the CLI does. Requests never overlap.
    call(body) {
      const run = async () => {
        this.queue.length = 0;
        await this.t.send(body);
        const end = Date.now() + this.timeoutMs;
        for (;;) {
          const left = end - Date.now();
          if (left <= 0) throw new Error('no answer from the board within ' + this.timeoutMs / 1000 + ' s');
          const r = await this.next(left);
          if (r === null) continue;
          if (r.length === N && r[0] === body[0] && !isEvent(r)) {
            const a = decode(body[0], r);
            if (!a) throw new Error('bad answer');
            return a;
          }
        }
      };
      const p = this.chain.then(run, run);
      this.chain = p.catch(() => {});
      return p;
    }
    async expectOk(body) {
      const a = await this.call(body);
      if (a.type === 'ack' && a.status === 0) return a.detail;
      if (a.type === 'ack') throw new Error('board refused: ' + statusName(a.status) + ' (detail ' + a.detail + ')');
      throw new Error('unexpected answer ' + a.type);
    }
    async info() {
      const a = await this.call(enc.info());
      if (a.type !== 'info') throw new Error(a.type === 'ack' ? 'board refused: ' + statusName(a.status) : 'unexpected answer');
      return a;
    }
    async progress() {
      const a = await this.call(enc.calProgress());
      if (a.type !== 'progress') throw new Error(a.type === 'ack' ? 'board refused: ' + statusName(a.status) : 'unexpected answer');
      return a;
    }
    // Every key's status (19 requests of 4 keys).
    async statuses() {
      const all = [];
      for (let first = 0; first < K.num_keys; first += K.keys_per_status) {
        const a = await this.call(enc.keyStatus(first));
        if (a.type !== 'key_status') throw new Error(a.type === 'ack' ? 'board refused: ' + statusName(a.status) : 'unexpected answer');
        all.push(...a.keys);
      }
      return all;
    }
    // The active slot's name, number and every key's profile parameters (read only).
    async profile() {
      const pi = await this.call(enc.profileInfo());
      if (pi.type !== 'profile_info') throw new Error('board refused: ' + (pi.type === 'ack' ? statusName(pi.status) : 'unexpected answer'));
      const keys = [];
      for (let first = 0; first < pi.num_keys; first += K.keys_per_profile_read) {
        const a = await this.call(enc.getProfile(pi.active, first));
        if (a.type !== 'profile_keys') throw new Error('board refused: ' + (a.type === 'ack' ? statusName(a.status) : 'unexpected answer'));
        keys.push(...a.keys.slice(0, a.count));
      }
      return { info: pi, keys };
    }
  }

  // ---- what to say about one key's calibration (`format_status` in the CLI)
  function keyCal(k) {
    const cal = (k.flags & K.flag.CALIBRATED) !== 0;
    const disabled = (k.flags & K.flag.DISABLED) !== 0;
    const out = { calibrated: cal, disabled, pressed: (k.flags & K.flag.PRESSED) !== 0, notes: [] };
    if (disabled) return out;
    if (!cal) { out.notes.push('uncalibrated'); return out; }
    out.span = Math.abs(k.rest - k.bottom);
    out.margin = k.bottom >= k.rest ? K.adc_max - k.bottom : k.bottom;
    if (k.flags & K.flag.CLIPPING) out.notes.push('clipping');
    if (k.flags & K.flag.NOISY) out.notes.push('noisy');
    if (k.noise_bottom === 0) out.notes.push('held-noise-unmeasured');
    else if (k.noise_bottom * 1000 > out.span * K.held_noisy_pm) out.notes.push('held-noise-large');
    return out;
  }

  // ---- the calibration, as the CLI runs it (spring speeds, an optional last step there, are not part of it here)
  // What to do in the press phase with `left` keys missing and no new one for `idleMs`.
  function pressWait(left, idleMs) {
    if (left <= K.max_skipped && idleMs >= K.skip_after_s * 1000) return 'save_without';
    if (idleMs >= K.give_up_after_s * 1000) return 'give_up';
    return 'wait';
  }

  // io: { sleep(ms), now(), log(step, text), progress(p), cancelled() }
  // The steps after the rest command was accepted; any error is thrown to `calibrate`, which aborts the board.
  async function measure(board, io) {
    for (;;) {
      if (io.cancelled()) throw new Error('cancelled');
      const p = await board.progress();
      if (p.phase === K.phase.RestDone) break;
      if (p.phase !== K.phase.Rest) throw new Error('calibration left the rest phase (phase ' + p.phase + ')');
      io.progress(p);
      await io.sleep(200);
    }
    io.log('press', 'Press every key to the bottom, one at a time (any order), and lean on it with your finger for about a second.');
    await board.expectOk(enc.calPress());
    let shown = -1;
    let lastNew = io.now();
    let partial;
    for (;;) {
      if (io.cancelled()) throw new Error('cancelled');
      const p = await board.progress();
      if (p.phase !== K.phase.Press) throw new Error('calibration stopped (phase ' + p.phase + '); run it again');
      io.progress(p);
      const left = [];
      for (let k = 0; k < K.num_keys; k++) if (!p.done.includes(k)) left.push(k);
      if (left.length !== shown) {
        shown = left.length;
        lastNew = io.now();
        if (left.length === 0) { partial = false; break; }
      }
      const w = pressWait(left.length, io.now() - lastNew);
      if (w === 'wait') await io.sleep(100);
      else if (w === 'save_without') { partial = true; break; }
      else throw new Error(left.length + ' keys never registered (' + left.join(', ') + '): nothing saved');
    }
    const a = await board.call(enc.calSave(partial));
    if (a.type !== 'ack') throw new Error('saving failed: unexpected answer');
    if (a.status === K.status_names.indexOf('KeysMissing')) {
      throw new Error('board says key ' + a.detail + ' was not pressed far enough');
    }
    if (a.status !== 0) throw new Error('saving failed: ' + statusName(a.status));
    return partial;
  }

  async function calibrate(board, io) {
    const info = await board.info();
    if (info.table_hash !== K.table_hash) {
      throw new Error("the board's key table differs from this page's; rebuild both from the same checkout");
    }
    io.log('rest', 'Take your hands off the board. Measuring rest levels in ' + K.rest_wait_s + ' s...');
    await io.sleep(K.rest_wait_s * 1000);
    await board.expectOk(enc.calRest());
    let partial;
    try {
      partial = await measure(board, io);
    } catch (e) {
      try { await board.call(enc.calAbort()); } catch (_) { /* the board may be gone */ }
      throw e;
    }
    const statuses = await board.statuses();
    const disabled = [];
    statuses.forEach((k, i) => { if (k.flags & K.flag.DISABLED) disabled.push(i); });
    return { statuses, disabled, partial };
  }


  // ======== the config file (firmware/calib/src/config.rs is the other implementation; docs/webhid/FORMAT.md)
  // A small subset of TOML: # comments, [sections], key = value; values: integers, true/false, "strings", { tables }.
  const NAME_CHARS = /^[A-Za-z0-9_]+$/;
  const SECTION_CHARS = /^[A-Za-z0-9_.]+$/;
  function stripComment(line) {
    let q = false;
    for (let i = 0; i < line.length; i++) {
      if (line[i] === '"') q = !q;
      else if (line[i] === '#' && !q) return line.slice(0, i);
    }
    return line;
  }
  function parseValue(str) {
    const s = str.trim();
    if (s.startsWith('{')) {
      if (!s.endsWith('}')) throw new Error('a { table needs its closing }');
      let rest = s.slice(1, -1).trim();
      const items = [];
      while (rest.length) {
        const eq = rest.indexOf('=');
        if (eq < 0) throw new Error('expected key = value in the table');
        const key = rest.slice(0, eq).trim();
        if (!NAME_CHARS.test(key)) throw new Error('bad key "' + key + '" in the table');
        const after = rest.slice(eq + 1).replace(/^\s+/, '');
        let end = after.length, q = false;
        for (let i = 0; i < after.length; i++) {
          if (after[i] === '"') q = !q;
          else if (after[i] === ',' && !q) { end = i; break; }
        }
        items.push([key, parseValue(after.slice(0, end))]);
        rest = after.slice(end).replace(/^,+/, '').trim();
      }
      return { t: 'table', v: items };
    }
    if (s.startsWith('"')) {
      if (s.length < 2 || !s.endsWith('"')) throw new Error('a string needs its closing quote');
      const inner = s.slice(1, -1);
      if (inner.includes('"') || inner.includes('\\')) throw new Error('strings take no quotes or backslashes');
      return { t: 'str', v: inner };
    }
    if (s === 'true') return { t: 'bool', v: true };
    if (s === 'false') return { t: 'bool', v: false };
    if (/^[+-]?[0-9]+$/.test(s)) return { t: 'int', v: parseInt(s, 10) };
    throw new Error('cannot read value "' + s + '"');
  }
  function parseDoc(text) {
    const doc = { top: [], sections: [] };
    text.split('\n').forEach((raw, idx) => {
      const n = idx + 1;
      const line = stripComment(raw).trim();
      if (!line) return;
      try {
        if (line.startsWith('[')) {
          if (!line.endsWith(']')) throw new Error('a [section] needs its closing ]');
          const name = line.slice(1, -1).trim();
          if (!SECTION_CHARS.test(name)) throw new Error('bad section name "' + name + '"');
          doc.sections.push({ name, lines: [], n });
          return;
        }
        const eq = line.indexOf('=');
        if (eq < 0) throw new Error('expected key = value');
        const key = line.slice(0, eq).trim();
        if (!NAME_CHARS.test(key)) throw new Error('bad key "' + key + '"');
        const entry = { key, value: parseValue(line.slice(eq + 1)), n };
        (doc.sections.length ? doc.sections[doc.sections.length - 1].lines : doc.top).push(entry);
      } catch (e) { throw new Error('line ' + n + ': ' + e.message); }
    });
    return doc;
  }

  const keyIndex = (id) => { const i = K.key_ids.indexOf(id); if (i < 0) throw new Error('unknown key "' + id + '"'); return i; };
  const slotOf = (name) => {
    const i = K.slot_names.indexOf(name);
    if (i < 0) throw new Error('unknown slot "' + name + '" (one of ' + K.slot_names.join(', ') + ')');
    return i;
  };
  function tableFields(v, names, what) {
    if (v.t !== 'table') throw new Error(what + ' must be a { table }');
    for (const [k] of v.v) if (!names.includes(k)) throw new Error(what + ': unknown field "' + k + '"');
    return names.map((n) => {
      const m = v.v.filter(([k]) => k === n);
      if (m.length === 0) throw new Error(what + ': missing ' + n);
      if (m.length > 1) throw new Error(what + ': ' + n + ' given twice');
      return m[0][1];
    });
  }
  const asInt = (v, what, max) => {
    if (v.t !== 'int' || v.v < 0 || v.v > max) throw new Error(what + ' must be a whole number from 0 to ' + max);
    return v.v;
  };
  const asBool = (v, what) => { if (v.t !== 'bool') throw new Error(what + ' must be true or false'); return v.v; };
  const asStr = (v, what) => { if (v.t !== 'str') throw new Error(what + ' must be a "string"'); return v.v; };

  // KeyParams::validate (RtConfig::validate) of the firmware; config-cases.json holds cases both sides must agree on.
  function validateKey(p) {
    const T = K.travel_full;
    if (p.release_point >= p.actuation) return 'release point must lie below the actuation point';
    const hyst = p.actuation - p.release_point;
    if (p.actuation > T || hyst > T || p.rt_press > T || p.rt_release > T || p.top_deadzone > T || p.bottom_deadzone > T) return 'value beyond the full travel';
    if (hyst === 0 || p.rt_press === 0 || p.rt_release === 0) return 'hysteresis and sensitivities must be non-zero';
    if (p.top_deadzone + p.bottom_deadzone >= T) return 'dead zones overlap';
    if (p.actuation >= T - p.bottom_deadzone) return 'actuation point inside the bottom dead zone';
    if (hyst >= p.actuation || p.actuation - hyst <= p.top_deadzone) return 'release point must lie below actuation and above the top dead zone';
    return null;
  }
  const pairActive = (p) => p.mode !== 0;
  function pairsConsistent(pairs) {
    for (let i = 0; i < pairs.length; i++) {
      const p = pairs[i];
      if (p.key_a >= K.num_keys || p.key_b >= K.num_keys) return false;
      if (pairActive(p) && p.key_a === p.key_b) return false;
      if (p.hysteresis > K.travel_full) return false;
      if (!pairActive(p)) continue;
      for (const q of pairs.slice(i + 1)) {
        if (pairActive(q) && (q.key_a === p.key_a || q.key_b === p.key_a || q.key_a === p.key_b || q.key_b === p.key_b)) return false;
      }
    }
    return true;
  }
  function validateWasd(keys, tap) {
    if (keys.some((k) => k >= K.num_keys)) return 'WASD key out of range';
    for (let i = 0; i < 4; i++) for (let j = i + 1; j < 4; j++) if (keys[i] === keys[j]) return 'WASD keys must be four different keys';
    return null; // tap length is checked by the firmware too (extras.rs); the page only knows it is a u16
  }

  // Text -> { slots: [{ keys: Map, pairs: Map, wasd }], calibrationLines }. Nothing is sent anywhere; throws on the first problem.
  function parseConfig(text) {
    const doc = parseDoc(text);
    let fmt = false, ver = false;
    for (const { key, value, n } of doc.top) {
      if (key === 'format') { if (value.t !== 'str' || value.v !== K.config_format) throw new Error('line ' + n + ': format must be "' + K.config_format + '"'); fmt = true; }
      else if (key === 'version') { if (value.t !== 'int' || value.v !== K.config_version) throw new Error('line ' + n + ': this page reads version ' + K.config_version + ' files only'); ver = true; }
      else throw new Error('line ' + n + ': unknown top-level setting "' + key + '"');
    }
    if (!fmt || !ver) throw new Error('the file must start with format = "' + K.config_format + '" and version = ' + K.config_version);
    const cfg = { slots: K.slot_names.map(() => ({ keys: new Map(), pairs: new Map(), wasd: null })), calibrationLines: 0 };
    for (const sec of doc.sections) {
      const dot = sec.name.indexOf('.');
      const kind = dot < 0 ? sec.name : sec.name.slice(0, dot);
      const slotName = dot < 0 ? null : sec.name.slice(dot + 1);
      const at = (n, f) => { try { return f(); } catch (e) { throw new Error('line ' + n + ': ' + e.message); } };
      if (kind === 'profile' && slotName !== null) {
        const slot = at(sec.n, () => slotOf(slotName));
        for (const { key, value, n } of sec.lines) at(n, () => {
          const idx = keyIndex(key);
          const f = tableFields(value, ['actuation', 'release_point', 'rapid_trigger', 'rt_press', 'rt_release', 'top_deadzone', 'bottom_deadzone'], key);
          const p = {
            actuation: asInt(f[0], 'actuation', 1000), release_point: asInt(f[1], 'release_point', 1000),
            rapid_trigger: asBool(f[2], 'rapid_trigger'), rt_press: asInt(f[3], 'rt_press', 1000),
            rt_release: asInt(f[4], 'rt_release', 1000), top_deadzone: asInt(f[5], 'top_deadzone', 1000),
            bottom_deadzone: asInt(f[6], 'bottom_deadzone', 1000),
          };
          const bad = validateKey(p);
          if (bad) throw new Error(key + ': ' + bad);
          if (cfg.slots[slot].keys.has(idx)) throw new Error(key + ' given twice in [' + sec.name + ']');
          cfg.slots[slot].keys.set(idx, p);
        });
      } else if (kind === 'socd' && slotName !== null) {
        const slot = at(sec.n, () => slotOf(slotName));
        for (const { key, value, n } of sec.lines) at(n, () => {
          const m = /^pair([0-9]+)$/.exec(key);
          if (!m || +m[1] >= K.max_socd_pairs) throw new Error('"' + key + '" is not pair0 .. pair' + (K.max_socd_pairs - 1));
          const idx = +m[1];
          const f = tableFields(value, ['a', 'b', 'mode', 'hysteresis'], key);
          const modeName = asStr(f[2], 'mode');
          const mode = K.socd_modes.indexOf(modeName);
          if (mode < 0) throw new Error('bad SOCD mode "' + modeName + '"');
          const p = { key_a: keyIndex(asStr(f[0], 'a')), key_b: keyIndex(asStr(f[1], 'b')), mode, hysteresis: asInt(f[3], 'hysteresis', 1000) };
          if (cfg.slots[slot].pairs.has(idx)) throw new Error(key + ' given twice in [' + sec.name + ']');
          cfg.slots[slot].pairs.set(idx, p);
        });
      } else if (kind === 'wasd' && slotName !== null) {
        const slot = at(sec.n, () => slotOf(slotName));
        at(sec.n, () => {
          const f = tableFields({ t: 'table', v: sec.lines.map((l) => [l.key, l.value]) }, ['mode', 'w', 'a', 's', 'd', 'tap_scans'], sec.name);
          const modeName = asStr(f[0], 'mode');
          const mode = K.wasd_modes.indexOf(modeName);
          if (mode < 0) throw new Error('bad WASD mode "' + modeName + '"');
          const keys = f.slice(1, 5).map((v) => keyIndex(asStr(v, 'a WASD key')));
          const tap = asInt(f[5], 'tap_scans', 65535);
          const bad = validateWasd(keys, tap);
          if (bad) throw new Error(bad);
          cfg.slots[slot].wasd = { mode, keys, tap };
        });
      } else if (kind === 'calibration' && slotName === null) {
        for (const { key, value, n } of sec.lines) at(n, () => {
          keyIndex(key);
          if (value.t !== 'table') throw new Error(key + ' must be a { table }');
          cfg.calibrationLines++;
        });
      } else throw new Error('line ' + sec.n + ': unknown section [' + sec.name + ']');
    }
    for (const s of cfg.slots) {
      const given = [...s.pairs.values()].filter(pairActive);
      if (!pairsConsistent(given)) throw new Error('a SOCD pair is invalid, or a key is in two active pairs');
    }
    return cfg;
  }

  // ---- reading the whole board (what `config dump` reads)
  async function readDevice(board) {
    const dev = { slots: [], statuses: null };
    for (let slot = 0; slot < K.slot_names.length; slot++) {
      const keys = [];
      for (let first = 0; first < K.num_keys; first += K.keys_per_profile_read) {
        const a = await board.call(enc.getProfile(slot, first));
        if (a.type !== 'profile_keys') throw new Error('board refused: ' + (a.type === 'ack' ? statusName(a.status) : 'unexpected answer'));
        keys.push(...a.keys.slice(0, a.count));
      }
      const pairs = [];
      for (let p = 0; p < K.max_socd_pairs; p++) {
        const a = await board.call(enc.getSocd(slot, p));
        if (a.type !== 'socd') throw new Error('board refused: ' + (a.type === 'ack' ? statusName(a.status) : 'unexpected answer'));
        pairs.push({ key_a: a.key_a, key_b: a.key_b, mode: a.mode, hysteresis: a.hysteresis });
      }
      const x = await board.call(enc.getExtras(slot));
      if (x.type !== 'extras') throw new Error('board refused: ' + (x.type === 'ack' ? statusName(x.status) : 'unexpected answer'));
      dev.slots.push({ keys, pairs, wasd: { mode: x.mode, keys: x.wasd, tap: x.tap_hold } });
    }
    dev.statuses = await board.statuses();
    return dev;
  }

  const keyLine = (id, k) => id + ' = { actuation = ' + k.actuation + ', release_point = ' + k.release_point + ', rapid_trigger = ' + k.rapid_trigger +
    ', rt_press = ' + k.rt_press + ', rt_release = ' + k.rt_release + ', top_deadzone = ' + k.top_deadzone + ', bottom_deadzone = ' + k.bottom_deadzone + ' }';
  const pairLine = (i, p) => 'pair' + i + ' = { a = "' + K.key_ids[p.key_a] + '", b = "' + K.key_ids[p.key_b] + '", mode = "' + K.socd_modes[p.mode] + '", hysteresis = ' + p.hysteresis + ' }';

  // The device (as readDevice returns it) as file text: byte for byte what `lykboard-calib config dump` writes.
  function dumpText(dev) {
    const out = [
      '# lykboard settings. Edit and `lykboard-calib config apply FILE`, or open it in docs/webhid/index.html.',
      '# Travel values are thousandths of the calibrated travel (0..1000). Format: docs/webhid/FORMAT.md.',
      'format = "' + K.config_format + '"', 'version = ' + K.config_version,
    ];
    K.slot_names.forEach((name, slot) => {
      const s = dev.slots[slot];
      out.push('', '[profile.' + name + ']');
      s.keys.forEach((k, i) => out.push(keyLine(K.key_ids[i], k)));
      out.push('', '[socd.' + name + ']');
      s.pairs.forEach((p, i) => out.push(pairLine(i, p)));
      out.push('', '[wasd.' + name + ']', 'mode = "' + K.wasd_modes[s.wasd.mode] + '"');
      ['w', 'a', 's', 'd'].forEach((l, n) => out.push(l + ' = "' + K.key_ids[s.wasd.keys[n]] + '"'));
      out.push('tap_scans = ' + s.wasd.tap);
    });
    out.push('', '# Read only: `lykboard-calib calibrate` writes this; apply ignores it.', '[calibration]');
    dev.statuses.forEach((k, i) => {
      const id = K.key_ids[i];
      if (k.flags & K.flag.DISABLED) out.push(id + ' = { disabled = true }');
      else if (!(k.flags & K.flag.CALIBRATED)) out.push(id + ' = { uncalibrated = true }');
      else out.push(id + ' = { rest = ' + k.rest + ', bottom = ' + k.bottom + ', noise = ' + k.noise + ', noise_bottom = ' + k.noise_bottom + ' }');
    });
    return out.join('\n') + '\n';
  }

  const keyChanges = (a, b) => ['actuation', 'release_point', 'rapid_trigger', 'rt_press', 'rt_release', 'top_deadzone', 'bottom_deadzone']
    .filter((f) => a[f] !== b[f]).map((f) => f + ' ' + a[f] + ' -> ' + b[f]).join(', ');
  const pairText = (p) => K.key_ids[p.key_a] + ' / ' + K.key_ids[p.key_b] + ' ' + K.socd_modes[p.mode] + ' (hysteresis ' + p.hysteresis + ')';
  const wasdText = (w) => K.wasd_modes[w.mode] + ' on ' + w.keys.map((k) => K.key_ids[k]).join(' ') + ', taps ' + w.tap;

  // What applying `cfg` to `dev` changes: { lines, writes: [Uint8Array], slots: [changed slot numbers] }. The same changes, in the
  // same order, as `config apply` (the wording of the lines differs a little).
  function plan(dev, cfg) {
    const lines = [], writes = [], slots = [];
    cfg.slots.forEach((sc, slot) => {
      const name = K.slot_names[slot], before = writes.length, have = dev.slots[slot];
      for (const [i, p] of [...sc.keys].sort((a, b) => a[0] - b[0])) {
        if (keyChanges(have.keys[i], p)) {
          lines.push('profile ' + name + ' ' + K.key_ids[i] + ': ' + keyChanges(have.keys[i], p));
          writes.push(enc.setKeyParams(slot, K.field_all, p, [i]));
        }
      }
      if (sc.pairs.size) {
        const all = have.pairs.map((p) => ({ ...p }));
        for (const [i, p] of sc.pairs) all[i] = p;
        if (!pairsConsistent(all.filter(pairActive))) throw new Error('[socd.' + name + ']: with the pairs the file does not mention, a key is in two active pairs');
        for (const [i, p] of [...sc.pairs].sort((a, b) => a[0] - b[0])) {
          const h = have.pairs[i];
          if (h.key_a !== p.key_a || h.key_b !== p.key_b || h.mode !== p.mode || h.hysteresis !== p.hysteresis) {
            lines.push('socd ' + name + ' pair' + i + ': ' + pairText(h) + ' -> ' + pairText(p));
            writes.push(enc.setSocd(slot, i, p));
          }
        }
      }
      if (sc.wasd) {
        const h = have.wasd, w = sc.wasd;
        if (h.mode !== w.mode || h.tap !== w.tap || h.keys.some((k, n) => k !== w.keys[n])) {
          lines.push('wasd ' + name + ': ' + wasdText(h) + ' -> ' + wasdText(w));
          writes.push(enc.setExtras(slot, w.mode, w.keys, w.tap));
        }
      }
      if (writes.length !== before) slots.push(slot);
    });
    return { lines, writes, slots };
  }

  // Sends a plan; with `save` also saves each changed slot to flash (which makes the active slot the boot slot).
  async function applyPlan(board, pl, save) {
    for (const w of pl.writes) await board.expectOk(w);
    if (save) for (const s of pl.slots) await board.expectOk(enc.saveProfile(s));
  }

  // The same text as the firmware's `config pull` file name: lykboard-config-<stamp>.toml
  const downloadName = (d) => K.config_prefix + d.getFullYear() + String(d.getMonth() + 1).padStart(2, '0') + String(d.getDate()).padStart(2, '0') +
    '-' + String(d.getHours()).padStart(2, '0') + String(d.getMinutes()).padStart(2, '0') + String(d.getSeconds()).padStart(2, '0') + '.' + K.config_ext;

  return { parseDoc, parseConfig, readDevice, dumpText, plan, applyPlan, downloadName, validateKey, enc, decode, isEvent, statusName, Board, keyCal, pressWait, calibrate };
}

if (typeof module !== 'undefined') module.exports = { makeLib };
