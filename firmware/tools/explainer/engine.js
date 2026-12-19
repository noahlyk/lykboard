// A port of steno_hands::depthstroke::DepthStroke::step (firmware/hands/src/depthstroke.rs), integer arithmetic and all.
// Left out: the join-key holder (the explainer scenarios use none).
// Kept in step by firmware/hands/tests/golden.rs + firmware/tools/check-explainer.js (same traces, same edges, same strokes).
const SPEED_WINDOW_US = 2000, KNEE_PERCENT = 70;
const HOW = { 1: 'arrived: reached the depth asked of it', 2: 'arrived: slowing down, its stopping distance reaches the depth asked of it', 3: 'arrived: held still with others, together one regular press', 4: 'left: never got the depth asked of it' };
const u32 = (x) => x >>> 0;
const c1000 = (x) => Math.min(1000, x);

// The universal constants (Tuning::FROZEN in the Rust): the same for every hand.
const SETTLE_PM = 60, STOP_PM = 200;
// ref: {noise, held, spring} of a key (thousandths of travel, spring per ms); reach: percent
function levels(ref, reachPct) {
  const r = reachPct * 10;
  const gr = ref.noise * 2 + 2;
  const heldInUse = ref.held !== 0 ? ref.held : ref.noise * 4;
  const gh = Math.max(heldInUse * 2 + 2, gr);
  const lo = Math.max(Math.trunc(r / 5), gr);
  const mid = Math.max(Math.trunc(r * 2 / 5), lo + gr);
  const regular = Math.max(Math.max(r - gh, 0), mid + gr);
  const margin = Math.max(gh, Math.trunc(SETTLE_PM * r / 1000));
  return { reach: c1000(r), lo: c1000(lo), mid: c1000(mid), regular: c1000(regular), gr: c1000(gr), gh: c1000(gh), margin: c1000(margin) };
}

