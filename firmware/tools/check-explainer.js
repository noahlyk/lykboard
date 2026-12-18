#!/usr/bin/env node
// Checks that the JavaScript engine inside docs/steno-depth-explainer.html gives exactly the key edges the Rust engine
// recorded in hands/tests/golden/depthstroke.json (written by `cargo test -p steno-hands --test golden`).
//   node firmware/tools/check-explainer.js [page.html]
'use strict';
const fs = require('fs');
const path = require('path');
const root = path.resolve(__dirname, '..', '..');
const page = process.argv[2] || path.join(root, 'docs', 'steno-depth-explainer.html');
const html = fs.readFileSync(page, 'utf8');
const m = html.match(/<script id="engine">([\s\S]*?)<\/script>/);
if (!m) { console.error('no <script id="engine"> in ' + page); process.exit(2); }
const mod = { exports: {} };
new Function('module', m[1])(mod);
const { makeEngine, curveFromDial } = mod.exports;
const golden = JSON.parse(fs.readFileSync(path.join(root, 'firmware', 'hands', 'tests', 'golden', 'depthstroke.json'), 'utf8'));

function depthAt(points, t) {
  if (t <= points[0][0]) return points[0][1];
  for (let i = 1; i < points.length; i++) {
    if (t <= points[i][0]) {
      const u = (t - points[i - 1][0]) / (points[i][0] - points[i - 1][0]);
      return points[i - 1][1] + (points[i][1] - points[i - 1][1]) * u;
    }
  }
  return points[points.length - 1][1];
}
// Rust's f64::round: half away from zero
const rround = (x) => (x < 0 ? -Math.round(-x) : Math.round(x));

let bad = 0, total = 0;
for (const sc of golden.scenarios) {
  for (const dial of golden.dials) {
    const c = curveFromDial(dial);
    const cfg = { ...c, dial, brush_depth: 300, ambiguous: 0 };
    const reach = {}; const idx = [];
    for (const k of sc.keys) { reach[k.idx] = k.reach; idx.push(k.idx); }
    idx.sort((a, b) => a - b);
    const eng = makeEngine(cfg, reach, idx);
    const prev = {}; const edges = [];
    let x = 12345;
    const steps = Math.trunc(sc.duration_ms * 1000 / golden.step_us);
    for (let s = 0; s < steps; s++) {
      const depth = {};
      for (const k of sc.keys) {
        let d = rround(depthAt(k.points, (s * golden.step_us) / 1000));
        if (sc.noise) {
          x = ((Math.imul(x, 1103515245) + 12345) >>> 0) & 0x7fffffff;
          d += ((x >>> 16) % 7) - 3;
        }
        depth[k.idx] = Math.min(1000, Math.max(0, d));
      }
      const out = eng.step(depth, s * golden.step_us);
      for (const k of idx) {
        if (!!out[k] !== !!prev[k]) { edges.push([s, k, out[k] ? 1 : 0]); prev[k] = out[k]; }
      }
    }
    total++;
    const want = JSON.stringify(sc.edges[String(dial)]), got = JSON.stringify(edges);
    if (want !== got) { bad++; console.error(`MISMATCH ${sc.name} dial ${dial}\n  rust ${want}\n  js   ${got}`); }
  }
}
if (bad) { console.error(`${bad} of ${total} traces differ`); process.exit(1); }
console.log(`explainer engine matches the Rust engine on ${total} traces (${golden.scenarios.length} scenarios x ${golden.dials.length} dials)`);
