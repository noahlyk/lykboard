# Changelog

From the first routed board (2026-11-27) to now, by day, newest first. Numbers are from the commits, from `private/purchased.md` and from re-running the checks on the dates named; current status and open items are in `STATUS.md`. The keyboard PCB and the FR4 plate are ordered and shipped (12-13, 12-16); nothing has been assembled and no firmware has run on a board. `main` is pushed to the private `origin`; the repository is private and nothing is pushed without the owner's yes.

## 2026-12-20 (branch `profile-rework`)

- **Profile switches are immediate, like keymux's.** `switch.rs` no longer waits for all keys to be up. A key that is down keeps the action it latched at key-down until it comes up (the engine already latched actions; layer keys that are held now keep their layer through a switch, `keyengine` `leave_to_base`), keys pressed after the switch use the new profile, and the rapid-trigger engine's re-seed gives a held key its release from the new profile's thresholds, exactly once. Per-key modes (`modes.rs`) are latched at key-down in the same way instead of changing only with all keys up. The steno *mode* (strokes to the brain) still starts and ends with all keys up: keys held when entering steno make no stroke until let go and pressed again, and a stroke held when leaving is dropped, as before. Tests: held key across a switch with different actuation / release / rapid trigger and a different keymap (6 cases), steno in and out with keys held, recovery with a key down, 12 000 random presses and switches (nothing sticks), per-key mode latching.
- **Keys.** Top-left (R1C1) is the base-profile key in every profile (typing, or gaming with the game mode on; every layer off, also the no-home-row-mods layer); it types nothing (it was Caps Lock in the common table and Esc in typing / gaming). Fn+top-left is still the game mode. Leaving steno is the top-left key, F1, `{:engine:toggle}` or a replug; Esc, F8 and Fn+Esc no longer leave. Top-right (R1C13) enters steno from typing and gaming (nothing in steno); Fn+top-right is F12. F10 and F8 are plain keys again (Fn+F10 ScrLk, Fn+F8 brightness knob), F1 and F9 stay. Fn+Esc is Caps Lock. The Application key moved from Fn+top-right to **Fn+PgUp** (the one free place that is not a modifier or radio key). `layout/layout.html` legends and `pcb/layout.json` regenerated (`make layout`): R1C1 "Base", R1C13 "Steno" / F12, Esc / Caps, PgUp / Menu. The Caps Lock indicator LED moved from R1C1 to Esc. The brain's `Escape` (abandon the stroke, back to normal) now comes from the top-left key only.
- **`practice` removed; slot 3 is `raw`.** Slots: `0 gaming, 1 typing, 2 steno, 3 raw` (profile.rs, `calib`, `config dump / edit`, WebHID page and golden file regenerated, LED colours: raw white). Profile page version 4 -> 5 and keymap page version 1 -> 2 (same layouts): older pages load, slot 3 becomes the raw defaults, and a key that pointed at the old slot 3 in another slot is put back to the common table's key. A stored LED page whose slot-3 colour is still the old practice purple gets white. The recovery combo restores the new defaults. Not migrated: keys the owner saved from the old defaults (old Esc / Caps / F8 / F10 bindings) stay as saved until `calib keymap reset <slot>` or the recovery combo.
- **The raw profile.** One layer, the plain QWERTY-position keys (Tab, F12 on the top-right key, the top-left key leaves), no layers, home-row mods, mod-tap, tap-dance, nav / mouse / command layers, SOCD, binds, depth strokes, steno, game mode or LED keys. Actuation 50 %, release 45 %, rapid trigger 10 / 10 %. Enter: Fn + Space tapped three times in a row (`rawgesture.rs`, a plain counter on the physical keys; any other key resets it, no clock); leave: one Fn + Space, back to the profile it came from (typing, or gaming with the game mode on; steno from steno) and control goes back to the PC; leaving resets the counter. Entering takes the on-board override; unlike the other on-board switches a keymux focus change is refused in raw too, so only Fn + Space or the top-left key takes the board out. Fn + Space is also the wireless "dongle is live" chord: it keeps working outside raw, the tap that enters or leaves raw does not also select the dongle (`Confirm::consume`), and a keyboard live on Bluetooth still switches to the dongle on the first tap of the three. Without the radio (wired-only build) Fn + Space no longer types a space.
- **Key LEDs on the Fn layer.** The keys that do something on the active layer are told apart: Caps (Esc) amber, F12 lime, game mode pink, knob keys violet, a key that switches profile in that profile's colour, Space (the raw gesture) in raw's colour; plain layer keys keep the layer's colour. `Hints` in `steno_leds::engine`, computed from the keymap in `ledsvc::roles`. The firmware already received the host's Caps Lock state (keyboard LED report); its indicator now lights Esc.
- Docs: `docs/USAGE.md`, `firmware/docs/hid-profiles.md`, `firmware/docs/leds.md`, `firmware/README.md`, `docs/ARCHITECTURE.md`. Host-tested only, **nothing here has run on a board**.

## 2026-12-20 (branch `webhid-testmode`)