function makeEngine(refs, reach, keyIdx) {
  const T = {}, LV = {};
  for (const k of keyIdx) {
    T[k] = { phase: 'I', how: 0, d: 0, peak: 0, low: 0, q: 0, ask: 0, r0d: 0, r1d: 0, r0t: 0, r1t: 0 };
    LV[k] = levels(refs[k] ?? refs.all, reach[k] ?? 100);
  }
  const springOf = (k) => { const s = (refs[k] ?? refs.all).spring; return s === 0 ? 100 : s; };
  const st = { primed: false, open: new Set(), z: 0, strokes: 0, rejects: [] };
  const out = {};
  const traces = [];
  const stopUs = (k) => Math.trunc(Math.trunc(1000000 / springOf(k)) * STOP_PM / 1000);

  const engagement = (peak, lv) => {
    const span = Math.max(Math.max(lv.regular - lv.lo, 0), 1);
    return Math.min(1000, Math.max(1, Math.trunc(Math.max(peak - lv.lo, 0) * 1000 / span)));
  };
  const fallRatio = (t, now, spring) => {
    const age = u32(now - t.r0t);
    if (age < SPEED_WINDOW_US || t.r0d <= t.d) return 0;
    const fall = t.r0d - t.d;
    const knee = spring * KNEE_PERCENT;
    return Math.min(100000, Math.trunc(fall * 1000 * 100 * 1000 / (Math.max(knee, 1) * age)));
  };
  const released = (t, lv, now, spring) => {
    if (t.d + lv.gr <= lv.lo) return 1000;
    const fall = t.peak - t.d;
    const beyond = Math.max(fall - lv.gh, 0);
    const byDepth = Math.trunc(beyond * 1000 / Math.max(beyond + lv.margin, 1));
    if (fall < lv.gh) return byDepth;
    const v = fallRatio(t, now, spring);
    return Math.max(byDepth, Math.trunc(v * 1000 / (v + 1000)));
  };
  const landing = (t, now, gh, stopUs) => {
    const newUs = u32(now - t.r1t), oldUs = u32(t.r1t - t.r0t);
    if (oldUs < SPEED_WINDOW_US || newUs === 0) return null;
    const rn = t.d - t.r1d, ro = t.r1d - t.r0d;
    const [rise, over] = newUs >= SPEED_WINDOW_US / 2 ? [rn, newUs] : [ro, oldUs];
    const ahead = Math.trunc(Math.max(rise, 0) * stopUs / Math.max(over, 1));
    const slowing = rn * oldUs <= ro * newUs + gh * oldUs;
    return [t.d + ahead, slowing];
  };

  function commit(now) {
    const tr = { t_us: now, z: st.z, keys: [], left: [] };
    for (const k of [...st.open].sort((a, b) => a - b)) {
      const t = T[k], lv = LV[k];
      tr.keys.push({ key: k, how: t.how, peak: Math.min(1000, Math.trunc(t.peak * 1000 / Math.max(lv.reach, 1))), ask: t.ask, release: released(t, lv, now, springOf(k)) });
      t.phase = t.d + lv.gr > lv.lo ? 'L' : 'I';
      t.low = t.d;
    }
    tr.left = st.rejects.slice(0, Math.max(12 - tr.keys.length, 0));
    st.rejects = [];
    st.open = new Set(); st.z = 0; st.strokes++;
    traces.push(tr);
  }

  function step(depth, now) {
    if (!st.primed) {
      for (const k of keyIdx) {
        const t = T[k], lv = LV[k];
        t.d = depth[k]; t.r0d = depth[k]; t.r1d = depth[k]; t.r0t = now; t.r1t = now; t.low = depth[k];
        t.phase = depth[k] + lv.gr > lv.lo ? 'L' : 'I';
      }
      st.primed = true;
    }
    // Pass A
    let num = 0, den = 0, floorPm = 1000;
    for (const k of keyIdx) {
      const t = T[k], lv = LV[k];
      t.d = depth[k];
      if (u32(now - t.r1t) >= SPEED_WINDOW_US) { t.r0d = t.r1d; t.r0t = t.r1t; t.r1d = t.d; t.r1t = now; }
      if (t.phase === 'D') {
        t.peak = Math.max(t.peak, t.d);
        t.q = Math.max(t.q, engagement(t.peak, lv));
        if (st.open.has(k)) {
          const c = released(t, lv, now, springOf(k));
          num += t.q * c; den += t.q;
          floorPm = Math.min(floorPm, Math.trunc(t.peak * 1000 / Math.max(lv.reach, 1)));
        }
      }
    }
    st.z = den === 0 ? 0 : Math.trunc(num / den);
    const openPulse = st.open.size !== 0 && num * 2 < den * 1000;
    // Pass B
    const arrived = [];
    const still = [];
    const amps = {};
    for (const k of keyIdx) {
      const t = T[k], lv = LV[k];
      if (t.phase === 'L') {
        t.low = Math.min(t.low, t.d);
        if (t.d + lv.gr <= lv.lo) t.phase = 'I';
        else if (t.d >= t.low + lv.margin) { t.phase = 'C'; t.peak = t.d; }
      }
      if (t.phase === 'I' && t.d >= lv.lo) { t.phase = 'C'; t.peak = t.d; }
      if (t.phase !== 'C') continue;
      t.peak = Math.max(t.peak, t.d);
      const askPm = openPulse ? Math.min(floorPm, 1000) : 1000;
      const ask = Math.min(Math.max(Math.max(Math.trunc(lv.reach * askPm / 1000) - lv.gh, 0), lv.mid + lv.gr), lv.regular);
      const askOfReach = Math.trunc(ask * 1000 / Math.max(lv.reach, 1));
      let got = 0;
      if (t.d >= ask) got = 1;
      else if (t.d >= lv.mid) {
        const l = landing(t, now, lv.gh, stopUs(k));
        if (l && l[1] && l[0] >= ask) got = 2;
      }
      if (got !== 0) {
        t.phase = 'D'; t.how = got; t.ask = askOfReach; t.q = engagement(t.peak, lv);
        arrived.push(k);
      } else if (t.d + lv.gr <= lv.lo) {
        const peak = t.peak;
        t.phase = 'I';
        if (st.rejects.length < 6) st.rejects.push({ key: k, how: 4, peak: Math.min(1000, Math.trunc(peak * 1000 / Math.max(lv.reach, 1))), ask: askOfReach, release: 0 });
      } else if (Math.abs(t.d - t.r0d) <= lv.gr && Math.abs(t.d - t.r1d) <= lv.gr && t.d >= lv.mid) {
        still.push(k);
        amps[k] = Math.min(1000, Math.trunc(t.d * 1000 / Math.max(lv.reach, 1)));
      }
    }
    if (still.length >= 2) {
      let floor = 0;
      for (const j of still) {
        let sum = 0;
        for (const k of still) if (amps[k] >= amps[j]) sum += amps[k];
        if (sum >= 1000 && amps[j] > floor) floor = amps[j];
      }
      if (floor > 0) {
        for (const k of still) {
          if (amps[k] >= floor) {
            const t = T[k];
            t.phase = 'D'; t.how = 3; t.ask = floor; t.q = engagement(t.peak, LV[k]);
            arrived.push(k);
          }
        }
      }
    }
    if (st.open.size !== 0 && num * 2 >= den * 1000) commit(now);
    for (const k of arrived) st.open.add(k);
    for (const k of keyIdx) out[k] = T[k].phase === 'D';
    return out;
  }
  return { step, traces, score: () => st.z, state: T };
}

if (typeof module !== 'undefined') module.exports = { makeEngine, levels, HOW };
if (typeof window !== 'undefined') window.__engine = { makeEngine, levels, HOW };
