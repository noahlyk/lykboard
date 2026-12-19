# Depth strokes: design note

Branch `wireless-steno-depth`. **Host-tested only: nothing here has run on a chip, and every number below comes from a
simulator whose finger model is a guess.** User-facing description: `docs/USAGE.md` ("Depth strokes"). Interactive
explainer: `docs/steno-depth-explainer.html` (a JavaScript port of the engine, checked against the Rust one).

## What it is

A profile setting for the steno slot (`common/src/strokecfg.rs`, default **off**) and an engine
(`hands/src/depthstroke.rs`) that sits in front of `Capture` (`hands/src/capture.rs`, `chord.rs` unchanged). With it on,
the steno keys are judged from their calibrated depth every scan instead of the rapid-trigger engine's 90 % / 85 % key
states. `Capture` still sees plain key-down / key-up edges, so the first-up question, sticky `+` and hold-to-repeat keep
working; only *who counts as down* and *when the stroke ends* change.

Scope gate: `ScanKeys::scan_depth` (`hands/src/scankeys.rs`) is the single entry. The engine runs only after the existing
mode check says steno with the brain alive **and** the slot's setting is enabled. Every other path returns before it
(or runs `DepthStroke::reset_state`, one branch on `primed`). `tests/depthstroke_scan.rs` proves a scan is `==` to the
old one (`Scan { keys, any_down }` and queued strokes) for about 3000 random scans x 6 seeds each in a non-steno profile, in steno with
no brain, and in steno with the setting off.

## Determinism

Integer arithmetic only; the clock is the `now_us` argument; no randomness; learning off unless `adapt` is set. The same
depths at the same times with the same settings give the same key edges, always. `tests/golden.rs` fixes this on seven
canned traces x three dials, and the explainer's JS port reproduces those edges exactly (`tools/check-explainer.js`).

## The model

Per key: `Idle -> Candidate -> Down -> Rising -> (Latched | Idle)`.

- **Evidence** `E = n + bonus + dwell` (thousandths). `n` = deepest depth / the key's *reach* (percent of travel the
  finger normally gets to, per key, per profile slot; priors from the layout: home row 100, outer columns 92, top row 82
  and 76, thumbs 92 and 100). `bonus = min(v_gain x vn, 250)`, `vn` = fastest rise as a share of the reach per ms (cap
  100). `dwell` up to 40 only for a key that is still, and only once `n` is within 40 of the line.
- **Defaults changed 2026-12-19:** the speed credit and the big-chord loosening are mild now (`v_gain` 3 at dial 0 down to 1 at dial 100, was 6 to 2; `line_slope` 1.5 % down to 0.5 % per extra key, was 3.0 % to 1.0 %). By reasoning they are the least certain rules (a fast light flick looks like a firm press; a resting finger can ride into a big chord); the per-key reach and the rollover rule are the core. The simulator report below predates this change and was not regenerated; judge the feature on a real recording (`calib stroke replay`), not on it.
- **Acceptance line**: `line_base` alone. Once a firm key (one that reached `line_base`) is in the stroke or arriving
  inside the window, others face `max(line_floor, line_base - line_slope x (keys so far - 1))`. Guard: with no firm key
  nothing is loosened; below `line_floor` nothing joins; outside the window the key needs `line_base` on its own to start
  the next stroke.
- **Stroke**: the first key past the line opens it and a window of `grace_ms`. Inside the window keys join. A key that
  makes its line after the window ends the stroke and opens the next (`Ambiguous::Window`, the default; `JoinOld` keeps it
  in the old stroke unless a key of the old one is rising; `JoinNew` splits at every later key). A key that lands while
  keys of the stroke are `Rising` is the next stroke's in the default and in `JoinOld`.
- **Commit**: a key is `Rising` when it has fallen `fall_margin` below its peak at `>= commit_velocity` per ms; a rebound of
  25 cancels it; it is *lifted* after 1.5 ms of falling (or at once when it is back under the candidate floor). The
  stroke commits once some key is lifted and the window is over (or all keys are lifted): every key of it gets its
  key-up in the same scan, key-ups before key-downs, so `Capture` sends it once at the last release. Keys still held
  are `Latched` until they come back up.
