#!/usr/bin/env node
// Checks that docs/webhid/index.html cannot drift from the Rust side:
//   - its constants are the ones the Rust test wrote (firmware/common/tests/golden/webhid.json), the CLI's calibration
//     timings (firmware/calib/src/main.rs), the config file identity (config.rs) and pcb/layout.json
//   - its JavaScript codec writes the requests and reads the answers byte for byte as the Rust encoder/decoder
//   - its calibration flow, run against a mock board that replays Rust-encoded exchanges, sends the same requests
//     in the same order as the CLI and ends the same way
//   - its config parser agrees with the Rust one on firmware/calib/golden/config-cases.txt, reads and rewrites the
//     Rust dump (firmware/calib/golden/config-default.toml) byte for byte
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
const cfgRs = read('firmware', 'calib', 'src', 'config.rs');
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
    const c = (n) => cfgRs.match(new RegExp('pub const ' + n + ': [^=]+ = "?([^";]+)"?;'))[1];
    assert.strictEqual(K.config_format, c('FORMAT'));
    assert.strictEqual(K.config_version, +c('VERSION'));
    assert.strictEqual(K.config_prefix, c('DOWNLOAD_PREFIX'));
    assert.strictEqual(K.config_ext, c('EXT'));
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
    get_socd_3_7: () => E.getSocd(3, 7), get_extras_2: () => E.getExtras(2), save_profile_1: () => E.saveProfile(1),
    set_key_params: () => E.setKeyParams(2, K.field_all, { actuation: 333, release_point: 300, rapid_trigger: true, rt_press: 21, rt_release: 22, top_deadzone: 23, bottom_deadzone: 24 }, [0, 9, 75]),
    set_socd: () => E.setSocd(1, 5, { key_a: 3, key_b: 70, mode: K.socd_modes.indexOf('depth'), hysteresis: 150 }),
    set_extras: () => E.setExtras(3, 1, [4, 5, 6, 7], 0x0102),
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

  // ---- the config file
  const goldenToml = fs.readFileSync(path.join(root, 'firmware', 'calib', 'golden', 'config-default.toml'), 'utf8');
  // the device the default dump describes, rebuilt from the file
  function deviceFrom(text) {
    const cfg = lib.parseConfig(text);
    const doc = lib.parseDoc(text);
    const cal = doc.sections.find((s) => s.name === 'calibration').lines;
    const field = (v, n) => (v.v.find(([k]) => k === n) || [0, { v: 0 }])[1].v;
    return {
      slots: cfg.slots.map((s) => ({
        keys: [...s.keys].sort((a, b) => a[0] - b[0]).map((e) => e[1]),
        pairs: [...s.pairs].sort((a, b) => a[0] - b[0]).map((e) => e[1]),
        wasd: s.wasd,
      })),
      statuses: cal.map((l) => ({
        flags: field(l.value, 'disabled') ? K.flag.DISABLED : field(l.value, 'uncalibrated') ? 0 : K.flag.CALIBRATED,
        rest: field(l.value, 'rest'), bottom: field(l.value, 'bottom'), noise: field(l.value, 'noise'), noise_bottom: field(l.value, 'noise_bottom'),
      })),
    };
  }
  await test('config: reads the Rust dump and writes it back byte for byte', () => {
    const dev = deviceFrom(goldenToml);
    assert.strictEqual(dev.slots.length, K.slot_names.length);
    assert.strictEqual(dev.slots[0].keys.length, K.num_keys);
    assert.strictEqual(lib.dumpText(dev), goldenToml);
  });
  await test('config: the default dump changes nothing', () => {
    const dev = deviceFrom(goldenToml);
    assert.strictEqual(lib.plan(dev, lib.parseConfig(goldenToml)).writes.length, 0);
  });
  await test('config: an edit becomes the same bytes as the Rust encoder', () => {
    const dev = deviceFrom(goldenToml);
    const sec = goldenToml.indexOf('[profile.typing]');
    const edited = goldenToml.slice(0, sec) + goldenToml.slice(sec).replace('actuation = ', 'actuation = 5');
    // 5xxx is beyond the travel: refused before anything is planned
    assert.throws(() => lib.parseConfig(edited), /actuation must be a whole number/);
    const cur = dev.slots[1].keys[0];
    const want = { ...cur, rt_press: cur.rt_press + 1 };
    const t = goldenToml.slice(0, sec) + goldenToml.slice(sec).replace('rt_press = ' + cur.rt_press, 'rt_press = ' + want.rt_press);
    const pl = lib.plan(dev, lib.parseConfig(t));
    assert.strictEqual(pl.writes.length, 1);
    assert.strictEqual(hex(pl.writes[0]), hex(E.setKeyParams(1, K.field_all, want, [0])));
    assert.deepStrictEqual(pl.slots, [1]);
    assert.ok(/^profile typing R1C1: rt_press \d+ -> \d+$/.test(pl.lines[0]), pl.lines[0]);
  });
  await test('config: apply runs through the board (writes, then saves on request)', async () => {
    const dev = deviceFrom(goldenToml);
    const cur = dev.slots[2].wasd;
    const t = goldenToml.replace(new RegExp('(\\[wasd\\.steno\\][^\\[]*?)tap_scans = ' + cur.tap), '$1tap_scans = ' + (cur.tap + 1));
    const pl = lib.plan(dev, lib.parseConfig(t));
    assert.strictEqual(pl.writes.length, 1);
    const steps = [
      { req: hex(pl.writes[0]), resp: hex(frame(K.cmd.SET_EXTRAS, 0)) },
      { req: hex(E.saveProfile(2)), resp: hex(frame(K.cmd.SAVE_PROFILE, 0)) },
    ];
    const m = mockBoard(steps);
    await lib.applyPlan(new lib.Board(m.t, { timeoutMs: 300 }), pl, true);
    assert.ok(m.done());
  });
  // the shared cases
  const cases = [];
  for (const line of read('firmware', 'calib', 'golden', 'config-cases.txt').split(/(?<=\n)/)) {
    const h = /^=== (.*) \| (ok|err)\s*$/.exec(line);
    if (h) cases.push({ name: h[1], ok: h[2] === 'ok', text: '' });
    else if (cases.length) cases[cases.length - 1].text += line;
  }
  await test('config: enough shared cases', () => assert.ok(cases.length > 20));
  for (const c of cases) {
    await test('config case: ' + c.name, () => {
      let err = null;
      try { lib.parseConfig(c.text); } catch (e) { err = e; }
      assert.strictEqual(err === null, c.ok, 'the Rust parser says ' + (c.ok ? 'ok' : 'error') + '; the page says ' + (err ? err.message : 'ok'));
    });
  }
  await test('config: file name', () => {
    assert.strictEqual(lib.downloadName(new Date(2026, 11, 20, 9, 5, 7)), 'lykboard-config-20261220-090507.toml');
  });

  console.log(checks - failures + ' of ' + checks + ' checks pass');
  process.exit(failures ? 1 : 0);
})();
