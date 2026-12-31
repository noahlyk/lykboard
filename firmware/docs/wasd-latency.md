# WASD latency: the lead, the fast path for the movement keys, and how to measure them (2026-12-31)

Everything here is **calculated, simulated on the host or read in the code**; nothing was measured on the board (it was
unplugged). Every switch is RAM only and off at power-up.

The owner's aim: 0.1 ms on average from a key crossing its actuation point to the host having the report, for W A S
D in the gaming profile first, both press and release and the A to D change of direction; a held key must never be
dropped.

To measure it: `lykboard-calib latency wasd` in the gaming profile, and tap. To play with it:
`lykboard-calib latency wasd set fast rc`; `latency wasd off` or a power cycle ends it.

## 0. What is there

| Piece | Where | Default | Switch (`lykboard-calib diag ...`) |
|---|---|---|---|
| A key edge's report goes first | `common/src/early.rs`, `edge_first` and `full_stages` in `app/src/main.rs`, mirrored in `hands/tests/rest.rs` `Side::pass` | on | `first on|off` (bench flag `WALK_FIRST` = off) |
| A moving key's newest reading decides | `Frontend::set_lead`, `KeyFront::sample` in `common/src/frontend.rs`; `common/tests/lead.rs` | **off** (never run on a board) | `lead on|off` (bench flag `LEAD`) |
| The timer's scan follows the host's frames | `app/src/sof.rs` `follow` measures, the timer's interrupt steers (`sampler::steer`, `common/src/sof.rs` `Steer`); `common/tests/sof.rs` | off | `sof on|off` (bench flag `SOF_FOLLOW`) |
| Diag page 10 | `DiagFirst` in `common/src/diag.rs`, `app/src/diag.rs` `first`, `format_diag_first` in `calib/src/main.rs` | - | `diag` |
| **The WASD fast path** | `common/src/wasd.rs`, `app/src/wasd.rs`; `common/tests/wasd.rs`; section 2 | off | `lykboard-calib latency wasd set fast [rc] [quick] [predict] [margin=US]` (vendor command 0xEE) |
| The latency meter | `common/src/wasd_meter.rs`, diag pages 11 and 12 | off | `lykboard-calib latency wasd` |
| The fast path on the firmware's own code | `common/examples/wasd_latency.rs` | - | `cargo run --release -p steno-common --example wasd_latency` |
| The model | `common/examples/latency_model.rs` | - | `cargo run --release -p steno-common --example latency_model` |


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

## 2. The fast path as built

**What it does.** When the scan's last step is in the ring, the same interrupt (TIM8, above all others) reads W A S D
once more: only their select states and only their ADC inputs (derived from the bound keys, `Visit::of`: by default
W and S share a state, so 3 states and 4 conversions), on the ADCs' **injected** channels, so the scan's sequences
and DMA are not touched. It decides the four keys there and hands a changed report to the report's executor. The scan
is steered to the host's frames so that this report is in the FIFO a margin (10 us) before the IN token.

**Who decides.** While it is armed it alone decides the four keys. The pass's engine is fed what it said (all the way
down or up), so the keymap, the learner and the LEDs follow a scan later; the report is put together from two halves,
the four usages (the interrupt's) and the rest (the pass's), and sent only when it changes. Nothing is decided twice
and nothing can be sent and taken back. SOCD of the profile (last, first, neutral) and of the keymap (`Socd`, the
gaming default) are resolved there: A to D is one report. Two opposing keys read in one visit reach the engine a pass
apart, in the order the host's report went by, also when the path is let go in that very pass (it stays one pass
longer; not in dry mode, a calibration or the boot protocol). In analog and Rocket League modes the gamepad report is
its own.

**How a key is judged.** A still key costs one compare: a range of readings in which nothing can happen is kept for
each. Otherwise:

- the press at the actuation point is the newest reading's, for a key that has been at rest for 5 ms since it was
  last down; it is on trial as after a leading reading (1);
