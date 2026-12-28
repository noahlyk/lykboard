#!/usr/bin/env node
// Checks that docs/webhid/index.html cannot drift from the Rust side:
//   - its constants are the ones the Rust test wrote (firmware/common/tests/golden/webhid.json), the CLI's calibration
//     timings (firmware/calib/src/main.rs) and pcb/layout.json
//   - its JavaScript codec writes the requests and reads the answers byte for byte as the Rust encoder/decoder
//   - its calibration flow, run against a mock board that replays Rust-encoded exchanges, sends the same requests
//     in the same order as the CLI and ends the same way
//   - its test mode (keys not typing while the page watches), run against a mock board that replays Rust-encoded sessions:
//     the modes read, every key set raw, the heartbeat, the exact previous modes put back, the wait for released keys
//   - the meter on each key (fraction of calibrated or learned travel), automatic quiet (focus, blur, visibility)
//   (The page no longer reads or writes the settings file: the board is the only source, `lykboard-calib config` the editor.)
//   node firmware/tools/check-webhid.js [page.html]
// What it cannot check: WebHID itself, the page's drawing and buttons (a browser and a board are needed).
'use strict';
const fs = require('fs');
const path = require('path');
const root = path.resolve(__dirname, '..', '..');
const page = process.argv[2] || path.join(root, 'docs', 'webhid', 'index.html');
const read = (...p) => fs.readFileSync(path.join(root, ...p), 'utf8');
const html = fs.readFileSync(page, 'utf8');
const grab = (id) => {
  const m = html.match(new RegExp('<script[^>]*id="' + id + '"[^>]*>([\\s\\S]*?)</script>'));
  if (!m) { console.error('no <script id="' + id + '"> in ' + page); process.exit(2); }
  return m[1];
};
const assert = require('assert');
let failures = 0, checks = 0;
const test = async (name, fn) => {
  checks++;
  try { await fn(); } catch (e) { failures++; console.error('FAIL ' + name + '\n  ' + String(e.message || e).split('\n').join('\n  ')); }
};

const DATA = JSON.parse(grab('data'));
const K = DATA.K;
const golden = JSON.parse(read('firmware', 'common', 'tests', 'golden', 'webhid.json'));
const layout = JSON.parse(read('pcb', 'layout.json'));
const cli = read('firmware', 'calib', 'src', 'main.rs');
// the lib text the page carries is what runs here
const mod = { exports: {} };
new Function('module', grab('lib'))(mod);
new Function(grab('app')); // the page's own script at least compiles
const lib = mod.exports.makeLib(K);

const hex = (b) => Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('');
const unhex = (h) => Uint8Array.from(h.match(/../g).map((x) => parseInt(x, 16)));
const num = (re, what) => { const m = cli.match(re); if (!m) throw new Error('cannot find ' + what + ' in main.rs'); return +m[1]; };

