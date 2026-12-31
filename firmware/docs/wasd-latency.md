# WASD latency: the lead made safe, then a fast path for the movement keys (handover, 2026-12-30)

For whoever implements it next. Everything here is **calculated, simulated on the host or read in the code**;
nothing was measured on the board (it was unplugged). The state it starts from is round eight
(`firmware/README.md`, "Round eight"; commits `f579853` to the one that adds this file).

The owner's aim: 0.1 ms on average from a key crossing its actuation point to the host having the report, for W A S
D in the gaming profile first, both press and release and the A to D change of direction; every trick behind its
own RAM switch, default off; a held key must never be dropped.

## 0. What is there

| Piece | Where | Default | Switch (`lykboard-calib diag ...`) |
|---|---|---|---|
| A key edge's report goes first | `common/src/early.rs`, `edge_first` and `full_stages` in `app/src/main.rs`, mirrored in `hands/tests/rest.rs` `Side::pass` | on | `first on|off` (bench flag `WALK_FIRST` = off) |
| A moving key's newest reading decides | `Frontend::set_lead`, `KeyFront::sample` in `common/src/frontend.rs`; `common/tests/lead.rs` | **off** (never run on a board) | `lead on|off` (bench flag `LEAD`) |
| The timer's scan follows the host's frames | `app/src/sof.rs` `follow`, `sampler::set_period`; `common/tests/sof.rs` | off | `sof on|off` (bench flag `SOF_FOLLOW`) |
| Diag page 10 | `DiagFirst` in `common/src/diag.rs`, `app/src/diag.rs` `first`, `format_diag_first` in `calib/src/main.rs` | - | `diag` |
| The model | `common/examples/latency_model.rs` | - | `cargo run --release -p steno-common --example latency_model` |

Bench flags are one byte (`radio-link/src/vendor.rs` `bench`): bits 0 to 6 are taken, **bit 7 is the last free
one**. The fast path needs several switches: give it its own vendor byte (a second flags byte in the `Bench`
request, or a new request) before adding any.

## 1. The lead made safe (done)

**What was wrong** (review, 2026-12-30): a fast press that led put rapid trigger's deepest point at the reading's; the
key then rebounded, the travel fell back onto the filtered value, a release step below that point, and the key was
let go and pressed again. And the band (up to 60 LSB) could exceed gaming's release step (about 53).

**What it is now** (`Frontend::set_lead`, `Engine::lead_begin` / `lead_end`):

- a reading only ever makes the **press at the actuation point** sooner, by a key on its way down, from the second
  reading in a row beyond the band;
- rapid trigger's deepest point is the filtered value's; releases, and presses again inside the zone, are the
  filter's alone;
- it presses only a key that has been at rest for a whole visit's interval (9.5 ms) since it was last down
  (`Frontend::led`), and that key is **on trial** until the filtered travel is at the actuation point too: it stays
  down through a rebound, and the trial ends at the latest after 48 scans (6 ms), whatever the depth, so it cannot
  stick (`Engine::lead_begin`). A second tap less than 10 to 19 ms after the key is back up is pressed by the
  filter, as without the lead; a touch that the filter never sees reach the point lasts up to 6 ms;
- every depth but the one that presses is the filtered one: depth binds, SOCD by depth and the analog stick read what
  they read without the lead;
- the band is the key's noise, at most a third of its smallest step in force (18 LSB on a 1,500 LSB key in gaming); a
  key too noisy for that never leads, nor does one without a calibration.

**Simulated** (`common/tests/lead.rs`, assumed half-sine rebounds of 40 to 130 LSB over 2 to 16 scans, at the bottom,
at the top and in mid travel, arriving at 15 to 200 LSB a scan, both noises unequal either way): leading makes no
edge that the filter alone does not. The filter's own doubled keys on the larger rebounds are the release step's to
fix, not the lead's.

Stops and turn-rounds from 8 % of the travel above each profile's own actuation point to 5 % below it, with the same
rebounds (46,080 of them): the lead doubled 1,619 presses before the trial and none with it. Keys tuned to their noise
(`gametune`: the point about 90 LSB from rest, the top dead zone to 45) on the same stops: 1,190 of 34,560 while the
trial ended, and a key counted as rested, at depth 0 at once; none now.

**What it costs**: leading releases too was tried with 3, 4 and 5 readings in a row and margins up to 18 LSB. Every variant
that kept any of the gain doubled some keys the filter does not: a rebound a little over the release step turns round
inside the filter's lag. Without it a release at 10 to 40 LSB a scan (0.2 to 0.85 m/s) is let go one scan (125 us)
later than the old lead did; from 80 LSB a scan on there is no difference, the filter lets go on the same scan.