- a release, and a press again inside the zone, need the filtered value too, or a reading 4.5 % past the step;
- a step that would press or let go, and a reading more than half a step from the last, is converted a second time and
  the more cautious of the two counts: one bad conversion types nothing and drops nothing;
- a key noisier than 60 % of its smallest step is read through the filter.

**Switches**: `fast`; `rc` (the RC filter undone for a press, and for a quick release: delay removed); `quick` (a
release by the newest reading alone, for keys quieter than half their release step); `predict` (a press judged 50 us
ahead, at most 2.5 % of the travel: **prediction**, not delay removed); `margin=US`.

**When it runs**: gaming slot, the timer's scan, held to its place in the host's frames (in lock, a key report taken since
the lock so that the token's place is known, and steered within the last 4 ms), high-speed USB, not suspended, no bench
measuring, nothing pending in the engine, all four keys up when it takes over; each types a plain key or a `Socd` pair
(or is on the pad), and no other key of the keymap types the same letter. **Not used** with SOCD by depth, a pair or a
depth bind that reaches outside the four, raw keys, or while Fn or another layer changes what they type. On anything
else (a lost lock, suspend, full speed, the cell, the loop, a failed conversion, a profile switch, dry mode) the keys
go back to the engine as they are, a held key held, and the ordinary scan has them from that pass on. A conversion
that never finishes turns it off until the next power-up.

**Budget** (calculated): a visit about 8 us in the interrupt (3 x (1.0 settle + 1.0 conversion + about 0.6)), 6 % of the
CPU; a moving key about 7 us more, its code comes from flash. With the scan's interrupts (14 us) and a rest pass (46 us)
that is about 55 % at rest and about 70 % with all four keys moving in analog mode. All four keys pressed or let go in
one visit: about 30 us, once. A full pass still runs over two
or three periods, as before. Every other key keeps its 8,000 scans a second; its report is ready about 60 us after
the token the fast path aims for, so it makes the next one: about 200 us from its scan's start, what it has now on
average with the frames not followed (130 + 62). What can hold off a visit: a critical section, from this code the
pass's word to the engine at most (about 1.5 us, 3 with all of its 0.7 KB of code out of the instruction cache; from
the code's size, not timed: arming, letting go and asking the keymap run with the interrupts on), the drivers' few
microseconds, and a flash erase as ever.

**What a visit holds off**: every other interrupt. The start of frame is stamped by the visit itself (a look at every stop
and at its end, half way between two looks: 1.4 us off at most, instead of up to 8 us late, which lost the lock). The
brown-out guard has the same priority and waits for the visit's end: 8 us, 30 at worst, and 5 us more once if an ADC
never finishes, after which the path is off (up to nine waits of about 130 us before).

**To watch on the board**: with several keys moving at once the visit works between two looks for longer than the 2.7 us
the simulation assumes (its code comes from flash), so a frame that starts just then is stamped further off; past 4 us
the lock leaves it out, and eight in a row lose it. `lykboard-calib diag` while pressing all four: "frame starts behind a
visit" may count, but the path has to go on running ("taken over ... times" stands still).

**Off** it costs the scan's interrupt four instructions at the end of each scan (a flag loaded and tested, about 5
cycles, 0.02 us of 125), and no register: the visit is a function of its own, and the interrupt's entry and exit are
those of the firmware before it (2bb4e76), read in both disassemblies.

