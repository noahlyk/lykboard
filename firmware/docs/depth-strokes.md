# Depth strokes: design note

Branch `depthstroke-v2` (the v3 candidate release evidence was evaluated on `depthstroke-v3` and not adopted: see "v3: evaluated"). **Host-tested only: nothing here has run on a chip or on a hand.** What is proved below is proved
against the stated objective on constructed traces; what only the owner's hands can settle is listed at the end.
User-facing description: `docs/USAGE.md` ("Depth strokes"). Interactive explainer: `docs/steno-depth-explainer.html`
(a JavaScript port of the engine, checked against the Rust one by `node firmware/tools/check-explainer.js`).

## What it is

A profile setting for the steno slot (`common/src/strokecfg.rs`, default **off**) and an engine
(`hands/src/depthstroke.rs`) in front of `Capture` (`hands/src/capture.rs`, `chord.rs` unchanged). With it on, the steno keys
are judged from their calibrated depth every scan instead of the rapid-trigger engine's 90 % / 85 % key states. `Capture`
still sees plain key-down / key-up edges, so the first-up question, sticky `+` and hold-to-repeat keep working; only *who
counts as down* and *when the stroke ends* change. `ScanKeys::scan_depth` is the single entry; every other path returns
before it (or runs `DepthStroke::reset_state`, one branch). `tests/depthstroke_scan.rs` proves a scan is `==` to the old one
outside steno, with no brain, and with the setting off.

**There is nothing to tune.** No dial, preset, window, policy or per-user constant. A person enters only through what
`calib calibrate` measures (and, optionally, the reach). The only persistent settings: on or off per steno slot, and the
per-key reach (a manual value is a correction of a wrong measurement).

## The objective

Ground truth: the set of keys the typist *meant* to send together, in order. Errors: a merged pair of strokes, a split
stroke, a dropped key, an extra key. Relative cost: **one each**, because the brain's translation of a stroke is wrong in
every one of those cases and the typist has to notice and undo it; nothing in the data says one is cheaper. Then minimise
latency (the stroke is sent as early as the rule allows), **never trading an error for speed**.

## What a stroke is, in plain words

The hand is judged as one system, not key by key.

1. **A key arrives** when it gets as deep as the pulse of the hand asks of it: its *regular depth* (its reach, less the held-down
   noise) when nothing is going on, or as deep as the lightest key of the stroke being made when one is open. A press that is
   already slowing down may arrive a little early, by the distance it still has to stop in (its speed times a stopping time that
   is a fifth of the time its own spring takes to return the whole travel). Keys held still together that add up to one regular
   press (a gentle chord) arrive together. Slow is never penalised.
2. **The stroke is a pulse.** Each member has a weight (how far into its range it got, `q`) and a release `c` (how far it has let go).
   The stroke is **sent when the weighted share that has let go, `Z = sum(q c) / sum(q)`, reaches one half**: as much of the hand has
   gone up as is still down. All its keys go out together (key-ups first), in the scan Z reaches a half.
3. **Ghosts.** A key still down when its stroke was sent belongs to no stroke until it has been let go (or lifted by a margin and pressed
   again). It cannot hold the stroke hostage (it is not waited for) and cannot chain two strokes (it is in none after the first).
4. **A key that arrives while the stroke is unsealed joins it, however slowly; one that arrives after the seal starts the next.** No
   window and no clock decides anything between two keys. The only times are a key's own (how long it takes to stop; the 2 ms window
   its speed is read over).

### The two comparisons that make `c`

`c` is the stronger of two explanations of the same motion, each written as a ratio of two competing hypotheses so that no line is needed:

- a **lift against settling**: `c = b / (b + margin)` where `b` is the fall from the plateau beyond the noise of a held key and `margin`
  is how far a held key settles (it is one half exactly when the key has fallen as far as it settles anyway);
- a **finger that has let go against one in control**: `c = v / (v + 1)` with `v` the key's fall speed over the last window or two as a
  share of the knob's knee speed (`KNOB_KNEE_PERCENT` = 70 % of its own spring-return speed), counted only once the key has fallen
  further than the noise of a held key.

A key back at rest counts as fully let go (`c = 1`). The released share is continuous in depth and in speed; the only hard decision is
the seal, at one half, which is the symmetry point of "as much has gone up as is down".

### Arrival, as a surface in (depth, speed)

