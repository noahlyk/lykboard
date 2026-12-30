#!/usr/bin/env node
// Checks that docs/webhid/index.html cannot drift from the Rust side:
//   - its constants are the ones the Rust test wrote (firmware/common/tests/golden/webhid.json), the CLI's calibration
//     timings (firmware/calib/src/main.rs) and pcb/layout.json
//   - its JavaScript codec writes the requests and reads the answers byte for byte as the Rust encoder/decoder
//   - its calibration flow, run against a mock board that replays Rust-encoded exchanges, sends the same requests
//     in the same order as the CLI and ends the same way
//   - dry mode: the sessions replayed from Rust (on after typing, beat, off, left on the board by Esc x3 / Fn x5), and
//     the page's own script on a stub DOM: nothing on load, focus or alt-tab, on after a typed key, off on blur
//   - the meter on each key (fraction of calibrated or learned travel)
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
const vm = require('vm');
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
// A key's position on the board (R3C12, T1): never written on a cap.
const POSITION = /R\d+C\d+|^T[1-4]$/;
const num = (re, what) => { const m = cli.match(re); if (!m) throw new Error('cannot find ' + what + ' in main.rs'); return +m[1]; };

(async () => {
  await test('constants are the Rust ones', () => {
    for (const [k, v] of Object.entries(golden.constants)) assert.deepStrictEqual(K[k], v, 'constant ' + k + ' differs from the Rust test');
    assert.strictEqual(K.max_skipped, num(/const MAX_SKIPPED: usize = (\d+);/, 'MAX_SKIPPED'));
    assert.strictEqual(K.skip_after_s, num(/const SKIP_AFTER: Duration = Duration::from_secs\((\d+)\);/, 'SKIP_AFTER'));
    assert.strictEqual(K.give_up_after_s, num(/const GIVE_UP_AFTER: Duration = Duration::from_secs\((\d+)\);/, 'GIVE_UP_AFTER'));
    assert.strictEqual(K.rest_wait_s, num(/Measuring rest levels in (\d+) s/, 'the hands-off wait'));
    assert.strictEqual(K.last_key_lean_ms, num(/const LAST_KEY_LEAN: Duration = Duration::from_millis\((\d+)\);/, 'LAST_KEY_LEAN'));
    assert.deepStrictEqual(K.key_ids, layout.keys.map((k) => k.id));
    assert.deepStrictEqual(DATA.layout.keys.map((k) => [k.id, k.base, k.x, k.y, k.rot]), layout.keys.map((k) => [k.id, k.base, k.x, k.y, k.rot]));
    assert.strictEqual(layout.keys.length, K.num_keys);
  });

  // ---- codec
  const E = lib.enc;
  const encoders = {
    info: () => E.info(), key_status_0: () => E.keyStatus(0), key_status_72: () => E.keyStatus(72),
    cal_rest: () => E.calRest(), cal_press: () => E.calPress(), cal_progress: () => E.calProgress(),
    learn_status_0: () => E.learnStatus(0), learn_status_72: () => E.learnStatus(72), cal_wipe_12: () => E.calWipe(12), cal_wipe_all: () => E.calWipe(null),
    cal_save: () => E.calSave(false), cal_save_partial: () => E.calSave(true), cal_abort: () => E.calAbort(), cal_save_done: () => E.calSaveDone(),
    cal_no_switch_set: () => E.calNoSwitch([12], false, false, K.no_switch.rest_mv, K.no_switch.bottom_mv),
    cal_no_switch_force: () => E.calNoSwitch([0, 37, 75], false, true, K.no_switch.rest_mv, K.no_switch.bottom_mv),
    cal_no_switch_clear: () => E.calNoSwitch([12], true, false),
    profile_info: () => E.profileInfo(), get_profile_1_0: () => E.getProfile(1, 0), get_profile_2_72: () => E.getProfile(2, 72),
    get_stroke_2: () => E.getStroke(2),
    get_socd_3_7: () => E.getSocd(3, 7), get_extras_2: () => E.getExtras(2), save_profile_1: () => E.saveProfile(1),
    set_key_params: () => E.setKeyParams(2, K.field_all, { actuation: 333, release_point: 300, rapid_trigger: true, rt_press: 21, rt_release: 22, top_deadzone: 23, bottom_deadzone: 24 }, [0, 9, 75]),
    set_socd: () => E.setSocd(1, 5, { key_a: 3, key_b: 70, mode: K.socd_modes.indexOf('depth'), hysteresis: 150 }),
    set_extras: () => E.setExtras(3, 1, [4, 5, 6, 7], 0x0102, 0x21, K.stick_socd.indexOf('depth')),
    get_keymap_2_1_14: () => E.getKeymap(2, 1, 14), get_layers_2: () => E.getLayers(2),
    host_heartbeat: () => E.heartbeat(), dry_on: () => E.dry(1), dry_off: () => E.dry(0), dry_beat: () => E.dry(3), dry_on_typed: () => E.dry(4), get_key_modes_2: () => E.getKeyModes(2),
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
    assert.deepStrictEqual(await board.plover(), { slot: 2, enabled: false, mode: 'machine', crack: [42, 60, 40, 0, 0, 0, 60, 40, 43, 40, 60] });
    assert.ok(m.done());
  });
  // ---- crack assist (protocol: GetStroke parameter bytes 2..13): the levels a board has set read back, and in words
  await test('crack: the pairs are the Rust ones and the levels sit between the Plover mode and the reserved bytes', () => {
    assert.deepStrictEqual(K.crack.names, ['TK', 'PW', 'HR', 'FR', 'PB', 'LG', 'TS', 'DZ', 'AO', 'EU', 'num']);
    assert.ok(K.crack.at === 2 && K.crack.at + K.crack.names.length < K.stroke_params_len);
    assert.ok(golden.vectors.answers.some((a) => a.expect && a.expect.type === 'stroke' && a.expect.crack.some((l) => l)), 'a golden stroke answer with levels set');
  });
  await test('crack: a stroke answer with levels set decodes (the live board\'s bytes)', () => {
    const live = unhex('4d000200002a3c280000003c282b283c' + '00'.repeat(K.report_len - 16));
    assert.deepStrictEqual(lib.decode(K.cmd.GET_STROKE, live), { type: 'stroke', slot: 2, enabled: false, plover: 0, crack: [42, 60, 40, 0, 0, 0, 60, 40, 43, 40, 60] });
  });
  await test('wasd: the map in words, as the CLI says it (golden examples)', () => {
    assert.ok(K.wasd_map.examples.length >= 3);
    for (const x of K.wasd_map.examples) assert.strictEqual(lib.wasdMapText(x.map), x.text);
    assert.strictEqual(lib.wasdMapText(0), 'stick (W=LY- A=LX- S=LY+ D=LX+)');
    const racing = K.wasd_map.presets.find((p) => p.name === 'racing').map;
    assert.strictEqual(lib.wasdMapText(racing), 'racing (W=RT A=LX- S=LT D=LX+)');
    const rocket = K.wasd_map.presets.find((p) => p.name === 'rocket').map;
    assert.strictEqual(lib.wasdMapText(rocket), 'rocket (W=none A=LX- S=none D=LX+)');
    // an answer from a board before the map (byte 11 = 0) reads as the stick
    const a = golden.vectors.answers.find((x) => x.name === 'extras');
    const b = unhex(a.bytes); b[11] = 0;
    assert.strictEqual(lib.decode(K.cmd.GET_EXTRAS, b).map, 0);
  });
  await test('wasd: the stick SOCD in the extras answer, none from a board before it', () => {
    assert.deepStrictEqual(K.stick_socd, ['auto', 'last', 'first', 'neutral', 'depth', 'classic']);
    const a = golden.vectors.answers.find((x) => x.name === 'extras');
    assert.strictEqual(K.stick_socd[lib.decode(K.cmd.GET_EXTRAS, unhex(a.bytes)).stick], 'neutral');
    const b = unhex(a.bytes); b[12] = 0;
    assert.strictEqual(lib.decode(K.cmd.GET_EXTRAS, b).stick, null);
    // setExtras without a stick SOCD keeps the slot's (byte 10 = 0)
    assert.strictEqual(E.setExtras(0, 1, [1, 2, 3, 4], 64)[10], 0);
  });
  await test('crack: the levels in words', () => {
    assert.strictEqual(lib.crackText(new Array(K.crack.names.length).fill(0)), 'off');
    assert.strictEqual(lib.crackText(null), 'off');
    assert.strictEqual(lib.crackText([42, 60, 40, 0, 0, 0, 60, 40, 43, 40, 60]),
      'TK 42 %, PW 60 %, HR 40 %, TS 60 %, DZ 40 %, AO 43 %, EU 40 %, num 60 % of the short key\'s actuation, the other pairs off');
    assert.strictEqual(lib.crackText(new Array(K.crack.names.length).fill(50)).endsWith('num 50 % of the short key\'s actuation'), true);
  });
  await test('plover: an older firmware that refuses the request reads as no support, not an error', async () => {
    const t = { send: async () => { const b = new Uint8Array(K.report_len); b[0] = K.cmd.GET_STROKE; b[1] = K.status_names.indexOf('UnknownCommand'); t.cb(b); }, onReport: (cb) => { t.cb = cb; } };
    assert.ok(K.status_names.includes('UnknownCommand'));
    assert.strictEqual(await new lib.Board(t, { timeoutMs: 300 }).plover(), null);
  });

  // ---- the range learner: what the page reads, says and wipes
  const vec = (name) => unhex(golden.vectors.answers.find((a) => a.name === name).bytes);
  // answers each request with what `reply` gives (one report or a list of them)
  const scripted = (reply) => {
    const t = { sent: [], send: async (b) => { t.sent.push(Uint8Array.from(b)); [].concat(reply(b)).forEach((r) => t.cb(r)); }, onReport: (cb) => { t.cb = cb; } };
    return { t, board: new lib.Board(t, { timeoutMs: 300 }) };
  };
  const ack = (cmd, status, detail) => { const b = new Uint8Array(K.report_len); b[0] = cmd; b[1] = K.status_names.indexOf(status); b[2] = detail; return b; };
  const allLearn = () => golden.vectors.answers.filter((a) => a.expect && a.expect.type === 'learn_status').flatMap((a) => a.expect.keys);
  await test('learn: 19 pages make 76 keys, and another program\'s page is not taken for ours', async () => {
    // every request is answered first with somebody else's page, then with its own
    const { t, board } = scripted((b) => [vec('learn_status_' + ((b[1] + 4) % 76)), vec('learn_status_' + b[1])]);
    const r = await board.learn();
    assert.strictEqual(t.sent.length, 19);
    assert.strictEqual(r.median, 1100);
    assert.deepStrictEqual(r.keys, allLearn());
    assert.strictEqual(r.keys.length, K.num_keys);
    const old = scripted((b) => ack(b[0], 'UnknownCommand', 0));
    assert.strictEqual(await old.board.learn(), null, 'firmware from before the range learner');
    assert.strictEqual(old.t.sent.length, 1);
  });
  await test('learn: every state in words, millimetres as `lykboard-calib learn` computes them', () => {
    const s = K.learn_state;
    const e = (over) => Object.assign({ state: s.locked, way: 1, settled: true, misfit: false, rest: 2000, span: 1400, estimate: 1407, presses: 42, rest_noise: 8, bottom_noise: 14, spring: 100 }, over);
    assert.deepStrictEqual([0, 1, 2, 3, 4, 5].map((st) => lib.learnWords(e({ state: st }))), ['disabled', 'learning', 'confident', 'clamped', 'locked', 'no switch']);
    assert.strictEqual(lib.learnWords(e({ misfit: true })), 'locked, calibration no longer fits');
    assert.strictEqual(lib.learnWords(e({ state: s.learning, settled: false })), 'learning, held at plug-in?');
    assert.strictEqual(K.travel_mm100, 350, '3.5 mm');
    assert.strictEqual(lib.mmText(lib.travelMm100(K.travel_full)), '3.50');
    assert.strictEqual(lib.noiseMm(14, 1400), '0.04');
    assert.strictEqual(lib.noiseMm(14, 0), '');
    assert.strictEqual(lib.springMm(100), 350);
    const key = { raw: 0, distance: 500, rest: 2000, bottom: 3400, noise: 8, noise_bottom: 14, flags: K.flag.CALIBRATED };
    const rows = Object.fromEntries(lib.learnRows(key, e()));
    assert.deepStrictEqual(rows, {
      state: 'locked', 'travel now': '1.75 mm of 3.50 mm', range: 'rest 2000, bottom 3400, span 1400 LSB (own estimate 1407)',
      'rest noise': '8 LSB peak to peak = 0.02 mm', 'held-down noise': '14 LSB peak to peak = 0.04 mm', 'spring speed': '350 mm/s', 'presses since plug-in': '42',
    });
    const fresh = Object.fromEntries(lib.learnRows({ raw: 0, distance: 0, rest: 2000, bottom: 0, noise: 0, noise_bottom: 0, flags: 0 },
      e({ state: s.learning, way: 0, rest_noise: 255, bottom_noise: 0, spring: 0 })));
    assert.strictEqual(fresh['travel now'], 'no depth yet');
    assert.ok(/^rest 2000, bottom -,/.test(fresh.range), fresh.range);
    assert.ok(/^255 or more LSB/.test(fresh['rest noise']), fresh['rest noise']);
    assert.strictEqual(fresh['held-down noise'], 'not measured yet');
    assert.strictEqual(fresh['spring speed'], 'not timed yet');
    assert.ok(Object.fromEntries(lib.learnRows(key, e({ way: 2 }))).range.includes('bottom 600,'), 'a falling sensor');
    assert.ok(/calibrate or wipe it$/.test(Object.fromEntries(lib.learnRows(key, e({ misfit: true }))).state));
    assert.deepStrictEqual(lib.learnRows(key, e({ state: s.disabled })), [['state', 'disabled']]);
    assert.deepStrictEqual(lib.learnRows(key, e({ state: s.no_switch })).map((r) => r[0]), ['state', 'travel now', 'range']);
    const all = allLearn();
    const sum = lib.learnSummary(all, 1100, (i) => K.key_ids[i]);
    const n = (st) => all.filter((x) => x.state === st).length;
    for (const [name, st] of Object.entries(s)) assert.ok(sum.includes(n(st) + ' ' + name.replace('_', ' ')), name + ': ' + sum);
    const bad = all.map((x, i) => (x.misfit && x.settled ? K.key_ids[i] : null)).filter(Boolean);
    assert.ok(bad.length > 0 && sum.includes('Calibration no longer fits: ' + bad.join(', ')), sum);
  });
  await test('wipe: one key or all; only our own Ack counts; refusals are errors', async () => {
    const one = scripted((b) => [vec('ack_wipe_all'), vec('ack_wipe_12')]);
    await lib.wipe(one.board, 12);
    assert.strictEqual(hex(one.t.sent[0]), golden.vectors.requests.find((r) => r.name === 'cal_wipe_12').bytes);
    const all = scripted(() => [vec('ack_wipe_12'), vec('ack_wipe_all')]);
    await lib.wipe(all.board, null);
    assert.strictEqual(hex(all.t.sent[0]), golden.vectors.requests.find((r) => r.name === 'cal_wipe_all').bytes);
    // somebody else's wipe of another key alone is no answer
    await assert.rejects(lib.wipe(scripted(() => vec('ack_wipe_all')).board, 12), /no answer/);
    await assert.rejects(lib.wipe(scripted(() => vec('ack_wipe_flash')).board, 12), /FlashError/);
    await assert.rejects(lib.wipe(scripted((b) => ack(b[0], 'UnknownCommand', 0)).board, 12), /update it/);
  });

  await test('wipe all: "no switch" keys are never sent, neither is the all-keys request while any mark is set', async () => {
    const pages = golden.vectors.answers.filter((a) => a.expect && a.expect.type === 'key_status');
    const sts = pages.flatMap((a) => a.expect.keys);
    const marked = sts.map((k, i) => (k.flags2 & K.flag2.NO_SWITCH ? i : -1)).filter((i) => i >= 0);
    const off = sts.map((k, i) => (k.flags & K.flag.DISABLED ? i : -1)).filter((i) => i >= 0);
    assert.ok(marked.length && off.length);
    const want = sts.map((_, i) => i).filter((i) => !marked.includes(i) && !off.includes(i));
    const reply = (marks) => (b) => {
      if (b[0] === K.cmd.CAL_WIPE) return ack(K.cmd.CAL_WIPE, 'Ok', b[1]);
      const r = vec('key_status_' + b[1]);
      if (!marks) for (let n = 0; n < K.keys_per_status; n++) r[4 + n * K.key_status_entry + 13] = 0;
      return r;
    };
    const wiped = (t) => t.sent.filter((b) => b[0] === K.cmd.CAL_WIPE).map((b) => b[1]);
    const some = scripted(reply(true));
    const steps = [];
    const r = await lib.wipeSwitched(some.board, (done, total) => steps.push(done + '/' + total));
    assert.deepStrictEqual(wiped(some.t), want);
    assert.deepStrictEqual([r.keys, r.marked], [want, marked]);
    assert.strictEqual(steps.length, want.length);
    const none = scripted(reply(false));
    await lib.wipeSwitched(none.board);
    assert.deepStrictEqual(wiped(none.t), [0xff], 'no mark to lose: one request');
    // a failure part way says how far it got
    let n = 0;
    const bad = scripted((b) => (b[0] === K.cmd.CAL_WIPE && n++ === 2 ? ack(b[0], 'FlashError', b[1]) : reply(true)(b)));
    await assert.rejects(lib.wipeSwitched(bad.board), new RegExp('^Error: 2 of ' + want.length + ' keys wiped.*FlashError'));
    assert.strictEqual(wiped(bad.t).length, 3, 'stops at the failure');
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
  // cancelAt: Cancel is pressed once the clock reaches it (ms)
  const clock = (cancelAt) => {
    const c = { t: 0, log: [] };
    c.io = { sleep: async (ms) => { c.t += ms; }, now: () => c.t, cancelled: () => cancelAt !== undefined && c.t >= cancelAt, log: (s, text) => c.log.push(s), progress: () => {} };
    return c;
  };
  const run = async (name, noise, cancelAt, skip) => {
    const m = mockBoard(golden.sessions[name], { noise });
    const board = new lib.Board(m.t, { timeoutMs: 300 });
    const c = clock(cancelAt);
    if (skip) c.io.skip = skip;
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
    assert.strictEqual(res.kept, null);
    assert.ok(c.t >= K.rest_wait_s * 1000);
    // the last key gets its lean before the save: the save comes at least last_key_lean_ms after it registered
    assert.ok(K.last_key_lean_ms >= 1000, 'lean time ' + K.last_key_lean_ms);
    assert.ok(c.log.includes('lean'), 'the page asked to keep leaning on the last key');
    assert.ok(c.t >= K.rest_wait_s * 1000 + K.last_key_lean_ms, 'saved before the last key had its lean: ' + c.t);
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
  await test('calibration: keys with no switch fitted are not waited for, the page is saved whole at once', async () => {
    // the keys the Rust session's statuses mark as having no switch
    const st = golden.vectors.answers.filter((a) => a.expect && a.expect.type === 'key_status').flatMap((a) => a.expect.keys);
    const skip = st.map((k, i) => (lib.keyCal(k).noSwitch ? i : -1)).filter((i) => i >= 0);
    assert.deepStrictEqual(skip, [17, 36, 55, 74]);
    const { m, c, res, err } = await run('no_switch', false, undefined, skip);
    assert.ifError(err);
    assert.ok(m.done(), 'the page left part of the Rust session unused');
    assert.strictEqual(res.partial, false);
    assert.strictEqual(res.kept, null);
    assert.ok(c.t < K.rest_wait_s * 1000 + K.skip_after_s * 1000, 'it waited for the keys with no switch: ' + c.t);
    // without the skip list the same board would be a partial save after the wait
    const r2 = await run('no_switch', false, undefined, []);
    assert.ok(r2.err, 'without skipping them the session cannot match');
  });
  await test('no switch: the key reads as such, has no meter, is dim and has no mark; the request and its answers', async () => {
    const F = K.flag, F2 = K.flag2;
    const answer = (n) => golden.vectors.answers.find((a) => a.name === n);
    const k = { raw: 2110, distance: 0, rest: 1888, bottom: 503, noise: 8, noise_bottom: 0, flags: F.CALIBRATED, flags2: F2.NO_SWITCH };
    const c = lib.keyCal(k);
    assert.ok(c.noSwitch && !c.calibrated && !c.learned && !c.disabled);
    assert.strictEqual(c.span, 1385);
    assert.deepStrictEqual(c.notes, []);
    assert.strictEqual(lib.meter(Object.assign({}, k, { distance: 700 })), null, 'no depth drawn, whatever the board says');
    for (const mode of ['idle', 'live', 'progress']) {
      const look = lib.keyLook(mode, c, false, false, false);
      assert.ok(look.cls.split(' ').includes('noswitch'), mode);
      assert.strictEqual(look.mark, '');
    }
    assert.ok(lib.keyLook('progress', c, true, false, false).cls.includes('done'), 'pressed with a magnet during a calibration: done');
    assert.ok(!lib.keyCal(Object.assign({}, k, { flags2: 0 })).noSwitch, 'an older board sends 0 there');
    assert.ok(!lib.keyCal({ raw: 0, distance: 0, rest: 0, bottom: 0, noise: 0, noise_bottom: 0, flags: 0 }).noSwitch, 'no flags2 at all');
    assert.deepStrictEqual([K.no_switch.rest_mv, K.no_switch.bottom_mv], [1500, 400]);
    assert.ok(lib.noSwitchSupported({ protocol: 10 }) && !lib.noSwitchSupported({ protocol: 9 }) && !lib.noSwitchSupported(null));
    // a bare sensor at 1.55 V (1923 counts at 3.3 V) is too close to the 1.5 V rest: 1.40 V fits it; one at the rest's
    // level or past it toward the bottom gets no offer
    assert.strictEqual(lib.noSwitchRestBelow(1923), 1400);
    assert.strictEqual(lib.noSwitchRestBelow(2100), null, 'the default already fits: no lower rest');
    assert.strictEqual(lib.noSwitchRestBelow(900), null, 'within 300 mV of the bottom');
    assert.strictEqual(lib.noSwitchRestBelow(218), null);
    // set, refused (the board says which key), forced, cleared, an older board
    const answers = [];
    const t = { send: async (b) => { t.sent.push(hex(b)); t.cb(answers.shift()); }, onReport: (cb) => { t.cb = cb; }, sent: [] };
    const board = new lib.Board(t, { timeoutMs: 300 });
    answers.push(unhex(answer('ack_no_switch_set').bytes));
    assert.deepStrictEqual(await lib.setNoSwitch(board, [12], true, false), { changed: 1 });
    assert.strictEqual(t.sent[0], golden.vectors.requests.find((r) => r.name === 'cal_no_switch_set').bytes);
    answers.push(unhex(answer('ack_no_switch_bad_key').bytes));
    assert.deepStrictEqual(await lib.setNoSwitch(board, [12], true, false), { refused: 12 });
    const refused = (status) => { const b = new Uint8Array(K.report_len); b[0] = K.cmd.CAL_NO_SWITCH; b[1] = K.status_names.indexOf(status); return b; };
    answers.push(refused('UnknownCommand'));
    await assert.rejects(lib.setNoSwitch(board, [12], true, false), /protocol 10/);
    answers.push(refused('WrongPhase'));
    await assert.rejects(lib.setNoSwitch(board, [12], false, false), /calibration is running/);
    answers.push(unhex(answer('ack_no_switch_set').bytes));
    await lib.setNoSwitch(board, [12], false, false);
    assert.strictEqual(t.sent[t.sent.length - 1], golden.vectors.requests.find((r) => r.name === 'cal_no_switch_clear').bytes);
    answers.push(unhex(answer('ack_no_switch_set').bytes));
    await lib.setNoSwitch(board, [12], true, false, 1400);
    assert.strictEqual(t.sent[t.sent.length - 1], hex(E.calNoSwitch([12], false, false, 1400, K.no_switch.bottom_mv)));
  });
  await test('page: a hidden row stays hidden (a class with its own display would show it)', () => {
    assert.ok(/\[hidden\] \{ display: none !important; \}/.test(html));
  });
  await test('page: a "No switch fitted" toggle in the key details, one key at a time, no dialog, no yellow', () => {
    assert.ok(/<input type="checkbox" id="noswitch">/.test(html), 'the toggle');
    assert.ok(/id="keyctl"/.test(html) && /id="noswitchlower"/.test(html));
    const app = grab('app');
    for (const s of ['lib.setNoSwitch(board, [i], on, false, restMv)', 'lib.noSwitchRestBelow(raw)', "$('noswitch').addEventListener('change'", 'lib.noSwitchSupported(infoNow)', 'skip,']) assert.ok(app.includes(s), s);
    assert.ok(!/Mark all|untouched keys/i.test(html), 'no "mark all untouched keys" button');
    const css = html.match(/<style>([\s\S]*?)<\/style>/)[1];
    assert.ok(/\.key\.noswitch rect\.cap \{ opacity/.test(css), 'dim');
  });
  await test('calibration: too many keys missing, gives up and keeps what was measured', async () => {
    const { m, c, res, err } = await run('give_up');
    assert.ifError(err);
    assert.ok(m.done(), 'the keep request or the statuses were not sent');
    assert.ok(c.t >= K.give_up_after_s * 1000);
    assert.strictEqual(res.left.length, 20);
    assert.deepStrictEqual(res.kept, { rest: K.num_keys, bottom: K.num_keys - 20 });
  });
  await test('calibration: Cancel in the press phase keeps the rests and the bottoms pressed', async () => {
    const { m, res, err } = await run('cancel_press', false, K.rest_wait_s * 1000 + 1500);
    assert.ifError(err);
    assert.ok(m.done(), 'the keep request or the statuses were not sent');
    assert.strictEqual(res.left, null);
    assert.deepStrictEqual(res.kept, { rest: K.num_keys, bottom: 12 });
    assert.strictEqual(lib.keptText(res.kept), 'rest for ' + K.num_keys + ' keys, bottom for 12; the rest keep their old calibration');
    assert.ok(/still learning/.test(lib.keptText({ rest: 50, bottom: 0 })));
    assert.ok(/^nothing saved/.test(lib.keptText({ rest: 0, bottom: 0 })));
  });
  await test('calibration: Cancel while leaning on the last key keeps every key', async () => {
    const { m, res, err } = await run('cancel_lean', false, K.rest_wait_s * 1000 + 700);
    assert.ifError(err);
    assert.ok(m.done());
    assert.deepStrictEqual(res.kept, { rest: K.num_keys, bottom: K.num_keys });
  });
  await test('calibration: Cancel during the rest measurement saves nothing', async () => {
    const { m, err } = await run('cancel_rest', false, K.rest_wait_s * 1000 + 300);
    assert.ok(err && /cancelled/.test(err.message), String(err));
    assert.ok(m.done(), 'no abort sent');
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

  // ---- dry mode against a mock board that replays the Rust sessions
  const fakeTimers = () => {
    const f = { fn: null, ms: 0, cleared: 0, set: 0 };
    f.t = { setInterval: (fn, ms) => { f.fn = fn; f.ms = ms; f.set++; return 7; }, clearInterval: (id) => { assert.strictEqual(id, 7); f.fn = null; f.cleared++; } };
    return f;
  };
  const dmRun = (name) => {
    const m = mockBoard(golden.sessions[name]);
    const board = new lib.Board(m.t, { timeoutMs: 300 });
    const f = fakeTimers();
    const changes = [];
    const dmode = new lib.DryMode(board, f.t, (x) => changes.push(x.state));
    return { m, board, f, dmode, changes };
  };
  const reqs = (name) => golden.sessions[name].map((s) => s.req);
  await test('dry: the beat is a third of the board\'s timeout, so one lost beat does not end it', () => {
    assert.strictEqual(lib.DRY_BEAT_MS, Math.floor(K.dry_timeout_ms / 3));
    assert.ok(lib.DRY_BEAT_MS * 2 < K.dry_timeout_ms);
    assert.ok(K.dry_timeout_ms <= 2000, 'a crashed page leaves the board mute for 2 s at most');
  });
  const M = K.dry_mode;
  await test('dry: on after typing, beats that never turn it on, off; no key mode is ever read or set', async () => {
    const { m, f, dmode, changes } = dmRun('dry');
    await dmode.arm();
    assert.strictEqual(dmode.state, 'on');
    assert.strictEqual(f.ms, lib.DRY_BEAT_MS);
    assert.strictEqual(f.set, 1);
    await f.fn(); await f.fn();
    assert.strictEqual(dmode.state, 'on');
    dmode.drop();
    assert.strictEqual(f.cleared, 1);
    assert.strictEqual(f.fn, null, 'the beat timer must be gone');
    assert.strictEqual(dmode.state, 'off');
    assert.ok(m.done(), 'the page did not replay the whole Rust session');
    assert.deepStrictEqual(m.st.sent, [E.dry(M.on_typed), E.dry(M.beat), E.dry(M.beat), E.dry(M.off)].map(hex));
    assert.ok(changes.includes('on'));
    assert.strictEqual(changes[changes.length - 1], 'off');
  });
  await test('dry: left on the board by Esc x3 / Fn x5: said so, no more beats, the next typed key turns it on again', async () => {
    const { m, f, dmode } = dmRun('dry_escaped');
    await dmode.arm();
    await f.fn();
    assert.strictEqual(dmode.state, 'off');
    assert.strictEqual(dmode.left, 'gesture');
    assert.strictEqual(f.fn, null);
    await dmode.arm();
    assert.strictEqual(dmode.state, 'on');
    assert.strictEqual(dmode.left, null);
    assert.ok(m.done());
  });
  await test('dry: a board that does not know the command is reported and the keyboard keeps typing', async () => {
    const { m, f, dmode } = dmRun('dry_refused');
    await assert.rejects(dmode.arm(), /refused dry mode: UnknownCommand/);
    assert.strictEqual(dmode.state, 'off');
    assert.strictEqual(f.set, 0, 'no beat timer after a failed start');
    assert.ok(m.done());
  });
  await test('dry: leaving while it starts ends off, with no beat', async () => {
    const { m, f, dmode } = dmRun('dry');
    const p = dmode.arm();
    dmode.drop(); // alt-tab before the board has answered
    await p;
    assert.strictEqual(dmode.state, 'off');
    assert.strictEqual(f.set, 0);
    assert.strictEqual(m.st.sent[m.st.sent.length - 1], hex(E.dry(M.off)), 'the last word to the board is off');
  });
  await test('dry: a board that is gone sends nothing more', async () => {
    const { m, f, dmode } = dmRun('dry');
    await dmode.arm();
    const n = m.st.sent.length;
    dmode.abandon();
    assert.strictEqual(f.fn, null);
    assert.strictEqual(m.st.sent.length, n);
  });
  await test('dry: a failed beat is reported, not thrown', async () => {
    const { m, f, dmode } = dmRun('dry');
    await dmode.arm();
    await f.fn();
    m.t.send = async () => { throw new Error('gone'); };
    await f.fn();
    assert.ok(dmode.error && /gone/.test(dmode.error.message));
  });
  await test('dry: only a key typed on purpose counts', () => {
    const k = (key, over) => lib.deliberateKey(Object.assign({ key, target: { tagName: 'BODY' }, isTrusted: true }, over));
    for (const key of ['a', 'Z', '1', ' ', ';', 'Enter', 'Backspace', 'ArrowUp']) assert.ok(k(key), key);
    for (const key of ['Alt', 'Tab', 'Meta', 'OS', 'Super', 'Shift', 'Control', 'AltGraph', 'CapsLock', 'Escape', 'F5', 'Unidentified', 'AudioVolumeUp']) assert.ok(!k(key), key);
    for (const over of [{ altKey: true }, { ctrlKey: true }, { metaKey: true }, { repeat: true }, { isTrusted: false }]) assert.ok(!k('a', over), JSON.stringify(over));
    assert.ok(!k('Enter', { target: { tagName: 'BUTTON' } }) && !k(' ', { target: { tagName: 'INPUT' } }));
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
  // ---- the page itself, run against a stub DOM: what turns dry on and off
  const runPage = () => {
    const listeners = {};
    const on = (who) => (type, fn) => { (listeners[who + ':' + type] = listeners[who + ':' + type] || []).push(fn); };
    const fire = async (who, type, ev) => { for (const fn of listeners[who + ':' + type] || []) fn(ev || {}); for (let i = 0; i < 20; i++) await new Promise((r) => setImmediate(r)); };
    const el = () => {
      const e = { textContent: '', innerHTML: '', hidden: false, className: '', children: [], style: {}, dataset: {},
        setAttribute() {}, addEventListener() {}, appendChild(c) { e.children.push(c); return c; },
        querySelector: () => el(), querySelectorAll: () => [] };
      return e;
    };
    const ids = {};
    const document = { visibilityState: 'visible', focused: true, hasFocus: () => document.focused, addEventListener: on('doc'),
      createElement: el, createElementNS: el,
      getElementById: (id) => ids[id] || (ids[id] = el()) };
    ids.data = { textContent: grab('data') };
    const window = { addEventListener: on('win') };
    const sent = [];
    const dryMode = { sent, escaped: false };
    const ctx = { document, window, navigator: {}, requestAnimationFrame() {}, console, Date, Promise, Uint8Array, DataView, JSON, Math,
      setTimeout, clearTimeout, setInterval: (fn) => { dryMode.beat = fn; return 1; }, clearInterval: () => { dryMode.beat = null; } };
    vm.createContext(ctx);
    vm.runInContext(grab('lib') + '\n' + grab('app') + '\n;globalThis.__connect = (t) => { board = new lib.Board(t, { timeoutMs: 300 }); dm = new lib.DryMode(board, timers, renderDry); buttons(); };', ctx);
    let cb = null;
    ctx.__connect({ onReport: (f) => { cb = f; }, send: async (b) => {
      sent.push(b[1]);
      const r = new Uint8Array(K.report_len);
      r[0] = K.cmd.DRY; r[2] = dryMode.escaped ? K.dry_detail.escaped : b[1] === K.dry_mode.off ? 0 : K.dry_detail.on;
      cb(r);
    } });
    const key = (k, over) => fire('doc', 'keydown', Object.assign({ key: k, target: { tagName: 'BODY' }, isTrusted: true }, over));
    return { fire, key, ids, document, dryMode, sent };
  };
  await test('page: load, focus and alt-tab into it send nothing; a letter goes dry and says how to leave', async () => {
    const p = runPage();
    await p.fire('win', 'focus'); await p.fire('doc', 'visibilitychange');
    await p.key('Alt'); await p.key('Tab', { altKey: true }); await p.key('Tab'); await p.key('Meta', { metaKey: true }); await p.key('Escape');
    await p.fire('win', 'focus');
    assert.deepStrictEqual(p.sent, []);
    assert.strictEqual(p.ids.dry.textContent, 'keyboard typing');
    await p.key('a');
    assert.deepStrictEqual(p.sent, [K.dry_mode.on_typed]);
    assert.strictEqual(p.ids.testtext.textContent, 'Dry: the board sends nothing to the PC. Esc x3 or Fn x5 to leave');
    assert.strictEqual(p.ids.dry.textContent, 'dry: keyboard sends nothing');
  });
  await test('page: blur and a hidden tab send dry off and stop the beat; coming back does not go dry', async () => {
    for (const leave of [(p) => p.fire('win', 'blur'), (p) => { p.document.visibilityState = 'hidden'; return p.fire('doc', 'visibilitychange'); }, (p) => p.fire('win', 'pagehide')]) {
      const p = runPage();
      await p.key('a');
      assert.ok(p.dryMode.beat);
      await leave(p);
      assert.deepStrictEqual(p.sent, [K.dry_mode.on_typed, K.dry_mode.off]);
      assert.strictEqual(p.dryMode.beat, null);
      p.document.visibilityState = 'visible';
      await p.fire('doc', 'visibilitychange'); await p.fire('win', 'focus');
      assert.strictEqual(p.sent.length, 2);
    }
  });
  await test('page: after Esc x3 / Fn x5 it says dry was left by the gesture, and only a new letter goes dry', async () => {
    const p = runPage();
    await p.key('a');
    p.dryMode.escaped = true;
    await p.dryMode.beat();
    await p.fire('win', 'focus');
    assert.ok(/left by Esc x3 \/ Fn x5/.test(p.ids.testtext.textContent), p.ids.testtext.textContent);
    await p.key('Escape');
    assert.deepStrictEqual(p.sent, [K.dry_mode.on_typed, K.dry_mode.beat]);
    p.dryMode.escaped = false;
    await p.key('b');
    assert.strictEqual(p.sent[2], K.dry_mode.on_typed);
  });
  await test('dry: the page uses no raw key modes, says "dry" everywhere, and the pill is the only yellow', () => {
    assert.ok(!/addEventListener\('focus'/.test(grab('app')), 'focus must not turn anything on');
    assert.ok(/\.pill\.dry/.test(html));
    assert.ok(!/quiet/i.test(html), 'a "quiet" label is left');
    assert.ok(!/setKeyModes|getKeyModes|TestMode|key_mode\.raw/.test(grab('app')), 'the page still touches key modes');
    assert.ok(html.includes('dry: keyboard sends nothing') && html.includes('keyboard typing'));
    assert.ok(!/confirm\(/.test(grab('app')), 'Calibrate must not open a dialog');
  });
  // ---- no yellow on the keys
  await test('keys: no state gets a warning class or a yellow style, calibrated looks like uncalibrated', () => {
    const F = K.flag;
    const key = (flags, over) => lib.keyCal(Object.assign({ raw: 4095, distance: 500, rest: 2000, bottom: 4095, noise: 4000, noise_bottom: 0, flags }, over));
    const states = [null];
    for (let flags = 0; flags < 256; flags++) for (const noise_bottom of [0, 1, 4000]) states.push(key(flags, { noise_bottom }));
    for (const flags of [0, F.CALIBRATED, F.CALIBRATED | F.PRESSED]) states.push(key(flags, { flags2: K.flag2.NO_SWITCH }));
    const allowed = ['key', 'done', 'off', 'learned', 'held', 'alt', 'sel', 'noswitch'];
    const seen = new Set();
    for (const mode of ['idle', 'live', 'progress']) for (const c of states) for (const done of [false, true]) for (const alt of [false, true]) for (const sel of [false, true]) {
      const look = lib.keyLook(mode, c, done, alt, sel);
      look.cls.split(' ').forEach((x) => seen.add(x));
      assert.ok(['', '\u2713', '\u00d7'].includes(look.mark), look.mark);
    }
    assert.deepStrictEqual([...seen].filter((x) => !allowed.includes(x)), []);
    // a calibrated key with every note there is looks like an uncalibrated one
    const noted = key(F.CALIBRATED | F.CLIPPING | F.NOISY);
    assert.deepStrictEqual(noted.notes, ['clipping', 'noisy', 'held-noise-unmeasured']);
    for (const mode of ['idle', 'live']) assert.deepStrictEqual(lib.keyLook(mode, noted, false, false, false), lib.keyLook(mode, key(0), false, false, false));
    assert.strictEqual(lib.noteText(noted.notes).split('. ').length, 3, 'every note has its words');
    assert.ok(lib.noteText(['held-noise-large']));
    // the key map's styles: none uses the warning colours or a literal colour, and no key rule is dashed
    const css = html.match(/<style>([\s\S]*?)<\/style>/)[1];
    const rules = css.split('\n').filter((l) => /\.key\b|svg#map/.test(l));
    assert.ok(rules.length > 5);
    for (const r of rules) assert.ok(!/--warn|--testbg|#[0-9a-f]{3}|yellow|orange|amber|gold|rgb|hsl|dasharray/i.test(r), r);
    // nothing else puts a class or a style on a key or its cap
    const app = grab('app');
    assert.ok(app.includes('lib.keyLook('));
    assert.strictEqual(app.split("e.g.setAttribute('class'").length, 2);
    assert.ok(!/\.(g|meter)\.(style|classList)|setAttribute\('(stroke|fill)/.test(app));
  });
  // ---- legends fit their key caps
  await test('legend: every form fits the cap (width estimate), long ones shrink then get cut, full text stays whole', () => {
    const capW = JSON.parse(grab('data')).layout.keycap;
    const kind = K.action_kind;
    const layers = K.layer_names, slots = K.slot_names;
    const acts = [];
    for (let l = 0; l < K.num_layers; l++) for (const kd of [kind.MO, kind.TG, kind.TO]) acts.push([kd, l, 0, 0]);
    for (let sl = 0; sl < slots.length; sl++) acts.push([kind.PROFILE, sl, 0, 0]);
    acts.push([kind.MOD_TAP, 0x04, 0xe1, 0], [kind.MOD_TAP, 0x2c, 0xe0, 0], [kind.ONE_SHOT, 0xe1, 0, 0], [kind.KEY_MODS, 0x06, 0x11, 0], [kind.CMD, 5, 0, 0]);
    for (let u = 4; u < 0x60; u++) acts.push([kind.KEY, u, 0, 0]);
    for (const a of acts) {
      const g = lib.actionLegend(a);
      for (const [text, base, min] of [[g.main, g.sub ? 4.4 : 4.2, 2.6], [g.sub, 3, 2.2]]) {
        if (!text) continue;
        const f = lib.fitLegend(text, capW, base, min);
        assert.ok(f.size >= min && f.size <= base, text + ' size ' + f.size);
        assert.ok(lib.textWidth(f.text, f.size) <= capW, JSON.stringify(a) + ' "' + f.text + '" is ' + lib.textWidth(f.text, f.size) + ' wide in a ' + capW + ' cap');
      }
      assert.ok(lib.actionLabel(a).length >= (g.main + g.sub).length - 3 || g.sub, 'the full label is kept');
    }
    assert.deepStrictEqual(lib.actionLegend([kind.MOD_TAP, 0x04, 0xe1, 0]), { main: 'a', sub: 'Shift' }, 'tap big, hold small');
    assert.deepStrictEqual(lib.actionLegend([kind.MO, 5, 0, 0]), { main: 'Command', sub: 'hold' });
    assert.deepStrictEqual(lib.actionLegend([kind.PROFILE, 1, 0, 0]), { main: 'Typing', sub: 'profile' });
    const cut = lib.fitLegend('a-very-long-legend-text', capW, 4.2, 2.6);
    assert.ok(cut.text.endsWith('\u2026') && cut.size === 2.6);
    assert.deepStrictEqual(lib.fitLegend('a', capW, 4.2, 2.6), { text: 'a', size: 4.2 });
  });
  await test('legend: the key map has no text selection and room for the rotated thumb keys', () => {
    assert.ok(/user-select:\s*none/.test(html));
    assert.ok(/rot/.test(grab('app')) && /Math\.cos/.test(grab('app')), 'the view box follows the rotated keys');
  });
  await test('meter: every key of the Rust answers gets a number in 0..1 or null', () => {
    for (const v of golden.vectors.answers) {
      if (v.expect && v.expect.type === 'key_status') for (const k of v.expect.keys) {
        const m = lib.meter(k);
        assert.ok(m === null || (m >= 0 && m <= 1), String(m));
        assert.strictEqual(m === null, !(k.flags & (K.flag.CALIBRATED | K.flag.LEARNED)) || !!(k.flags & K.flag.DISABLED) || !!(k.flags2 & K.flag2.NO_SWITCH));
      }
    }
  });


  // ---- what the board ships with: every key of every layer of every profile reads as words
  // Every slot's default layers as GetKeymap would give them (the Rust side wrote them): defaults[slot][layer][key].
  const defaults = golden.default_keymaps.map((slot) => slot.map((hexLayer) => hexLayer.match(/.{8}/g).map((h) => Array.from(unhex(h)))));
  const BAD = [
    [/0x[0-9a-f]+/i, 'a hex code'], [/knob/i, '"Knob"'], [POSITION, 'a position name'], [/KC_|_|nohrm|\bMO\b|\bTG\b|\bTO\b|\bOS\b|HostCmd/, 'an internal name'],
    [/^(base|fn|mouse|nav|cmd|gaming|typing|steno|raw|none|\?)$/, 'an internal name'], [/undefined|null|NaN|object/, 'a broken value'],
  ];
  const readable = (texts, what) => {
    for (const t of texts) for (const [re, why] of BAD) assert.ok(!re.test(t), what + ' shows ' + why + ': ' + JSON.stringify(t));
  };
  const PRIO = [0, 2, 1, 1, 1, 1];
  await test('legend: every key of every layer of every default profile is a readable word that fits its cap', () => {
    const capW = JSON.parse(grab('data')).layout.keycap;
    assert.strictEqual(defaults.length, K.num_slots);
    defaults.forEach((maps, slot) => {
      assert.strictEqual(maps.length, K.num_layers);
      maps.forEach((layer, l) => {
        assert.strictEqual(layer.length, K.num_keys);
        lib.resolveLegend(maps, 1 | (1 << l), PRIO, slot).forEach((g, i) => {
          const what = K.slot_names[slot] + '/' + K.layer_names[l] + ' key ' + K.key_ids[i];
          assert.ok(g.main && g.label, what + ' has no legend');
          // the action itself too: in the steno slot the sound hides what the layer holds
          const own = layer[i][0] === K.action_kind.TRANSPARENT ? [] : [lib.actionLabel(layer[i]), lib.actionLegend(layer[i]).main, lib.actionLegend(layer[i]).sub];
          readable([g.main, g.sub, g.label, ...own], what);
          assert.ok(g.main !== 'Other' && !/Media key|does not know|without a name/.test(g.label), what + ' fell back: ' + g.label);
          for (const [text, base, min] of [[g.main, g.sub ? 4.4 : 4.2, 2.6], [g.sub, 3, 2.2]]) {
            if (text) assert.strictEqual(lib.fitLegend(text, capW, base, min).text, text, what + ' is cut off on the cap');
          }
        });
      });
    });
  });
  await test('legend: any action on any key reads as words (every kind and argument, unknown ones too)', () => {
    const kind = K.action_kind;
    const acts = [];
    for (const kd of Object.values(kind)) {
      for (let u = 0; u < 256; u++) acts.push([kd, u, 0, 0], [kd, u, 0x11, 0]);
      for (let u = 0x100; u < 0x300; u++) acts.push([kd, u & 255, u >> 8, 0]);
    }
    for (let u = 0; u < 256; u++) acts.push([kind.MOD_TAP, 4, u, 0]);
    for (let kd = 0; kd < 5; kd++) {
      for (let u = 0; u < 256; u += 5) { const v = ((kd << 8) | u) * 4097; acts.push([kind.TAP_DANCE, v & 255, (v >> 8) & 255, v >> 16]); }
    }
    for (const a of acts) readable([lib.actionLabel(a), lib.actionLegend(a).main, lib.actionLegend(a).sub], JSON.stringify(a));
  });
  await test('legend: every keycode, media, LED, knob and mouse code the firmware and the CLI name has its own legend', () => {
    const kc = fs.readFileSync(path.join(root, 'firmware/calib/src/kc.rs'), 'utf8');
    const hidRs = fs.readFileSync(path.join(root, 'firmware/common/src/hid.rs'), 'utf8');
    const list = (name) => kc.slice(kc.indexOf('const ' + name), kc.indexOf('\n];', kc.indexOf('const ' + name)));
    const hkConst = (n) => Number(new RegExp('pub const ' + n + ': u8 = (0x[0-9A-F]+);').exec(hidRs)[1]);
    const usages = [...list('KEYS:').matchAll(/\(\s*(0x[0-9A-F]+|hk::(\w+)),\s*"KC_/g)].map((m) => (m[2] ? hkConst(m[2]) : Number(m[1])));
    const consumers = [...list('CONSUMER:').matchAll(/\((0x[0-9A-F]+),/g)].map((m) => Number(m[1]));
    const mod = hidRs.slice(hidRs.indexOf('pub mod consumer'), hidRs.indexOf('\n}', hidRs.indexOf('pub mod consumer')));
    consumers.push(...[...mod.matchAll(/: u16 = (0x[0-9A-F]+);/g)].map((m) => Number(m[1])));
    assert.ok(usages.length > 100 && consumers.length > 35, 'the lists were read: ' + usages.length + ', ' + consumers.length);
    const kind = K.action_kind;
    for (const u of usages) assert.notStrictEqual(lib.actionLegend([kind.KEY, u, 0, 0]).main, 'Other', 'usage ' + u);
    for (const u of consumers) assert.notStrictEqual(lib.actionLabel([kind.CONSUMER, u & 255, u >> 8, 0]), 'Media key', 'consumer ' + u);
    for (let n = 0; n < 5; n++) assert.notStrictEqual(lib.actionLabel([kind.LED, n, 0, 0]), 'LED', 'LED code ' + n);
    for (let n = 0; n < 14; n++) assert.notStrictEqual(lib.actionLabel([kind.KNOB, n, 0, 0]), 'Analog key', 'knob code ' + n);
    for (const n of [0, 1, 2, 3, 4, 5, 6, 7, 0x11, 0x12, 0x13, 0x14, 0x15]) assert.ok(!/^Mouse( button)?$/.test(lib.actionLabel([kind.MOUSE, n, 0, 0])), 'mouse code ' + n);
  });
  await test('legend: in the steno slot a steno key shows its sound unless a layer above binds it', () => {
    const steno = K.slot_names.indexOf('steno'), typing = K.slot_names.indexOf('typing');
    const shown = lib.resolveLegend(defaults[steno], 1, PRIO, steno);
    const fn = lib.resolveLegend(defaults[steno], 3, PRIO, steno);
    const at = (id) => K.key_ids.indexOf(id);
    const want = { R4C2: 'S-', R3C3: 'T-', R4C3: 'K-', R3C4: 'P-', R4C4: 'W-', R3C5: 'H-', R4C5: 'R-', T1: 'A', T2: 'O', T3: 'E', T4: 'U',
      R3C7: '*', R4C7: '*', R3C8: '-F', R4C8: '-R', R3C9: '-P', R4C9: '-B', R3C10: '-L', R4C10: '-G', R3C11: '-T', R4C11: '-S', R3C12: '-D',
      R4C12: '-Z', R2C2: '#', R2C11: '#', R5C2: '#', R3C2: 'ə', R3C6: '+', R4C6: '+' };
    for (const [id, sound] of Object.entries(want)) {
      assert.strictEqual(shown[at(id)].main, sound, id);
      const own = defaults[steno][1][at(id)];
      if (own[0] === K.action_kind.TRANSPARENT) assert.strictEqual(fn[at(id)].main, sound, id + ' falls through with Fn held');
      else assert.deepStrictEqual(fn[at(id)], lib.resolveLegend(defaults[typing], 3, PRIO, typing)[at(id)], id + ' shows its Fn action');
    }
    assert.strictEqual(fn[at('R3C7')].main, 'Home');
    assert.strictEqual(fn[at('T2')].main, 'O');
    assert.strictEqual(K.steno_keys.filter(Boolean).length, 37, 'and no other key');
    // outside the steno slot the same keys are what they type
    assert.strictEqual(lib.resolveLegend(defaults[typing], 1, PRIO, typing)[at('R4C3')].main, 's');
  });

  // ---- live page: layers and legends, selection, polling, connecting by itself
  const ans = (name) => golden.vectors.answers.find((a) => a.name === name);
  await test('layers: the active layers and the legend of a key come from the keymap pages the Rust side wrote', () => {
    const km = lib.decode(K.cmd.GET_KEYMAP, unhex(ans('keymap_page').bytes));
    assert.deepStrictEqual(km.actions.map(lib.actionLabel),
      ['a', 'Ctrl+c', 'Mute', 'Fn (hold)', 'Nav layer (hold)', 'Tab (tap), Shift (hold)', '', 'Does nothing', 'Mouse ←',
        'Typing profile (Gaming while game mode is on)', 'a, twice: hold Fn', 'Shift (one-shot)', 'Command "D" for the computer (keymux runs what you map to it)', 'Bright+ screen']);
    const ly = lib.decode(K.cmd.GET_LAYERS, unhex(ans('layers').bytes));
    assert.strictEqual(ly.on, 3);
    assert.strictEqual(ly.priority.length, K.num_layers);
    // base has 'x' on every key, the fn layer (priority 2) overrides key 0 and is transparent elsewhere
    const key = (u) => [K.action_kind.KEY, u, 0, 0], clear = [K.action_kind.TRANSPARENT, 0, 0, 0];
    const maps = Array.from({ length: K.num_layers }, () => null);
    maps[0] = Array.from({ length: K.num_keys }, () => key(0x1b));
    maps[1] = Array.from({ length: K.num_keys }, (_, i) => (i === 0 ? key(0x3a) : clear));
    const base = lib.resolveLegend(maps, 1, ly.priority);
    assert.strictEqual(base[0].label, 'x'); assert.strictEqual(base[0].layer, 0);
    const fn = lib.resolveLegend(maps, 3, ly.priority);
    assert.deepStrictEqual(fn[0], { label: 'F1', layer: 1, main: 'F1', sub: '' });
    assert.deepStrictEqual(fn[1], { label: 'x', layer: 0, main: 'x', sub: '' });
    assert.strictEqual(lib.resolveLegend([null, null, null, null, null, null], 3, ly.priority)[0].label, '', 'layers not read yet: nothing');
    assert.ok(K.layer_names.length === K.num_layers && K.layer_names[1] === 'fn');
  });
  await test('layers: the board reads a whole layer in pages and the active slot with one request', async () => {
    const page = unhex(ans('keymap_page').bytes);
    const prof = unhex(golden.vectors.answers.find((a) => a.name === 'profile_info').bytes);
    const t = { send: async (b) => {
      if (b[0] === K.cmd.GET_KEYMAP) { const r = Uint8Array.from(page); r[2] = b[1]; r[3] = b[2]; r[4] = b[3]; t.cb(r); }
      else if (b[0] === K.cmd.PROFILE_INFO) t.cb(prof);
      else if (b[0] === K.cmd.GET_LAYERS) t.cb(unhex(ans('layers').bytes));
    }, onReport: (cb) => { t.cb = cb; } };
    const board = new lib.Board(t, { timeoutMs: 300 });
    const l = await board.keymapLayer(2, 1);
    assert.strictEqual(l.length, K.num_keys);
    assert.strictEqual(typeof (await board.activeSlot()), 'number');
    assert.strictEqual((await board.layers(2)).on, 3);
  });
  await test('selection: click selects, the same key again lets go, another key switches, Esc and empty space let go', () => {
    let sel = -1;
    sel = lib.nextSelection(sel, 5); assert.strictEqual(sel, 5);
    sel = lib.nextSelection(sel, 5); assert.strictEqual(sel, -1);
    sel = lib.nextSelection(sel, 5); sel = lib.nextSelection(sel, 6); assert.strictEqual(sel, 6);
    sel = lib.nextSelection(sel, null); assert.strictEqual(sel, -1, 'Esc / empty space');
    assert.strictEqual(lib.nextSelection(-1, null), -1);
  });
  await test('page: no toggles or read buttons are left, selection and live wiring are there', () => {
    for (const id of ['auto', 'live', 'refresh', 'profile']) assert.ok(!new RegExp('id="' + id + '"').test(html), 'element ' + id + ' is still there');
    for (const s of ["ev.key === 'Escape'", 'lib.nextSelection', 'navigator.hid.getDevices'.replace('navigator.hid.', ''), 'new lib.Connector', 'new lib.Poller', 'connector.start()']) assert.ok(html.includes(s), s);
    assert.ok(!/Read status|Read profile/.test(html));
    assert.ok(!/\$\('auto'\)|\$\('live'\)/.test(html));
  });

  // the Poller against a fake board whose state the test changes between sweeps
  const fakeLive = () => {
    const st = { slot: 0, on: 1, keyDown: false, calibrated: false, fail: null, calls: [], clock: 0 };
    const key = (i) => ({ raw: 1000, distance: st.keyDown && i === 0 ? 500 : 0, rest: 1000, bottom: 2000, noise: 1, noise_bottom: 2,
      flags: (st.calibrated ? K.flag.CALIBRATED : 0) | (st.keyDown && i === 0 ? K.flag.PRESSED : 0) });
    const board = {
      learn: async () => { st.calls.push('learn'); return null; },
      statuses: async () => { st.calls.push('statuses'); if (st.fail) throw st.fail; return Array.from({ length: K.num_keys }, (_, i) => key(i)); },
      activeSlot: async () => st.slot,
      layers: async () => ({ slot: st.slot, on: st.on, priority: [0, 2, 1, 1, 1, 1] }),
      keymapLayer: async (slot, l) => { st.calls.push('keymap' + l); return Array.from({ length: K.num_keys }, () => (l === 1 ? [K.action_kind.KEY, 0x3a, 0, 0] : [K.action_kind.KEY, 4 + slot, 0, 0])); },
      info: async () => { st.calls.push('info'); return { page_error: 0 }; },
      profile: async () => { st.calls.push('profile'); return { info: { active: st.slot }, keys: [] }; },
      plover: async () => { st.calls.push('plover'); return null; },
      extras: async (s) => { st.calls.push('extras' + s); return { mode: 0, wasd: [0, 0, 0, 0], tap_hold: 150 }; },
    };
    return { st, board, io: { now: () => st.clock, sleep: async (ms) => { st.clock += ms + 50; } } };
  };
  await test('live: layers, status, calibration and slow reads follow the board without any button, and repeat', async () => {
    const f = fakeLive();
    const got = { status: [], layers: [], keymaps: 0, info: 0, profile: 0, plover: 0, extras: 0, extrasSeen: [], err: null };
    let p;
    const on = {
      status: (s) => { got.status.push(s); if (got.status.length === 3) { f.st.on = 3; f.st.keyDown = true; } if (got.status.length === 5) f.st.calibrated = true;
        if (got.status.length === 7) f.st.slot = 2; if (got.status.length >= 400) p.stop(); },
      learn: () => {}, layers: (l) => got.layers.push(l), keymaps: () => { got.keymaps++; }, info: () => { got.info++; }, profile: () => { got.profile++; },
      plover: () => { got.plover++; }, extras: (e) => { got.extras++; got.extrasSeen.push(e); }, error: (e) => { got.err = e; },
    };
    p = new lib.Poller(f.board, f.io, on);
    await p.run();
    assert.ifError(got.err);
    assert.strictEqual(got.layers[0].on, 1);
    assert.ok(got.layers.some((l) => l.on === 3), 'holding Fn shows up in the next sweep');
    assert.ok(got.status.some((s) => s[0].flags & K.flag.PRESSED));
    assert.ok(got.status.some((s) => !(s[0].flags & K.flag.CALIBRATED)) && got.status[got.status.length - 1][5].flags & K.flag.CALIBRATED, 'calibration shows without reconnecting');
    assert.ok(got.layers.some((l) => l.slot === 2), 'a profile switch shows');
    // only the gaming profile's WASD runs: the page reads slot 0's, whatever is active, and says which is active
    assert.ok(f.st.calls.includes('extras0') && !f.st.calls.some((c) => /^extras[1-9]/.test(c)), 'the gaming slot\'s WASD');
    assert.ok(got.extrasSeen.some((e) => e.slot === 0 && e.active === 2), JSON.stringify(got.extrasSeen));
    assert.ok(f.st.calls.includes('keymap5') && f.st.calls.filter((c) => c === 'keymap1').length >= 2, 'keymaps are read again');
    assert.ok(got.info >= 2 && got.profile >= 2 && got.plover >= 1 && got.extras >= 1, JSON.stringify(got.info + ',' + got.profile + ',' + got.plover + ',' + got.extras));
    // the legend the page would draw, holding Fn
    const maps = []; for (let l = 0; l < K.num_layers; l++) maps.push(await f.board.keymapLayer(0, l));
    assert.strictEqual(lib.resolveLegend(maps, 3, [0, 2, 1, 1, 1, 1])[10].label, 'F1');
  });
  // A board whose key status is slow (19 requests of `chunk` ms each, on the fake clock); Fn goes down and up mid-sweep
  await test('live: a held layer key shows its layer within 50 ms, also while a key status read is slow', async () => {
    for (const chunk of [2, 30]) {
      const f = fakeLive();
      const tick = (ms) => { f.st.clock += ms; f.st.on = f.st.clock >= 1000 && f.st.clock < 1200 ? 3 : 1; };
      f.board.statuses = async (between) => { for (let i = 0; i < 19; i++) { tick(chunk); await between(); } return []; };
      f.board.activeSlot = async () => { tick(1); return 0; };
      const layers = f.board.layers;
      f.board.layers = async () => { tick(1); return layers(); };
      f.io.sleep = async (ms) => tick(ms);
      const seen = [];
      let p;
      p = new lib.Poller(f.board, f.io, {
        status() { if (f.st.clock > 2500) p.stop(); }, learn() {}, layers: (l) => seen.push([f.st.clock, l.on]), keymaps() {}, info() {},
        profile() {}, plover() {}, extras() {}, error: (e) => assert.fail(e.message),
      });
      await p.run();
      const shown = seen.find((x) => x[1] === 3), left = seen.find((x) => x[0] >= 1200 && x[1] === 1);
      assert.ok(shown && shown[0] - 1000 <= 50 + chunk, 'held, chunk ' + chunk + ': ' + JSON.stringify(shown));
      assert.ok(left && left[0] - 1200 <= 50 + chunk, 'let go, chunk ' + chunk + ': ' + JSON.stringify(left));
    }
  });
  await test('another program reading the board: every key keeps its own status', async () => {
    // every report reaches both programs: a page the other one asked for arrives before this request's answer
    const pages = [];
    for (let first = 0; first < K.num_keys; first += K.keys_per_status) pages.push(first);
    let n = 0;
    const t = { send: async (b) => {
      const other = pages[(n++ * 7 + 3) % pages.length];
      t.cb(unhex(ans('key_status_' + other).bytes));
      t.cb(unhex(ans('key_status_' + b[1]).bytes));
    }, onReport: (cb) => { t.cb = cb; } };
    const want = pages.flatMap((p) => ans('key_status_' + p).expect.keys.map((k) => k.raw));
    const got = await new lib.Board(t, { timeoutMs: 300 }).statuses();
    assert.deepStrictEqual(got.map((k) => k.raw), want);
  });
  await test('live: the board reads run the in-between step after every request', async () => {
    const t = { send: () => t.cb(unhex(ans('key_status_' + t.first).bytes)), onReport: (f) => { t.cb = f; } };
    const board = new lib.Board({ send: (b) => { t.first = b[1]; t.send(); }, onReport: t.onReport });
    let n = 0;
    try { await board.statuses(async () => { n++; if (n === 2) throw new Error('enough'); }); } catch (e) { assert.strictEqual(e.message, 'enough'); }
    assert.strictEqual(n, 2);
  });
  await test('live: an error stops the poller and is reported once; stop() ends it quietly', async () => {
    const f = fakeLive();
    const errs = [];
    const p = new lib.Poller(f.board, f.io, { status: () => { f.st.fail = new Error('gone'); }, learn() {}, layers() {}, keymaps() {}, info() {}, profile() {}, plover() {}, extras() {}, error: (e) => errs.push(e.message) });
    await p.run();
    assert.deepStrictEqual(errs, ['gone']); // the first sweep succeeded; the second fails, once
    const f2 = fakeLive(); f2.st.fail = new Error('gone');
    const errs2 = [];
    await new lib.Poller(f2.board, f2.io, { status() {}, learn() {}, layers() {}, keymaps() {}, info() {}, profile() {}, plover() {}, extras() {}, error: (e) => errs2.push(e.message) }).run();
    assert.deepStrictEqual(errs2, ['gone']);
    const f3 = fakeLive(); f3.st.fail = new Error('x');
    const q = new lib.Poller(f3.board, f3.io, { error: () => assert.fail('reported after stop') }); q.stop(); await q.run();
  });

  // connecting by itself
  const fakeHid = (granted) => {
    const h = { granted, handlers: { connect: [], disconnect: [] }, requested: 0, nextPick: null };
    h.getDevices = async () => h.granted.slice();
    h.requestDevice = async () => { h.requested++; return h.nextPick ? [h.nextPick] : []; };
    h.addEventListener = (n, f) => h.handlers[n].push(f);
    h.fire = (n, device) => h.handlers[n].forEach((f) => f({ device }));
    return h;
  };
  const dev = (name) => ({ name, vendorId: K.vid, productId: K.pid_app });
  const connTimers = { setTimeout: (f) => setTimeout(f, 1) };
  await test('connect: a board allowed before opens on load without a click, no permission prompt', async () => {
    const d = dev('a'); const hid = fakeHid([d]); const seen = [];
    const c = new lib.Connector(hid, () => true, async (x) => { seen.push(x.name); }, connTimers);
    assert.strictEqual(await c.start(), true);
    assert.deepStrictEqual(seen, ['a']);
    assert.strictEqual(hid.requested, 0);
  });
  await test('connect: first time (nothing allowed) waits for the button, which asks once', async () => {
    const hid = fakeHid([]); const seen = [];
    const c = new lib.Connector(hid, () => true, async (x) => { seen.push(x.name); }, connTimers);
    assert.strictEqual(await c.start(), false);
    assert.deepStrictEqual(seen, []);
    hid.nextPick = dev('b');
    assert.strictEqual(await c.request([{}]), true);
    assert.deepStrictEqual(seen, ['b']);
    assert.strictEqual(hid.requested, 1);
  });
  await test('connect: unplug and replug (or a reflash) reconnects by itself', async () => {
    const d = dev('a'); const hid = fakeHid([d]); const seen = [];
    const c = new lib.Connector(hid, (x) => x.vendorId === K.vid, async (x) => { seen.push(x.name); }, connTimers);
    await c.start();
    hid.fire('disconnect', d); c.detached();
    hid.fire('connect', dev('a2')); // the same board back, a new device object
    await new Promise((r) => setTimeout(r, 20));
    assert.deepStrictEqual(seen, ['a', 'a2']);
    hid.fire('connect', dev('a3')); // already connected: ignored
    await new Promise((r) => setTimeout(r, 20));
    assert.deepStrictEqual(seen, ['a', 'a2']);
    hid.fire('connect', { name: 'mouse', vendorId: 1, productId: 2 });
    const c2 = new lib.Connector(fakeHid([]), (x) => x.vendorId === K.vid, async () => assert.fail('other device'), connTimers);
    await c2.start();
  });
  await test('connect: a board that is still starting is retried, then the page gives up and reports', async () => {
    const hid = fakeHid([dev('a')]); let n = 0; const errs = [];
    const c = new lib.Connector(hid, () => true, async () => { if (++n < 3) throw new Error('busy'); }, connTimers, { retryMs: 1, retries: 5, onError: (e) => errs.push(e.message) });
    await c.start();
    assert.strictEqual(n, 3); assert.strictEqual(errs.length, 2);
    const c2 = new lib.Connector(fakeHid([dev('a')]), () => true, async () => { throw new Error('never'); }, connTimers, { retryMs: 1, retries: 3 });
    await c2.start(); // returns, does not loop forever
  });
  await test('connect: after Disconnect nothing reconnects until Connect is pressed (and that needs no prompt)', async () => {
    const d = dev('a'); const hid = fakeHid([d]); const seen = [];
    const c = new lib.Connector(hid, () => true, async (x) => { seen.push(x.name); }, connTimers);
    await c.start();
    c.manualDisconnect();
    hid.fire('connect', d); await c.rescan();
    await new Promise((r) => setTimeout(r, 10));
    assert.deepStrictEqual(seen, ['a']);
    await c.request([{}]);
    assert.deepStrictEqual(seen, ['a', 'a']);
    assert.strictEqual(hid.requested, 0);
  });


  // ---- the page's own script, run against a stub DOM and a fake WebHID board that answers from the Rust golden bytes
  await test('page: opens by itself, shows the live legend, selection toggles, replug reconnects', async () => {
    const mkEl = (tag) => {
      const el = { tag, children: [], style: {}, _l: {}, _q: {}, textContent: '', _h: '', hidden: false, disabled: false, className: '', value: 0, max: 1,
        scrollTop: 0, scrollHeight: 0, attrs: {},
        setAttribute(k, v) { this.attrs[k] = v; }, addEventListener(n, f) { (this._l[n] = this._l[n] || []).push(f); }, removeEventListener() {},
        appendChild(c) { this.children.push(c); return c; },
        querySelector(q) { return (this._q[q] = this._q[q] || mkEl(q)); }, querySelectorAll() { return []; }, closest() { return null; },
        fire(n, ev) { (this._l[n] || []).forEach((f) => f(ev || { target: this })); } };
      Object.defineProperty(el, 'innerHTML', { get() { return this._h; }, set(v) {
        this._h = v; if (/<(td|dt|dd)/.test(v)) el.children = (v.match(/<(td|dt|dd)\b/g) || []).map(() => mkEl('c'));
      } });
      return el;
    };
    const ids = {};
    const preset = () => { ids.data = mkEl('data'); ids.data.textContent = grab('data'); };
    preset();
    const doc = { getElementById: (i) => (ids[i] = ids[i] || mkEl(i)), createElementNS: (_, t) => mkEl(t), createElement: (t) => mkEl(t),
      addEventListener(n, f) { (doc._l[n] = doc._l[n] || []).push(f); }, _l: {}, visibilityState: 'visible', hasFocus: () => true };
    const hidL = { connect: [], disconnect: [] };
    let layerOn = 3; const sentCmds = []; const wipes = []; let confirms = 0; let progressPolls = 0;
    const answerFor = (b) => {
      const a = (name) => unhex(golden.vectors.answers.find((x) => x.name === name).bytes);
      switch (b[0]) {
        case K.cmd.INFO: { const r = a('info'); for (let i = 0; i < 4; i++) r[6 + i] = (K.table_hash >>> (8 * i)) & 255; return r; } // this page's own key table
        case K.cmd.KEY_STATUS: return a('key_status_' + b[1]);
        case K.cmd.PROFILE_INFO: return a('profile_info');
        case K.cmd.LEARN_STATUS: return a('learn_status_' + b[1]);
        case K.cmd.CAL_WIPE: { wipes.push(b[1]); const r = new Uint8Array(K.report_len); r[0] = b[0]; r[2] = b[1]; return r; }
        case K.cmd.GET_LAYERS: { const r = a('layers'); r[2] = b[1]; r[4 + K.num_layers] = layerOn; return r; }
        case K.cmd.DRY: { const r = new Uint8Array(K.report_len); r[0] = b[0]; r[2] = b[1] === K.dry_mode.off ? 0 : K.dry_detail.on; return r; }
        case K.cmd.CAL_ABORT: case K.cmd.CAL_REST: case K.cmd.CAL_PRESS: { const r = new Uint8Array(K.report_len); r[0] = b[0]; return r; }
        // the rest is done at the first poll, then twelve keys are done (the press phase)
        case K.cmd.CAL_PROGRESS: { const r = a('progress_press'); r[2] = progressPolls++ ? K.phase.Press : K.phase.RestDone; return r; }
        case K.cmd.CAL_SAVE_DONE: { const r = new Uint8Array(K.report_len); r[0] = b[0]; r[2] = 12; r[3] = K.num_keys; return r; }
        case K.cmd.GET_KEYMAP: { const r = a('keymap_page'); r[2] = b[1]; r[3] = b[2]; r[4] = b[3]; if (b[2] === 0 && b[3] === 0) { r[6] = K.action_kind.KEY; r[7] = 0x1b; r[8] = 0; r[9] = 0; } return r; }
        case K.cmd.HOST_HEARTBEAT: return a('heartbeat_raw_on');
        case K.cmd.GET_KEY_MODES: return a('key_modes');
        case K.cmd.SET_KEY_MODES: return a('ack_set_key_modes');
        case K.cmd.GET_PROFILE: { const r = a('profile_keys'); r[2] = b[1]; r[3] = b[2]; return r; }
        case K.cmd.GET_EXTRAS: { const r = a('extras'); r[2] = b[1]; return r; }
        case K.cmd.GET_STROKE: { const r = a('stroke_crack_levels'); r[2] = b[1]; return r; }
        default: { const r = new Uint8Array(K.report_len); r[0] = b[0]; r[1] = K.status_names.indexOf('UnknownCommand'); return r; }
      }
    };
    const mkDev = () => {
      const d = { vendorId: K.vid, productId: K.pid_app, collections: [{ usagePage: K.usage_page }], opened: false, productName: 'lykboard', _l: [], opens: 0,
        async open() { d.opened = true; d.opens++; }, async close() { d.opened = false; },
        addEventListener(n, f) { if (n === 'inputreport') d._l.push(f); }, removeEventListener(n, f) { d._l = d._l.filter((x) => x !== f); },
        async sendReport(id, bytes) {
          if (!d.opened) throw new Error('closed');
          sentCmds.push(bytes[0]);
          const r = answerFor(bytes);
          setTimeout(() => d._l.forEach((f) => f({ data: new DataView(r.buffer, r.byteOffset, r.byteLength) })), 0);
        } };
      return d;
    };
    const d1 = mkDev();
    const hid = { getDevices: async () => [d1], requestDevice: async () => assert.fail('asked for permission'),
      addEventListener: (n, f) => hidL[n].push(f) };
    const nav = { hid };
    const win = { addEventListener() {} };
    const frames = [];
    new Function('document', 'window', 'navigator', 'requestAnimationFrame', 'confirm', 'makeLib', 'setInterval', 'clearInterval',
      grab('app'))(doc, win, nav, (f) => { frames.push(f); }, () => { confirms++; return true; }, mod.exports.makeLib, () => 0, () => {});
    const settle = async (ms) => { for (let t = 0; t < ms; t += 20) { await new Promise((r) => setTimeout(r, 20)); const f = frames.splice(0); f.forEach((x) => x()); } };
    await settle(600);
    assert.ok(d1.opened, 'the board opened without a click');
    assert.ok(/^connected/.test(ids.state.textContent), ids.state.textContent);
    assert.ok(/layers on now: Base \+ Fn/.test(ids.layers.textContent), ids.layers.textContent);
    const key0 = ids.map.children[0];
    assert.strictEqual(key0.querySelector('text').textContent, 'a', 'the legend shows the Fn layer, live');
    assert.ok(!ids.connect.hidden, 'connect exists');
    assert.ok(ids.connect.disabled, 'connect is greyed out while connected');
    // opening does not go dry: only a typed key does
    assert.ok(!sentCmds.includes(K.cmd.DRY), 'dry was requested without a key');
    assert.strictEqual(ids.dry.textContent, 'keyboard typing');
    doc._l.keydown.forEach((f) => f({ key: 'a', target: { tagName: 'BODY' } })); await settle(100);
    // dry mode, not raw keys: the board was asked for dry, never for key modes, and the pill says so
    assert.ok(sentCmds.includes(K.cmd.DRY), 'dry was requested');
    assert.ok(!sentCmds.includes(K.cmd.SET_KEY_MODES) && !sentCmds.includes(K.cmd.GET_KEY_MODES), 'no key mode requests');
    assert.strictEqual(ids.dry.textContent, 'dry: keyboard sends nothing');
    assert.ok(/\bdry\b/.test(ids.dry.className));
    // holding Fn in dry mode: the layers answer changes and the legends follow live; letting go brings them back
    const fnLegend = key0.querySelector('text').textContent;
    layerOn = 1; await settle(1500);
    assert.notStrictEqual(key0.querySelector('text').textContent, fnLegend, 'the legend left the Fn layer');
    layerOn = 3; await settle(1500);
    assert.strictEqual(key0.querySelector('text').textContent, fnLegend, 'and back');
    // every legend fits its cap, none is selectable
    for (const g of ids.map.children) {
      const t = g.querySelector('text');
      assert.ok(t.attrs.style && /font-size:[\d.]+px/.test(t.attrs.style), 'legend sized');
    }
    // Calibrate: no dialog; Cancel works during the rest countdown and tells the board
    assert.ok(!ids.calibrate.disabled && ids.cancel.disabled);
    const abortsBefore = sentCmds.filter((c) => c === K.cmd.CAL_ABORT).length;
    ids.calibrate.fire('click'); await settle(300);
    assert.strictEqual(confirms, 0, 'Calibrate opened a dialog');
    assert.ok(!ids.cancel.disabled && ids.calibrate.disabled, 'Cancel is live during the countdown: ' + ids.step.textContent + ' / ' + ids.error.textContent);
    assert.ok(!sentCmds.includes(K.cmd.CAL_REST), 'still counting down');
    ids.cancel.fire('click'); await settle(500);
    assert.ok(sentCmds.filter((c) => c === K.cmd.CAL_ABORT).length > abortsBefore, 'the board was told to stop');
    assert.ok(!sentCmds.includes(K.cmd.CAL_REST), 'nothing was started on the board');
    assert.strictEqual(ids.step.textContent, 'Cancelled, nothing saved.');
    assert.ok(!sentCmds.includes(K.cmd.CAL_SAVE_DONE), 'a cancelled countdown keeps nothing');
    assert.ok(!ids.calibrate.disabled && ids.cancel.disabled, 'back to idle');
    assert.ok(ids.dry.textContent === 'dry: keyboard sends nothing', 'dry stayed on');
    // no cap carries a position name, and the tooltip on a key does not either
    for (const g of ids.map.children) {
      for (const q of ['text', 'text.sub', 'title']) assert.ok(!POSITION.test(g.querySelector(q).textContent), 'position name on a key: ' + g.querySelector(q).textContent);
      assert.ok(!('text.id' in g._q) && !/class="id"/.test(g.innerHTML), 'the caps carry no id line');
    }
    // the fake board's active slot is steno: its steno keys show their sounds with only the base layer on
    layerOn = 1; await settle(1500);
    assert.deepStrictEqual(ids.map.children.map((g) => g.querySelector('text').textContent).filter((t, i) => K.steno_keys[i]), K.steno_keys.filter(Boolean));
    layerOn = 3; await settle(1500);
    // Once the rest is measured the button is Partial save: only what finished is kept, and the page says so
    ids.calibrate.fire('click'); await settle(300);
    assert.strictEqual(ids.cancel.textContent, 'Cancel', 'Cancel during the countdown');
    await settle(K.rest_wait_s * 1000 + 600);
    assert.ok(sentCmds.includes(K.cmd.CAL_PRESS), 'the press phase started: ' + ids.step.textContent + ' / ' + ids.error.textContent);
    assert.strictEqual(ids.cancel.textContent, 'Partial save');
    ids.cancel.fire('click'); await settle(600);
    assert.ok(sentCmds.includes(K.cmd.CAL_SAVE_DONE), 'the partial save was asked for');
    assert.strictEqual(sentCmds.filter((c) => c === K.cmd.CAL_SAVE).length, 0, 'never the whole-page save');
    assert.strictEqual(ids.step.textContent, 'Partial save: rest for ' + K.num_keys + ' keys, bottom for 12; the rest keep their old calibration.');
    assert.ok(!/ancel/.test(ids.step.textContent));
    assert.strictEqual(ids.cancel.textContent, 'Cancel', 'the button is Cancel again');
    assert.ok(!ids.calibrate.disabled && ids.cancel.disabled, 'back to idle after the partial save');
    // selection: click, click again, another key, Esc
    key0.fire('click'); await settle(60);
    assert.ok(/^R/.test(ids.keyinfo.textContent) || ids.keyinfo.textContent.includes(':'), ids.keyinfo.textContent);
    const sel = ids.keyinfo.textContent;
    key0.fire('click'); await settle(60);
    assert.ok(/Click a key/.test(ids.keyinfo.textContent), 'the second click lets go');
    key0.fire('click'); ids.map.children[3].fire('click'); await settle(60);
    assert.notStrictEqual(ids.keyinfo.textContent, sel, 'another key switches');
    doc._l.keydown.forEach((f) => f({ key: 'Escape' })); await settle(60);
    assert.ok(/Click a key/.test(ids.keyinfo.textContent), 'Esc lets go');
    // ---- the learning view: every field in the table and in the details, live
    await settle(900);
    const all = golden.vectors.answers.filter((a) => a.expect && a.expect.type === 'learn_status').flatMap((a) => a.expect.keys);
    const sts = golden.vectors.answers.filter((a) => a.expect && a.expect.type === 'key_status').flatMap((a) => a.expect.keys);
    const tr = ids.table.children;
    assert.strictEqual(tr.length, K.num_keys);
    for (let i = 0; i < K.num_keys; i++) {
      const cell = (n) => tr[i].children[n].textContent;
      assert.strictEqual(cell(8), lib.learnWords(all[i]), 'state of key ' + i);
      assert.strictEqual(cell(9), lib.travelNow(sts[i]) === null ? '-' : lib.travelNow(sts[i]), 'travel of key ' + i);
      assert.strictEqual(cell(10), all[i].spring ? String(lib.springMm(all[i].spring)) : '-', 'spring of key ' + i);
      if (all[i].rest_noise) assert.strictEqual(cell(5), String(all[i].rest_noise), 'rest noise of key ' + i);
      if (all[i].bottom_noise) assert.strictEqual(cell(6), String(all[i].bottom_noise), 'held noise of key ' + i);
    }
    const words = all.map(lib.learnWords);
    for (const w of ['learning', 'locked', 'no switch', 'locked, calibration no longer fits']) assert.ok(words.includes(w), 'the fake board has a key ' + w);
    assert.ok(/Calibration no longer fits: R/.test(ids.learnsummary.textContent) && !ids.learnsummary.hidden, ids.learnsummary.textContent);
    assert.ok(ids.wipekeyctl.hidden && !ids.wipeallctl.hidden, 'no key selected: only wipe all');
    const misfit = all.findIndex((e) => e.misfit && e.settled);
    ids.map.children[misfit].fire('click'); await settle(100);
    const detail = () => ids.keylearn.children.map((c) => c.textContent);
    assert.ok(!ids.keylearn.hidden && !ids.wipekeyctl.hidden);
    assert.deepStrictEqual(detail(), lib.learnRows(sts[misfit], all[misfit]).flat());
    for (const label of ['state', 'travel now', 'range', 'rest noise', 'held-down noise', 'spring speed', 'presses since plug-in']) assert.ok(detail().includes(label), label);
    // ---- wipe: the first click asks, the second sends; no dialog
    ids.wipekey.fire('click'); await settle(100);
    assert.deepStrictEqual(wipes, [], 'one click wipes nothing');
    assert.strictEqual(ids.wipekey.textContent, 'Yes, wipe ' + K.key_ids[misfit]);
    assert.ok(!ids.wipekeyno.hidden && /learns again/.test(ids.wipekeynote.textContent));
    ids.wipekeyno.fire('click'); await settle(100);
    assert.strictEqual(ids.wipekey.textContent, 'Wipe this key');
    assert.ok(ids.wipekeyno.hidden && ids.wipekeynote.textContent === '');
    ids.wipekey.fire('click'); ids.map.children[misfit + 1].fire('click'); await settle(100);
    assert.strictEqual(ids.wipekey.textContent, 'Wipe this key', 'another key drops the question');
    ids.wipekey.fire('click'); ids.wipekey.fire('click'); await settle(400);
    assert.deepStrictEqual(wipes, [misfit + 1], ids.error.textContent);
    assert.ok(/wiped: learning again/.test(ids.log.textContent), ids.log.textContent);
    const marked = sts.map((k, i) => (k.flags2 & K.flag2.NO_SWITCH ? i : -1)).filter((i) => i >= 0);
    const switched = sts.map((_, i) => i).filter((i) => !marked.includes(i) && !(sts[i].flags & K.flag.DISABLED));
    ids.wipeall.fire('click'); await settle(100);
    assert.strictEqual(ids.wipeall.textContent, 'Yes, wipe ' + switched.length + ' keys');
    assert.ok(ids.wipeallnote.textContent.startsWith('Wipes the ' + switched.length + ' keys with a switch; the ' + marked.length + ' no-switch keys stay marked.'), ids.wipeallnote.textContent);
    assert.ok(!ids.wipeallno.hidden);
    assert.strictEqual(wipes.length, 1);
    ids.wipeall.fire('click'); await settle(1500);
    assert.deepStrictEqual(wipes.slice(1), switched, ids.error.textContent);
    assert.ok(!ids.calibrate.disabled, 'Calibrate is back after the wipe');
    // a marked key has no wipe, only its toggle
    ids.map.children[marked[0]].fire('click'); await settle(100);
    assert.ok(ids.wipekeyctl.hidden && !ids.keyctl.hidden && ids.noswitch.checked, 'no-switch key: toggle only');
    assert.strictEqual(ids.wipeall.textContent, 'Wipe all keys');
    assert.strictEqual(confirms, 0, 'wipe opened a dialog');
    doc._l.keydown.forEach((f) => f({ key: 'Escape' })); await settle(60);
    // the settings show the steno slot's crack assist levels (read only), as the board answers them
    const setting = (name) => { const c = ids.settings.children; for (let n = 0; n + 1 < c.length; n += 2) if (c[n].textContent === name) return c[n + 1].textContent; return null; };
    assert.strictEqual(setting('crack assist (steno)'), lib.crackText(golden.vectors.answers.find((x) => x.name === 'stroke_crack_levels').expect.crack));
    assert.ok(/^TK 42 %/.test(setting('crack assist (steno)')), String(setting('crack assist (steno)')));
    assert.strictEqual(setting('Plover HID'), 'off');
    // unplug, replug
    d1.opened = false; hidL.disconnect.forEach((f) => f({ device: d1 })); await settle(100);
    assert.ok(/^not connected/.test(ids.state.textContent), ids.state.textContent);
    const d2 = mkDev();
    hidL.connect.forEach((f) => f({ device: d2 })); await settle(600);
    assert.ok(d2.opened && /^connected/.test(ids.state.textContent), 'reconnected by itself: ' + ids.state.textContent);
    assert.ok(ids.map.children[0].querySelector('text').textContent === 'a', 'legend is back');
  });

  console.log(checks - failures + ' of ' + checks + ' checks pass');
  process.exit(failures ? 1 : 0);
})();
