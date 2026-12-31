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
    learnStatus: (first) => req(C.LEARN_STATUS, first),
    // Request::CalWipe: one key (or null: every key) goes back to learning, stored
    calWipe: (key) => req(C.CAL_WIPE, key === null ? 0xff : key),
    calRest: () => req(C.CAL_REST),
    calPress: () => req(C.CAL_PRESS),
    calProgress: () => req(C.CAL_PROGRESS),
    calSave: (partial) => req(C.CAL_SAVE, partial ? 1 : 0),
    calAbort: () => req(C.CAL_ABORT),
    // End a calibration early and keep what it measured (Request::CalSaveDone)
    calSaveDone: () => req(C.CAL_SAVE_DONE),
    // Protocol 10, Request::CalNoSwitch: keys with no switch fitted get the fixed calibration (rest and bottom in mV,
    // stored), or (clear) go back to learning. Byte 1: bit 0 clear, bit 1 force; 2-3 rest mV, 4-5 bottom mV; 6.. bitmap.
    calNoSwitch: (keyList, clear, force, restMv, bottomMv) => {
      const b = req(C.CAL_NO_SWITCH, (clear ? 1 : 0) | (force ? 2 : 0));
      const r = clear ? 0 : restMv, bt = clear ? 0 : bottomMv;
      b[2] = r & 255; b[3] = r >> 8; b[4] = bt & 255; b[5] = bt >> 8;
      for (const k of keyList) b[6 + (k >> 3)] |= 1 << (k & 7);
      return b;
    },
    profileInfo: () => req(C.PROFILE_INFO),
    getProfile: (slot, first) => req(C.GET_PROFILE, slot, first),
    getSocd: (slot, pair) => req(C.GET_SOCD, slot, pair),
    getExtras: (slot) => req(C.GET_EXTRAS, slot),
    saveProfile: (slot) => req(C.SAVE_PROFILE, slot),
    // A slot's stroke settings: the depth-stroke flag and, in parameter byte 1, the Plover HID mode (read only here)
    getStroke: (slot) => req(C.GET_STROKE, slot),
    // Protocol 5: the host is there (answers the switch state), and the per-key modes (Request::SetKeyModes: slot, mode, bitmap)
    heartbeat: () => req(C.HOST_HEARTBEAT),
    // Dry mode (RAM only), K.dry_mode: off, on, ask, beat (keeps it on, never turns it on), on_typed; the answer's
    // detail has the K.dry_detail bits
    dry: (mode) => req(C.DRY, mode),
    getKeyModes: (slot) => req(C.GET_KEY_MODES, slot),
    getKeymap: (slot, layer, first) => req(C.GET_KEYMAP, slot, layer, first),
    getLayers: (slot) => req(C.GET_LAYERS, slot),
    setKeyModes: (slot, mode, keyList) => {
      const b = req(C.SET_KEY_MODES, slot, mode);
      for (const k of keyList) b[3 + (k >> 3)] |= 1 << (k & 7);
      return b;
    },
    // Request::SetKeyParams: slot, field mask, the 13 parameter bytes, then the bitmap of the keys
    setKeyParams: (slot, mask, p, keyList) => {
      const b = req(C.SET_KEY_PARAMS, slot, mask);
      const put16 = (o, v) => { b[o] = v & 255; b[o + 1] = v >> 8; };
      put16(3, p.actuation); put16(5, p.release_point); put16(7, p.rt_press); put16(9, p.rt_release);
      put16(11, p.top_deadzone); put16(13, p.bottom_deadzone);
      b[15] = p.rt_auto ? 3 : (p.rapid_trigger ? 1 : 0); // bit 0 on, bit 1 auto (3 = auto)
      for (const k of keyList) b[3 + K.key_params_len + (k >> 3)] |= 1 << (k & 7);
      return b;
    },
    setSocd: (slot, pair, c) => {
      const b = req(C.SET_SOCD, slot, pair, c.key_a, c.key_b, c.mode);
      b[6] = c.hysteresis & 255; b[7] = c.hysteresis >> 8;
      return b;
    },
    // map: the WASD map byte (K.wasd_map; 0 = stick); stick: the stick SOCD (index into K.stick_socd), null keeps the slot's
    setExtras: (slot, mode, wasd, tap, map = 0, stick = null) => {
      const b = req(C.SET_EXTRAS, slot, mode, wasd[0], wasd[1], wasd[2], wasd[3]);
      b[7] = tap & 255; b[8] = tap >> 8;
      b[9] = map & 255;
      b[10] = stick === null ? 0 : stick + 1;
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
            noise: u16(b, o + 8), noise_bottom: u16(b, o + 10), flags: b[o + 12], flags2: b[o + 13],
          });
        }
        return { type: 'key_status', first: b[2], count, keys };
      }
      case C.LEARN_STATUS: {
        const count = b[3];
        if (count > K.keys_per_learn) return null;
        const keys = [];
        for (let n = 0; n < count; n++) {
          const o = 6 + n * K.learn_entry;
          keys.push({
            state: b[o], way: b[o + 1] & 3, settled: (b[o + 1] & 0x80) !== 0, misfit: (b[o + 1] & 0x40) !== 0,
            rest: u16(b, o + 2), span: u16(b, o + 4), estimate: u16(b, o + 6), presses: u16(b, o + 8),
            rest_noise: b[o + 10], bottom_noise: b[o + 11], spring: b[o + 12],
          });
        }
        return { type: 'learn_status', first: b[2], count, median: u16(b, 4), keys };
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
          if (b[o + 12] & ~7) return null; // reserved flag bits
          keys.push({
            actuation: u16(b, o), release_point: u16(b, o + 2), rapid_trigger: (b[o + 12] & 3) !== 0, rt_auto: (b[o + 12] & 2) !== 0,
            tune: (b[o + 12] & 4) !== 0, // tuned to its noise (gametune): it may run lower than these numbers
            rt_press: u16(b, o + 4), rt_release: u16(b, o + 6),
            top_deadzone: u16(b, o + 8), bottom_deadzone: u16(b, o + 10),
          });
        }
        return { type: 'profile_keys', slot: b[2], first: b[3], count, keys };
      }
      case C.GET_KEY_MODES: {
        const modes = []; // 2 bits a key: 0 normal, 1 stream, 2 raw
        for (let k = 0; k < K.num_keys; k++) {
          const v = (b[3 + (k >> 2)] >> (2 * (k & 3))) & 3;
          if (v > K.key_mode.raw) return null;
          modes.push(v);
        }
        return { type: 'key_modes', slot: b[2], modes };
      }
      case C.GET_KEYMAP: {
        const count = b[5];
        if (count < 1 || count > K.actions_per_report) return null;
        const actions = [];
        for (let n = 0; n < count; n++) actions.push(Array.from(b.slice(6 + 4 * n, 10 + 4 * n)));
        return { type: 'keymap', slot: b[2], layer: b[3], first: b[4], count, actions };
      }
      case C.GET_LAYERS: {
        if (b[3] !== K.num_layers) return null;
        return { type: 'layers', slot: b[2], priority: Array.from(b.slice(4, 4 + K.num_layers)), on: b[4 + K.num_layers] };
      }
      case C.HOST_HEARTBEAT:
        return {
          type: 'switch', active: b[2], override: (b[3] & 1) !== 0, raw_on: (b[3] & 2) !== 0,
          pending: (b[3] & 4) !== 0 ? b[4] : null, keymap_page: b[5], dry_on: (b[3] & 8) !== 0,
        };
      case C.GET_SOCD:
        return { type: 'socd', slot: b[2], pair: b[3], key_a: b[4], key_b: b[5], mode: b[6], hysteresis: u16(b, 8) };
      case C.GET_STROKE: {
        // K.stroke_params_len parameter bytes from byte 3 (DepthStrokeCfg::decode_params): [0] flags (bit 0 depth
        // strokes), [1] Plover HID mode, then one crack assist level per pair (0 off, else K.crack.min..max), the rest
        // reserved zeros
        const p = 3, at = p + K.crack.at, end = at + K.crack.names.length;
        if (b[p] & ~1) return null;
        if (b[p + 1] >= K.plover.modes.length) return null;
        const crack = Array.from(b.slice(at, end));
        if (crack.some((l) => l !== 0 && (l < K.crack.min || l > K.crack.max))) return null;
        for (let i = end; i < p + K.stroke_params_len; i++) if (b[i] !== 0) return null;
        return { type: 'stroke', slot: b[2], enabled: (b[p] & 1) !== 0, plover: b[p + 1], crack };
      }
      case C.GET_EXTRAS:
        // byte 11: the WASD map (a board from before it answers 0 there: stick); byte 12: 1 + the stick SOCD (index into
        // K.stick_socd), 0 from a board from before it (null: its stick is classic)
        return { type: 'extras', slot: b[2], mode: b[3], wasd: [b[4], b[5], b[6], b[7]], tap_hold: u16(b, 8), map: b[11] || 0,
          stick: b[12] && b[12] <= K.stick_socd.length ? b[12] - 1 : null };
      default:
        // a command without a payload: only the status matters
        return { type: 'ack', cmd: b[0], status: 0, detail: u16(b, 2) };
    }
  }

  const isEvent = (b) => b.length > 0 && b[0] >= K.events_first && b[0] <= K.events_last;
  const statusName = (s) => K.status_names[s] || ('status ' + s);
  // Every program with the board open gets every answer: an Ok answer must repeat this request's parameters
  // (K.echoes: [command, [[request byte, answer byte], ...]], protocol::answers in Rust).
  const answers = (body, r) => r[0] === body[0] && (r[1] !== 0 ||
    K.echoes.every(([cmd, pairs]) => cmd !== body[0] || pairs.every(([q, a]) => body[q] === r[a])));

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
    // answers to other commands or other parameters (another program's) are skipped, as the CLI does. Requests never overlap.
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
          if (r.length === N && answers(body, r) && !isEvent(r)) {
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
    // Every key's status (19 requests of 4 keys). `between`, here and in the other long reads, runs after each
    // request: the poller reads the layers there.
    async statuses(between) {
      const all = [];
      for (let first = 0; first < K.num_keys; first += K.keys_per_status) {
        const a = await this.call(enc.keyStatus(first));
        if (a.type !== 'key_status') throw new Error(a.type === 'ack' ? 'board refused: ' + statusName(a.status) : 'unexpected answer');
        all.push(...a.keys);
        if (between) await between();
      }
      return all;
    }
    // What every key's learner knows (19 requests of 4 keys) and the board's median span (0: too few sure keys), or
    // null when the firmware is from before the range learner.
    async learn(between) {
      const keys = [];
      let median = 0;
      for (let first = 0; first < K.num_keys; first += K.keys_per_learn) {
        const a = await this.call(enc.learnStatus(first));
        if (a.type === 'ack' && a.status === K.status_names.indexOf('UnknownCommand')) return null;
        if (a.type !== 'learn_status') throw new Error(a.type === 'ack' ? 'board refused: ' + statusName(a.status) : 'unexpected answer');
        keys.push(...a.keys);
        median = a.median;
        if (between) await between();
      }
      return { keys, median };
    }
    // The steno slot's depth-stroke flag, Plover HID mode (`modes[plover]`) and crack assist levels (one per
    // K.crack.names pair, 0 off), or null when the firmware does not know the request (older firmware answers a refusal).
    async plover() {
      const slot = K.slot_names.indexOf('steno');
      const a = await this.call(enc.getStroke(slot));
      if (a.type === 'stroke') return { slot, enabled: a.enabled, mode: K.plover.modes[a.plover], crack: a.crack };
      if (a.type === 'ack') return null;
      throw new Error('unexpected answer ' + a.type);
    }
    // The active slot number (one request, no side effects).
    async activeSlot() {
      const pi = await this.call(enc.profileInfo());
      if (pi.type !== 'profile_info') throw new Error('board refused: ' + (pi.type === 'ack' ? statusName(pi.status) : 'unexpected answer'));
      return pi.active;
    }
    // Which layers are on now in `slot` (bit l = layer l; 0 when the slot is not the active one) and their priorities.
    async layers(slot) {
      const a = await this.call(enc.getLayers(slot));
      if (a.type !== 'layers') throw new Error('board refused: ' + (a.type === 'ack' ? statusName(a.status) : 'unexpected answer'));
      return a;
    }
    // One layer of a slot's keymap: K.num_keys actions as [kind, a, b, c].
    async keymapLayer(slot, layer, between) {
      const out = [];
      for (let first = 0; first < K.num_keys; first += K.actions_per_report) {
        const a = await this.call(enc.getKeymap(slot, layer, first));
        if (a.type !== 'keymap') throw new Error('board refused: ' + (a.type === 'ack' ? statusName(a.status) : 'unexpected answer'));
        out.push(...a.actions);
        if (between) await between();
      }
      return out.slice(0, K.num_keys);
    }
    async extras(slot) {
      const a = await this.call(enc.getExtras(slot));
      if (a.type !== 'extras') throw new Error('board refused: ' + (a.type === 'ack' ? statusName(a.status) : 'unexpected answer'));
      return a;
    }
    // The active slot's name, number and every key's profile parameters (read only).
    async profile(between) {
      const pi = await this.call(enc.profileInfo());
      if (pi.type !== 'profile_info') throw new Error('board refused: ' + (pi.type === 'ack' ? statusName(pi.status) : 'unexpected answer'));
      const keys = [];
      for (let first = 0; first < pi.num_keys; first += K.keys_per_profile_read) {
        const a = await this.call(enc.getProfile(pi.active, first));
        if (a.type !== 'profile_keys') throw new Error('board refused: ' + (a.type === 'ack' ? statusName(a.status) : 'unexpected answer'));
        keys.push(...a.keys.slice(0, a.count));
        if (between) await between();
      }
      return { info: pi, keys };
    }
  }

  // ---- the steno slot's crack assist levels in words: 'off', or the pairs that have a level ("TK 42 %, ...")
  function crackText(levels) {
    if (!levels || levels.every((l) => l === 0)) return 'off';
    return levels.map((l, i) => (l ? K.crack.names[i] + ' ' + l + ' %' : null)).filter(Boolean).join(', ') +
      ' of the short key\'s actuation' + (levels.includes(0) ? ', the other pairs off' : '');
  }

  // ---- the analog WASD map in words, as `lykboard-calib wasd get` says it: 'racing (W=RT A=LX- S=LT D=LX+)'
  function wasdMapText(map) {
    const m = K.wasd_map;
    const p = m.presets.find((x) => x.map === (map & 255));
    const keys = m.letters.map((l, k) => {
      const t = (map >> (2 * k)) & 3;
      return l + '=' + (t === 0 ? m.stick_names[k] : m.targets[t]);
    });
    return (p ? p.name : 'custom') + ' (' + keys.join(' ') + ')';
  }

  // ---- what to say about one key's calibration (`format_status` in the CLI)
  function keyCal(k) {
    // no switch fitted (protocol 10, flags2): a fixed calibration that reads depth 0 without a magnet, never learned
    const noSwitch = ((k.flags2 || 0) & K.flag2.NO_SWITCH) !== 0;
    const cal = (k.flags & K.flag.CALIBRATED) !== 0 && !noSwitch;
    const disabled = (k.flags & K.flag.DISABLED) !== 0;
    const learned = !cal && !disabled && !noSwitch && (k.flags & K.flag.LEARNED) !== 0;
    const out = { calibrated: cal, learned, disabled, noSwitch, pressed: (k.flags & K.flag.PRESSED) !== 0, conf: (k.flags >> 6) & 3, notes: [] };
    if (disabled) return out;
    if (noSwitch) { out.span = Math.abs(k.rest - k.bottom); return out; }
    if (learned) { out.span = Math.abs(k.rest - k.bottom); out.notes.push('learned'); return out; }
    if (!cal) { out.notes.push('uncalibrated'); return out; }
    out.span = Math.abs(k.rest - k.bottom);
    out.margin = k.bottom >= k.rest ? K.adc_max - k.bottom : k.bottom;
    if (k.flags & K.flag.CLIPPING) out.notes.push('clipping');
    if (k.flags & K.flag.NOISY) out.notes.push('noisy');
    if (k.noise_bottom === 0) out.notes.push('held-noise-unmeasured');
    else if (k.noise_bottom * 1000 > out.span * K.held_noisy_pm) out.notes.push('held-noise-large');
    return out;
  }

  // ---- the range learner (`LearnStatus`), in the words and numbers of `lykboard-calib learn`
  const MISFIT = 'calibration no longer fits';
  function learnState(e) {
    const s = K.learn_state;
    const name = Object.keys(s).find((n) => s[n] === e.state);
    return name ? name.replace('_', ' ') : 'unknown';
  }
  // The state as one line: what the learner says, plus what is wrong with it.
  function learnWords(e) {
    const out = [learnState(e)];
    if (e.state !== K.learn_state.disabled && !e.settled) out.push('held at plug-in?');
    else if (e.misfit) out.push(MISFIT);
    return out.join(', ');
  }
  // Depth in thousandths of travel to hundredths of a millimetre (settings::travel_mm100), and as text.
  const travelMm100 = (pm) => Math.floor((pm * K.travel_mm100 + Math.floor(K.travel_full / 2)) / K.travel_full);
  const mmText = (mm100) => Math.floor(mm100 / 100) + '.' + String(mm100 % 100).padStart(2, '0');
  // A noise in LSB as travel over a range of `span` LSB; '' when the range is not known.
  const noiseMm = (lsb, span) => (span ? mmText(travelMm100(Math.min(K.travel_full, Math.floor(lsb * K.travel_full / span)))) : '');
  const springMm = (v) => Math.floor(v * K.travel_mm100 / 100);
  // How far down a key is now in mm, null when it has no depth (as `meter`).
  const travelNow = (k) => (meter(k) === null ? null : mmText(travelMm100(Math.min(K.travel_full, k.distance))));
  // The rows of a key's details: [label, text]. k: its KeyStatus, e: its learn entry.
  function learnRows(k, e) {
    const s = K.learn_state;
    const rows = [['state', learnWords(e) + (e.misfit && e.settled ? ': deep presses did not type; calibrate or wipe it' : '')]];
    if (e.state === s.disabled) return rows;
    const now = travelNow(k);
    rows.push(['travel now', now === null ? 'no depth yet' : now + ' mm of ' + mmText(K.travel_mm100) + ' mm']);
    const bottom = e.way === 0 ? '-' : e.way === 1 ? e.rest + e.span : Math.max(0, e.rest - e.span);
    rows.push(['range', 'rest ' + e.rest + ', bottom ' + bottom + ', span ' + e.span + ' LSB' +
      (e.state === s.no_switch ? '' : ' (own estimate ' + e.estimate + ')')]);
    if (e.state === s.no_switch) return rows;
    const noise = (v) => (v === 0 ? 'not measured yet' : (v >= 255 ? '255 or more' : v) + ' LSB peak to peak' +
      (noiseMm(v, e.span) ? ' = ' + noiseMm(v, e.span) + ' mm' : ''));
    rows.push(['rest noise', noise(e.rest_noise)], ['held-down noise', noise(e.bottom_noise)],
      ['spring speed', e.spring === 0 ? 'not timed yet' : springMm(e.spring) + ' mm/s'],
      ['presses since plug-in', String(e.presses)]);
    return rows;
  }
  // One line over all keys: how many are in each state, and which calibrations no longer fit.
  function learnSummary(keys, median, name) {
    const count = (st) => keys.filter((e) => e.state === st).length;
    const parts = Object.values(K.learn_state).map((st) => [count(st), learnState({ state: st })])
      .filter((p) => p[0] > 0).sort((a, b) => b[0] - a[0] || a[1].localeCompare(b[1])).map((p) => p[0] + ' ' + p[1]);
    let t = 'Learning: ' + parts.join(', ') + (median ? ' (typical range ' + median + ' LSB).' : '.');
    const bad = keys.map((e, i) => (e.misfit && e.settled ? name(i) : null)).filter((x) => x !== null);
    if (bad.length) t += ' Calibration no longer fits: ' + bad.join(', ') + ' (calibrate or wipe).';
    return t;
  }
  // Request::CalWipe: `key` (null: every key) goes back to learning, stored at once.
  async function wipe(board, key) {
    const a = await board.call(enc.calWipe(key));
    if (a.type !== 'ack') throw new Error('unexpected answer ' + a.type);
    if (a.status === 0) return;
    if (a.status === K.status_names.indexOf('UnknownCommand')) throw new Error('this firmware cannot wipe a calibration: update it');
    if (a.status === K.status_names.indexOf('FlashError')) throw new Error('the board could not store the wipe (FlashError): it may come back after a replug');
    throw new Error('the board refused: ' + statusName(a.status));
  }

  // "Wipe all keys" never takes a "no switch" mark off (a bare sensor without it reads as a key again). The firmware's
  // CalWipe for all keys erases the marks, so with any mark set the keys are wiped one by one: not the marked ones, nor
  // the disabled ones (no working sensor; one wiped by name would be live again until the next plug-in).
  function wipeTargets(statuses) {
    const marked = [], disabled = [], keys = [];
    statuses.forEach((k, i) => {
      const c = keyCal(k);
      (c.noSwitch ? marked : c.disabled ? disabled : keys).push(i);
    });
    // no mark to lose: the one all-keys request (a single flash write), which the board handles for disabled keys itself
    return marked.length ? { all: false, keys, marked, disabled } : { all: true, keys: statuses.map((_, i) => i), marked, disabled: [] };
  }
  // The marks are read again right before, so one set since the question was asked stays. progress(done, total)
  async function wipeSwitched(board, progress) {
    const t = wipeTargets(await board.statuses());
    if (t.all) { await wipe(board, null); return t; }
    for (let n = 0; n < t.keys.length; n++) {
      if (progress) progress(n, t.keys.length);
      try { await wipe(board, t.keys[n]); } catch (e) {
        throw new Error(n + ' of ' + t.keys.length + ' keys wiped, then: ' + (e.message || e));
      }
    }
    return t;
  }

  // How a key is drawn on the map. Calibrated or not, clean or with notes, a key looks the same (the notes are words in
  // its details and in the table); the classes only say what is happening to it now. mode: 'progress' (calibrating,
  // `done` says the key has registered) or anything else with `c` = keyCal (null: nothing read yet).
  // mark: the small sign inside the cap.
  // A key with no switch fitted is dim in every mode (it has no depth to show, and the calibration does not wait for it).
  function keyLook(mode, c, done, alt, selected) {
    let cls = 'key', mark = '';
    if (mode === 'progress') {
      if (done) { cls += ' done'; mark = '\u2713'; }
      else if (c && c.noSwitch) cls += ' noswitch';
    } else if (c) {
      if (c.disabled) { cls += ' off'; mark = '\u00d7'; }
      else if (c.noSwitch) cls += ' noswitch';
      else if (c.learned) cls += ' learned';
      if (mode === 'live' && c.pressed) cls += ' held';
    }
    if (alt) cls += ' alt';
    if (selected) cls += ' sel';
    return { cls, mark };
  }

  // What is worth saying about a calibrated key's notes, in words ('' when there is nothing).
  const NOTE_TEXT = {
    clipping: 'The sensor reaches the end of its range near the bottom (clipping).',
    noisy: 'Its reading at rest is noisy.',
    'held-noise-unmeasured': 'Its noise while held down was not measured: lean on it for a second the next time you calibrate.',
    'held-noise-large': 'Its reading moves a lot while held down.',
  };
  const noteText = (notes) => notes.map((n) => NOTE_TEXT[n]).filter(Boolean).join(' ');

  // ---- the calibration, as the CLI runs it (spring speeds, an optional last step there, are not part of it here)
  // What to do in the press phase with `left` keys missing and no new one for `idleMs`.
  function pressWait(left, idleMs) {
    if (left <= K.max_skipped && idleMs >= K.skip_after_s * 1000) return 'save_without';
    if (idleMs >= K.give_up_after_s * 1000) return 'give_up';
    return 'wait';
  }

  // What a partial save kept, in the CLI's words (`kept_text`). k: { rest, bottom } key counts.
  function keptText(k) {
    if (k.rest === 0) return 'nothing saved (no key finished its press, and keys still learning have no stored rest); every key keeps what it had';
    let s = 'rest for ' + k.rest + ' keys, bottom for ' + k.bottom + '; the rest keep their old calibration';
    if (k.rest < K.num_keys) s += ' (keys still learning keep learning)';
    return s;
  }

  // The partial save (CalSaveDone): ends the run and keeps what finished: every key's rest once the hands-off phase is
  // done, the bottom of each key pressed and leant on; every other key keeps its calibration. Answer detail: rest count << 8 | bottoms.
  async function keepMeasured(board) {
    const a = await board.call(enc.calSaveDone());
    if (a.type !== 'ack') throw new Error('keeping what was measured failed: unexpected answer');
    if (a.status !== 0) throw new Error('keeping what was measured failed: ' + statusName(a.status));
    return { rest: a.detail >> 8, bottom: a.detail & 255 };
  }

  // io: { sleep(ms), now(), log(step, text), progress(p), cancelled() }
  // The steps after the rest command was accepted. Cancel before the rest phase has finished throws (`calibrate` aborts
  // the board, nothing is saved); from then on Cancel is a partial save, as is giving up ({ kept, left }).
  async function measure(board, io) {
    // keys with no switch fitted never register: not waited for (the board keeps their entry), as in the CLI
    const skip = io.skip || [];
    for (;;) {
      if (io.cancelled()) throw new Error('cancelled');
      const p = await board.progress();
      if (p.phase === K.phase.RestDone) break;
      if (p.phase !== K.phase.Rest) throw new Error('calibration left the rest phase (phase ' + p.phase + ')');
      io.progress(p);
      await io.sleep(200);
    }
    if (io.cancelled()) return { kept: await keepMeasured(board) };
    io.log('press', 'Press every key to the bottom, one at a time (any order), and lean on it with your finger for about a second.');
    await board.expectOk(enc.calPress());
    let shown = -1;
    let lastNew = io.now();
    let partial;
    for (;;) {
      if (io.cancelled()) return { kept: await keepMeasured(board) };
      const p = await board.progress();
      if (p.phase !== K.phase.Press) throw new Error('calibration stopped (phase ' + p.phase + '); run it again');
      io.progress(p);
      const left = [];
      for (let k = 0; k < K.num_keys; k++) if (!p.done.includes(k) && !skip.includes(k)) left.push(k);
      if (left.length !== shown) {
        shown = left.length;
        lastNew = io.now();
        if (left.length === 0) {
          // A key counts as done as soon as it is pressed far enough: the last one gets the same time to reach the
          // bottom and be leant on as the others had (its bottom and held-down noise), as in the CLI.
          io.log('lean', 'All keys registered. Keep leaning on the last one for a moment...');
          const until = io.now() + K.last_key_lean_ms;
          while (io.now() < until) {
            if (io.cancelled()) return { kept: await keepMeasured(board) };
            await io.sleep(100);
          }
          partial = false;
          break;
        }
      }
      const w = pressWait(left.length, io.now() - lastNew);
      if (w === 'wait') await io.sleep(100);
      else if (w === 'save_without') { partial = true; break; }
      else return { kept: await keepMeasured(board), left };
    }
    const a = await board.call(enc.calSave(partial));
    if (a.type !== 'ack') throw new Error('saving failed: unexpected answer');
    if (a.status === K.status_names.indexOf('KeysMissing')) {
      throw new Error('board says key ' + a.detail + ' was not pressed far enough');
    }
    if (a.status !== 0) throw new Error('saving failed: ' + statusName(a.status));
    return { partial };
  }

  async function calibrate(board, io) {
    const info = await board.info();
    if (info.table_hash !== K.table_hash) {
      throw new Error("the board's key table differs from this page's; rebuild both from the same checkout");
    }
    io.log('rest', 'Take your hands off the board. Measuring rest levels in ' + K.rest_wait_s + ' s...');
    let r;
    try {
      // The countdown can be cancelled too: it sleeps in short steps, and the board is told to stop at once.
      for (let t = 0; t < K.rest_wait_s * 1000; t += 100) {
        if (io.cancelled()) throw new Error('cancelled');
        await io.sleep(100);
      }
      if (io.cancelled()) throw new Error('cancelled');
      await board.expectOk(enc.calRest());
      r = await measure(board, io);
    } catch (e) {
      try { await board.call(enc.calAbort()); } catch (_) { /* the board may be gone */ }
      throw e;
    }
    const statuses = await board.statuses();
    const disabled = [];
    statuses.forEach((k, i) => { if (k.flags & K.flag.DISABLED) disabled.push(i); });
    // kept: { rest, bottom } when the run ended early (Cancel, or `left` keys never registered) and kept what it measured
    return { statuses, disabled, partial: !!r.partial, kept: r.kept || null, left: r.left || null };
  }

  // ---- keys with no switch fitted (protocol 10). on: mark them (the fixed calibration K.no_switch, stored), off: back
  // to learning. Resolves { changed } (keys that changed), or { refused: key } when the board refuses a key that reads
  // near or past the fixed rest (it would read pressed; `force` marks it anyway). Other refusals throw.
  const noSwitchSupported = (info) => !!info && info.protocol >= 10;
  // restMv: the fixed rest (default K.no_switch.rest_mv), e.g. noSwitchRestBelow's for a key the default does not fit.
  async function setNoSwitch(board, keyList, on, force, restMv) {
    const a = await board.call(enc.calNoSwitch(keyList, !on, !!force, restMv || K.no_switch.rest_mv, K.no_switch.bottom_mv));
    if (a.type !== 'ack') throw new Error('unexpected answer ' + a.type);
    if (a.status === 0) return { changed: a.detail };
    if (a.status === K.status_names.indexOf('BadKey') && on) return { refused: a.detail };
    if (a.status === K.status_names.indexOf('UnknownCommand')) throw new Error('this firmware has no "no switch" setting (protocol 10): update it');
    if (a.status === K.status_names.indexOf('WrongPhase')) throw new Error('a calibration is running: finish it first');
    throw new Error('the board refused: ' + statusName(a.status));
  }

  // A lower fixed rest (mV, a multiple of 50) for a key the default refused: 100 mV below what it reads now (raw counts,
  // taken at a nominal 3.3 V: the page does not know the measured 3V3A, and 100 mV leaves room for the difference),
  // as `calib::no_switch_rest_below`; null when that comes within 300 mV of the bottom or is no lower than the default.
  function noSwitchRestBelow(raw) {
    const mv = Math.floor(raw * 3300 / K.adc_max);
    if (mv < 100) return null;
    const r = Math.floor((mv - 100) / 50) * 50;
    return r >= K.no_switch.bottom_mv + 300 && r < K.no_switch.rest_mv ? r : null;
  }

  // ---- the meter on a key: how far down it is, 0..1, or null when there is nothing to show.
  // `distance` is the board's own calibrated depth (0 = rest, travel_full = bottom, from the key's calibrated rest and
  // bottom), the number the depth stream and the actuation points use. A key with no calibration but a learned travel
  // (flag LEARNED: measured against the deepest press since plug-in, used for actuation) reports the same `distance`.
  // A key still learning (no travel yet), a disabled one or one with no switch shows nothing. Below METER_FLOOR the key counts as at rest (sensor noise does not draw).
  const METER_FLOOR = 0.01;
  function meter(k) {
    const c = keyCal(k);
    if (c.disabled || c.noSwitch || !(c.calibrated || c.learned)) return null;
    const f = Math.min(1, Math.max(0, k.distance / K.travel_full));
    return f < METER_FLOOR ? 0 : f;
  }

  // ---- dry mode: the board runs as usual (layers, Fn, mod-taps, profiles, LEDs, depth) but sends nothing to the computer.
  // Only a key typed into the page turns it on (never load or focus), and leaving the page turns it off; on the board Esc
  // x3 or Fn x5 ends it even if this page hangs. The board ends it by itself dry_timeout_ms after the last beat (and on a USB reset), so a
  // page that dies cannot leave the keyboard mute. RAM only: nothing is saved, no key mode changes.
  // timers: { setInterval(fn, ms), clearInterval(id) }, so a test can drive the clock.
  const DRY_BEAT_MS = Math.floor(K.dry_timeout_ms / 3);
  class DryMode {
    constructor(board, timers, onChange) {
      this.board = board;
      this.timers = timers;
      this.onChange = onChange || (() => {});
      this.state = 'off'; // off, starting, on
      this.left = null; // why the board ended dry on its own: 'gesture' (Esc x3 / Fn x5) or 'board'
      this.error = null; // the last beat failed: the board types again within dry_timeout_ms
      this.timer = null;
      this.beating = false;
      this.gen = 0; // bumped on every leave: an answer of an older turn is ignored
    }
    emit() { this.onChange(this); }
    async ask(mode) {
      const a = await this.board.call(enc.dry(mode));
      if (a.type !== 'ack' || a.status !== 0) {
        if (a.type === 'ack' && a.status === K.status_names.indexOf('BadArgument')) {
          throw new Error('this firmware has no on-board escape: flash the current firmware');
        }
        throw new Error('board refused dry mode: ' + (a.type === 'ack' ? statusName(a.status) : 'unexpected answer'));
      }
      return a.detail;
    }
    // Only for a key the user just typed into the page (`deliberateKey`): nothing else turns dry on.
    async arm() {
      if (this.state !== 'off') return;
      const turn = ++this.gen;
      this.state = 'starting'; this.left = null; this.error = null;
      this.emit();
      try {
        const d = await this.ask(K.dry_mode.on_typed);
        if (turn !== this.gen) { this.sendOff(); return; } // left while it was starting
        if (!(d & K.dry_detail.on)) throw new Error('the board did not turn dry on');
      } catch (e) {
        if (turn !== this.gen) return;
        this.state = 'off'; this.emit();
        throw e;
      }
      this.state = 'on';
      this.timer = this.timers.setInterval(() => this.beat(), DRY_BEAT_MS);
      this.emit();
    }
    async beat() {
      if (this.beating || this.state !== 'on') return;
      this.beating = true;
      const turn = this.gen;
      try {
        const d = await this.ask(K.dry_mode.beat);
        if (turn === this.gen) {
          this.error = null;
          if (!(d & K.dry_detail.on)) {
            this.gen++; this.clear(); this.state = 'off';
            this.left = d & K.dry_detail.escaped ? 'gesture' : 'board';
          }
          this.emit();
        }
      } catch (e) {
        if (turn === this.gen) { this.error = e; this.emit(); }
      } finally { this.beating = false; }
    }
    clear() { if (this.timer !== null) { this.timers.clearInterval(this.timer); this.timer = null; } }
    // Sent at once, past the request queue, and no answer is waited for.
    sendOff() {
      try { Promise.resolve(this.board.t.send(enc.dry(K.dry_mode.off))).catch(() => {}); } catch (_) { /* gone */ }
    }
    // Blur, hidden, pagehide, Disconnect: the keyboard types again now.
    drop() {
      if (this.state === 'off') return;
      this.gen++; this.clear(); this.state = 'off';
      this.sendOff();
      this.emit();
    }
    // The board is gone: nothing can be sent.
    abandon() { this.gen++; this.clear(); this.state = 'off'; }
  }

  // ---- the key that turns dry on: typed into the page on purpose. Not a modifier or a shortcut (that is how one
  // switches windows: Alt, Tab, Super), not Esc (pressing it again after Esc x3 must not go dry), not a held key
  // repeating, not Space or Enter working a button, nothing a script made.
  const TYPING_KEYS = ['Enter', 'Backspace', 'Delete', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight'];
  function deliberateKey(ev) {
    if (ev.isTrusted === false || ev.repeat || ev.ctrlKey || ev.altKey || ev.metaKey) return false;
    const printable = typeof ev.key === 'string' && Array.from(ev.key).length === 1;
    if (!printable && !TYPING_KEYS.includes(ev.key)) return false;
    const tag = ev.target && ev.target.tagName;
    if ((ev.key === ' ' || ev.key === 'Enter') && ['BUTTON', 'INPUT', 'SELECT', 'TEXTAREA', 'A'].includes(tag)) return false;
    return true;
  }


  // ---- what a key does on the layers that are on now (the legend on the key map)
  // Every action the board can put on a key has a readable legend: never a hex code, a number standing for itself, an
  // internal name or a key position. check-webhid.js checks that over every layer of the default keymaps.
  // USAGE: keyboard page usage -> [big line, small line, full text]; small and full are optional.
  const USAGE = {};
  const usage = (u, main, sub, label) => { USAGE[u] = [main, sub || '', label || (sub ? main + ' ' + sub : main)]; };
  'abcdefghijklmnopqrstuvwxyz'.split('').forEach((c, i) => usage(4 + i, c));
  '1234567890'.split('').forEach((c, i) => usage(0x1e + i, c));
  [[0x28, 'Enter'], [0x29, 'Esc'], [0x2a, 'Bksp', '', 'Backspace'], [0x2b, 'Tab'], [0x2c, 'Space'], [0x2d, '-'], [0x2e, '='],
    [0x2f, '['], [0x30, ']'], [0x31, '\\'], [0x32, '#', 'ISO', '# (ISO key)'], [0x33, ';'], [0x34, "'"], [0x35, '`'], [0x36, ','],
    [0x37, '.'], [0x38, '/'], [0x39, 'Caps', 'Lock'], [0x46, 'Print', 'screen'], [0x47, 'Scroll', 'Lock'], [0x48, 'Pause'],
    [0x49, 'Insert'], [0x4a, 'Home'], [0x4b, 'PgUp', '', 'Page up'], [0x4c, 'Del', '', 'Delete'], [0x4d, 'End'],
    [0x4e, 'PgDn', '', 'Page down'], [0x4f, '→', '', 'Right arrow'], [0x50, '←', '', 'Left arrow'],
    [0x51, '↓', '', 'Down arrow'], [0x52, '↑', '', 'Up arrow'], [0x53, 'Num', 'Lock'], [0x54, '/', 'numpad'],
    [0x55, '*', 'numpad'], [0x56, '−', 'numpad', 'Minus (numpad)'], [0x57, '+', 'numpad'], [0x58, 'Enter', 'numpad'],
    [0x63, '.', 'numpad'], [0x64, '\\', 'ISO', '\\ (ISO key)'], [0x65, 'Menu'], [0x66, 'Power'], [0x67, '=', 'numpad'],
    [0x74, 'Run'], [0x75, 'Help'], [0x76, 'Menu'], [0x77, 'Select'], [0x78, 'Stop'], [0x79, 'Again'], [0x7a, 'Undo'],
    [0x7b, 'Cut'], [0x7c, 'Copy'], [0x7d, 'Paste'], [0x7e, 'Find'], [0x7f, 'Mute'], [0x80, 'Vol+'], [0x81, 'Vol−'],
    [0x85, ',', 'numpad'],
    [0xe0, 'Ctrl'], [0xe1, 'Shift'], [0xe2, 'Alt'], [0xe3, 'Super'], [0xe4, 'Ctrl', 'right', 'Right Ctrl'],
    [0xe5, 'Shift', 'right', 'Right Shift'], [0xe6, 'AltGr', '', 'Right Alt (AltGr)'], [0xe7, 'Super', 'right', 'Right Super'],
  ].forEach((x) => usage(...x));
  for (let i = 0; i < 12; i++) { usage(0x3a + i, 'F' + (i + 1)); usage(0x68 + i, 'F' + (i + 13)); }
  '1234567890'.split('').forEach((c, i) => usage(0x59 + i, c, 'numpad'));
  for (let i = 0; i < 9; i++) { usage(0x87 + i, 'Intl', 'key', 'International key'); usage(0x90 + i, 'Lang', 'key', 'Language key'); }
  const CONSUMER = {
    0x30: ['Power'], 0x32: ['Sleep'], 0x6f: ['Bright+', 'screen'], 0x70: ['Bright−', 'screen'],
    0xb0: ['Play'], 0xb1: ['Pause'], 0xb2: ['Record'], 0xb3: ['Fast', 'forward'], 0xb4: ['Rewind'], 0xb5: ['Next', 'track'],
    0xb6: ['Prev', 'track'], 0xb7: ['Stop'], 0xb8: ['Eject'], 0xb9: ['Shuffle'], 0xbc: ['Repeat'], 0xcd: ['Play', 'Pause', 'Play/Pause'],
    0xe2: ['Mute'], 0xe9: ['Vol+'], 0xea: ['Vol−'], 0x183: ['Media', 'player'], 0x18a: ['Mail'], 0x18f: ['Task', 'manager'],
    0x192: ['Calc', '', 'Calculator'], 0x194: ['Files'], 0x196: ['Browser'], 0x19e: ['Lock', 'screen'],
    0x221: ['Search', 'web'], 0x223: ['Web', 'home', 'Browser home'], 0x224: ['Back', 'web', 'Browser back'],
    0x225: ['Forward', 'web', 'Browser forward'], 0x227: ['Reload'], 0x22a: ['Book', 'marks', 'Bookmarks'],
    0x22d: ['Zoom in'], 0x22e: ['Zoom out'],
  };
  const part = (main, sub, label) => ({ main, sub: sub || '', label: label || (sub ? main + ' ' + sub : main) });
  // The layers and profiles as they are written on the page (the firmware's names are internal).
  const LAYER_TEXT = { base: 'Base', fn: 'Fn', mouse: 'Mouse', nav: 'Nav', nohrm: 'No mods', cmd: 'Command' };
  const layerName = (l) => LAYER_TEXT[K.layer_names[l]] || 'Layer';
  const SLOT_TEXT = { gaming: 'Gaming', typing: 'Typing', steno: 'Steno', raw: 'Raw' };
  const slotName = (s) => SLOT_TEXT[K.slot_names[s]] || 'Profile';
  const usagePart = (u) => {
    // a mod-tap's hold may name a layer instead of a key
    if (u >= K.layer_hold) return part(layerName(u - K.layer_hold));
    const x = USAGE[u];
    return x ? { main: x[0], sub: x[1], label: x[2] } : part('Other', 'key', 'A key without a name here');
  };
  // Mouse codes: 0-3 pointer, 4-5 wheel, 6-7 sideways wheel, 0x10 + n button n.
  const MOUSE = [['Mouse ←'], ['Mouse →'], ['Mouse ↑'], ['Mouse ↓'], ['Wheel ↑'], ['Wheel ↓'], ['Wheel ←'], ['Wheel →']];
  const BUTTONS = [['Click L', '', 'Left click'], ['Click R', '', 'Right click'], ['Click M', '', 'Middle click'],
    ['Mouse', 'back', 'Mouse back button'], ['Mouse', 'forward', 'Mouse forward button']];
  // Knob codes (knob::codes): keys whose repeat speed follows how deep they are pressed.
  const KNOB = [['Vol+'], ['Vol−'], ['Bright+', 'screen'], ['Bright−', 'screen'], ['Scroll ↑'], ['Scroll ↓'],
    ['Scroll →'], ['Scroll ←'], ['↑', '', 'Up arrow'], ['↓', '', 'Down arrow'], ['→', '', 'Right arrow'],
    ['←', '', 'Left arrow'], ['LED+', 'brighter', 'LED brighter'], ['LED−', 'dimmer', 'LED dimmer']];
  // Led codes (keymap::led).
  const LED = [['LED', 'on/off', 'LEDs on/off'], ['LED+', 'brighter', 'LED brighter'], ['LED−', 'dimmer', 'LED dimmer'],
    ['LED', 'mode', 'Next LED mode'], ['LED', 'depth', 'LED depth view']];
  // Command ids the default command and nav layers send. What an id does is decided on the computer (keymux), so the
  // legend names the command by the key it sits on by default.
  const CMD_KEYS = ['Bksp', 'Space', 'Bksp', ...'ABCDEFGHIJKLMNOPQRSTUVWXYZ', ...'1234567890'];
  const MODS = ['Ctrl', 'Shift', 'Alt', 'Super'];
  const table = (t, i, other) => (t[i] ? part(...t[i]) : part(other));

  // One action [kind, a, b, c] as { main, sub, label }: the big line on the cap, the small one ('' for none) and the
  // full text (tooltip and key details).
  function actionPart(a) {
    const k = K.action_kind;
    switch (a[0]) {
      case k.TRANSPARENT: return part('');
      case k.NO_OP: return part('—', '', 'Does nothing');
      case k.KEY: return usagePart(a[1]);
      case k.SOCD: {
        const p = usagePart(a[1]);
        return { ...p, label: p.label + ' (against ' + usagePart(a[2]).label + ', the one pressed last wins)' };
      }
      case k.KEY_MODS: {
        const mods = MODS.filter((_, i) => a[2] & (0x11 << i)).join('+');
        const p = usagePart(a[1]);
        return part(p.main, mods, mods ? mods + '+' + p.label : p.label);
      }
      case k.CONSUMER: return table(CONSUMER, a[1] | (a[2] << 8), 'Media key');
      case k.FN: return part('Fn', '', 'Fn (hold)');
      case k.MOUSE_LAYER: return part('Mouse', 'hold', 'Mouse layer (hold)');
      case k.BOOTLOADER: return part('Boot', 'loader', 'Bootloader (for flashing)');
      case k.TOGGLE_WASD: return part('WASD', 'stick', 'WASD mode: off, analog stick, Rocket League (one step a press)');
      case k.MOUSE: return a[1] > 0x10 ? table(BUTTONS, a[1] - 0x11, 'Mouse button') : table(MOUSE, a[1], 'Mouse');
      case k.MO: return part(layerName(a[1]), 'hold', layerName(a[1]) + ' layer (hold)');
      case k.TG: return part(layerName(a[1]), 'toggle', layerName(a[1]) + ' layer (toggle)');
      case k.TO: return part(layerName(a[1]), 'go to', 'Go to the ' + layerName(a[1]) + ' layer');
      case k.MOD_TAP: {
        const t = usagePart(a[1]), h = usagePart(a[2]);
        return part(t.main, h.main, t.label + ' (tap), ' + h.label + ' (hold)');
      }
      case k.TAP_DANCE: {
        const v = a[1] | (a[2] << 8) | (a[3] << 16);
        const one = (p) => {
          const kd = p >> 8, arg = p & 255;
          if (kd === 0) return usagePart(arg).main;
          if (kd === 4) return 'one-shot ' + usagePart(arg).main;
          return ['', 'hold', 'toggle', 'go to'][kd] + ' ' + layerName(arg);
        };
        const first = one(v & 0xfff), second = one(v >> 12);
        return part(first, '2× ' + second, first + ', twice: ' + second);
      }
      case k.ONE_SHOT: { const p = usagePart(a[1]); return part(p.main, 'one-shot', p.label + ' (one-shot)'); }
      case k.CMD: {
        const key = CMD_KEYS[(a[1] | (a[2] << 8)) - 1];
        return key ? part('PC cmd', key, 'Command "' + key + '" for the computer (keymux runs what you map to it)')
          : part('PC cmd', 'custom', 'A command of your own for the computer (keymux)');
      }
      case k.PROFILE: {
        const name = slotName(a[1]);
        if (K.slot_names[a[1]] === 'typing') {
          if (!a[2]) return part(name, 'profile', 'Typing profile (Gaming while game mode is on)');
          const plain = K.layer_names[a[2]] === 'nohrm';
          return part(name, plain ? 'no mods' : layerName(a[2]), name + ' profile, ' + (plain ? 'without home-row mods' : 'with the ' + layerName(a[2]) + ' layer'));
        }
        return part(name, 'profile', name + ' profile');
      }
      case k.GAME_MODE: return part('Game', 'mode', 'Game mode on/off (also leaves a running game\'s game mode)');
      case k.LED: return table(LED, a[1], 'LED');
      case k.KNOB: return table(KNOB, a[1], 'Analog key');
      default: return part('Other', '', 'An action this page does not know');
    }
  }
  const actionLabel = (a) => actionPart(a).label;
  const actionLegend = (a) => { const p = actionPart(a); return { main: p.main, sub: p.sub }; };

  // A steno key's sound in the usual notation (K.steno_keys: the board's own stroke map, by key; '' is no steno key).
  const STENO_WHAT = { '#': 'number key', '*': 'star', '+': 'join key', 'ə': 'schwa vowel' };
  const stenoLegend = (s) => ({ label: 'Steno ' + s + (STENO_WHAT[s] ? ' (' + STENO_WHAT[s] + ')' : ''), layer: 0, main: s, sub: '' });
  // ---- fitting a legend to its cap: an estimate of the text width (an average glyph is GLYPH_EM of the font size, wide
  // enough for the widest letters), the largest size that fits (at most `base`, at least `min`), and when even the minimum
  // is too wide the text is cut with an ellipsis. Full text stays in the tooltip.
  const GLYPH_EM = 0.62, CAP_FILL = 0.88;
  const textWidth = (text, size) => Array.from(text).length * size * GLYPH_EM;
  function fitLegend(text, capW, base, min) {
    const room = capW * CAP_FILL;
    const chars = Array.from(text);
    let size = Math.min(base, room / (Math.max(1, chars.length) * GLYPH_EM));
    if (size >= min) return { text, size: Math.round(size * 100) / 100 };
    const keep = Math.max(1, Math.floor(room / (min * GLYPH_EM)));
    return { text: chars.length <= keep ? text : chars.slice(0, keep - 1).join('') + '\u2026', size: min };
  }
  // Per key the action that wins on the layers that are on now (`on` bit mask), highest priority first, a later layer on
  // top at equal priority (the board's rule: the newest layer wins; the page cannot see the order, so the higher number).
  // maps[layer][key] = [kind, a, b, c], null while a layer is not read yet. Returns [{ label, layer, main, sub }] per key.
  // The same rule in every slot; in steno the capture is part of the base layer, so a steno key shows its sound unless
  // a layer above binds it (`keyengine::layers::resolve` on the board).
  function resolveLegend(maps, on, priority, slot) {
    const order = [];
    for (let l = 0; l < K.num_layers; l++) if (l === 0 || (on & (1 << l))) order.push(l);
    order.sort((x, y) => (priority[y] - priority[x]) || (y - x));
    const steno = K.slot_names[slot] === 'steno';
    return Array.from({ length: K.num_keys }, (_, i) => {
      for (const l of order) {
        if (l === 0 && steno && K.steno_keys[i]) return stenoLegend(K.steno_keys[i]);
        const a = maps[l] && maps[l][i];
        if (!a || a[0] === K.action_kind.TRANSPARENT) continue;
        const { label, main, sub } = actionPart(a);
        return { label, layer: l, main, sub };
      }
      return { label: '', layer: 0, main: '', sub: '' };
    });
  }

  // ---- the selection on the key map: a click selects, the same key again deselects, another key switches,
  // Escape and the empty space deselect.
  const nextSelection = (cur, clicked) => (clicked === null || clicked === cur ? -1 : clicked);

  // ---- everything live: one loop that keeps the page's numbers current while the board is connected.
  // board: Board; io: { sleep(ms), now() }; on: callbacks { status(keys), learn({keys,median}|null),
  // layers({slot,on,priority}), keymaps(slot, maps),
  // info(i), profile(p), plover(p), extras(e: the gaming slot's, with the active slot), error(e) }. Each sweep reads every key's status, the active slot and its
  // layers; the slower things are read when their period is up (the first time at once). Stops at the first error
  // (it is reported to on.error: the board is gone or stopped answering) or when stop() is called.
  const POLL = { layers_ms: 20, learn_ms: 500, info_ms: 2000, profile_ms: 2000, plover_ms: 3000, extras_ms: 3000, keymap_ms: 6000 };
  class Poller {
    constructor(board, io, on, periods) {
      this.board = board; this.io = io; this.on = on;
      this.per = Object.assign({}, POLL, periods || {});
      this.stopped = false; this.sweeps = 0;
      this.slot = -1; this.layersSig = ''; this.layersDue = 0;
      this.due = { learn: 0, info: 0, profile: 0, plover: 0, extras: 0, keymap: 0 };
      this.maps = null; this.mapSlot = -1; this.keymapLayer = 0;
    }
    stop() { this.stopped = true; }
    isDue(what) { return this.io.now() >= this.due[what]; }
    done(what) { this.due[what] = this.io.now() + this.per[what + '_ms']; }
    // The active slot and the layers on in it. `always`: tell the page even when nothing changed.
    async readLayers(always) {
      const slot = await this.board.activeSlot();
      const ly = await this.board.layers(slot);
      if (this.stopped) return;
      this.layersDue = this.io.now() + this.per.layers_ms;
      if (slot !== this.slot) { this.slot = slot; this.due.profile = 0; }
      const sig = slot + ':' + ly.on + ':' + ly.priority.join();
      if (!always && sig === this.layersSig) return;
      this.layersSig = sig;
      this.on.layers({ slot, on: ly.on, priority: ly.priority });
    }
    async step() {
      const b = this.board, on = this.on;
      // a sweep of all keys takes long: the layers are read between its requests, so a short hold shows
      const between = async () => { if (!this.stopped && this.io.now() >= this.layersDue) await this.readLayers(false); };
      on.status(await b.statuses(between));
      if (this.stopped) return;
      await this.readLayers(true);
      if (this.stopped) return;
      const slot = this.slot;
      // what each key has learned: live, but slower than the depth
      if (this.isDue('learn')) {
        const l = await b.learn(between);
        if (this.stopped) return;
        on.learn(l); this.done('learn');
      }
      // keymaps: one layer a step, all six every keymap_ms; a new active slot starts over at once
      if (slot !== this.mapSlot) { this.maps = new Array(K.num_layers).fill(null); this.mapSlot = slot; this.keymapLayer = 0; this.due.keymap = 0; }
      if (this.keymapLayer > 0 || this.isDue('keymap')) {
        this.maps[this.keymapLayer] = await b.keymapLayer(slot, this.keymapLayer, between);
        this.keymapLayer++;
        if (this.keymapLayer >= K.num_layers) { this.keymapLayer = 0; this.done('keymap'); }
        on.keymaps(slot, this.maps.slice());
        if (this.stopped) return;
      }
      // one slow read a sweep at most, so a sweep stays short
      if (this.isDue('info')) { on.info(await b.info()); this.done('info'); }
      else if (this.isDue('profile')) { on.profile(await b.profile(between)); this.done('profile'); }
      else if (this.isDue('plover')) { on.plover(await b.plover()); this.done('plover'); }
      // the gaming profile's (slot 0) WASD: the only one that runs, while gaming is active; elsewhere W A S D type
      else if (this.isDue('extras')) { on.extras(Object.assign({ slot: 0, active: slot }, await b.extras(0))); this.done('extras'); }
    }
    async run() {
      try {
        while (!this.stopped) {
          await this.step();
          this.sweeps++;
          if (!this.stopped) await this.io.sleep(10);
        }
      } catch (e) {
        if (!this.stopped) this.on.error(e);
      }
    }
  }

  // ---- connecting by itself: a board the page was allowed before opens when the page opens, and again after an
  // unplug and replug or a reflash. hid: navigator.hid (getDevices, requestDevice, addEventListener); match(dev) says
  // whether a device is the board; attach(dev) opens it and starts everything, and rejects when that fails (retried
  // up to `retries` times, `retryMs` apart: a board that has just restarted is not ready at once).
  class Connector {
    constructor(hid, match, attach, timers, opts) {
      this.hid = hid; this.match = match; this.attachFn = attach; this.timers = timers;
      this.retryMs = (opts && opts.retryMs) || 1000;
      this.retries = (opts && opts.retries) || 5;
      this.dev = null; this.attaching = false; this.manualOff = false; this.retryTimer = null;
      this.onError = (opts && opts.onError) || (() => {});
    }
    async start() {
      this.hid.addEventListener('connect', (ev) => { if (this.match(ev.device)) this.consider(ev.device); });
      this.hid.addEventListener('disconnect', (ev) => { if (this.dev && ev.device === this.dev) this.dev = null; });
      return this.rescan();
    }
    // Looks at the boards the page may already use and opens the first one (on load, and while waiting for a board).
    async rescan() {
      const have = (await this.hid.getDevices()).filter((d) => this.match(d));
      if (have.length) await this.consider(have[0]);
      return have.length > 0;
    }
    // The page's own state says the board went away (an error from the device); allow the next connect event in.
    detached() { this.dev = null; }
    async consider(dev, force) {
      if (this.dev || this.attaching) return;
      if (this.manualOff && !force) return;
      this.attaching = true;
      try {
        for (let n = 0; ; n++) {
          try { await this.attachFn(dev); this.dev = dev; return; } catch (e) {
            this.onError(e);
            if (n + 1 >= this.retries) return;
            await new Promise((r) => { this.retryTimer = this.timers.setTimeout(r, this.retryMs); });
          }
        }
      } finally { this.attaching = false; }
    }
    // The Connect button: the first time (or after Disconnect) the browser asks which board; a board already allowed
    // is used without asking.
    async request(filters) {
      this.manualOff = false;
      const have = (await this.hid.getDevices()).filter((d) => this.match(d));
      const dev = have[0] || (await this.hid.requestDevice({ filters }))[0];
      if (!dev) return false;
      await this.consider(dev, true);
      return true;
    }
    manualDisconnect() { this.manualOff = true; this.dev = null; }
  }

  return { enc, decode, isEvent, statusName, Board, crackText, wasdMapText, learnState, learnWords, learnRows, learnSummary, travelNow, travelMm100, mmText, noiseMm, springMm, wipe, wipeTargets, wipeSwitched, keyCal, keyLook, setNoSwitch, noSwitchSupported, noSwitchRestBelow, noteText, pressWait, calibrate, keptText, meter, DryMode, deliberateKey, DRY_BEAT_MS, actionLabel, actionLegend, layerName, slotName, fitLegend, textWidth, resolveLegend, nextSelection, Poller, Connector, POLL };
}

if (typeof module !== 'undefined') module.exports = { makeLib };
