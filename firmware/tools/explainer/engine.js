// A port of steno_hands::depthstroke::DepthStroke::step (firmware/hands/src/depthstroke.rs), integer arithmetic and all.
// Left out: the join-key holder, the learned reach (adapt off) and the trace ring: the explainer scenarios use none.
// Kept in step with the Rust by firmware/hands/tests/golden.rs + firmware/tools/check-explainer.js (same traces, same edges).
const VEL_WINDOW_US = 1000, LIFT_CONFIRM_US = 1500, BOUNCE_BAND = 25, VEL_BONUS_CAP = 250, DWELL_CAP = 40;
const u32 = (x) => x >>> 0;
const clamp = (x, lo, hi) => Math.min(hi, Math.max(lo, x));

function curveFromDial(dial) {
  const s = Math.min(dial, 100);
  return {
    grace_ms: 14 + Math.trunc(s * 12 / 100),
    commit_velocity: 8 + Math.trunc(s * 10 / 100),
    fall_margin: 20 + Math.trunc(s * 20 / 100),
    line_base: 560 + s * 3,
    line_slope: 30 - Math.trunc(s * 20 / 100),
    line_floor: 380 + s * 2,
    v_gain: 6 - Math.trunc(s * 4 / 100),
  };
}

// cfg: {dial, grace_ms, brush_depth, commit_velocity, fall_margin, line_base, line_slope, line_floor, v_gain,
//       ambiguous: 0 window | 1 old | 2 new}; reach: {keyIndex: percent}
function makeEngine(cfg, reach, keyIdx) {
  const T = {};
  for (const k of keyIdx) T[k] = { phase: 'I', d: 0, ref_d: 0, ref_t: 0, v: 0, cpeak: 0, vmax: 0, t_cand: 0, e: 0, line: 0, t_reg: 0, peak: 0, lift_t: 0, lift_min: 0 };
  const st = { primed: false, open: false, first_t: 0, window_us: 0, last_reg_t: 0, n_keys: 0, strokes: 0, rejects: [] };
  const out = {};
  const traces = [];
  const reachOf = (k) => (reach[k] ?? 100) * 10;
  const floorOf = (r) => Math.trunc(cfg.brush_depth * r / 1000);
  const isIn = (t) => t.phase === 'D' || t.phase === 'R';
  const lifted = (t, now) => t.phase === 'R' && u32(now - t.lift_t) >= LIFT_CONFIRM_US;

  function commit(now, next, line) {
    const tr = { t_us: now, window_us: st.window_us, keys: [] };
    const at = (t) => Math.trunc((u32(t - st.first_t) | 0) / 1000);
    for (const k of keyIdx) {
      const t = T[k], r = reachOf(k), floor_d = Math.trunc(floorOf(r) / 2);
      const norm = Math.min(1000, Math.trunc(Math.max(t.peak, t.cpeak) * 1000 / r));
      const entry = { key: k, evidence: t.e, depth: norm, speed: t.vmax, at_ms: at(isIn(t) ? t.t_reg : t.t_cand), line: isIn(t) ? t.line : line[k] || 0 };
      if (next[k]) { tr.keys.push({ ...entry, why: 'next', at_ms: at(now) }); continue; }
      if (t.phase === 'C' && t.e >= 100) tr.keys.push({ ...entry, why: 'below' });
      if (!isIn(t)) continue;
      tr.keys.push({ ...entry, why: t.phase === 'R' ? 'in-rising' : 'in' });
      t.phase = t.d >= floor_d ? 'L' : 'I';
      t.e = 0;
    }
    for (const [k, e, n, v, since] of st.rejects) tr.keys.push({ key: k, why: 'below', evidence: e, depth: n, speed: v, at_ms: at(since), line: cfg.line_base });
    st.rejects = [];
    st.open = false; st.n_keys = 0; st.strokes++;
    traces.push(tr);
  }

  function step(depth, now) {
    if (!st.primed) {
      for (const k of keyIdx) {
        const t = T[k], floor = Math.trunc(floorOf(reachOf(k)) / 2);
        t.d = depth[k]; t.ref_d = depth[k]; t.ref_t = now; t.v = 0;
        t.phase = depth[k] >= floor ? 'L' : 'I';
      }
      st.primed = true;
    }
    const dtFirst = u32(now - st.first_t);
    const inWindow = st.open && dtFirst <= st.window_us;
    let firm = inWindow, crowd = inWindow ? st.n_keys : 0;
    for (const k of keyIdx) {
      const r = reachOf(k), floor_d = floorOf(r), t = T[k];
      t.d = Math.trunc((t.d + depth[k] + 1) / 2);
      const dt = u32(now - t.ref_t);
      if (dt >= VEL_WINDOW_US) {
        const dv = t.d - t.ref_d;
        t.v = clamp(Math.trunc(dv * 1000 / Math.min(dt, 1000000)), -2000, 2000);
        t.ref_d = t.d; t.ref_t = now;
      }
      if (t.phase === 'I' || t.phase === 'C') {
        if (t.d >= floor_d) {
          if (t.phase === 'I') { t.phase = 'C'; t.cpeak = t.d; t.vmax = Math.max(t.v, 0); t.t_cand = now; }
          t.cpeak = Math.max(t.cpeak, t.d);
          t.vmax = Math.max(t.vmax, t.v);
          const n = Math.min(Math.trunc(t.cpeak * 1000 / r), 1000);
          const vn = Math.min(Math.trunc(Math.max(t.vmax, 0) * 1000 / r), 100);
          const bonus = Math.min(cfg.v_gain * vn, VEL_BONUS_CAP);
          const dwell = Math.abs(t.v) < 6 && n + DWELL_CAP >= cfg.line_base ? Math.min(Math.trunc(u32(now - t.t_cand) / 1000), DWELL_CAP) : 0;
          t.e = Math.min(n + bonus + dwell, 2000);
          if (t.e >= cfg.line_base) firm = true;
          if (t.e >= cfg.line_floor) crowd += 1;
        } else if (t.phase === 'C' && t.d < Math.trunc(floor_d / 2)) {
          if (t.e >= 100) {
            if (st.rejects.length < 6) st.rejects.push([k, t.e, Math.min(Math.trunc(t.cpeak * 1000 / r), 1000), t.vmax, now]);
          }
          t.phase = 'I'; t.e = 0;
        }
      } else if (t.phase === 'D' || t.phase === 'R') {
        t.peak = Math.max(t.peak, t.d);
        if (t.phase === 'R') {
          t.lift_min = Math.min(t.lift_min, t.d);
          if (t.d >= t.lift_min + BOUNCE_BAND) t.phase = 'D';
        }
        const fell = t.d + cfg.fall_margin <= t.peak && t.v <= -cfg.commit_velocity;
        if (t.phase === 'D' && (fell || t.d < floor_d)) {
          t.phase = 'R'; t.lift_t = now; t.lift_min = t.d;
          if (t.d < floor_d) t.lift_t = u32(now - LIFT_CONFIRM_US);
        }
      } else if (t.phase === 'L') {
        if (t.d < Math.trunc(floor_d / 2)) t.phase = 'I';
      }
    }
    const want = {}, line = {};
    let anyWant = false;
    const loosened = Math.max(cfg.line_base - cfg.line_slope * Math.max(crowd - 1, 0), cfg.line_floor);
    for (const k of keyIdx) {
      const t = T[k];
      if (t.phase !== 'C') continue;
      const a = firm && (inWindow || !st.open) ? loosened : cfg.line_base;
      line[k] = a; t.line = a;
      if (t.e >= a) { want[k] = true; anyWant = true; }
    }
    const next = {};
    if (st.open) {
      let anyLift = false, allLifted = true, rising = false;
      for (const k of keyIdx) {
        const t = T[k];
        if (isIn(t)) {
          rising = rising || t.phase === 'R';
          if (lifted(t, now)) anyLift = true; else allLifted = false;
        }
      }
      let joiner = false, late = false;
      for (const k of keyIdx) {
        if (!want[k]) continue;
        const joins = dtFirst <= st.window_us;
        const split = cfg.ambiguous === 0 ? !joins : cfg.ambiguous === 1 ? (!joins && rising) : dtFirst > 0;
        if (split) {
          if (T[k].e >= cfg.line_base) { late = true; next[k] = true; } else want[k] = false;
        } else joiner = true;
      }
      if (!joiner && ((anyLift && (dtFirst >= st.window_us || allLifted)) || late)) commit(now, next, line);
    }
    if (anyWant) {
      for (const k of keyIdx) {
        if (!want[k]) continue;
        const t = T[k];
        t.phase = 'D'; t.peak = t.d; t.t_reg = now;
        if (st.open) { st.n_keys++; st.last_reg_t = now; }
        else { st.open = true; st.first_t = now; st.last_reg_t = now; st.n_keys = 1; st.window_us = cfg.grace_ms * 1000; }
      }
    }
    for (const k of keyIdx) out[k] = isIn(T[k]);
    return out;
  }
  return { step, T, st, traces, out };
}

// The fixed rule the board uses today: down at 90 %, up at 85 %, a stroke when every key is up.
function makeOld(keyIdx) {
  const down = {}; let held = new Set(); let stroke = new Set();
  const strokes = [];
  return {
    step(depth, now) {
      for (const k of keyIdx) {
        const was = !!down[k], is = was ? depth[k] >= 850 : depth[k] >= 900;
        if (is && !was) { down[k] = true; held.add(k); stroke.add(k); }
        if (!is && was) {
          down[k] = false; held.delete(k);
          if (held.size === 0) { strokes.push({ t_us: now, keys: [...stroke] }); stroke = new Set(); }
        }
      }
    },
    strokes,
  };
}

if (typeof module !== 'undefined') module.exports = { makeEngine, makeOld, curveFromDial };
if (typeof window !== 'undefined') window.__engine = { makeEngine, makeOld, curveFromDial };
