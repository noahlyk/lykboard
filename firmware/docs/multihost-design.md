# Several Bluetooth hosts: design note

2026-12-19, branch `multihost-ble` (from `wireless-final`). **Host-tested and compiled only: no board exists and nothing has
run on a chip.** Full text for the owner: `../../docs/wireless.md` section 10; keys and blinks: `../../docs/USAGE.md`.

## Decisions

| Question | Decision | Why | What would change it |
|---|---|---|---|
| What is a host? | cable (not a slot, always wins), dongle, Bluetooth slots 1..3; exactly one wireless host live, reports only to it | the owner's earlier decisions (cable wins, both links) | |
| How many slots? | 3 (`settings::SLOTS`; the format holds 4) | what multi-host keyboards ship; one number-row digit each; the controller is built for one connection so bonds cost no controller RAM; a slot is 40 B of a 4 KB page | a bigger `SLOTS` needs only the constant, the key list and a name |
| Where do bonds live? | the radio's two settings pages, record v2 (224 B); v1 (96 B) loads as slot 0 | old pages must keep working; A/B pages already survive a power cut at every step | |
| Which bond is in the stack? | only the live slot's (none while pairing is open) | other hosts cannot reconnect behind the live one; the same host can pair again; the resolving list stays one entry | if hosts must reconnect while another is live (they would need all bonds loaded and an accept list) |
| Switch (Bluetooth to Bluetooth) | release on the old host, disconnect, then directed advertising, then (IRK bonds only) undirected with a bond check, 5 min, then quiet until a key press | bounded, never silent for good, no strangers on a bond without an IRK | directed advertising to a private-address host is the unverified part |
| Pair | explicit chord or command only; 60 s; LESC only; the old bond stays in flash until the new one is complete | a failed pairing must not cost the old host | |
| Dongle to Bluetooth | the module resets (one radio stack at a time, as before) | unchanged, a second of delay | |
| Keys held across a switch | all-up to the old host, queue dropped, keys still down masked until let go | no stuck keys, no autorepeat on a host that never saw the press | |
| Persistence | bond change at once, live slot after 10 s | flash wear, power cut costs at most the last switch | |
| Chords | `Fn+Enter` held + digit, `Fn+Del` (+ digit) held 2 s | thumb keys the radio already owns, the Fn layer is full; a digit is taken only inside the chord, so F13-F24 on `Fn+1..` are untouched; bottom-left modifiers rejected (`Fn+Ctrl+Home` exists) | |
| Feedback | `Alert::Host`: N blinks, blue / green / magenta, red for problems; `calib radio hosts` | no link LED existed; reuses the alert path | a dedicated status key LED needs a per-key overlay in the LED engine |

## Code map

| What | Where | Tests |
|---|---|---|
| record, v1 migration | `radio-link/src/settings.rs` | `tests/hosts.rs`, `tests/{link,fuzz}.rs`, `radio-sim/tests/flash.rs` |
| state machine, `Router`, `Indication` | `radio-link/src/hosts.rs` | `tests/hosts.rs` (random events, a power cut after every third step, no stuck keys over 300 random sessions) |
| chords | `radio-link/src/hostkeys.rs` | `tests/hosts.rs` |
| messages | `radio-link/src/{uart,vendor}.rs` | `tests/hosts.rs`, `tests/budgets.rs` |
| glue | `radio-fw/keyboard/src/{ble,host,main}.rs`, `app/src/{wireless,leds}.rs`, `leds/src/engine.rs`, `calib/src/radio.rs` | compiled and linted for thumb; `leds/tests`, `calib` tests |

## Not covered

TrouBLE and the SoftDevice Controller are not simulated (`radio-sim` has no Bluetooth model, so no scenario was added there).
Everything that depends on them is listed in `../../docs/wireless.md` 10.8 and measured by
`../tools/first-flash-checklist.md` section 6.