(async () => {
  await test('constants are the Rust ones', () => {
    for (const [k, v] of Object.entries(golden.constants)) assert.deepStrictEqual(K[k], v, 'constant ' + k + ' differs from the Rust test');
    assert.strictEqual(K.max_skipped, num(/const MAX_SKIPPED: usize = (\d+);/, 'MAX_SKIPPED'));
    assert.strictEqual(K.skip_after_s, num(/const SKIP_AFTER: Duration = Duration::from_secs\((\d+)\);/, 'SKIP_AFTER'));
    assert.strictEqual(K.give_up_after_s, num(/const GIVE_UP_AFTER: Duration = Duration::from_secs\((\d+)\);/, 'GIVE_UP_AFTER'));
    assert.strictEqual(K.rest_wait_s, num(/Measuring rest levels in (\d+) s/, 'the hands-off wait'));
    assert.deepStrictEqual(K.key_ids, layout.keys.map((k) => k.id));
    assert.deepStrictEqual(DATA.layout.keys.map((k) => [k.id, k.base, k.x, k.y, k.rot]), layout.keys.map((k) => [k.id, k.base, k.x, k.y, k.rot]));
    assert.strictEqual(layout.keys.length, K.num_keys);
  });

  // ---- codec
  const E = lib.enc;
  const encoders = {
    info: () => E.info(), key_status_0: () => E.keyStatus(0), key_status_72: () => E.keyStatus(72),
    cal_rest: () => E.calRest(), cal_press: () => E.calPress(), cal_progress: () => E.calProgress(),
    cal_save: () => E.calSave(false), cal_save_partial: () => E.calSave(true), cal_abort: () => E.calAbort(),
    profile_info: () => E.profileInfo(), get_profile_1_0: () => E.getProfile(1, 0), get_profile_2_72: () => E.getProfile(2, 72),
    get_stroke_2: () => E.getStroke(2),
    get_socd_3_7: () => E.getSocd(3, 7), get_extras_2: () => E.getExtras(2), save_profile_1: () => E.saveProfile(1),
    set_key_params: () => E.setKeyParams(2, K.field_all, { actuation: 333, release_point: 300, rapid_trigger: true, rt_press: 21, rt_release: 22, top_deadzone: 23, bottom_deadzone: 24 }, [0, 9, 75]),
    set_socd: () => E.setSocd(1, 5, { key_a: 3, key_b: 70, mode: K.socd_modes.indexOf('depth'), hysteresis: 150 }),
    set_extras: () => E.setExtras(3, 1, [4, 5, 6, 7], 0x0102),
    host_heartbeat: () => E.heartbeat(), get_key_modes_2: () => E.getKeyModes(2),
    set_key_modes_raw_all: () => E.setKeyModes(1, K.key_mode.raw, Array.from({ length: K.num_keys }, (_, i) => i)),
    set_key_modes_stream_some: () => E.setKeyModes(3, K.key_mode.stream, [0, 9, 75]),
  };
  for (const v of golden.vectors.requests) {
    await test('request ' + v.name, () => {
      assert.ok(encoders[v.name], 'no JS encoder for ' + v.name);
      assert.strictEqual(hex(encoders[v.name]()), v.bytes);
    });
  }
  for (const v of golden.vectors.answers) {
    await test('answer ' + v.name, () => assert.deepStrictEqual(lib.decode(v.request, unhex(v.bytes)), v.expect));
  }

  // ---- Plover HID: the constants the page shows, and the steno slot's mode read through the codec
  await test('plover: the descriptor is the Plover HID README\'s, byte for byte', () => {
    const readme = [0x06, 0x50, 0xff, 0x0a, 0x56, 0x4c, 0xa1, 0x02, 0x85, 0x50, 0x25, 0x01, 0x75, 0x01, 0x95, 0x40,
      0x05, 0x0a, 0x19, 0x00, 0x29, 0x3f, 0x81, 0x02, 0xc0];
    assert.strictEqual(K.plover.descriptor, hex(Uint8Array.from(readme)));
    assert.strictEqual(K.plover.usage_page, 0xff50);
    assert.strictEqual(K.plover.usage, 0x4c56);
    assert.strictEqual(K.plover.report_id, 0x50);
    assert.strictEqual(K.plover.report_len, 9);
    assert.strictEqual(K.plover.interface, 7);
  });
  await test('plover: the key order is the README\'s and the board map names only keys that exist', () => {
    const first = 'S1- T- K- P- W- H- R- A- O- *1 -E -U -F -R -P -B -L -G -T -S -D -Z #1 S2- *2 *3 *4 #2 #3 #4 #5 #6 #7 #8 #9 #A #B #C'.split(' ');
    assert.deepStrictEqual(K.plover.key_names.slice(0, first.length), first);
    assert.strictEqual(K.plover.key_names.length, 64);
    assert.strictEqual(K.plover.key_names[63], 'X26');
    const seen = new Set();
    for (const [id, name] of K.plover.map) {
      assert.ok(K.key_ids.includes(id), id);
      assert.ok(K.plover.key_names.includes(name), name);
      assert.ok(!seen.has(name), name + ' twice');
      seen.add(name);
    }
    assert.strictEqual(K.plover.map.length, 37);
  });
  await test('plover: the steno slot\'s mode is read with one request, as the Rust session says', async () => {
    const m = mockBoard(golden.sessions.plover_read);
    const board = new lib.Board(m.t, { timeoutMs: 300 });
    assert.deepStrictEqual(await board.plover(), { slot: 2, enabled: false, mode: 'machine' });
    assert.ok(m.done());
  });
  await test('plover: an older firmware that refuses the request reads as no support, not an error', async () => {
    const t = { send: async () => { const b = new Uint8Array(K.report_len); b[0] = K.cmd.GET_STROKE; b[1] = K.status_names.indexOf('UnknownCommand'); t.cb(b); }, onReport: (cb) => { t.cb = cb; } };
    assert.ok(K.status_names.includes('UnknownCommand'));
    assert.strictEqual(await new lib.Board(t, { timeoutMs: 300 }).plover(), null);
  });

  // ---- the calibration flow against a mock board
  const frame = (first, ...rest) => { const b = new Uint8Array(K.report_len); b[0] = first; rest.forEach((v, i) => { b[1 + i] = v; }); return b; };
  function mockBoard(steps, opts) {
    const st = { i: 0, last: null, cb: null, sent: [] };
    const t = {
      send: async (bytes) => {
        const h = hex(bytes);
        st.sent.push(h);
        let step;
        if (st.last && h === st.last.req) step = st.last;
        else if (steps[st.i] && h === steps[st.i].req) { step = steps[st.i++]; st.last = step.sticky ? step : null; }
        else throw new Error('the page sent a request the Rust session does not expect at step ' + st.i + ': ' + h.replace(/(00)+$/, ''));
        if (opts && opts.noise) { st.cb(frame(K.events_first, 1, 2, 3)); st.cb(frame(bytes[0] === K.cmd.INFO ? K.cmd.KEY_STATUS : K.cmd.INFO, 0)); }
        st.cb(unhex(step.resp));
      },
      onReport: (cb) => { st.cb = cb; },
    };
    return { t, st, done: () => st.i === steps.length };
  }
  const clock = () => {
    const c = { t: 0, log: [] };
    c.io = { sleep: async (ms) => { c.t += ms; }, now: () => c.t, cancelled: () => false, log: (s, text) => c.log.push(s), progress: () => {} };
    return c;
  };
  const run = async (name, noise) => {
    const m = mockBoard(golden.sessions[name], { noise });
    const board = new lib.Board(m.t, { timeoutMs: 300 });
    const c = clock();
    let res, err;
    try { res = await lib.calibrate(board, c.io); } catch (e) { err = e; }
    return { m, c, res, err };
  };
  await test('calibration: clean run', async () => {
    const { m, c, res, err } = await run('clean');
    assert.ifError(err);
    assert.ok(m.done(), 'the page left part of the Rust session unused');
    assert.strictEqual(res.statuses.length, K.num_keys);
    assert.strictEqual(res.partial, false);
    assert.ok(c.t >= K.rest_wait_s * 1000);
    assert.deepStrictEqual(res.disabled, res.statuses.map((s, i) => (s.flags & K.flag.DISABLED ? i : -1)).filter((i) => i >= 0));
    assert.ok(res.disabled.length > 0);
  });
  await test('calibration: events and other answers in between are skipped', async () => {
    const { m, err, res } = await run('clean', true);
    assert.ifError(err);
    assert.ok(m.done() && res.statuses.length === K.num_keys);
  });
  await test('calibration: six keys never register, saved without them after the wait', async () => {
    const { m, c, res, err } = await run('partial');
    assert.ifError(err);
    assert.ok(m.done());
    assert.strictEqual(res.partial, true);
    assert.ok(c.t >= K.rest_wait_s * 1000 + K.skip_after_s * 1000, 'saved too early: ' + c.t);
    assert.ok(c.t < K.rest_wait_s * 1000 + K.skip_after_s * 1000 + 2000, 'waited too long: ' + c.t);
  });
  await test('calibration: too many keys missing, gives up and aborts', async () => {
    const { m, c, err } = await run('give_up');
    assert.ok(err && /never registered/.test(err.message), String(err));
    assert.ok(m.done(), 'no abort sent');
    assert.ok(c.t >= K.give_up_after_s * 1000);
  });
  await test('calibration: the board refuses', async () => {
    const { m, err } = await run('refused');
    assert.ok(err && /WrongPhase/.test(err.message), String(err));
    assert.ok(m.done());
  });
  await test('calibration: save says a key is missing', async () => {
    const { m, err } = await run('missing');
    assert.ok(err && /key 5 was not pressed far enough/.test(err.message), String(err));
    assert.ok(m.done());
  });
  await test('calibration: other key table', async () => {
    const { err, m } = await run('wrong_table');
    assert.ok(err && /key table differs/.test(err.message), String(err));
    assert.ok(m.done());
  });
  await test('no answer is an error, not a hang', async () => {
    const board = new lib.Board({ send: async () => {}, onReport: () => {} }, { timeoutMs: 50 });
    await assert.rejects(board.info(), /no answer/);
  });
  await test('the wait rule is the CLI rule', () => {
    const s = (n) => n * 1000;
    assert.strictEqual(lib.pressWait(K.max_skipped, s(K.skip_after_s)), 'save_without');
    assert.strictEqual(lib.pressWait(K.max_skipped, s(K.skip_after_s) - 1), 'wait');
    assert.strictEqual(lib.pressWait(K.max_skipped + 1, s(K.skip_after_s)), 'wait');
    assert.strictEqual(lib.pressWait(K.max_skipped + 1, s(K.give_up_after_s)), 'give_up');
  });

  // ---- test mode against a mock board that replays the Rust sessions
  const fakeTimers = () => {
    const f = { fn: null, ms: 0, cleared: 0, set: 0 };
    f.t = { setInterval: (fn, ms) => { f.fn = fn; f.ms = ms; f.set++; return 7; }, clearInterval: (id) => { assert.strictEqual(id, 7); f.fn = null; f.cleared++; } };
    return f;
  };
  const clock2 = () => { const c = { t: 0 }; c.sleep = async (ms) => { c.t += ms; }; return c; };
  const tmRun = (name) => {
    const m = mockBoard(golden.sessions[name]);
    const board = new lib.Board(m.t, { timeoutMs: 300 });
    const f = fakeTimers();
    const changes = [];
    const tmode = new lib.TestMode(board, f.t, (x) => changes.push(x.state + (x.active ? '+active' : '')));
    return { m, board, f, tmode, changes };
  };
  const reqs = (name) => golden.sessions[name].map((s) => s.req);
  await test('test mode: heartbeat interval is a third of the timeout', () => {
    assert.strictEqual(lib.BEAT_MS, K.heartbeat_timeout_ms / 3);
    assert.ok(lib.BEAT_MS * 2 < K.heartbeat_timeout_ms, 'one lost heartbeat must not end the mode');
  });
  await test('test mode: modes read, all keys raw, heartbeat, exact previous modes put back, heartbeat stopped', async () => {
    const { m, f, tmode, changes } = tmRun('test_mode');
    await tmode.start();
    assert.strictEqual(tmode.state, 'on');
    assert.strictEqual(tmode.active, false, 'the first answer says the keys are not with the host yet');
    assert.strictEqual(f.ms, lib.BEAT_MS);
    assert.strictEqual(f.set, 1);
    await f.fn(); // the next heartbeat
    assert.strictEqual(tmode.active, true);
    await f.fn(); // and another, the same answer
    assert.strictEqual(tmode.active, true);
    const sentBefore = m.st.sent.length;
    await tmode.stop();
    assert.strictEqual(f.cleared, 1);
    assert.strictEqual(f.fn, null, 'the heartbeat timer must be gone');
    assert.strictEqual(tmode.state, 'off');
    assert.ok(m.done(), 'the page did not replay the whole Rust session (modes read, set, restore)');
    // what was sent, in order: 4 reads, 4 sets, heartbeats, then only mode restores (no heartbeat after the off)
    const sent = m.st.sent;
    assert.deepStrictEqual(sent.slice(0, 8), reqs('test_mode').slice(0, 8));
    assert.ok(sent.slice(8, sentBefore).every((h) => h === hex(E.heartbeat())));
    assert.ok(sent.slice(sentBefore).every((h) => h !== hex(E.heartbeat())), 'heartbeat after Off');
    assert.deepStrictEqual(sent.slice(sentBefore), reqs('test_mode').slice(10));
    assert.ok(changes.includes('on+active'));
    assert.strictEqual(changes[changes.length - 1], 'off');
  });
  await test('test mode: a key still held keeps it waiting, with the message to release all keys', async () => {
    const { m, f, tmode } = tmRun('test_mode_blocked');
    await tmode.start();
    const c = clock2();
    await assert.rejects(tmode.waitActive(c.sleep, 2000), /release all keys/);
    assert.ok(c.t >= 2000 && c.t <= 2400, 'waited ' + c.t);
    assert.strictEqual(tmode.active, false);
    assert.ok(f.fn, 'still heartbeating while it waits');
    await tmode.stop();
    assert.ok(m.done());
  });
  await test('test mode: waitActive returns as soon as the board has the keys', async () => {
    const { tmode } = tmRun('test_mode');
    await tmode.start();
    const c = clock2();
    await tmode.waitActive(c.sleep, 5000);
    assert.strictEqual(tmode.active, true);
    assert.ok(c.t <= 200, 'waited ' + c.t);
    await tmode.waitActive(c.sleep, 5000); // already active: no wait
  });
  await test('test mode: a refusal half way puts back what was changed and says why', async () => {
    const { m, f, tmode } = tmRun('test_mode_refused');
    await assert.rejects(tmode.start(), /Busy/);
    assert.strictEqual(tmode.state, 'off');
    assert.strictEqual(f.set, 0, 'no heartbeat timer after a failed start');
    assert.ok(m.done(), 'the restore of the modes read before was not sent');
  });
  await test('test mode: leaving the page sends the restore without waiting, and stops the heartbeat', async () => {
    const { m, f, tmode } = tmRun('test_mode_blocked');
    await tmode.start();
    const before = m.st.sent.length;
    tmode.stopFast();
    assert.strictEqual(f.fn, null);
    assert.strictEqual(tmode.state, 'off');
    assert.deepStrictEqual(m.st.sent.slice(before), reqs('test_mode_blocked').slice(-4));
    await new Promise((r) => setTimeout(r, 10));
    assert.ok(m.done());
    tmode.stopFast(); // twice (pagehide, then beforeunload): nothing more is sent
    assert.strictEqual(m.st.sent.length, before + 4);
  });
  await test('test mode: a board that is gone sends nothing more', async () => {
    const { m, f, tmode } = tmRun('test_mode_blocked');
    await tmode.start();
    const n = m.st.sent.length;
    tmode.abandon();
    assert.strictEqual(f.fn, null);
    assert.strictEqual(m.st.sent.length, n);
  });
  await test('test mode: a failed heartbeat is reported, not thrown, and clears the active flag', async () => {
    const { m, f, tmode } = tmRun('test_mode');
    await tmode.start();
    await f.fn();
    assert.strictEqual(tmode.active, true);
    m.t.send = async () => { throw new Error('gone'); };
    await f.fn();
    assert.strictEqual(tmode.active, false);
    assert.ok(tmode.error && /gone/.test(tmode.error.message));
  });

  // ---- the meter on a key
  await test('meter: a fraction of the calibrated travel, nothing for keys without one', () => {
    const cal = K.flag.CALIBRATED;
    const key = (distance, flags) => ({ raw: 0, distance, rest: 2000, bottom: 3000, noise: 0, noise_bottom: 0, flags });
    assert.strictEqual(lib.meter(key(0, cal)), 0);
    assert.strictEqual(lib.meter(key(K.travel_full / 2, cal)), 0.5);
    assert.strictEqual(lib.meter(key(K.travel_full, cal)), 1);
    assert.strictEqual(lib.meter(key(K.travel_full * 3, cal)), 1, 'more than the travel is full, not more');
    assert.strictEqual(lib.meter(key(K.travel_full / 1000 * 5, cal)), 0, 'sensor noise at rest draws nothing');
    assert.strictEqual(lib.meter(key(K.travel_full / 100, cal)), 0.01, 'the floor itself draws');
    assert.strictEqual(lib.meter(key(400, cal | K.flag.PRESSED)), 0.4, 'a held key shows its depth');
    assert.strictEqual(lib.meter(key(400, 0)), null, 'uncalibrated: nothing');
    assert.strictEqual(lib.meter(key(400, cal | K.flag.DISABLED)), null, 'disabled: nothing');
  });
  await test('meter: a learned (uncalibrated) key shows its learned depth, a key still learning shows nothing', () => {
    const L = K.flag.LEARNED;
    const key = (distance, flags) => ({ raw: 0, distance, rest: 2000, bottom: 3000, noise: 0, noise_bottom: 0, flags });
    assert.strictEqual(K.flag.LEARNED, 32);
    assert.strictEqual(lib.meter(key(0, L)), 0, 'learned, at rest: empty');
    assert.strictEqual(lib.meter(key(250, L | K.flag.PRESSED)), 0.25);
    assert.strictEqual(lib.meter(key(K.travel_full, L)), 1);
    assert.strictEqual(lib.meter(key(0, 0)), null, 'still learning: nothing');
    assert.strictEqual(lib.meter(key(400, L | K.flag.DISABLED)), null);
    const c = lib.keyCal(key(250, L));
    assert.ok(c.learned && !c.calibrated && c.span === 1000);
    assert.ok(!lib.keyCal(key(250, K.flag.CALIBRATED)).learned);
  });
  // ---- quiet: test mode follows connected + visible + focused
  const fakeTm = () => {
    const log = [];
    const mk = () => {
      const t = { state: 'off', get running() { return this.state === 'on'; },
        async start() { log.push('start'); await Promise.resolve(); this.state = 'on'; },
        async stop() { log.push('stop'); await Promise.resolve(); this.state = 'off'; } };
      return t;
    };
    return { log, mk };
  };
  await test('quiet: on while wanted, off (exact restore) when not, no double starts', async () => {
    const { log, mk } = fakeTm();
    const q = new lib.Quiet(mk);
    await q.set(true); await q.set(true);
    assert.deepStrictEqual(log, ['start']);
    assert.ok(q.running);
    await q.set(false); // blur / hidden / disconnect
    assert.deepStrictEqual(log, ['start', 'stop']);
    assert.ok(!q.running);
    await q.set(true); // focus again
    assert.deepStrictEqual(log, ['start', 'stop', 'start']);
  });
  await test('quiet: a blur during the start ends with it stopped; quick focus/blur flapping settles on the last value', async () => {
    const { log, mk } = fakeTm();
    const q = new lib.Quiet(mk);
    const a = q.set(true); const b = q.set(false); const c = q.set(true); const d = q.set(false);
    await Promise.all([a, b, c, d]);
    assert.ok(!q.running);
    assert.strictEqual(log.filter((x) => x === 'start').length, log.filter((x) => x === 'stop').length);
  });
  await test('quiet: a failed start is reported and leaves the keyboard typing', async () => {
    const errs = [];
    const q = new lib.Quiet(() => ({ state: 'off', running: false, async start() { throw new Error('nope'); }, async stop() {} }), (e, w) => errs.push(w));
    await q.set(true);
    assert.deepStrictEqual(errs, ['start']);
    assert.ok(!q.running);
  });
  await test('quiet: the page wires focus, blur and visibility, and the status pill is the only yellow', () => {
    for (const s of ["addEventListener('visibilitychange'", "addEventListener('focus'", "addEventListener('blur'", 'document.hasFocus()']) assert.ok(html.includes(s), s);
    assert.ok(!/\.testbar/.test(html), 'no card-wide test mode styling is left');
    assert.ok(/\.pill\.quiet/.test(html));
  });
  await test('test mode: every key is set raw (stream keys still report press state and depth in the key status)', async () => {
    // the board keeps reporting depth and the pressed flag for raw keys (firmware: status PRESSED = what the fingers hold)
    const { m, tmode } = tmRun('test_mode');
    await tmode.start();
    assert.ok(m.st.sent.some((h) => h === hex(E.setKeyModes(0, K.key_mode.raw, Array.from({ length: K.num_keys }, (_, i) => i)))));
  });
  await test('meter: every key of the Rust answers gets a number in 0..1 or null', () => {
    for (const v of golden.vectors.answers) {
      if (v.expect && v.expect.type === 'key_status') for (const k of v.expect.keys) {
        const m = lib.meter(k);
        assert.ok(m === null || (m >= 0 && m <= 1), String(m));
        assert.strictEqual(m === null, !(k.flags & (K.flag.CALIBRATED | K.flag.LEARNED)) || !!(k.flags & K.flag.DISABLED));
      }
    }
  });

  console.log(checks - failures + ' of ' + checks + ' checks pass');
  process.exit(failures ? 1 : 0);
})();
