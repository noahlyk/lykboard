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
    // A slot's stroke settings: the depth-stroke flag and, in parameter byte 1, the Plover HID mode (read only here)
    getStroke: (slot) => req(C.GET_STROKE, slot),
    // Protocol 5: the host is there (answers the switch state), and the per-key modes (Request::SetKeyModes: slot, mode, bitmap)
    heartbeat: () => req(C.HOST_HEARTBEAT),
    getKeyModes: (slot) => req(C.GET_KEY_MODES, slot),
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
      case C.GET_KEY_MODES: {
        const modes = []; // 2 bits a key: 0 normal, 1 stream, 2 raw
        for (let k = 0; k < K.num_keys; k++) {
          const v = (b[3 + (k >> 2)] >> (2 * (k & 3))) & 3;
          if (v > K.key_mode.raw) return null;
          modes.push(v);
        }
        return { type: 'key_modes', slot: b[2], modes };
      }
      case C.HOST_HEARTBEAT:
        return {
          type: 'switch', active: b[2], override: (b[3] & 1) !== 0, raw_on: (b[3] & 2) !== 0,
          pending: (b[3] & 4) !== 0 ? b[4] : null, keymap_page: b[5],
        };
      case C.GET_SOCD:
        return { type: 'socd', slot: b[2], pair: b[3], key_a: b[4], key_b: b[5], mode: b[6], hysteresis: u16(b, 8) };
      case C.GET_STROKE: {
        // parameter bytes 3..18: [0] flags (bit 0 depth strokes), [1] Plover HID mode, the rest reserved zeros
        if (b[3] & ~1) return null;
        if (b[4] >= K.plover.modes.length) return null;
        for (let i = 5; i < 19; i++) if (b[i] !== 0) return null;
        return { type: 'stroke', slot: b[2], enabled: (b[3] & 1) !== 0, plover: b[4] };
      }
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
    // The steno slot's depth-stroke flag and Plover HID mode (`modes[plover]`), or null when the firmware does not know
    // the request (older firmware answers a refusal).
    async plover() {
      const slot = K.slot_names.indexOf('steno');
      const a = await this.call(enc.getStroke(slot));
      if (a.type === 'stroke') return { slot, enabled: a.enabled, mode: K.plover.modes[a.plover] };
      if (a.type === 'ack') return null;
      throw new Error('unexpected answer ' + a.type);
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
    const learned = !cal && !disabled && (k.flags & K.flag.LEARNED) !== 0;
    const out = { calibrated: cal, learned, disabled, pressed: (k.flags & K.flag.PRESSED) !== 0, notes: [] };
    if (disabled) return out;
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

  // ---- the meter on a key: how far down it is, 0..1, or null when there is nothing to show.
  // `distance` is the board's own calibrated depth (0 = rest, travel_full = bottom, from the key's calibrated rest and
  // bottom), the number the depth stream and the actuation points use. A key with no calibration but a learned travel
  // (flag LEARNED: measured against the deepest press since plug-in, used for actuation) reports the same `distance`.
  // A key still learning (no travel yet) or a disabled one shows nothing. Below METER_FLOOR the key counts as at rest (sensor noise does not draw).
  const METER_FLOOR = 0.01;
  function meter(k) {
    const c = keyCal(k);
    if (c.disabled || !(c.calibrated || c.learned)) return null;
    const f = Math.min(1, Math.max(0, k.distance / K.travel_full));
    return f < METER_FLOOR ? 0 : f;
  }

  // ---- test mode: the keyboard types nothing while the page looks at it.
  // Every key of every slot goes to `raw` (the board sends nothing for a raw key while the host's heartbeat came within
  // heartbeat_timeout_ms, and acts normally again once it stops; a key keeps the mode it went down with, so held keys change when let go). The modes
  // before are read first and put back exactly. Modes are RAM only: nothing here is saved to flash.
  // timers: { setInterval(fn, ms), clearInterval(id) }, so a test can drive the clock.
  const BEAT_MS = Math.floor(K.heartbeat_timeout_ms / 3);
  const ALL_KEYS = Array.from({ length: K.num_keys }, (_, i) => i);
  class TestMode {
    constructor(board, timers, onChange) {
      this.board = board;
      this.timers = timers;
      this.onChange = onChange || (() => {});
      this.state = 'off'; // off, starting, on, stopping
      this.active = false; // the board says the keys are with the host now
      this.error = null; // the last heartbeat failed: keys type again within the timeout
      this.prev = null; // [slot][key] mode before
      this.timer = null;
      this.beating = false;
    }
    get running() { return this.state === 'starting' || this.state === 'on'; }
    emit() { this.onChange(this); }
    async start() {
      if (this.state !== 'off') return;
      this.state = 'starting'; this.active = false; this.error = null; this.prev = null;
      this.emit();
      try {
        const prev = [];
        for (let s = 0; s < K.num_slots; s++) {
          const a = await this.board.call(enc.getKeyModes(s));
          if (a.type !== 'key_modes') throw new Error('board refused: ' + (a.type === 'ack' ? statusName(a.status) : 'unexpected answer'));
          prev.push(a.modes);
        }
        this.prev = prev;
        for (let s = 0; s < K.num_slots; s++) {
          const n = await this.board.expectOk(enc.setKeyModes(s, K.key_mode.raw, ALL_KEYS));
          if (n !== K.num_keys) throw new Error('board set ' + n + ' of ' + K.num_keys + ' keys');
        }
        await this.beat();
        this.timer = this.timers.setInterval(() => this.beat(), BEAT_MS);
        this.state = 'on';
      } catch (e) {
        try { await this.restore(); } catch (_) { /* the heartbeat timeout is the net */ }
        this.state = 'off'; this.prev = null; this.active = false;
        this.emit();
        throw e;
      }
      this.emit();
    }
    async beat() {
      if (this.beating) return;
      this.beating = true;
      try {
        const a = await this.board.call(enc.heartbeat());
        if (a.type !== 'switch') throw new Error('board refused the heartbeat: ' + (a.type === 'ack' ? statusName(a.status) : 'unexpected answer'));
        this.active = a.raw_on; this.error = null;
      } catch (e) {
        this.active = false; this.error = e;
      }
      this.beating = false;
      if (this.state !== 'stopping') this.emit();
    }
    // Resolves once the board has the keys; rejects after `ms` (a key is still held).
    async waitActive(sleep, ms) {
      for (let t = 0; ; t += 200) {
        if (this.state !== 'on') throw new Error('test mode is off');
        if (this.active) return;
        if (t >= ms) throw new Error('release all keys: test mode starts when every key is up');
        await sleep(200);
        await this.beat();
      }
    }
    // The requests that put back what start() found: per slot the keys that were normal, then those that were stream.
    // Keys that were raw before stay raw.
    restoreRequests() {
      const out = [];
      (this.prev || []).forEach((modes, s) => {
        for (const m of [K.key_mode.normal, K.key_mode.stream]) {
          const ks = ALL_KEYS.filter((k) => modes[k] === m);
          if (ks.length) out.push(enc.setKeyModes(s, m, ks));
        }
      });
      return out;
    }
    async restore() {
      let first = null;
      for (const r of this.restoreRequests()) {
        try { await this.board.expectOk(r); } catch (e) { first = first || e; }
      }
      if (first) throw first;
    }
    clear() { if (this.timer !== null) { this.timers.clearInterval(this.timer); this.timer = null; } }
    // The Off button and Disconnect: stop the heartbeat, put the modes back and wait for the board to confirm.
    async stop() {
      if (this.state === 'off') return;
      this.state = 'stopping'; this.clear(); this.emit();
      try { await this.restore(); } finally {
        this.state = 'off'; this.active = false; this.prev = null; this.emit();
      }
    }
    // pagehide / beforeunload: send the restore without waiting for any answer.
    stopFast() {
      if (this.state === 'off') return;
      this.clear();
      for (const r of this.restoreRequests()) {
        try { Promise.resolve(this.board.t.send(r)).catch(() => {}); } catch (_) { /* gone */ }
      }
      this.state = 'off'; this.active = false; this.prev = null;
    }
    // The board is gone: nothing can be sent.
    abandon() {
      this.clear();
      this.state = 'off'; this.active = false; this.prev = null;
    }
  }

  // ---- quiet: test mode follows the page. `want` is true while the page is connected, visible and focused (and
  // automatic quiet is on); the keyboard then types nothing, and types normally again as soon as it is false.
  // One start or stop at a time; whatever `want` is when one finishes decides the next.
  class Quiet {
    constructor(make, onError) {
      this.make = make; // () => TestMode, a new one per start
      this.onError = onError || (() => {});
      this.tm = null; this.want = false; this.working = false;
    }
    get running() { return !!this.tm && this.tm.running; }
    async set(want) {
      this.want = want;
      if (this.working) return;
      this.working = true;
      try {
        while (this.want !== this.running) {
          if (this.want) {
            this.tm = this.make();
            try { await this.tm.start(); } catch (e) { this.onError(e, 'start'); this.want = false; }
          } else {
            try { await this.tm.stop(); } catch (e) { this.onError(e, 'stop'); }
            if (this.running) break;
          }
        }
      } finally { this.working = false; }
    }
  }

  return { enc, decode, isEvent, statusName, Board, keyCal, pressWait, calibrate, meter, TestMode, Quiet, BEAT_MS };
}

if (typeof module !== 'undefined') module.exports = { makeLib };