**The steering**: the pass cannot do it. With a visit in the scan it ends 100 us or more into the period, a full one two
or three periods later, and the length of the period that runs can no longer be written then: the first version did,
at up to three quarters of the period, so the scan was hardly ever moved while the path ran. Now the pass only
measures how far a scan was from its place, and the interrupt that begins a scan sets that period's length, up to
1.25 us either way, less what was steered since the scan that was measured. Simulated with passes of 95 to 700 us,
clocks 100 ppm apart: within 0.2 us of its place, 1.4 with every frame starting behind a visit, a new place 55 us away
reached in 44 periods, no measurement lost. `lykboard-calib diag` counts the ones that came too late ("steering
skipped").

**ITCM** 672 bytes free, **DTCM** 80.6 % (limit 85): the LED state, the USB descriptors and the radio's UART buffers went
to SRAM (3.5 KB), where the path's state (0.7 KB) and the meter are.

### Simulated, on the firmware's own code

`wasd_latency`: from the true crossing to the host having the report, mean / worst us; 2,000 strokes each, key 0.3 m/s,
gaming's untuned points, the parts' times as calculated above, the scan up to 1.5 us off its place.

| | press, 9 LSB noise | release | press, 24 LSB noise | release |
|---|---|---|---|---|
| as it ships | 405 / 538 | 385 / 517 | 405 / 572 | 386 / 544 |
| newest reading (`diag lead`) | 280 / 413 | 385 / 517 | 405 / 572 | 386 / 544 |
| fast, the scan not steered | 204 / 335 | 308 / 439 | 216 / 404 | 314 / 465 |
| fast | 156 / 247 | 259 / 340 | 167 / 352 | 265 / 373 |
| fast rc | 114 / 222 | 259 / 340 | 140 / 352 | 265 / 373 |
| fast rc quick | 114 / 222 | 86 / 196 | 140 / 352 | 119 / 296 |
| fast rc quick predict | 71 / 194 | 86 / 196 | 101 / 352 | 119 / 296 |

With the corrected timing no mean moved and the worst cases are up to 2 us worse. The third row is what the version
before the steering was repaired would have given: these figures were its promise, about 50 us better than it was.

The first rows are what the parts add up to, not a measurement: the board's own figure for a report's way is older
(README, round eight). The meter's opinion of the same strokes is within 10 us of the truth from 0.3 m/s on.

**Rebounds** (assumed half sines of up to 140 LSB over 2 to 19 periods; anywhere, and stops from 8 % above to 5 %
below the point; tuned keys and not): on the very same readings the fast path without `quick` makes no press the filter
does not (with `rc` one in 6,000 near the point of a tuned key: a key that stops just short and springs for more
than 6 ms). **With `quick` it doubles about 4 % of these hits that the filter does not, 7 % with `rc`** (the filter
itself doubles 17 to 30 % of them): whether the owner's keys rebound like that is not known. A held key, 24 LSB noise and one
and a half times that, one conversion in 500 wrong by anything: no edge in 3 million visits, all switches.

## 3. The arithmetic that shapes the fast path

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

## 4. What was left out, and why

- **The 4x schedule** (four visits a period without the lock): not built; without the lock the ordinary scan runs.
- **Skipping the visit while all four keys are still**: the first movement would be seen a period later, for 6 % CPU.
- **Leading releases for every key** (1), **SOCD by depth** in the interrupt.
- **Its own scan rate**: section 5.

## 5. C and D for all keys

- **C: each select state's keys as they are sampled.** The key's own state to the scan's end is 23 us on average,
  46 worst. For all keys it means the engine's per-key step in the interrupt (the fast path's step for 76 keys)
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

## 6. On the board, in this order

1. Flash, `lykboard-calib diag`: "WASD path" is not there (all off), everything else as before. The gamepad's report now
   goes out from the report's interrupt executor like the keyboard's, whatever the switches: check analog mode once.
2. `lykboard-calib diag` with `fast` on, after a key press: "steering skipped" stays 0, "scan ... us off its place" within
   about 2, "frame starts behind a visit" may count. Not so: the lock or the steering does not do what was simulated.
   Then `lykboard-calib latency wasd`: six rows. "missed their token" should be a few in a thousand; if it is more, try
   `latency wasd set fast rc margin=15` (up to 60), if 0.0 % less.
3. Visits: the mean about 8 us. Longer: the injected conversions wait for something.
4. Doubled letters after hard presses with `quick`: leave it off, and record the rebound (`lykboard-bench`, the depth
   stream) for the tests.

## 7. Not verified

Everything on hardware: the injected conversions next to the DMA sequences, the noise of the readings there, the lock,
the place of the token, every time in this file. The rebounds are assumed shapes.