- **Holder**: the join key (`+`) never opens a stroke and is not committed with one, so Capture's sticky-plus rule works.
- **Adapt** (off by default, RAM only, resettable by `--reset-learned on` or `reset_envelope`): a per-key typical peak
  (slow, 1/16 steps, used after 6 strokes, never more than a fifth below the profile's reach), and the chord spread
  (window = 3 x spread + 3 ms, between 6 ms and `grace_ms`). In the simulator it did not help (below), so it stays off.
- **Dial**: one number, 0 (fast) to 100 (strict) sets line, slope, floor, window, commit speed, fall margin and speed gain
  linearly (`Curve::from_dial`); presets are 20 / 50 / 80; any single field overrides it and the dial reads 255 (custom).

## Never twice, never lost

A key press is a `Down` episode; it ends in exactly one `commit`, which is the only place key-ups are produced.
`tests/depthstroke_sim.rs::property_*` runs 24 seeds x 3 policies of random depth walks with a clock that wraps `u32`,
and asserts: number of virtual key-downs == number of bits in the emitted strokes (none lost, none doubled), engine and
`Capture` idle afterwards, learned values bounded. Power-cycling the engine (`reset`) at six points mid-stroke leaves
nothing stuck and strokes keep coming. Leaving steno mid-stroke (`tests/depthstroke_scan.rs`) sends nothing, leaves no
state, and steno works again whole afterwards.

## Cost

- **RAM**: `DepthStroke` is 4,032 B (`size_of`) and lives in the steno state, which is in SRAM (`.sram`), not the DTCM. The
  profile slots carry 92 more bytes each (16 parameters + 76 reach): **DTCM data + bss 30,132 B -> 30,596 B (+464 B,
  46.0 % -> 46.7 %)** wired, 33,632 B (51.3 % of 64 KB) wireless (BUILD-STATUS recorded 32,984 B for the wireless build
  before; not re-measured on the base commit, so +648 B is an upper reading).
- **Flash page**: version 3, 92 more bytes per slot (368 per page). A version 2 page still loads with the settings off.
- **Protocol**: version 8; `GetStroke` 0x4D, `SetStroke` 0x4E, `GetReach` 0x4F, `SetReach` 0x55.
- **CPU**: one pass over the steno keys per scan, no division other than the speed (once per ms per key) and the
  evidence; **not timed on the chip** (the budget is a 125 us scan, the pass is a few hundred cycles per key by
  inspection).

## Simulator

`hands/tests/depthstroke_sim.rs`. A finger model (smoothstep presses and releases, per-key spread of landing and lifting,
holds, partial peaks, a stretch-key reach, a chord-size penalty, bottom bounce, release stutter, grazes, a resting finger,
sensor noise) feeds the *real* rapid-trigger engine, then either `Capture` directly (OLD) or `DepthStroke` then `Capture`
(NEW). Scoring matches every emitted stroke to what the typist meant. Same finger and noise for both. Numbers fixed before
the first run, not tuned for NEW. Full output: `firmware/docs/depth-strokes-sim.txt`. Reproduce:
`cargo test --release -p steno-hands --test depthstroke_sim -- --ignored --nocapture --test-threads=1` (about 5 min).

Errors in % of strokes (split + merged + dropped + extra), median latency first finger to stroke sent in ms; Balanced,
reach calibrated, adapt off, default policy; 1600-2000 strokes per row:

| Case | OLD err | NEW err | OLD ms | NEW ms |
|---|---|---|---|---|
| slow / alternating hands / 5 ms chords / bounce / noise | 0 | 0 | 64.5 / 48.0 / 63.5 / 64.9 / 64.4 | 60.4 / 45.6 / 60.0 / 60.9 / 60.4 |
| overlapped rolls | 19.4 (143 merges, 19 dropped, 16 extra) | 0 | 53.7 | 51.7 |
| chord spread 12 ms | 0 | 0 | 72.2 | 63.1 |
| chord spread 22 ms | 0 | **3.75 (75 splits)** | 83.5 | 67.3 |
| slow chords (25 ms spread) | 0 | **14.6 (291 splits)** | 153.0 | 135.2 |
| grazes and a resting finger | 0 | **6.05 (82 extra)** | 64.5 | 60.4 |
| partial presses (peak 88 %) | 69.6 | 0 | 62.3 | 60.2 |
| light presses (peak 80 %) | 95.4 | 0 | 59.9 | 60.2 |
| stretch keys (reach known / 60 short) | 46.8 / 51.7 | 0 / 0 | 63.5 / 63.2 | 60.4 / 60.2 |
| large chords (5-8 keys) | 16.5 | 0 | 71.7 | 60.9 |

Presets (error %, same scenarios): Fast has 24 % splits at 22 ms spread and 17 % extras on grazes; Strict has 0.2 % and
2.2 %, with the same latency to within 0.2 ms. Reach left at the layout prior instead of measured made no difference in
this model (its stretch keys were within 8 % of the prior). Adaptation changed nothing measurable. Speed ladder (mixed
typist, hold 55 to 75 % of the period, which makes rolls appear below about 75 ms): at 130 ms per stroke OLD 1.7 % vs NEW
0.0 %; at 95 ms 5.6 % vs 0.0 %; at 65 ms (923 strokes/min) 13.1 % vs 0.1 %.

**What this says and does not say**

- Speed: for ordinary strokes NEW sends about 4 ms (6 %) sooner, because most of the time is how long the fingers are
  held, which no detector can shorten. It is 9 to 18 ms sooner when the keys of a chord are spread, and it removes the
  merges that happen when the next stroke starts before the last key is fully up. The strokes-per-minute potential is
  therefore mostly **fewer errors at high speed** (rolls), not faster single strokes.
- Where NEW is worse: chords spread wider than the window split (the fixed rule never splits), fast shallow flicks that
  look like quick light presses become extra strokes, and everything depends on the reach being right. All three are real
  trade-offs of the model, not simulator artefacts, though their *sizes* are not measured.
- What would change the picture: the owner's actual hold time (if holds are shorter, latency matters more), chord
  spread (if wider than 20 ms, raise the window), real sensor noise, and whether the owner's light presses are as light as
  the model's. None of these is known.

## First bench checks

1. `calib profile get steno` still shows 90 / 85 and `calib stroke get steno` shows depth strokes **off**; type steno as
   before: no change.
2. `calib stream --csv > cap.csv` while typing 60 s of normal strokes; `calib stroke reach-from cap.csv` (read the
   table; is any key's reach under 80?); then `calib stroke replay cap.csv --preset balanced` and compare the stroke
   count with the fixed rule's. The strokes should match; any difference is listed with the evidence for each key.
3. Turn it on (`--enable on`) in the steno slot, brain alive: single keys, a 3-key chord, a 6-key chord, a stretch key,
   a roll. Watch for splits (raise `--grace-ms`) and extras (raise the dial).
4. Profile switch mid-stroke (F10 / Esc while a chord is held): no stuck key, no stroke sent.
5. Scan time with it on: `lykboard-bench scan` (late scans 0, longest scan unchanged within a few us).
6. `calib diag`: late scans and report drops stay 0 while stroking fast.