- **WebHID page: key map with live depth meters, and a test mode so the keyboard does not type.** The key map (real positions from `pcb/layout.json`) is now the page's main view: a thin depth bar on each key's right edge fills from the bottom with the board's calibrated depth (uncalibrated and disabled keys show no bar), a tint marks held keys, calibration progress colours the same keys; one paint per animation frame, status read in the background. Test mode: on connect the page reads every slot's key modes (`GetKeyModes`), sets every key raw (`SetKeyModes`), sends `HostHeartbeat` every 1 s (a third of the board's 3 s timeout) and shows a banner with an Off button; Off, Disconnect, `pagehide` and `beforeunload` put the previous modes back exactly (stream and raw keys included); "Release all keys" is shown until the board's heartbeat answer says it has the keys; Calibrate turns it on first. Golden file extended (heartbeat, key-mode requests and answers, three test-mode sessions); `check-webhid.js` 63 → 82 checks (mock-board test-mode sequences, meter math), 18 hand-made mutations of the new logic all fail it. Host-tested only; **never run on a real board or in a real WebHID browser** (smoke-run once in headless Firefox against a scripted fake `navigator.hid`).

## 2026-12-20 (branch `webhid2`)

- **The board is the only source of truth for settings; the file is a generated view.** `lykboard-calib config dump` now writes everything the CLI can set, in keymux's `config.ron` style (RON, named fields, a comment per setting): per slot the mod-tap timing and `mt_config` (keymux's names and values), the base layer as `remaps`, `layers` with priorities (keymux's key notation: `KC_A`, `MT(..)`, `MO("nav")`, `DT`, `OSM`, `SOCD`, `MULTI`), key modes, every key's actuation and rapid trigger, SOCD pairs, analog WASD, depth binds, depth strokes (`enabled`, per-key reach), plus LEDs and the read-only calibration. `config dump` prints to stdout (FILE optional). New `config edit [--save] [--yes]`: dumps to a private temp file, opens `$VISUAL` / `$EDITOR` (vi), checks the whole file on save, shows the diff, applies on y; unchanged, invalid or declined leaves the board alone. `config apply FILE [--dry-run] [--save]` stays. keymux fields with no board equivalent are read, reported with a note and ignored (`firmware/calib/CONFIG-FORMAT.md`, which also lists the field mapping). Reader: a small RON-subset parser in the tool (no `ron`/`serde` dependency). Tests: dump, edit and apply round trip for every section on the simulated device, and `edit` with a fake editor for changed, unchanged, invalid, declined and failing-editor cases. Host-tested only; nothing ran on a board.
- **Removed:** `config pull`, the Downloads discovery, `~/.config/lykboard/config.toml` and `.prev`, the drift warning (there is nothing to drift from), the TOML-subset format, its golden files, and the WebHID page's settings-file card (read, download, load, apply) with the page's file codec. The page keeps status, calibration and the read-only profile view; `node firmware/tools/check-webhid.js` checks what remains (63 checks).

## 2026-12-20 (branch `webhid-calib`)

- **WebHID page and a settings file** (`docs/webhid/index.html`, generated by `firmware/tools/build-webhid.py`): connect, info and status, the calibration flow of the CLI with a per-key map and live depth, a result per key (rest, span, noise, held-down noise), the active profile read only, and a settings file (profiles, SOCD, WASD, read-only calibration; format `docs/webhid/FORMAT.md`) that the page downloads and `lykboard-calib config dump | apply | pull` reads and writes, with a warning when the board has changes the saved file lacks. `firmware/tools/check-webhid.js` runs the page's codec and calibration flow against the Rust golden bytes (`firmware/common/tests/golden/webhid.json`) and a mock board, and its parser against the CLI's cases. **Never run in a browser or against a board.**

## 2026-12-20 (branch `swd-flash`)

- **The F723 can flash the radio module over SWD, so the first flash needs no probe** (`firmware/docs/swd-flash.md`): an ADIv5 SWD host (`radio-link/src/swd.rs`), an nRF52840 programmer (CTRL-AP erase-all and unlock, NVMC, verify, reset; handles the improved APPROTECT of newer silicon), the F723's session service behind vendor command 0xEB (only after `Fn+Space` held 2 s, ends by itself after 60 s, pins parked otherwise) and `lykboard-calib radio swd-flash [--dry-run] | swd-recover`. Tested against a bit-level model of the chip with fault injection (+67 tests); the dongle can be flashed through the keyboard's J800 pads before U800 is fitted (documented). The Pico H probe is optional (`docs/order/`). **Never run on a chip, a pin or a board.**

## 2026-12-19 (branches `wireless-steno-depth`, `depthstroke-v2`, `depthstroke-v3`, `multihost-ble`)

- **Several Bluetooth hosts** (branch `multihost-ble`): 3 bonded BLE slots next to the 2.4 GHz dongle and wired USB, one live at a time; `Fn`+`Enter` held then `1`/`2`/`3` selects, `Fn`+`Del` held 2 s pairs the live slot; directed advertising to the bonded host, explicit pairing only, old bond kept until the new one is complete; radio settings record v2 (a v1 record loads as slot 0); `calib radio hosts / host / pair-slot / forget-slot`; UART types 12-14 and view 0x84, vendor `HOST` 0xE9 and `HOSTS` 0xEA. State machine in `radio-link/src/hosts.rs`, design in `firmware/docs/multihost-design.md` and `docs/wireless.md` section 10. Host-tested (1172 tests) and compiled for the F723 and the radio; never run on a chip (TrouBLE directed advertising, private-address reconnect and reconnect time are the first bench checks, `firmware/tools/first-flash-checklist.md` section 6).
- Solder sheet: bag I (charger IC U700) is the power path and is soldered right after A; feet 0.6 mm in the order lists as in the CAD.
- **Depth strokes redesigned as a judgement of the whole hand** (default OFF, steno profile only, no settings besides on/off per slot and a per-key reach): a key arrives by its regular depth and its stopping distance, a stroke is sent when half of its weight has let go, ghosts cannot hold a stroke or chain two. Constants are universal in the key's own units (`Tuning`), no per-user stop or settle. Design note `firmware/docs/depth-strokes.md`; user text in `docs/USAGE.md`. Host-tested only.
- Calibration page v2 (held-down noise per key, measured while you lean on the key in the press step), profile page v4, protocol v9 (read from `PAGE_VERSION` / `PROTOCOL_VERSION` in `firmware/common/src`). `lykboard-calib calib stroke get / set / reach / reach-set / reach-from / replay / score / fit`; `score` compares the engine and the plain all-keys-up rule against the strokes the owner meant; `fit` is a development tool and applies nothing.
- Evaluated and not adopted: the v3 release-evidence candidate (`depthstroke-v3`, `hands/src/release.rs` not linked into the firmware); v2 stays.
- Docs: pictures page and explainer (`docs/steno-depth-explainer*.html`, generated) rewritten around the event-based design.

## 2026-12-18 (branches `wireless-dfm`, `wireless-shop`, `wireless-fw*`, `wireless-steno-depth`)

- **Dongle latch: push-push eject is the default** (heart-cam carrier, spring, follower pin; `RX_LATCH=arm` builds the old click arm). Geometry-checked in CAD only, never printed. The dongle shell is mirror-symmetric: it goes in either way up (dimple on both side walls, nail groove on both faces); roof over the slot. `make cad` after the change: 0 FAIL, 4 WARN (commit 906f5d7).
- **DFM pass for printing services** (`cad/src/dfm.py`, vendor rules in `docs/manufacturing.md`): case floor 2.0 with feet 0.6 (overall height unchanged at 25.05 mm), lap gap 0.20, dongle collar 0.20, slot 0.15, 2.0 pins, crush ribs 0.30, latch slit 0.8. `docs/manufacturing-package/` holds the README, the vendor quote text (`QUOTES.md`) and the first-article kit README (`test-kit/`, order first); the per-part STEP/STL, `NOTES.md` and `critical-dimensions.csv` are written by `python3 cad/src/fab_package.py` and are not tracked in git. Nothing uploaded or quoted.
- **CAD**: standard hardware (4.0 AF M2 hex standoffs 8.0 mm, 1.0 spacer + ISO 7092 washer, `docs/order/hardware.csv`); the real dongle in the assembly; `cad/lykboard.sc` rebuilt (one component per key `R1C1` to `T4`, Dongle with two shell halves, push-push carrier and pull-out sliders, model cache saved; `sc_build.py` runs the whole build). Overall height 25.05 mm accepted (`cad/ASSEMBLY.md`).
- **Sorting sheet for the hand build**: `docs/solder-groups.md`, generated by `pcb/tools/make_solder_groups.py` from `bom.csv` and the order files (test: `tests/test_solder_groups.py`): groups A to K, need against bought per line, MPN and Mouser numbers (not all verified, see its Match column). Order lists regenerated (`make_order_lists.py`: E73 x2, YDL cell, Pico).
- **LCSC parcel received** (12-17, logged 12-18); Mouser parts were received 12-11.
- **Wireless firmware**: radio channel adaptation (energy scan, 4-channel map, idle probes, quality-driven moves, handshake token bucket, A/B settings pages, TX power), keepalives no longer wake a sleeping PC; deterministic host simulation of the whole chain (`radio-sim`, `docs/wireless-sim-report.md`). Signed updates without a probe after the first flash: embassy-boot bootloaders on both nRF52840, signed image header with rollback counter, `calib radio keygen | image | verify | update keyboard | update dongle`, vendor commands 0xE7 / 0xE8; the update signing key was replaced and the test seed removed from the tree (the old seed stays in history and is retired). Nothing has run on a chip.
- **F723 firmware**: DTCM 57.9 / 60.7 KB down to 30.0 / 32.9 KB (steno state, keymaps and measurement mode moved to SRAM); `Diag` (protocol 7: boot self-test, reset cause, fault counters, stack mark), suspend policy, SOF-locked scan (off). `lykboard-calib diag`, `status faults`, `diag suspend`.
- Host tests on 12-19: 1122 passed, 0 failed, 8 ignored (`cargo test --locked` in `firmware/`, 116 suites).

## 2026-12-17

- **Order status**: UPS import fee on the LCSC parcel paid (12-16); the JLCPCB board and plate shipped 12-16 (UPS, DDP); the 10 Jade sample switches delivered 12-16 (`private/purchased.md`, local only).
- CAD: dongle pocket moved to the back wall, recessed power button (deep dish, tolerance checks), USB-C funnel, detailed XKB5858 / JST PH / E73 models; `lykboard.sc` rebuilt for rev C parts. Push-push eject variant first added (commit 3ad749e, then made the default on 12-18).
- `docs/order/SHOPPING.md`: the living tracker (phases NOW / NEXT / LATER, coverage diff, buy order). E73 is 2 (keyboard + spare), not 3: the dongle v3 uses the BC840M.

## 2026-12-16

- **Dongle board v3 routed** (`pcb/receiver`, BC840M, VBUS pi filter and ESD clamp, regenerated fab pack and buy list; pad orientation settled from Fanstel's Eagle package and the EV-BC840 Gerber). Shell and pocket rebuilt for it; cell bay for the YDL 403450 cell. No dongle PCB order is logged in `private/purchased.md`.
- Purchase log: UPS import fees paid online; LCSC lines for the dongle kept to 5 (UPS charges per customs line).

## 2026-12-13 to 12-15

- **12-13: orders placed.** JLCPCB board (5 pcs, black mask, ENIG 1U", plugged vias: tented is not offered on 4 layers; built from commit `0c3fa01`, silk label `g2640680`) and FR4 plate (5 pcs, 76 milled windows); supplements paid 12-13 (black mask + ENIG, plate windows); LCSC parts (47 lines, quote matched the list); Mouser and the 10 sample switches were bought 12-09. The log with amounts is `private/purchased.md` (local only).
- 12-13 to 12-14: first-boards checklist, radio noise study for phantom key inputs (`docs/wireless-noise-study.md`, paper estimates and a bench plan), per-key noise floor and two-scan press confirm in the engine (wireless mode only, off by default), radio-aware scan blanking (off), bench flag and TX power setting; receiver shell with 0.9 to 1.0 mm walls and its pocket in the case; 3D print quote text for case halves and caps (not ordered).
- 12-15: dongle VBUS filter, ESD clamp, in-stock C-numbers; carts prepared but not bought (radios, cell, dongle parts, probe, held switches and keycaps).

## 2026-12-12

- **Minimum-population bring-up guide** (`docs/minimal-bringup.md`: one key plus its LED over USB-C, 62 parts) with `make minimal-view` / `minimal-svg`.
- Rev C board polish, all copper-only: local re-routes (37 vias slid onto their runs, 70 micro-stubs dropped), 46 pad entries made collinear, thermal relief on SMD pads in the outer pours (343 solid to 22), hygiene limits reset to the rev C counts. **Board locked at `0c3fa01`**: `pcb/kicad/steno.kicad_pcb` and `bom.csv` have not changed since (only `3d/` models and the dongle board did).

## 2026-12-11

- **Rev C wireless board** placed, routed and repaired: E73-2G4M08S1C radio (U800), BQ24075 charger (U700), latching power button XKB5858 (SW700, added by hand: it is not on `bom.csv`), JST PH cell connector (J700), gated sensor rail (Q703 / `SENS_OFF`), J800 SWD pads. `make check` and the new `check_orientation.py` (pin 1, silk mark, CPL rotation, 3D model, nets of every orientable part) cover it. Wireless case: 8 mm standoffs, power button, cell bay, receiver pocket.
- Firmware follows the routed pin map (input fixed at 500 mA); keys cannot stick on the radio path; the pair key and Bluetooth pairing need Fn+Space on the physical keys. Mouser parts received (STM32F723VET6, 3 USB4105, W25Q01JVZEIQ, 3 FSUSB42MUX).

## 2026-12-10 (branch `leds-clean`)

- Board copper redrawn without a re-route (`pcb/tools/straighten.py`; vias and parts unmoved): every run between pads, vias and junctions is the simplest 0/45/90 path with one width where it fits. 4892 -> 4322 segments, mid-run width changes 472 -> 31, mid-run jogs under 0.5 mm 201 -> 33, copper under 0.2 mm 34 -> 6 mm; `check_routing.py` limits both counts.
- No visible right angles: 361 corners cut into two 45 degree bends, 38 T joins webbed with 45 degree copper triangles, 4 moved onto a via or pad (`check_routing.py` limits both to 0). The 55 mm +3V3 trunk re-routed at one width (0.4 mm, 6 more vias); mid-run width changes now 19.

## 2026-12-10 (branch `analog-volume`)

- Analog knobs: key pairs for volume, brightness, mouse wheel and arrows, one step per press, then a rate that follows the depth (`USAGE.md`), tunable per pair (`lykboard-calib knob`); `calibrate` also measures each key's spring-return speed. The nav layer's Y U I O now scroll (were Home PgDn PgUp End; Home and End stay on Fn+Y / Fn+O, PgUp and PgDn on their keys). Fn+F2/F3 (volume) and Fn+F7/F8 (brightness) are knobs by default (were plain consumer keys). Host-tested and compiled only.

## 2026-12-09 (branch `leds-fw`)

- Key LED firmware (60 LEDs, SK6812 over SPI1 + DMA, effects, settings, `lykboard-calib leds`, Fn keys): `../firmware/docs/leds.md`. Host-tested and compiled only.

## 2026-12-07 (branch `unicode-module`)

- All Unicode output decisions in `hands::unicode`. New default mode `auto` with host OS detection from USB enumeration; mode numbers changed (0 = auto, 4 = ascii; stroke `-G` for auto). Held modifiers, Caps / Num Lock and interruptions (suspend, bus reset, calibration) handled. Host-tested and compiled only.

## 2026-12-07 (branches `keymux-parity`, `steno-parity`)

- Default profiles behave like the owner's keymux (tables in `USAGE.md`); host tests only (`hands/tests/parity.rs`).
- `ActivateProfile` byte 2 marks a focus change and ends the on-board override.
- **Steno one to one with keymux** where a screenless USB keyboard can be (table: `ARCHITECTURE.md` 6.3). Link version 3: flash both chips together.
- Unicode input modes for a PC without keymux; `steno-dict-pack` takes the keymux steno folder; brain app slots 2.5 MB, so a dictionary up to 10.9 MB goes over the link. Host-tested and compiled only.

## 2026-12-07 (branch `audit-docs`)

- `docs/USAGE.md`: the whole feature set on one page. Flashing, recovery and bring-up corrected; steno legends (`layout.html`, `layout.json`, print) now match the firmware.

## 2026-12-07 (branch `audit-fixes`)

- **Pre-order audit fixes** (no re-route): J2 SWD names now on leaders to their own pads; C314 beside U300 pin 55 (5 mm, no via; was 13 mm + 2 vias); U401 pads 0.5 mm past the body for the iron, a QSPI via moved out from under it; `netlist.md` key numbers match `libhmk-analog.json`.
- **Silk for hand soldering**: 1 mm pin-1 dots (0.9 at U400) on U300, U400, U401, U201-U210, U303, U301; bar and `K` at D300. `silk.py --check` verifies pad names, dots and the cathode mark.
- **Parts that could not be bought**: Y1 C403946 (ESR 40 ohm: gm_crit 0.67 mA/V, limit 1), Y400 C5444549, FB1 C85837, R402 / R403 C98220; U401 from Mouser (LCSC sells tens), 2 USB-C. FB1, R402 / R403 are Extended at JLC (+$6 per assembly order).
- Version label, `make check`, `make cad`, `make test` rerun.

## 2026-12-07 (branch `usb-c-flash`, vias)

- **13 needless via hops removed** (26 vias; `SENSE_R3C8` at C147 now runs straight between its pads on one layer), 12 vias slid further from foreign pads. Tracks may pass a passive with >= 0.2 mm to its pads (`check_trespass.py`; 3 known left). Vias 922 -> 896; drill hits 1192 -> 1166; segments 3160 -> 3173.

## 2026-12-07 (branch `usb-c-flash`)

- **First flash over the board's own USB-C**: bridge PP1, plug in, `dfu-util`. A USB 2.0 HS switch (U304, FSUSB42MUX) in the pair sends the connector to the ROM loader's pins while BOOT0 is high; TP13 / TP14, SWD and UART stay. Order line: `docs/order/mouser.csv`. HS through the switch is checked on paper only.
- `check_usb.py` follows the pair through the switch. Ratchets: drill hits 1163 -> 1192, copper under 0.2 mm 191 -> 208 mm, spots under 0.2 mm 249 -> 265, segments 3095 -> 3160.

## 2026-12-07 (branch `flash-power`)

- **Flash VCC from +3V3B** (the board change `flash-128` asked for): a 2.2 mm copper tie, no new part; GPIO45 stays low.
- **BOM: U401 W25Q01JVZEIQ**, same footprint; Mouser (no LCSC number, so left out of the JLC files). Worst-case VBUS about 530 mA with the flash reading (typ unchanged): measure.

## 2026-12-07 (branch `flash-128`)

- **Brain flash 128 MB (W25Q01JVZEIQ)**: new default table `partitions-128mb.csv` (`dict` 41.9 MB, `lexicon` 80 MB at 0x3000000; apps unchanged, below 16 MB). One firmware for 128 and 64 MB (tables cut to the JEDEC size); `make brain-image FLASH_MB=64`. Over the link a dictionary past 16 MB is now refused before the first erase. Package, pinout and land match (datasheet Rev F). **Board change needed**: VDD_SPI from +3V3B (80 mA max read through the 14 ohm switch leaves 2.2 V). Not run on hardware.

## 2026-12-06 (branch `via-clearance`)

- **Vias moved off the SMD pads** (owner: solder could bridge onto them). Rule: every via ring >= 0.15 mm from every SMD pad, same net or not (hole >= 0.25 mm). Before: 520 of 893 vias closer (202 rings overlapping a pad, 156 at 0-0.10, 162 at 0.10-0.15 mm; 7 holes breaking into one). After: 0 of 894; only exception the ESP32-S3 exposed-pad vias.
- 519 vias moved (median 0.30, max 2.0 mm), 25 of them also shrunk to 0.5 / 0.3, one shared GND via split in two; two tracks pushed aside locally (`MUX3_OUT` 0.15 mm, `SENSE_R4C3` 0.55 mm). No other re-routing; +191 mm of short B.Cu stubs and bends, 2783 -> 3089 segments. One known trespass (C314) went away.
- New `pcb/tools/check_via_pad.py` (in `make check`); `via_off_pads.py` rewritten and run last in `route_delta.sh` / `route_all.sh`. Ratchets moved: segments 2830 -> 3095, short segments 165 -> 180, spots under 0.2 mm 213 -> 243, drill hits 1163 -> 1164; acid traps 9 -> 8.

## 2026-12-06 (branch `jlc-assembly`)

- **JLCPCB assembly files**: `make jlcasm` (and `make fabpack`) write `cad/fab/jlc/` BOM + CPL + rotation check list; rotation corrections are unverified (JLC 3D viewer). Parts status snapshot `pcb/jlc_parts.json`, cost estimate `pcb/tools/jlc_cost.py`, options in `docs/shopping-list.md` section 6. Minimum assembled quantity is 2; STM32F723VET6 and the 25 MHz crystal have no JLC stock. Nothing uploaded or ordered.

## 2026-12-06 (branch `brain-first-build`)

- **The brain firmware compiles** (first build, Xtensa toolchain via `espup`): `make brain-build`, `brain-clippy` (`-D warnings`, clean) and `brain-image` (merged image via `espflash save-image --merge --skip-padding`). Release: app 1,289,392 B of the 3 MB slot (41 %), merged image 1,420,464 B, static DRAM 203 KB (160 KB the heap array) with a 138 KB stack, IRAM 14.7 KB. It boots to `steno-brain 0.1.0` in Espressif's QEMU (`esp32s3` machine, 16 MB flash); not run on a chip. Host side unchanged: 522 tests, clippy, fmt, `fw-build`, `--features brain` and `make test` pass.
- API fixes: `esp_rtos::start` takes `FROM_CPU_INTR0`; `esp_hal` 1.x has no flash driver, so flash goes through `esp-storage` (`FlashStorage`, `read_nor` / `write_nor` / `erase`); DMA buffers via `dma_rx_buffer!` / `dma_tx_buffer!`; no `psram` feature (the module is unconditional); the logger is initialised (`esp_println::logger`); `esp-rom-sys` 0.1.5 pinned in `Cargo.lock` (esp-storage 0.10 does not link against 0.1.4); `rust-version` 1.95.
- **Partition table changed**: `dict` and `lexicon` are custom partition type 0x40 (subtypes 0x01, 0x02), not `data` with subtypes 0x40 / 0x41: `espflash` (esp-idf-part 0.6) panics on the latter, so the table could not be flashed or merged. The ESP-IDF bootloader reads the new table in QEMU. Offsets and sizes unchanged.
- Linker arguments moved from `rustflags` to `build.rs`: a `RUSTFLAGS` in the environment replaces the config's and the link failed.
- Still unverified (`firmware/brain/README.md`): the MMU window ROM calls, the 32-bit flash address cache for the lexicon above 16 MB, 4-byte flash writes (esp-storage uses the ROM routines, likely 24-bit), OTA on the real bootloader, the SPI slave link. `docs/bringup.md` step 3 runs the first of them.

## 2026-12-06 (branch `rename-lykboard`)

- The project is now **lykboard** (was steno-board). Crates `steno-board/app/bootloader/calib/bench` became `lykboard-board/app/bootloader/calib/bench` (binaries too), the USB strings are `lykboard` / `lykboard DFU` (VID/PID unchanged), the udev rule is `50-lykboard.rules`, the CAD files are `cad/lykboard.sc` and `cad/step/lykboard-assembly.step`, the silk label reads `lykboard rev 2 g<hash>` (text only, copper untouched). Entries below keep the old names as they were written.

## 2026-12-05 (branch `revb-cad`)

- CAD rerun on rev B: `make cad` ALL CHECKS PASSED (0 FAIL, 2 WARN, the same two open questions as before). The 23 brain parts hang 0.60-1.80 mm under the PCB (U402 SOT-223 1.80 is the tallest, 1.20 mm of air to the floor; QFN-56 0.90, WSON-8 0.80, 0402 0.60, crystals now 1.0), so the case needed no change. Heights added to `PART_HEIGHT`; a footprint without one now FAILs (before, it was silently 2.0 mm); new check `rev B brain parts clear the case`. KiCad has no 3D model for the WSON-8 8 x 6: it stays a box.
- `cad/step`, `cad/renders`, `pcb/kicad/3d` and `cad/steno-board.sc` regenerated (901 bodies, 76 sliders, 731 rigid joints, 0 errors); `make fabpack` rerun (PCB Gerbers drill 1163 hits, same as the rev B ratchet). `cad/stl` and `params.json` unchanged: the case is the same.

## 2026-12-05 (branch `fw-review-fixes`)

- Firmware review fixes, host-tested (red test first for each), brain firmware still uncompiled. **Updates**: the brain is never left updating (a failed chunk, abort, hello or silent F723 ends the job; strokes are typed meanwhile, raw keys while the dictionary is rewritten); the commit's ack is delivered before the brain restarts, and a restart into the new version counts as the commit's answer; the CRC pass runs in pieces and the F723 is patient (3 s, 100 ms resends) while the brain erases flash, so a long verify or a 400 ms sector erase no longer looks like a lost brain; the brain's IRQ rises only after its SPI slave is armed; aborts and commits are never dropped by a full link queue; `lexicon push` is refused up front without the brain's new `LEXICON_UPDATE` cap (4-byte writes are off); the loop moved into `steno-brain-core::session`, which the board simulation now runs. **Link**: acks match their frame exactly and heartbeats use no sequence numbers (an old ack covered a new stroke after 32k frames; a new stroke could equal the last one's seq after 65535); a brain restart is noticed from its heartbeat uptime. **Typing**: the typer moves on only once its report was taken (a 1 ms host dropped characters), and undo counts what was put on screen (`...` for the ellipsis, nothing for an unspellable character). **Keys**: a tap-dance whose tap is a one-shot arms it like an OSM tap (the modifier stayed down). **Image updates** select the slot they wrote (blank OTA data made the crate pick the running one) and no longer ask the crate for dict / lexicon partition types (it panics on sub-types 0x40 / 0x41). **Stack**: the link now asserts 128 KB (the save path needs about 102 KB measured, 179 KB headroom; the script promised 64 KB). No frame format changed: `LINK_VERSION` 2 and `TAGTEAM_VERSION` 2 stay; new values are ack code 7 and brain cap bit 5.

## 2026-12-05 (branch `revb-decoupling`)

- Brain decoupling at the pins: 11 caps now 0402 (C1525 / C52923 / C15525 / C1555), placed from `placement.json` `brain.decap`, wired by `pcb/tools/brain_decap.py` (pin straight out, 45 degrees, GND via at each), re-routed as a delta (rev A copper unchanged, DRC 0 / 0). Distances 2.7-13.1 mm -> 1.1-2.6 mm; `pcb/tools/check_decap.py` in `make check` (2.0 mm for 0.1 uF / flash / 22 pF, 3.0 mm for bulk). `generate.py` now places J1 where the board has it (the 0.75 mm move).

## 2026-12-05 (branch `fw-pins`)

- F723 brain pins reconciled with the routed rev B board (`pcb/brain-pins.md`): ROM-loader UART is **USART2 on PD5 / PD6** (DMA1 streams 6 / 5, channel 4), not USART3 PB10 / PB11; SPI3 TX moved to **DMA1 stream 7** (stream 5 is USART2 RX); GPIO0 strap open-drain (R402 pulls it up). SPI3 PA15 / PC10-12, PD12-15 and the brain's GPIO9-14 / UART0 checked unchanged; no pin shared with the scan, USB, SWD or HSE.

## 2026-12-05 (branch `fw-polish`)

- Solver model generic over its storage (`Mapped` slices for an image mapped whole, `Paged` for the page window): the whole mapping costs nothing again, per stroke 213 -> 165 us at beam 32 and 700 -> 510 us at 512 (before the page window 160 / 510). Answers unchanged (0 diffs against lyk at 512, windowed == whole on all 18,336 benchmark strokes).
- Flat lexicon **format 2**: trie nodes in 12 bytes (were 16), nodes 13.9 -> 10.4 MB, image 37.7 -> 33.7 MB; format 1 images are refused, repack with `steno-lexicon-pack`. The brain's 14 MB pin now holds 10 sections: page misses a stroke at beam 32 through 64 pages 96 -> 44, through 128 pages 31 -> 4.6 (`firmware/docs/solver-bench.md`).
- F723 RAM: the DTCM holds only data + bss (the link fails past 64 KB); DMA buffers, the 12.7 KB of settings pages read at boot and the stack moved to SRAM. DTCM spare 488 -> 13,176 bytes with `brain`, 1,276 -> 13,964 without.

## 2026-12-05 (branch `brain-wiring`)

- Two-chip steno wired end to end, host-tested only. **Vendor protocol 6** answers 0x80-0x86 on the F723 (`hands::tagteam`, `app/src/steno.rs`): keymux's hello and agreed capabilities, brain updates relayed over SPI (image to the other A/B slot, dictionary, lexicon; chunks gathered into 224-byte frames), brain status, ROM-loader recovery through USART3 (EN / GPIO0, Espressif's serial protocol, `protocol::esp_rom`), Unicode and engine commands to keymux, solver offload raced against 30 ms on the brain; statuses 15-18; SPI link v2 (host caps, name-lane flag; extras resent until acked, one frame in flight). Works with no brain and no keymux. `steno-calib brain status | flash | recover`, `dict push`, `lexicon push`, tested against the board's handler, a corrupted SPI link, the brain's updater and a simulated ROM loader.
- **MMU page window** (`firmware/pages`): the dictionary and the solver read through 64 KB pages mapped on demand (LRU), or with the lexicon's hottest sections mapped whole and the rest windowed; answers identical to the whole mapping (Plover's 4,437 cases through a two-page window; lyk's vectors and 18,336 benchmark strokes at every window size; still 0 diffs against lyk at beam 512). Page misses per stroke and their estimated cost in `firmware/docs/solver-bench.md`. Brain flash 64 MB (W25Q512JV): one table, everything but the lexicon below 16 MB; the 32 MB table is gone. Brain glue (uncompiled) maps through the ROM's MMU calls.
- F723: the brain's DMA buffers moved to SRAM1 (DMA1 cannot reach DTCM, where they were). App with `brain`: flash 123.9 KB, RAM 65,048 bytes (488 below the DTCM limit).

## 2026-12-05 (branch `fw-roadmap`)

- Firmware roadmap items 1-10 (`docs/ARCHITECTURE.md` 4), host-tested only: flash layout 3 (bootloader 32 KB, A/B settings store in sectors 2-3, app 448 KB; no 2 s save stall), run-time keymaps per slot (6 layers, priorities, mod-tap, tap-dance, one-shot, keys with modifiers) on the new `firmware/keyengine` crate ported from keymux with its tests, tap statistics, profile switches only with all keys up and an on-board override, events to the host (profile, `CMD`, raw keys), per-key modes with heartbeat fallback, stream activity filter and timestamps, recovery combo R2C1 + R2C13, vendor protocol 5 (0x80-0xBF reserved for steno), `steno-calib keymap / layer / modtap / mode / taps / heartbeat`. 364 host tests; `cargo fw-clippy` and `cargo fw-build` pass (app 82 KB, bootloader 19.8 KB); **not run on hardware**.

## 2026-12-03

- CAD: USB-C cable relief centred on the port and the same shape as it (12.74 x 6.96, notches the case bottom; was a 12.6 box 0.5 mm high) and flush (port 0.10 behind the pocket floor, was 0.22), opening 9.24 x 3.46, the shell's own rounded outline + 0.15 each side (was a 0.35-corner rectangle with 0.35). `make cad` peak memory 7+ GB -> 1.1 GB (imported part models were deep-copied with the whole board). `cad/steno-board.sc` regenerated.
- Docs: `docs/ARCHITECTURE.md` (chip split, firmware today and roadmap, two-chip steno plan, keymux tag-team); README and shopping list made terse; `pcb/` docs merged into `pcb/README.md` + `pcb/HISTORY.md`; firmware and CAD docs de-duplicated.

## 2026-12-02

- PCB: J1 (USB-C) 0.75 mm toward the back edge (CC1 / CC2 / VBUS re-run around it, house edge clearance 0.3 in the project); 19 trespassing tracks hopped to the other layer past the part (`pcb/tools/fix_trespass.py`, 35 known trespassers -> 16, +38 vias). Trespass checker and router part keepouts added.

- Firmware: **mouse keys** (new mouse interface, number 6; the mouse layer is on while the left-hand Tab key is held (Tab itself is Fn + Tab; the layer is decided at key-down, so a mouse key keeps its depth-driven motion after Tab is let go and a key already down keeps its own action): H J K L pointer, Y U I O wheel and pan, F D S buttons, A G back/forward; pointer and wheel speed follow key depth, no timers), **rest tracking** (each key's rest level follows temperature drift: about 5 s near rest, 0.15 s when the reading is above rest, frozen while pressed, limited to 12.5 % of the span; `common/src/frontend.rs`), **depth binds on release and as a hold** (`--when up|held`: with the existing ones a key has four points on one stroke; a hold bind is a second key further down, e.g. W past 85 % also holds Shift). Layout page and `layout.json` get "Mouse" on Fn + U; depth stream flag bit 1 = mouse layer on.
- Firmware hot path: one pass from the ADC buffers to depths with no division, report rebuilt only on a key edge, no 64-bit division left in the scan task (there was one every scan). Host benchmark `cargo run --release -p steno-common --example hotpath`: 565 -> 345 ns per scan on a desktop core (39 % less); the board is not measured. 28 new host tests (267 in `cargo test`); `cargo fw-clippy` and `cargo fw-build` pass; **not run on hardware** (first checks: the mouse enumerates and moves with `evtest`, `steno-bench noise` cold and warm for the drift constants).
- Firmware, protocol 4: **analog WASD** (per slot `digital` or `analog`; analog sends the left stick of a new gamepad interface instead of W A S D keys, diagonals held on the unit circle; switch live with Fn + G or `steno-calib wasd toggle`, the keys are released first and a held key stays quiet after switching back), **depth binds** (12 per slot: past a depth, tap a usage; optional mute of the key's own press, so five thresholds on E give five E in one stroke; depth-triggered, no dual-role keys) and a **depth stream** (own input-only HID interface, every key's calibrated depth plus the pressed bitmap, up to 8 kHz, off until `steno-calib stream` or a host program asks) for a Linux host to do the clever part. Profile page version 2 (the extras are saved with the slot), status 11, layout page and `layout.json` get "Wasd" on Fn + G, `steno-calib` gets `wasd`, `bind` and `stream`. 35 new host tests (`common/tests/extras.rs`, module tests, `calib/src/profiles.rs`); `cargo fw-clippy` and `cargo fw-build` pass; **not run on hardware** (endpoint/FIFO budget of the two new interfaces and the 8 kHz stream rate are the things to check first, `firmware/docs/hid-profiles.md`).

## 2026-12-01

- Fewer bends: the polish pass now re-chooses every run of segments between fixed points (`route_polish.py` `rechain`) for the fewest segments (a shortest-path search over the run's own vertices, 0/45/90 only, roomy 0.2 mm clearance, clear of holes and own-net vias, T-junctions and pad crossings pinned); a `weld` step joins overlapping ends first. 3260 -> 2769 segments (-15 %), acute bends 1 -> 0 off-pad aside, 0 odd angles. Two latent bugs fixed on the way: pcbnew's `GetStart()/GetEnd()/GetPosition()` return live references (saved values followed the move, so "revert" did nothing; `spec_fix.cp()` copies), and `spec_fix.centre_dir` pushed two too-close tracks toward each other.
- Track widths: a new `widen` step in `route_polish.py` gives every segment the widest width its surroundings allow (0.2 mm to all other copper, holes and the edge; never wider than the pad it ends on; longest first), up to a goal per net: power (+3V3, +3V3A, VBUS) 0.4 mm, GND 0.3 mm, signals 0.2 mm and 0.25 mm on runs of 3 mm or more; the USB pair keeps its impedance width (0.27). Before: 1171 mm of copper at the 0.15 mm minimum, 154 mm of it power; after: 168 mm under 0.2 mm (the pad-escape squeezes), 376 mm of power at 0.4 mm, GND all 0.3 mm. Wider copper is cheaper to make (yield) and carries more current at lower resistance; DRC 0, spec 0, the 0.2 mm comfort count did not go up. Same-width neighbours are re-merged afterwards: 2428 -> 2362 segments. New gates in `tests/test_route_polish.py`.
- Tiny segments: `rechain` re-checked even the segments it keeps at 0.2 mm, so a pad-side segment that already sat closer than that (a pinned one) walled off the whole run: the staircases of 0.1 mm steps next to pads stayed. Kept segments now always count (their copper is already there), and two-segment runs with a jog are looked at too; the USB pair is skipped (it is length-matched by `route_usb.py`). 2769 -> 2428 segments, segments under 0.2 mm 359 -> 137 (the rest are pad-to-via stubs and dodges around other copper), DRC 0, spec 0, `check_all.sh` passes; gates in `tests/test_route_polish.py` tightened (new metric `segments_0.01_to_0.2mm`). Tried 0.15 mm in non-analog nets: 16 fewer jogs but two clearance errors next to the analog net, dropped.
- Pre-route order: mux outputs, then NRST on its own, then +3V3, then the crystal and the rest (with the crystal first the Rust router never closed NRST).
- 3D models: `pcb/tools/fetch_3d_models.sh` downloads the ~15 KiCad library models the board uses (no 3 GB package); `attach_3d_models.py` gives the switch (from Gateron's datasheet drawing: no manufacturer STEP exists) and the standoffs a model, so KiCad's 3D viewer shows the whole board. The CAD swaps the box stand-ins of the underside parts for the real models in the assembly STEP.
- Silkscreen: `pcb/tools/silk.py` (+ `tests/test_silk.py`, in `check_all.sh`). The fab says text under 1.0 mm high is unidentifiable; the board had 0.8 / 0.9 mm labels. All bottom labels are now 1.0 mm / 0.16 mm, placed on the nearest free spot (not on pads, holes, outlines, the edge or each other), every switch has its key name (R3C8 ...), every test pad its net name, top silk (under the plate) is off. 8 crowded MCU-cluster passives stay unlabelled (named in the assembly drawing). DRC silk rule raised to 1.0 mm (`pcb/fab_spec.json` "silkscreen").
- KiCad 3D viewer: `kicad-library-3d` installed (the standard parts show), the switch is coloured (clear top over teal base), every switch carries its white stem and black keycap, and `make showcase` writes `pcb/kicad/steno-showcase.kicad_pcb` (git-ignored copy, not for the fab) with the top plate, the case (off by default) and the hardware as extra 3D-only footprints. The coloured models in `pcb/kicad/3d/` are made from the assembly STEP by `cad/src/kicad_models.py` (20 s; the full CAD rebuild needs 7.5 GB, which a low-memory guard on this machine kills). `tests/test_3d_models.py`.
- CAD: underside parts and the USB-C in `steno-board-assembly.step` are KiCad's real models (365 placed, 0 rejected, each checked against its footprint box); `cad/steno-board.sc` regenerated headless from it (152 joints, study, colours).
- Pipeline (`route_all.sh`), tried from a freshly generated unrouted board (`IN=...`): pre-route order is now mux outputs, NRST, crystal, +3V3, the rest (every local net closes); the Freerouting retry works (it died with exit 127 after the `cd`); `generate.py` writes the house 0.15 mm Default clearance into the project (it wrote 0.16 mm, so KiCad flagged clean routing and `repair.py` tore it up). Result of two from-scratch runs: spec 0 violations in one and 2 in the other, 1 and 5 nets left open, 2708-2780 segments: Freerouting is not deterministic, so a from-scratch run is not guaranteed clean and the committed board (hand-closed, polished) stays the reference.
- Gerbers changed again: re-upload the PCB zip.

## 2026-11-30

- PCB: the copper was re-routed to a stated spec. `pcb/fab_spec.json` holds the fab's minimum (0.09 mm track/space, source in the file) and the house spec used for this board (0.15 mm clearance and track width, via pad 0.5 mm, copper to hole 0.25 mm, edge 0.30 mm), with one documented exception: 0.127 mm inside the named rule area `mcu_escape` around the LQFP-100 (the pins are 0.2 mm apart). The old routing broke the house spec in 139 places (130 clearance); the new one has 0.
- New `pcb/tools/check_spec.py` (in `check_all.sh`), `pcb/tools/spec_fix.py` (nudges violations out), `pcb/tools/route_quality.py` (numbers for comparing routings). Tests: `tests/test_fab_spec.py` (synthetic boards with copper far too close must fail: negative controls; fixer; real board) and `tests/test_router_import.py` (router import regressions: dangling vias, open ends, kept rules). Router fixes: single-layer vias no longer cascade-delete, DRC rules carry through every stage, pre-route order MUX outputs, +3V3, then crystal/reset.
- Polish pass `pcb/tools/route_polish.py` (also the last routing step): 127 odd-angle segments straightened to 0/45/90, 70 stubs and 2 duplicate segments deleted, 3 vias moved out of SMD pads, tiny jogs collapsed; every change is checked against the spec and refused if it would put copper too close. Tests: `tests/test_route_polish.py` (negative control: blocked bends stay), `tests/test_pcb_performance.py` (decoupling-cap GND vias within 1.5 mm, no via in a pad, house widths and via sizes, GND plane above 80 % coverage).
- Gerbers changed: re-upload the PCB files to the fab; the quote and cart need the new zip.

## 2026-11-29 (evening)

- PCB: the last two vias that sat in SMD pads (LDO GND, MCU pin 49) moved beside their pads with short stubs; DRC 0/0.
- 22nd standoff (H22, beside the USB-C, mirrors H2): the connector sits between two holes about 13 mm either side (was 12.8 mm to one side and 48 mm to the other). Plate, CAD, order lists (22 standoffs / spacers / screws) and docs updated. Branch `upgrades`.
- Plate: white guide line on the underside at the inner face of the case wall (`pcb/tools/plate.py`), for aiming glue.
- Order lists (`docs/order/`): one CSV per shop, no backups, extras only on cheap parts; `digikey.csv` removed; mux on LCSC (Mouser has none until 2027).
- BOM: PTC 0.75 A MF-NSMF075-2 (C89653), crystal YL 3S25000068 (C516567).
- PCB: every via is 0.3 mm drill or larger (JLC standard option, no precision-via surcharge): `pcb/tools/upsize_small_vias.py`.
- JLCPCB cart set up: PCB (green, 1.2 mm, stackup 7628) + plate (black, 1.2 mm) together.

## 2026-11-29

- **Board, final**: no vias inside SMD pads (router rule, `strip_pad_vias.py`; vias centred in a pad 39 -> 3, all GND: U301 pad 1, MCU pads 49 and 99). `route_all.sh` strips pad vias, adds GND stubs (`gnd_pad_vias.py`), builds the In2 GND islands (`gnd_islands.py`) and retries Freerouting up to 3 times when nets stay open. Standoff keep-out: tracks and vias 1.6 mm from each hole centre. 2669 track segments, 723 vias, 0 DRC / 0 unconnected, ERC 0. Label `gec366e2`.
- **Flashing**: FS+ / FS- pads (TP13 / TP14, PA12 / PA11) are back, so the first flash and recovery go over a cut USB cable with the chip's ROM loader; no probe needed. Pad, net and pin wiring is tested (`tests/test_pcb_pads.py`).
- **Firmware fixes** (audit; 200 host tests, was 196): the Fn media key no longer freezes keyboard reports, instruction cache on, boot-key read waits 500 us for the key's RC filter, remote wakeup, mux settle 3 -> 1 us (scan 64 -> 48 us calculated), ADC DMA buffer in SRAM1, `flash.sh` accepts only the 320 KB app region, firmware key numbers follow `layout.json` order (10 thumb and bottom-row keys were on the wrong sensor). Still open: scan not tied to USB SOF, the 128 KB profile sector stalls a save for up to about 2 s, suspend current cannot meet 2.5 mA, bring-up checks.
- **Datasheet audit** (ST DS11853 Rev 8, TI SCLS428K, GCT USB4105, AP2114, Bourns, SC4702): no blockers; eight items to verify on the first board (PTC derating, crystal ESR, HS PHY, USB4105 board edge, decoupling distances, TVS clamp, filter-cap text, pre-enumeration current). See `STATUS.md` 2.1, 2.2.
- **CAD**: USB-C plug pocket in the back wall (12.6 x 5.75 x 1.4 mm, on by default), plug mating checks, `USB_POCKET_OPEN_BOTTOM` option; the mouth is 1.72 mm behind the wall face and a spec plug mates by 0.125 mm. Report: 49 PASS, 0 FAIL, 3 WARN, 6 INFO. Generated plate, STEP, STL, renders, PDF and print outputs are byte-identical on rerun (checked with `git status` after each).
- **Tests and CI**: `make test` (52 tests, about 25 s) and `make test-all`; `check.yml` has 5 jobs (`test`, `pcb`, `cad`, `firmware`, `slow`), not run anywhere yet.
- **Docs**: every count re-derived from the files; `STATUS.md` lists each open item once with how to verify it.

## 2026-11-28

- **Board**: 4 copper layers, electronics moved under the keys (underside), outline a true offset of the keys (now 2.5 mm to the caps), 21 standoffs, USB-C changed to the GCT USB4105-GF-A-060 so nothing pokes through the top, real Gateron Jade footprint (71 switches turned 180 degrees, 5 not). Routed with the new Rust maze router and `route_all.sh`: 0 DRC / 0 unconnected.
- **CAD**: parametric model in `cad/src`, tray case on the plate outline with a flush plate, thinner stack (3.0 mm standoffs, countersunk bottom screws, 1.0 mm feet: 22.05 -> 20.05 mm), fab pack export (`make fabpack`).
- **Firmware**: live profiles (4 slots) and SOCD, measurement mode (protocol 3), `steno-bench`, bootloader asks for 500 mA, unused GPIOs parked in analog mode.
- **Docs**: README, shopping list with prices, bring-up plan, manufacturing guide, `STATUS.md`.

## 2026-11-27

- First routed board: 2 layers, 256.8 x 145.6 mm with a back strip for the electronics, 19.29 mm pitch for the F5 flat caps, STM32F723 with the internal HS PHY, review-2 fixes (`pcb/HISTORY.md`; REXT, crystal, LDO copper, BOOT0 / NRST, X7R filter caps, SWD row), LDO thermal model.
- Rust firmware workspace (`common`, `board`, `app`, `bootloader`, `calib`) with host tests; first parametric CAD.
- Keycap research and decision (SP Keyboards F5), `make check`, BOM check, setup docs.