For one key alone, with regular depth `R`, stopping distance `s = v * tau` (`tau` = a fifth of its spring's traverse time) and
`slowing` meaning the newest speed window is not faster than the one before by more than the held-down noise can explain:

```
arrived  <=>  d >= R        (any speed, however slow)
         or   d >= mid  and  slowing  and  d + v tau >= R        (the boundary moves down by v tau: faster arrives earlier)
```

so in the `(d, v)` plane the boundary is the line `d = R` for `v <= 0` and the slanted line `d = R - v tau` for `v > 0`, cut off below
`mid = 2/5 R`. A graze that goes fast and reverses without getting within its stopping distance of `R` stays out (test:
`sweep_how_deep_the_arrival_gets`: the boundary is at `R - v tau` to within one step at 40 and at 4 per ms); one that gets within
it is taken for a press, which is the price of speed freedom (a motion that is a press until it reverses cannot be told apart
from a press before it reverses; see "ambiguities").

With an open stroke the asked depth `R` becomes `R_k * a_lightest - guard`: the boundary of every other key moves with the pulse
(a gentle stroke of keys all at 65 % is coherent as a whole; a lone touch beside a firm chord is not). Keys held still together
with no open stroke arrive when the amplitude of the group adds up to one regular press (`sum a_k >= 1`, the lightest key as deep
as the pulse they make). That group rule is the one place where "held still" is read at the resolution of the empty-key noise
over two windows: a press slower than that guard per window cannot be told from still (it can only arrive as part of a group).

## Reference frame (`common/src/refs.rs`)

One struct per key, read by the stroke engine and by the knobs (`spring_or_default`):

| Quantity | Source | If missing |
|---|---|---|
| depth range (rest, bottom) | `calib calibrate` (existing); depths are thousandths of that travel | uncalibrated: the travel learned on the fly (`learn.rs`, flagged `learned`); none until the key has moved `MIN_SPAN` |
| rest noise, peak to peak | existing hands-off phase | none: 0 |
| held-down noise, peak to peak | the existing press phase: press each key to the bottom and **lean on it for about a second** (windows of 100 ms, the first of a lean is the key arriving and is not counted; calibration page v2, `noise_bottom`) | 4 x the rest noise (**GUESS**), flagged by `calib status` and `calib stroke get` |
| spring-return speed | the existing flick step (`KnobSettings::speeds`) | 100 per ms (**GUESS**, the knob's default), flagged |
| reach | the layout's prior (home row 100, outer columns 92, number row 82/76, thumbs 92/100: **GUESS**); optionally refined by `calib stroke reach-from` on a capture | the prior |

Guards: `rest_guard = 2 x rest noise + 2`, `held_guard = max(2 x held noise + 2, rest_guard)` (twice the peak-to-peak because the
extremes of the noise are not all in a measurement). Every depth line is raised to at least a guard above the one below it,
so noise at or below the measured band can neither start a stroke nor end one (tests: `noise_inside_the_measured_bands_changes_nothing`,
`sweep_how_big_the_noise_on_a_held_key_is`). `calib status` and `calib stroke get` show both noises per key and flag keys whose
references are missing or implausible (not calibrated, spring or held-down noise unmeasured, rest noise over 48 LSB, held-down noise
over a tenth of the travel, ADC clipping).

**What calibration costs now against before.** Before: rest (hands off, a few seconds), press every key to the bottom once, optional
flicks for the spring speed. Now: the same three, with the press step asking for a lean of about a second on each key instead of a
tap: about one extra second per key (a minute and a quarter for 76 keys, or only the steno keys' share if only those are leant on).
No new step, no prompt, no typing sample. Keys that are only tapped get the flagged fallback.

## The state estimator

Depth and speed per key are estimated by **two finite-difference windows** (`r0` and `r1`: the depth and time of the last two refreshes, one
refresh per 2 ms): the speed over the newer window and the older one, and their comparison (slowing or speeding up). It is a boxcar
differentiator with a stated baseline, not a difference of two samples: its noise is the depth noise over the window
(`sqrt(2) sigma / T`), which the guards already allow for (a depth noise of `gh` over a window of `T` is a speed noise of `gh / T`; the
`slowing` test is `rn/un <= ro/uo + gh/un`), and its latency is half a window (1 to 2 ms). Cost: per steno key and scan one
timestamp compare and, once per 2 ms, four assignments; the speed is computed only for keys that are candidates or members, with one
64-bit multiply and divide. **Not timed on the chip** (the budget is 125 us a scan); state: 12 bytes a key.

**Why not an alpha-beta (or Kalman) filter or a Savitzky-Golay derivative.** Research (below): an alpha-beta filter is a steady-state
Kalman filter whose two gains must be derived from the process and measurement noise; they are tunables unless derived, and it adds
phase lag in the speed that the rules would have to compensate. A Savitzky-Golay derivative needs a window of samples (here
16 to 32 scans x 76 keys of history) or a non-causal delay. The boxcar needs two words a key, has an explicit baseline equal to the knob's
(`KNOB_SPEED_MS`), and its noise is expressed in the measured guard. At 8 kHz on a 12-bit ADC a two-sample difference is useless
(noise of a few LSB over 125 us is a speed of tens of units per ms, the size of a press); a 2 ms baseline cuts that by 16. An
alpha-beta filter with gains derived from the measured noise is the obvious upgrade if the real data shows the windowed speed is too
lagged; it would not change any rule.

Velocity is **not** the main decision variable. It enters three places, each a comparison with the key's own spring: the stopping
distance of a press that is slowing (arrive early), the fall speed in `c` (let go), and the `slowing` test. Everything else is
depth and order. Reason: depth is measured to within the calibrated noise; a derived speed at 8 kHz is not (see above).

## Constants

Every constant is **universal in the key's own frame** (fractions of its range, its noise guards, its spring) or comes from the
calibration. None depends on who types. Route: **D** derived (derivation given), **M** measured by the calibration the owner already
does, **F** to be fixed once at development time by optimisation on labelled data and frozen (not done yet: no labelled data
exists; until then the value rests on the reasoning given and is marked GUESS), **K** inherited from the knobs.

| Constant | Value | Route | Reason / what settles it |
|---|---|---|---|
| decision point `Z = 1/2` | 1/2 | D | the symmetry point of "as much has gone up as is down"; with equal costs for a merge and a split nothing else is neutral. A sweep shows one clean boundary at the weights it predicts. |
| lift half-point: `c = 1/2` at `fall = margin` | 1 margin | D | a lift is a lift when it has fallen as far as a held key settles anyway |
| `margin` | `max(held guard, 6 % of reach)` | M for the guard; the 6 % is **GUESS (F)** | the settling of a held key relative to its range. A hand that settles more shows it in its held-down noise. A labelled capture with the settling of real presses settles it (`calib stroke fit` scores other values) |
| speed half-point: `c = 1/2` at the knee speed | 70 % of spring | K | `KNOB_KNEE_PERCENT`; GUESS inherited from the knobs |
| speed window | 2 ms | K | `KNOB_SPEED_MS`; long enough that a bottom-out rebound (about 1 ms, a few percent) does not read as a lift, short enough to see the fall begin |
| stopping time | 1/5 of the spring's traverse time | **GUESS (F)** | 2 ms at a spring of 100 per ms. It scales with the spring, so a hand on a stiffer or softer key keeps the same fraction. Real presses decide it (the distance still travelled after the fastest instant) |
| touch level `lo` | 1/5 of reach (at least the rest guard) | D | where a key becomes a candidate; decisions do not depend on it except that it must be above the rest noise and below `mid`; any value in between gives the same strokes (property: frame invariance) |
| `mid` (lowest depth a press may be judged by its speed) | 2/5 of reach | **GUESS** | below it the speed of a press is the acceleration from rest |
| engagement weight `q` | `(deepest - lo) / (regular - lo)` | D | a key counts in proportion to how far into its range it got; the only consistent unit for a majority |
| group rule `sum a >= 1` | one regular press | D | "a gentle chord is coherent as a whole" with the only absolute line, the regular depth, as the unit |
| stillness band for the group rule | rest guard over two windows | D | what the measured noise of an empty key can explain |
| ghost re-press | rise of one margin above the lowest since | D | the same distance that makes a fall a lift makes a rise a press |
| noise guard factors | 2 x peak to peak + 2 | **GUESS** | the extremes beyond what a measurement saw |
| held-down fallback | 4 x rest noise | **GUESS** | only until the lean has measured it |
| reach prior | per layout position | **GUESS** | until `reach-from` or a labelled capture; a flat optimum would be acceptable |
| calibration measurement conventions | lean band 15 % of travel, 100 ms windows, "large" over 10 % | **GUESS** | they decide what `calib` calls held-down noise |

Routes **F** are the open ones. The procedure to close them is in "What real data settles".

## Evaluation of the ideas the owner gave

| Idea | Verdict | Reasoning and evidence |
|---|---|---|
| 1. Judge the hand holistically, not key by key | **Adopted.** | The seal is one aggregate (`Z`); membership, the early finger, the laggard and ghosts all come out of it. Evidence: `a_lingering_finger_does_not_hold_the_stroke_hostage...`, `an_early_finger...`, the weight sweeps. It beats "first key up seals" (one early finger seals the chord: the Twiddler/first-up rule) and "all up" (one laggard holds it hostage: the Plover rule). |
| 2. No clock or window; order and phase decide | **Adopted, with one exception.** | No time between keys. The windows that remain are one key's own (its stopping time, its speed window) and are fractions of its spring. Stroke ownership is decided by `Z` at the instant a key arrives. The tests: gaps and motions scaled 0.1x to 10x, spring scaled with the hand, give identical strokes. |
| 3. Velocity against each key's spring-return speed and the noise floors | **Adapted.** | Speeds are in units of the spring and noise guards come from the two measured floors; but a speed derived from a 12-bit ADC at 8 kHz is noisy (see the estimator), so velocity is a joint with depth in three places only and never the main variable. |
| 4. Depth and velocity define the boundary jointly; no hard lines but regular depth | **Adopted for arrival, adapted elsewhere.** | Arrival is the line `d = R - v tau`, moving with speed. The release uses comparisons (lift against settling, let-go against control) instead of lines. A few structural fractions remain (`lo`, `mid`, the 6 % settling); they are listed above as GUESS, not hidden. |
| 5. No dial or presets, deterministic, all speeds, beginner and elite alike | **Adopted.** | Nothing is configurable; the engine is integer-only and deterministic; frame invariance (travel, noise, spring per key) and speed freedom 0.1x to 10x are tests. |
| 6. Majority of mass / weighted phase; laggards never hostage | **Adopted.** | Exactly `Z`. One finger early cannot reach a half unless it carries half the weight (a pair is the tie: see ambiguities). |
| 7. Competing hypotheses instead of thresholds | **Adapted.** | Each continuous score is a ratio of two explanations (`b/(b + margin)`, `v/(v + knee)`, a gentle chord against a touch by summed amplitude), so the boundary is where two scores cross and moves with the situation. But a full generative model per key (graze vs press vs drift with likelihoods and hysteresis) needs a model of finger motion that would be a guess; the engine commits at the single instant `Z` reaches a half and keeps no per-key hypothesis state. |
| Peak co-engagement with phase agreement (pairwise coupling) | **Used as the offline objective, not as the online rule.** | It needs the future (is the pair ever engaged together?). The offline optimum under that coupling is the benchmark the online engine is checked against. |

## What is proved, and how

All in `hands/tests/depthstroke_props.rs` unless noted. **Proved** means: for every trace in the family the test generates, with the
stated model; it is not a claim about the owner's hands.

- **Online against offline** (`the_online_strokes_are_an_offline_optimum_except_for_ghosts_and_slow_easers`). The offline objective: over every set partition of the keys
  of a recording (Bell(6) = 203 at most), the one that puts keys that were engaged together in one stroke and keys that never were in different strokes (a merge
  and a split cost one a pair). On every ordering of two, three and four keys (2616), with spring-fast lifts, the engine's strokes are an offline optimum
  except in one family, and in every such case the cause is the same: a *ghost* (a key still held when its stroke was sent) that overlaps keys arriving later;
  the offline view would have put them in one stroke, the online engine could not know the later keys were coming (288 of 2616 traces). With slow-easing lifts and
  random orders of five and six keys (2816 traces, 395 with regret: 232 ghosts, 163 of the second kind) the second family appears: a member only partly let go when the next key lands. A pair never has
  regret (`a_pair_is_always_an_offline_optimum`). The regret is the cost of the objective's second term (latency): waiting for the future to remove it would hold every stroke until the hand was at rest.
- **Latency.** The stroke is sent in the scan `Z` reaches a half: never later than one scan after the weighted release has reached it, whatever the laggards do
  (`sweep_how_many_of_four_let_go` checks the engine's seal scan against an independent computation on the exact traces, within two scans; `max_score < 500`
  after every scan on every random trace). *Earliest possible* in the stronger sense (before any physically possible continuation could change the set) is **not
  claimed**: sending earlier means predicting that `Z` will reach a half (for instance, a key falling at the spring's speed will have fallen a margin in
  `margin / spring` ms), and a prediction can be wrong (the finger re-presses) and then costs an error, which the objective forbids trading for speed. The room is
  small: `margin / spring` is 0.6 ms at the defaults, so at most that much of the latency is a prediction away. The velocity term in `c` already moves the seal
  earlier for a key that is demonstrably falling at the spring's speed (`sweep_the_spring_against_the_lift`).
- **Invariances**: the timeline stretched 0.5x to 4x with fixed motions; the whole hand and its spring scaled 0.25x to 4x; any speed 0.1x to 10x (spring fixed) with
  gaps of at least 4 ms; the reference frame (travel share, noise, spring per key; 384 random frames); key permutation; determinism and a power cycle at rest; a wrapping
  `u32` clock; bounded noise inside the measured bands; a power cycle at any of 65 scans; switching the setting off and on. The first ten are exact equalities of the strokes
  against the independent computation of the rule on the analytic traces (`oracle`) for every ordering of 2 to 4 keys.
- **Structure** on every run: each arrived key is in exactly one stroke; strokes come out in the order of their first arrival; no key is in a stroke sealed before it
  arrived; a stroke's keys go up together in the sealing scan; no stroke is emitted twice; nothing for a key that never arrived; nothing stuck at the end.
- **Memory is fixed**: `DepthStroke` is under 4,000 bytes, no allocation, integers only.
- **Sweeps** (one parameter, a single flip, at the predicted place): how fast the only key lifts (boundary at `margin / 2 ms` = 31 per ms); how far a whole chord lifts (at
  62 = one margin plus the noise guard of 2); how many of four let go (a fifth key joins when 0 or 1 lifted, starts the next stroke from 2); the weight of the laggards (at
  one half); how fast the laggard eases back (at the speed where `(c_A + c_B)/3` reaches a half); the speed of the new arrival (at `(R - 2 v)/v` against the seal time); the depth of the
  arrival (at `R - v tau`); the noise on a held key (never a seal below the guard plus the margin, always above); the spring against the lift (monotone, one transition at the knee).
- **Continuity** (`the_score_moves_by_no_more_than_the_noise_allows`): noise inside the held-down band moves `Z` by at most `1000 d / margin` or the speed bound.
- **Unanimity**: a chord whose keys behave alike is that chord at any lift speed and any size (2 to 6); one early or one late finger does not split a chord of 3 to 6.
- **Explain**: every stroke carries the score that sealed it and, per key, how it arrived, its deepest, what was asked of it and how far it had let go.

### What the order table says (two keys)

Keys A and B, each arrives (a) then lets go (r) (a fall of one margin and back at rest, fast lifts). Result = strokes; the reasoning is the weight of the stroke that has let go at each arrival.

| Order | Strokes | Why |
|---|---|---|
| a_A r_A a_B r_B | {A} {B} | A is gone before B comes |
| a_A a_B r_A r_B | {A B} | when A is back at rest half the weight is gone: the stroke is sent then, with B in it (a tie at exactly one half; a pair cannot tell an early finger from a stroke) |
| a_A a_B r_B r_A | {A B} | the same, B first |
| a_B a_A r_A r_B | {A B} | the same with the roles swapped |
| a_B a_A r_B r_A | {A B} | the same |
| a_B r_B a_A r_A | {B} {A} | B gone before A comes |

For two keys there is no regret against the offline optimum. AMBIGUOUS BY NATURE: `a_A a_B r_A r_B` is a chord with an early finger or a roll with an overlap; order alone cannot say; the engine says chord.

### Three keys (the cases that matter; `the_triple_table_is_what_the_reasoning_says`)

| Order | Strokes | Why |
|---|---|---|
| aA aB aC rA rB rC | {A B C} | all arrived before anything let go; one finger early is a third of the weight; sent when the second lets go |
| aA rA aB rB aC rC | {A} {B} {C} | each is gone before the next lands |
| aA aB rA aC rB rC | {A B} {C} | chain roll: A's letting go is half of {A B}: sent; C lands after; B is a ghost. DEFENSIBLE: {A} {B C} (B held through C): the ghost regret |
| aA aB rA rB aC rC | {A B} {C} | a pair, then a key |
| aA aB rB aC rC rA | {A B} {C} | A held under later strokes is a ghost of the first; DEFENSIBLE: {A} {B} {C} or {A B C} |
| aA aB rB aC rA rC | {A B} {C} | the same with A let go during C |

## v3: evaluated, **not adopted** (branch `depthstroke-v3`; the engine is v2, unchanged)

**Decision: keep v2.** The candidate (direction-change evidence per key, pooled over the stroke, thresholds derived from a false-seal budget,
no weight fraction in the criterion) is in `hands/src/release.rs` and is compared with v2 on the same traces and noise draws by
`hands/tests/depthstroke_release_eval.rs` (`-- --ignored --nocapture --test-threads=1`). It is not wired into the engine. Host model only.

### The candidate

- **Noise model.** Calibration gives peak to peak `p` (rest, held-down). Read as uniform noise: `sigma^2 = (p^2 + 1) / 12` (the `+1` is one pm of
  quantisation). This is the conservative choice: for Gaussian noise `p` over 800 samples is about `6.9 sigma`, so `p/sqrt(12)` overstates sigma by 2x and the
  test is slower, never riskier. Consecutive scans are assumed independent (GUESS: the spectrum was never measured; a tremor test is below).
- **Per key.** A bank of 7 sequential tests (CUSUM on the per-scan fall), hypothesis "falling at `spring / 2^j`", `j = 0..6` (a log-uniform prior over speed: no scale
  preferred, which is the 0.1x to 10x invariance). Log-likelihood increment `z = mu (2 x - mu) / (2 sigma_d^2)`, `x` the fall this scan, `mu = u dt`, `sigma_d^2 = 2 sigma^2`.
  Floored at `-ln(hold time / dt)` (the hold hazard; hold time 100 ms is a GUESS). The key's log-odds of letting go: the best hypothesis less `ln 7`. Depth is the secondary
  evidence: until the key has fallen beyond its held-down guard from its peak its log-odds is at most zero.
- **Pooled (two variants measured).** (a) mean of the keys' log-odds weighted by `q`; (b) their sum. Each key is capped so that all but one lifted keys outweigh one held at the
  floor (`(n H + F) / (n - 1)`): the no-hostage requirement, as a count, not a share.
- **Seal** when the pooled evidence reaches `ln((1 - e) / e)` (mean) or `H_n` with `n ln(h/n) + n - h = ln e` (sum; Chernoff bound for `n` independent evidences with `e^-x` tails),
  `e` = false seals per stroke. **Join or next stroke** for an arriving key: pooled log-odds below zero joins, at or above starts the next (posterior odds 1: with a merge and a split
  costing the same this is a consequence of the objective and the noise model, not a chosen fraction; the position of the boundary in depth and speed moves with the evidence: a fast lift reaches 0
  within a scan or two, a slow one needs the fall, more keys need the cap `c_n`). This arrival rule was **not** built into the engine: the seal comparison below already decides.
- **The one number, `e`.** One false seal per 4 h of typing at 4 strokes/s = 57,600 strokes: `e = 1/57,600`, `ln((1 - e)/e) = 10.96 nats`. GUESS: the 4 h and the 4 strokes/s are the owner's to
  set; `calib stream` captures of real sessions (strokes per hour, hold time) would settle the hold time and the rate.

### Result: seal delay after the first key starts to lift, ms, median of 40 draws (v2 / v3 mean-pooled / v3 sum-pooled; `-` never sealed in the run)

Noise (peak to peak, pm): quiet = rest 2, held 4; typical = 6 / 12; noisy = 12 / 30. Spring 100 per ms.

| noise, keys, onsets | 2 % | 5 % | 10 % | 25 % | 50 % | 100 % |
|---|---|---|---|---|---|---|
| quiet, 1 key | 34.4 / 230 / 230 | 13.9 / 37 / 37 | 7.0 / 9.3 / 9.3 | 2.9 / **1.4** / **1.4** | 1.5 / **0.4** / **0.4** | 0.75 / **0.12** / **0.12** |
| quiet, 4 keys together | 35.0 / 231 / 166 | 14.1 / 37.5 / 26.8 | 7.1 / 9.5 / **6.8** | 2.9 / **1.5** / **1.1** | 1.5 / **0.4** / **0.4** | 0.75 / **0.12** / **0.12** |
| quiet, 4 keys 3 ms apart | 39.6 / 236 / 170 | 19.0 / 42 / 31 | 12.5 / 14.5 / **12.3** | 9.0 / 9.3 / 9.3 | 7.0 / 9.1 / 9.1 | 6.4 / 9.1 / 9.1 |
| typical, 1 key | 40.9 / - / - | 16.5 / - / - | 8.4 / 80 / 80 | 3.5 / 12 / 12 | 1.75 / 3.1 / 3.1 | 0.88 / 0.88 / 0.88 |
| typical, 4 keys together | 42.3 / - / - | 17.0 / - / - | 8.6 / 80 / 57 | 3.5 / 12 / 8.8 | 1.75 / 3.1 / 2.3 | 0.88 / 0.88 / **0.62** |
| typical, 4 keys 3 ms apart | 46.8 / - / - | 22 / - / - | 14.1 / 85 / 62 | 9.8 / 16.9 / 13.9 | 7.4 / 9.8 / 9.4 | 6.5 / 9.1 / 9.1 |
| noisy, 1 key | 55.9 / - / - | 22.6 / - / - | 11.5 / - / - | 4.8 / - / - | 2.5 / 18.8 / 18.8 | 1.25 / 4.6 / 4.6 |
| noisy, 4 keys together | 59.1 / - / - | 24.1 / - / - | 12.3 / - / - | 5.0 / - / - | 2.5 / 18.9 / 13.5 | 1.4 / 4.8 / **3.5** |
| noisy, 4 keys 3 ms apart | 63.6 / - / - | 29 / - / - | 17.6 / - / - | 11.1 / - / - | 8.0 / - / 18 | 6.8 / 10.9 / 10.0 |

(2 and 3 keys lie between the 1-key and 4-key rows; the full output is the test's.) Bold: v3 faster.

What the table says:

- v3 is faster only for fast lifts (25 % of spring or more) **and** quiet or typical noise, by 0.1 to 1.5 ms (the "0.6 ms of room" of the v2 report is the ceiling for a ballistic lift). With four keys letting go together
  the sum-pooled variant gains up to 0.3 ms more over the mean-pooled; the mean does not pool at all (equal keys give the single-key level).
- v3 is **much slower, or never**, for slow and controlled lifts (2 to 10 %) and for every lift at the noisy end; and slower for staggered lifts at 50 % and 100 % (the all-but-one cap against v2's half).
- Why. A velocity test with no knowledge of how far a held key settles can only tell a lift from noise, and noise limited detection of a slow lift needs a fall of `~16 h sigma_d^2 / u` (hundreds of pm at 2 %). v2's depth term is
  not a test against noise: it uses the settling margin (6 % of reach, a GUESS) as a bound, so a fall of one margin is a lift. That bound is the speed-up for slow lifts, and it is exactly the kind of fixed fraction the owner asked to remove. Removing it costs
  the delays above. Putting it back as a likelihood (settling displacement with a tail) needs the tail of real settling: data that does not exist.
- The "adopt only if faster in the cases that matter (slow and controlled lifts, pooled staggered lifts)" test fails on both: **keep v2.**

### False seals (held keys, no lift, uniform noise; the model is told only the peak to peak)

| keys, held p2p | scans | v3 mean-pooled seals | v3 sum-pooled seals |
|---|---|---|---|
| 3, 4 / 12 / 30 pm | 4 x 10^8 each | 0 | 0 |
| 1, 12 pm | 4 x 10^8 | 0 | 0 |
| 3, 12 and 30 pm, half of the peak to peak a 10 Hz tremor | 4 x 10^8 each | 0 | 0 |
| v2 engine, quiet / typical / noisy / noisy with tremor, 3 keys | 4 x 10^7 each | 0 | |

Zero events in `N` scans bound the per-scan rate at `3 / N` with 95 % confidence: **7.5 x 10^-9** per scan for v3, against the budget's `e / 800 scans = 2.2 x 10^-8`. v3 meets its budget with room (the threshold is
conservative: the bound is an upper bound on a model tail, and the uniform noise is lighter tailed than Gaussian). v2's rate is zero by construction inside the bands (guards); `4 x 10^7` scans bound it at `7.5 x 10^-8` by the same rule, which
is a weaker statement than the construction. What is **not** shown: real settling (a finger relaxing by a few percent, a bottom-out rebound) is not noise, and a slow-lift hypothesis bank can fire on it; no data on it exists.

### Cost (candidate; not linked into the firmware)

Per member key per scan: 7 multiply-accumulates in 64 bit and 1 clamp each, plus the pooled sum. State if wired: 7 x 4 + 4 = 32 B per key (about 2.4 KB for 76 keys, or 12 slots for the open stroke), under the 85 % DTCM limit
(now 49.3 %). Cycles not measured on the chip (est. 150 to 250 per member key per scan on the M7, 6 members: about 1,200 cycles = 5.5 us at 216 MHz of the 125 us scan: an estimate, not a measurement). Nothing in the firmware changed, so the DTCM guard is as before.

### The owner's directive "50 % is a hyperparameter"

v2 keeps `Z >= 1/2`. v3 removes it from the criterion, and the table shows what that costs: the speed the share bought comes from the settling bound. What cannot be removed by statistics is the voting
structure: a stroke with one early finger and a firmly held laggard is a question about how a hand's release times are spread, and that is a model of hands. In the candidate it is the cap `c_n` (all but one), derived from the no-hostage requirement, which is a count and not a share, but
an assumption all the same (a stroke with two laggards held waits). **Decision needed from the owner:** accept v2's `1/2` with this explanation (speed for slow lifts, derived as the symmetry point) or accept the slower v3.

### Where could a hyperparameter hide (v2 and candidate)

| Place | Status | What settles it |
|---|---|---|
| `Z >= 1/2` (v2 seal) | fixed fraction, defended as the symmetry point with equal costs; **not** derived from noise | release-time spread of real strokes; or the cost ratio of merge and split |
| shape of `c = b/(b + margin)` | assumption: a saturating ratio, one half at one margin | settling displacement distribution of real presses |
| weights `q` (depth into the range) | assumption: a finger counts as much as it was pressed | labelled strokes with a lone light finger |
| settling 6 % | GUESS (F) | `calib stroke fit` on captures |
| stopping time 1/5 | GUESS (F) | the distance still covered after the fastest instant |
| `mid` 2/5, `lo` 1/5 | GUESS / derived (any `lo` in range gives the same strokes) | acceleration of real presses |
| knee 70 % | inherited (knobs) | knob data |
| noise to sigma: `p/sqrt(12)` | assumption (uniform; conservative for Gaussian) | a raw noise capture: its spectrum and tails |
| independence of scans | assumption | the same capture (autocorrelation) |
| lean band 15 %, 100 ms windows, "large" 10 % | GUESS | what the lean step measures on real keys |
| guard factor `2 p + 2` | GUESS | longer captures against the bands |
| candidate: bank of 7 speeds, log-uniform | assumption (scale freedom) | slow-lift data |
| candidate: hold time 100 ms (hazard floor) | GUESS | `calib stream` hold durations |
| candidate: `e = 1/57,600` (4 h at 4 strokes/s) | the owner's budget, GUESS as a default | the owner |
| candidate: cap `c_n` (all but one) | assumption (a count) | release-time spread |
| candidate: join at pooled log-odds 0 | derived (equal costs) | the cost ratio |

## Ambiguities that stay

- A pair with one early finger against a pair that rolls: the same order; chord is chosen (the stroke waits for nothing).
- A key held through later strokes (a ghost): it is in the first stroke only. Carrying it into the next would put a lingering finger in every stroke.
- A slow easer: a member part-way off when the next key lands, with the rest of the stroke held, is "still holding": the stroke is not yet half let go and the new key joins.
- A fast shallow graze that gets within its stopping distance of the regular depth is a press (it cannot be told apart until it reverses).
- A finger that rests lightly on a key at more than 40 % of its reach, held still, together with another: a gentle chord.
- A press so slow that it moves less than the empty-key noise guard per two windows is read as still: it arrives only by reaching the regular depth.

## Research

What exists, what was taken, what was rejected (sources fetched on 2026-12-19):

- **Plover** sends a stroke once **all** keys are released ([Plover glossary](https://git.disroot.org/tfelypoc/theopenstenoproj_Plover/wiki/Glossary); a mailing-list thread lays out the alternative of ending at the first release,
  [ploversteno](https://groups.google.com/g/ploversteno/c/C42uhF0P8WI)); the glossary tells the stenographer to release the whole chord before the next. All-up is the rule the engine replaces
  (one laggard holds a stroke hostage; a roll merges). Taken: the chord is the keys pressed during the stroke, including one let go early.
- **The Twiddler** produces its character once the **first** button of a chord comes up, with the chord being the keys down just before it ([Lyons, Plaisted, Starner](https://sites.cc.gatech.edu/home/thad/p/030_10_MTE/twiddler-iswc.pdf);
  [US 4,042,777](https://image-ppubs.uspto.gov/dirsearch-public/print/downloadPdf/4042777)). First-up is fast and, for steno, wrong when one finger lifts early; the engine's rule is first-up generalised
  to a weighted majority (it equals first-up for one key).
- **QMK combos** group keys by a time window (`COMBO_TERM`, default 50 ms, optionally restarted at each press: [QMK docs](https://develop-docs.qmk.fm/features/combo)). That is the window the owner rejected; the engine
  has none; the cost is that two keys are in one stroke however far apart in time if neither has let go.
- **Music**: onsets within a window (35 ms, 12 ms to 50 ms in the sources) form a chord; notes sustained from earlier groups are excluded from the current one
  ([Kepler University paper](https://archives.ismir.net/ismir2006/paper/000163.pdf), [CoreAudio list](https://lists.apple.com/archives/coreaudio-api/2009/May/msg00055.html)). The ghost rule is that exclusion; the window is not taken.
- **Hall-effect keyboards**: rapid trigger resets a key as soon as it moves back by a set distance ([Wooting reviews](https://www.pcgamer.com/au/wooting-60he-review/), [RTINGS](https://www.rtings.com/keyboard/learn/what-is-a-hall-effect-keyboard)). The release margin is the same idea, distance not time,
  but the margin here is the hand's own settling and noise, not a setting. I found no published use of velocity against a measured spring speed for chord segmentation; this part is the project's own.
- **Velocity from noisy position**: an alpha-beta filter is a steady-state Kalman filter whose gains come from the process and noise variances ([Wikipedia](https://en.wikipedia.org/wiki/Alpha_beta_filter));
  differentiators trade noise for phase lag and latency ([arXiv 2308.08074](https://arxiv.org/pdf/2308.08074)). Taken: a long baseline (the windowed difference), with the noise guard derived from the measured band. Rejected for now: a filter whose gains would be new tunables.
- **Gesture segmentation by phases or HMMs**: not researched beyond the idea; the engine keeps no per-key hidden state and decides at one instant. A phase-based model would need labelled finger data to fit; it is the natural next step if the real data shows the single seal is too coarse.
- **Novelty**: I cannot show that "the stroke is sent when half of the weighted engagement has let go" is new; the sources found do first-up, all-up or a window. I did not find it. That is all I can claim.

## Cost

Measured by the DTCM guard (`firmware/tools/dtcm-budget.sh`), see `firmware/BUILD-STATUS.md`: the profile slots carry 92 bytes each as before (16 parameter bytes, 76 reach), the
calibration page is the same size (the held-down noise packs into the entry's two noise bytes), the references (`KeyRefs`, 6 bytes a key = 456 bytes) are in the shared state. The engine
(about 3.9 KB) is in SRAM with the rest of the steno state. CPU per scan: one pass over the steno keys, no per-scan division except for candidates; not timed on the chip.

Page versions: profile page **4** (versions 2 and 3 still load, with the feature off; a version 3 page's dial and window are ignored and its reach is kept); calibration page **2** (version 1
loads with the held-down noise unmeasured); protocol **9** (`KeyStatus` is 14 bytes an entry, four keys a report).

## What real data settles

Labelled data does not exist yet. The procedure to freeze the open constants (route F), once it does:

1. Capture: `calib stream --csv > cap.csv` during an ordinary typing session; the owner's practice tool knows the target strokes and can export them as `targets.txt` (one stroke a line, key ids, `#` comments).
   Nothing is written to the live files; the two files are all `calib stroke score` and `calib stroke fit` read.
2. `calib stroke score cap.csv targets.txt --from steno` prints, for the engine **and** for the plain all-keys-up rule: strokes exact, splits, merges, dropped and extra keys, missing and extra strokes, errors (one each) and
   median first-touch-to-sent latency. This is how the owner can see on their own hands whether it is better. It is optional.
3. `calib stroke fit` (a **development** tool; it applies nothing): the grid of settling and stopping time on two halves, cross-validated, nearest to the frozen values on ties, flat or sharp. Many captures from different hands
   are needed: a sharp optimum, or one that differs between hands, means the rule is wrong, not that a constant should move; a flat one that beats the frozen values on held-out strokes moves `Tuning::FROZEN` in one commit.
4. What decides each guess: the 6 % settling and the 1/5 stopping time (the presses' own shape: stopping distance after the fastest instant, relaxation after the deepest), the reach prior (typical peaks per key), `mid` (accelerations
   of real presses), the guard factors (peak-to-peak of the held-down and rest noise against the extremes in a longer capture), and the held-down fallback (a calibration run with the lean).

## First bench checks

1. `calib profile get steno` still shows 90 / 85 and `calib stroke get steno` shows depth strokes **off**; type steno as before: no change.
2. `calib calibrate`: press each key to the bottom and lean on it for about a second; `calib status` shows held-down noise per key and flags what is missing.
3. `calib stream --csv > cap.csv` while typing 60 s of normal strokes; `calib stroke replay cap.csv` and `calib stroke score cap.csv targets.txt`.
4. Turn it on (`calib stroke set steno --enable on`), brain alive: single keys, a 3-key chord, a 6-key chord, a stretch key, a roll.
5. Profile switch mid-stroke (F10 / Esc while a chord is held): no stuck key, no stroke sent.
6. Scan time with it on: `lykboard-bench scan` (late scans 0, longest scan unchanged within a few us); `calib diag`.