The gate of a report that goes first is one function (`early::Gate::open`), called by the firmware and by
`hands/tests/rest.rs`. "Replaced" (page 10) is counted against the report the pass ends with, after dry mode, the
typer and the knobs.

Not done: the rebound's real shape. Record it on the board (`lykboard-bench`, the depth stream at 8 kHz, hard
presses) and put it into the test.

## 2. The arithmetic that shapes the fast path

**One report a microframe.** A high-speed interrupt endpoint with bInterval 1 is asked once every 125 us (USB 2.0
5.7.4). A key crosses its point at a time that has nothing to do with the host's frames, so the report waits on
average **62.5 us** for the next token, plus the **cutoff**: the time before the token by which the last sample
that can still make it has to be taken (its conversions, the key's work, the report's write, a margin for the
token's jitter). Sampling more often inside the microframe does not change that mean: only the last sample before
the cutoff is carried by this token. So:

- with the scan locked to the frames, **one WASD sample placed just before the token is as good in the mean as
  any number of them**; the worst case is 125 us + cutoff either way;
- without the lock, more samples do help: the mean is T_s / 2 + work + 62.5 (four samples a period: 15.6 + about
  15 + 62.5 = 93 us before the RC).

Real delay, WASD, locked, calculated:

| Term | Mean | Worst | Note |
|---|---|---|---|
| RC, 2.2 k x 22 nF (tau 48.4 us, `pcb/README.md` 5.2) | 48, or about 0 +- 5 with the RC undone (3) | same | each key's tau within about 11 % (1 % R, 10 % C): the residual is tau error x speed |
| Wait for the last sample before the token | 62.5 | 125 | USB 2.0 |
| Cutoff: 3 select states of WASD-only conversions (4), 4 keys' work, the report into the FIFO, margin | 15 to 20 | 20 | 3 x 2.65 us + about 3 + about 5 + 5 |
| IN transaction | 3 | 3 | token, 36 bytes, handshake at 480 Mbit/s |
| **Sum** | **about 85 (133 without undoing the RC)** | **about 150** | |

So **0.1 ms on average is reachable for WASD in real delay only with the RC undone and the sample placed before
the token**; under about 85 us only by reporting a press before the key is at its point (prediction, 5).
Everything else of today's path (the 46 us scan, the engine pass, the task switch) is not in this sum because the
fast path does not wait for it.

## 3. A: the RC undone (delay removed, not prediction)

For a first-order RC, `in = out + tau * d(out)/dt`. On samples: `x + (tau / W) * (x - x_W)`, `x_W` the reading `W`
ago. With `W` = 125 us the gain is 0.387 and white noise grows by `sqrt(1.387^2 + 0.387^2)` = **1.44** (checked;
the coordinator's figure). With `W` = one sample at 32 kHz it would be 2.98: keep `W` at 125 us whatever the sample
rate (a ring of the last `W / T` readings per WASD key). Gate it on motion: the reading against the one `W` ago
beyond the key's noise band, two samples in a row, else the filtered value: a still key stays bit-identical.

`latency_model` (simulated: constant speed, 375 LSB/mm, press point 12 %, tau per key +-11 %, Gaussian noise; us
from the true crossing to the deciding sample, **the wait for the sample included, the scan and USB not**; "short"
= presses reported for a key that stops within 0.2 mm above its point, of 4,000):

| T, key | Decider | Press mean / worst, fast 0.8 m/s | Normal 0.3 m/s | Slow 0.05 m/s | Short stops fired, fast (mm short) |
|---|---|---|---|---|---|
| 125 us, noisiest key (24 LSB) | filter | 230 / 315 | 233 / 358 | 220 / 598 | 167 (0.007) |
| | lead | 108 / 209 | 234 / 343 | 223 / 646 | 171 (0.007) |
| | rc | **60** / 294 | 233 / 347 | 217 / 609 | 303 (0.014) |
| 125 us, quietest key (9 LSB) | filter | 231 / 301 | 233 / 324 | 234 / 425 | 28 (0.004) |
| | lead | 108 / 185 | 109 / 208 | 234 / 410 | 31 (0.004) |
| | rc | **59** / 140 | **62** / 279 | 233 / 434 | 249 (0.011) |
| 31.25 us, noisiest | filter | 92 / 134 | 92 / 164 | 17 / 273 | 236 (0.009) |
| | rc | **13** / 96 | 90 / 165 | 19 / 299 | 532 (0.018) |
| 31.25 us, quietest | rc | **15** / 49 | **13** / 101 | 82 / 217 | 384 (0.013) |

Read: the filter's 230 is RC 48 + T/2 62 + its own lag 125; lead takes the 125; rc takes the 48 as well and
leaves T/2. Releases are the same within 2 us. A still key 20 LSB above its point is pressed 0 times in a
million samples by every decider at 1 x noise (the gate). At 1.5 x noise rc's fast press is 72 / 320 and its
short stops 433. The price is the short stops: a key that is still decelerating reads as further than it is by
tau x speed (0.8 m/s x 48 us = 0.04 mm), and the noise is 1.44 times larger. A key slower than its band per
window gets nothing: on the noisiest key that is every normal press (0.3 m/s is 14 LSB a period against a band
of 24). **The noisy keys are where the microseconds are lost: the band, not the algorithm, is the limit**; check
which of W A S D are the noisy ones on the owner's board (`lykboard-calib status`).

## 4. The WASD fast path

### Where the keys are

As the coordinator read them from the generated key table (`common/src/keytable.rs`; the default gaming binds; **not
re-checked here, verify first**): **W = mux 0, select state 5; S = mux 7, state 5; A = mux 7, state 7; D = mux 6,
state 6**. Three of the eight select states; which ADC each mux is on: `SCAN_STEPS` / `step_keys_of`. Always derive the states from the engine's
`Extras::wasd` keys (`common/src/extras.rs`: the physical keys of W A S D, which follow a remap) and recompute on
a profile edit; never hard-code them.

### Schedule

A select state today: 1.0 us settle + 4 conversions x 1.0 us on the longest ADC + 0.65 us of interrupt = 5.65 us;
a scan 46.2 us (`common/src/sampler.rs` `CHAIN_NS`, `README.md` round six). A **WASD-only visit** of a state
converts one input per ADC that has a WASD key on it: 1.0 + 1.0 + 0.65 = **2.65 us**, three states **8 us**. The
ADC sequence length changes between a full state and a WASD-only one (`SQR1.L` and `SQR3` of each ADC, and the
DMA count): write them in the interrupt before the start bit; the settle time and the sampling time stay as they
are, so the 22 nF at each input sees the same charge sharing as now. The crosstalk correction
(`CROSSTALK_K_Q16`, 0 today) needs a neighbour's reading: with it non-zero the fast path must stay off.

| Schedule (per 125 us) | WASD interval, mean wait / worst | ADC busy | Interrupt CPU (1.5 us each) | Other keys |
|---|---|---|---|---|
| Today | 125: 62 / 125 | 46 us | 9: 14 us (11 %) | 8,000 scans/s |
| **L: today's scan + one WASD-only visit at token - cutoff** (needs the lock) | 62.5 / 125 to the token, by 2 | 54 us | 13: 20 us (16 %) | 8,000/s, unchanged |
| 2x: one WASD-only visit half a period after the scan's states 5 to 7 | 62.5: 31 / 62 | 54 us | 13: 20 us | unchanged |
| 4x: states 5,6,7,0,1 / visit + 2,3,4 / visit / visit | 31.25: 15.6 / 31 | 69 us | 21: 32 us (25 %) | 8,000/s; their scan is spread over 56 us, so their pass starts 10 us later |
| 8x: a visit and one full state in each of 8 slots | 15.6: 7.8 / 15.6 | 109 us | 40: 60 us (48 %) | 8,000/s; nothing left for the pass |

With a rest pass at 46 us (37 %) the 4x schedule is at about 62 % of the CPU at rest and leaves the full pass of
a key edge (200 us and more) to run over two periods as it does today; 8x breaks the 20 % spare rule. **Take L
when the lock works, 4x as the fallback without it, and stop there**: beyond 4x the wait for the token (62.5)
swamps what is gained.

**Spend by need.** While all four keys are still (every WASD reading within its band of the filtered value for
a millisecond) run schedule L or 2x; go to 4x for 20 ms from the first reading beyond the band. The first
movement is then seen up to 62 us later than under 4x, long before the key reaches its point (a key needs more
than 1 ms from rest to 12 % of the travel at any speed below 0.5 m/s), so the latency at the point is the same
and the CPU at rest is today's plus 6 us. Outside the gaming profile nothing of this runs: the schedule table is
the plain scan's.

### The work at a WASD sample (interrupt level, in the ITCM)

In `TIM8_CC` (`app/src/sampler.rs` `on_compare`), after a WASD-only state's readings are in:

1. Per WASD key: reading into its ring, the still test (`|x - filtered| <= band`): **return at once when still**
   (about 12 cycles a key).
2. Moving: the RC undone (3), the depth (`KeyFront::depth`: one multiply), the key's rapid-trigger step **on a
   copy of its state** (`rt[i]` and `cfg[i]`, 20 bytes) and the pair's SOCD resolve on a copy (`pair_state`,
   `PairState::resolve` in `common/src/socd.rs`); for analog and Rocket League modes the stick's axes
   (`AxisState`, `Engine::analog_pad`) on copies too.
3. If the key's output differs from what the last report holds: flip its usage in a copy of the last keyboard
   report (the usages the keymap latched for these keys: a table of four the scan task keeps up to date; a WASD key
   whose latched action is not a plain key or a keymap `Socd` gets no fast path), or the gamepad report for the
   stick, and hand it over (`REPORTS.signal`, which pends the report's interrupt executor).
4. Nothing else: no keymap, no steno, no LEDs, no learner.

The state the copies come from is the scan task's (`Shared`, a thread-mode mutex). **The interrupt must not read
it while the task writes it**: the task publishes the four keys' `rt`, `cfg`, scaler, pair state and the last
report into a small `static` block under a sequence counter (write odd, copy, write even) at the end of every
pass, and the interrupt takes a consistent copy or skips this sample. The fast path never writes the engine: the
next pass sees the same key on its own samples and decides the same, **exactly the "report first" pattern**: the
pass's report equals the one already sent and is not sent again; when it differs the pass's wins and a counter
(page 10, a "replaced" for the fast path) says so.

Cycle budget, calculated: a still visit 3 interrupts x about 140 cycles + 4 x 12 = about 470 cycles (2.2 us);
a moving key adds about 250 cycles (depth 30, RC 20, rapid trigger 80, SOCD 60, report 60); the report's executor
about 2,000 (10 us, today's `hid_task`). CPU at rest under L: 16 % interrupts + 37 % rest pass = 53 %; under 4x
with all four keys moving: 25 % + 4 x 1.2 us x 4 = about 28 % + the pass. The longest a WASD sample can be held
off: nothing masks `TIM8_CC` but a critical section (`REPORTS.signal`, the endpoint's FIFO write: a few
microseconds; a flash erase stalls the chip for milliseconds as today: no save while a WASD key moves). ITCM: the
handler is 850 bytes today and 972 are free with 512 to keep: about 460 bytes for all of the above is not
enough if the rapid-trigger step is inlined twice; move `hot::rapid_trigger`'s per-key body into one function
both call, or move something cold out of `scan_pass` (9,438 bytes) first.

### SOF placement

`sof::follow` steers the scan's start; the fast path needs the **WASD visit** at `token - cutoff`. Keep the scan
where it is (anywhere) and place the visit by a second compare (`CCR2` of TIM8) at
`token - 4 us (transfer) - margin - work` in timer ticks after the scan's start, with the whole grid still
steered by `set_period`. The token's place is what `follow` already measures (`TAKEN_AT`). Margin: start at 10
us, read page 10's "in the FIFO at" against "taken at" on the board and shrink it until a few in a thousand miss.
A miss costs 125 us, so the mean with margin m and miss rate p is 62.5 + cutoff + 125 p.

### Press, release, change of direction

All three are the same mechanism: the fast path computes the four keys' outputs through rapid trigger and SOCD,
so a release is a flipped bit like a press, and A to D under last-input-wins is D's press releasing A in the same
report (one report, as the engine does it). Hold the old glitch margin: a WASD key that is **down** is released by
the fast path only on the filtered value or on three readings in a row beyond the band upward (1): a dropped W is
worse than 0.05 ms.

## 5. B: reporting before the key is there (prediction; kept apart)

`rc+N` in the model: the RC undone plus the travel the key will make in N us at its present speed, capped at
37.5 LSB (**0.10 mm**), only for a key moving down, never on a release, never for a still key (the gate).

| N us | Press mean / worst, fast, noisiest key, T 125 | Quietest key, normal | Short stops fired of 4,000, fast (mm short) |
|---|---|---|---|
| 0 (rc) | 60 / 294 | 62 / 279 | 303 (0.014) |
| 50 | 13 / 268 | 13 / 283 | 866 (0.031) |
| 100 | -39 / 304 | -38 / 255 | 1,623 (0.047) |
| 200 | -62 / 284 | -139 / 204 | 2,043 (0.057) |

Negative = the sample that decides is before the key is at its point. Each 50 us of lead buys about 50 us and
adds about 15 points of the presses that stop within 0.2 mm above the point being reported anyway, 0.03 to 0.06 mm
short; with the cap the lead saturates near 100 us for a fast key. A still key is pressed 0 times in a million
samples at 1 x and at 1.5 x noise. The mean improves; the worst case does not (a key that starts moving right
after a sample). Whether a press reported 0.05 mm early is acceptable is the owner's call: it makes the actuation
point 0.05 mm shallower for fast presses, no more. Report it as "N us of prediction", never inside the delay
figure.

## 6. C and D for all keys

- **C: each select state's keys as they are sampled.** The key's own state to the scan's end is 23 us on average,
  46 worst. For all keys it means the engine's per-key step in the interrupt (the fast path's step 2 for 76 keys)
  and a report that can change eight times a scan: the keymap is not reentrant. Worth 23 us; do it only as the
  fast path's generalisation to keys with a plain action, after WASD is proven. Under schedule L it is worth
  nothing for WASD (their visit is already last).
- **D: 16,000 and 25,000 scans a second.** ADC time: 2 x 46 = 92 of 125 us at 16,000, 3 x 40 at 25,000 (does not
  fit with 1.0 us settle: needs the 0.15 us settle, 33 us a scan, 99 of 125). CPU: 18 and 27 interrupts a period
  (22 % and 32 %), the filter step per scan 10 us each (16 % and 24 %), so 25,000 leaves nothing for the pass:
  **16,000 is the ceiling for a full scan**, and it buys T/2: 31 us, less than the RC (48) and the token (62).
  Settle at 0.15 us: 9 tau of the mux node (190 ohm x 50 pF) is 86 ns, so the error is under 1 LSB by the
  datasheet; the bench has to show the noise. Every time constant counted in scans (`SCAN_HZ`: the filter, drift
  followers, the learner's spring timing, knobs, mouse) moves. After the fast path, not before.

## 7. Traps

- `TIM8_CC` is above every interrupt and may not touch `Shared`, `STENO` or anything behind a thread-mode mutex.
- `REPORTS` is a latest-value signal: a fast-path report and the pass's report race only in content, and the
  pass's is the later truth; never let the fast path overwrite a report the typer is sending (`Typer::rests` must
  hold, as for a report that goes first), nor send in dry mode, the boot protocol, steno, calibration, measurement
  mode or to a suspended host: reuse `early`'s gate (after 1.5 it is one function).
- A WASD key under a keymap layer (Fn held), a mod-tap or a raw-mode key has no plain usage: no fast path for it.
- `Rest`: a fast-path report must make the next pass run in full (it does: the engine will have moved).
- The wireless tiers (slower scans, gated sensors) and the loop fallback run the plain scan: fast path off, SOF
  interrupt off (`follow.step(false, ..)` is called on every pass that is not the timer's).
- DTCM 83.3 % of an 85 % limit; ITCM 972 free of which 512 must stay.
- Bench flags: one free bit (0).

## 8. Test plan

1. `common/tests/lead.rs`: the rebound cases of 1.4.
2. A host model of the fast path next to the engine (`common/tests/wasd_fast.rs`): the real `Engine` on full
   scans and the fast path's copies on WASD visits, random W A S D timelines with SOCD (last input wins, neutral,
   first wins), analog and Rocket League modes, rapid trigger on and off, noise at 1 x and 1.5 x: every fast-path
   report is confirmed by the next pass's (0 replaced without noise; with noise count them: target under 1 in
   10,000 edges), no key is ever dropped while held (the glitch test of `lead.rs` on a held W), A to D is one
   report.
3. `common/tests/sampler.rs`: the chain with WASD-only visits against the mux and ADC model (a select write
   during a conversion fails the test already): every key still gets one reading a scan, WASD the extra ones, the
   sequence lengths restored for the full states.
4. `hands/tests/rest.rs`: a fourth side with the fast path's reports, as "report first" is tested now.
5. `common/examples/latency_model.rs` extended with the schedule and the token: the mean and worst from crossing
   to the token for L, 2x, 4x, locked and unlocked, press and release, to check section 2's arithmetic.
6. On the board, one command: `lykboard-calib latency wasd` that sets each switch on and off in turn, asks the
   owner to tap W A S D for five seconds each time and prints page 10's histogram, "replaced", the token's place
   and the latency lines side by side (the comparison the owner asked for). The switches are RAM only, so a
   power cycle undoes all of it.

## 9. What is calculated and what is not

Calculated from datasheets and the code: every microsecond in sections 2, 4 and 6. Simulated on the host: section
3 and 5's tables (constant-speed keys, Gaussian noise, no rebound, no finger tremor). Host-measured: the 2,310
instructions of a report that goes first. Measured on the board: nothing; the readings quoted from rounds five to
seven (the 46 us scan, the 3.2 cycles an instruction of a cold pass, noise of 9 to 24 LSB peak to peak) are older
readings of the same board.
