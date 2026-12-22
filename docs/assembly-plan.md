# Assembly plan: zone by zone

How to build one board after Monday's checks (`docs/MONDAY.md` steps 1 to 7). Part counts and bags: `docs/solder-groups.md`. Meter checks to run after every zone (shorts, polarity, rail readings): `docs/multimeter-audit.md`. Test steps and pass numbers: `docs/bringup.md`, `docs/minimal-bringup.md`. This page only fixes the order, the technique and the gate after each zone. Stop at the first failed gate, write the number down, read the doc named there.

## Rules for every zone

- Build one board first. Keep the other four bare until board 1 types.
- Order inside a zone: smallest and flattest parts first (0402, 0603, 0805), then ICs, then tall parts (USB-C, connectors, crystals last if they get in the way of hot air).
- Paste + hot air for ICs with pads under the body (VQFN, WSON, QFN). Iron for everything else. Flux the pads on every IC.
- After each zone: look under magnification for bridges, then ohm the rails before power (nothing under 1 ohm to GND, nothing a dead short).
- Power only from the bench supply, 5 V, 100 mA limit. Never the PC port first. Never connect a cell.
- Parts with no spare: STM32F723, W25Q01JV, ESP32-S3R8, SN74LV4051 (10 of 10). Do not rework these more than once; stop and measure first.

## Zones

| # | Zone (bag) | Fit in this order | Technique | Gate (pass) | Doc |
|---|---|---|---|---|---|
| 1 | USB-C entry (A) + power path (I, partial) | K parts C330 R301 R302 C331; F1; U304; U303, D300 (may wait); U700 + C700 C701 C702 R700 R701 R702 R703 Q701; J1 last | U700 VQFN and U304 MSOP: paste + hot air or drag with flux. J1: check shield stakes (0.6 mm or less) first. Leave R706, Q702, cell, J700 empty | magnification: no bridge on U304, J1. VBUS, SYS (TP21), VBAT (TP22) not shorted. At 5 V / 100 mA: tens of mA, nothing warm, SYS near 5 V | `minimal-bringup.md` section 3-4, `bringup.md` B1a-B2 |
| 2 | 3.3 V + analog filter (B) | C301 C323 C303 C304 C305, R333, FB1, U301 (SOT-223, big pad: heat it) | Iron | TP2 3.20 to 3.40 V, TP3 a few mV under TP2, current still low | `bringup.md` B2-B3 |
| 3 | F723 core (C) | K parts C310 C311 C313 C320-C322 C324-C326 C327 C328 R331 R340-R342; C312 C314-C319; R330 R332; Y1; U300 last | U300 LQFP-100: flux, drag with fine tip, check every pin. Y1 3225 4-pin: paste or iron on the end pads | no new short on 3V3 rails; no heating at U300; SWD pads reachable | `first-boards-checklist.md` 1, `bringup.md` B5 |
| 4 | Flash + first boot | PP1 bridge, `dfu-util`, then `cargo fw-flash` | Not soldering. Board fully powered from the bench supply or the PC after zone 3 passes | `lsusb -t` shows `1209:0001` at 480M | `MONDAY.md` 11, `bringup.md` B5-B10 |
| 5 | Muxes (D) | C201-C210 first, then U201-U210 | Iron, drag solder with flux on TSSOP-16. Do 1 mux, read it, then the other nine | One mux reads through the F723 before fitting the rest | `bringup.md` |
| 6 | Sensor array (F) | Bag by row: R, C (K 0805 100 n), C (22 n), then U. Row by row, test each row | Iron or paste + hot plate/hot air per row. 76 x 3 parts: do 1 row, test, then the rest | Each row's keys read a depth change with a magnet or a switch; no row stuck | `first-boards-checklist.md` 2, `bringup.md` |
| 7 | ESP32 brain (E) | K parts R400 R402 R403 C420 C421; C400-C407 C410 C430 C431; U402; Y400; U401 (WSON); U400 last | Hot air for U401 and U400, paste, mask neighbours. One shot each | ESP 3.3 V rail good before U400; U400 enumerates | `bringup.md` |
| 8 | LED supply + LEDs (G, H) | R500 R501 R503 R504, C500 C502, C501, U500, U501; LEDs last | LEDs are moisture-sensitive: keep sealed until used. Fit LEDs after the plate and a first typing test | 5 V LED rail checked before any LED; chain lights from LED1 | `docs/leds.md` |
| 9 | Battery (rest of I) | R706 Q702 J700 SW700 Q703 (a wire across Q703 pads 2-3 stands in until then) | Iron. Cell is **not bought**: stop before connecting one | VBAT not a short | `bringup.md` |
| 10 | Radio (J) | Waits: E73 module not bought | - | - | `wireless.md` |

## Between zones

- Tick the Done column in `docs/solder-groups.md` for every row used.
- Write readings in the Monday table (step, number, pass or fail).
- Do not mix K stock bags between boards; recount before opening the next.

## Not decided here

- Hot-plate or hot-air for the 76-row array: try one row and pick by how clean the joints look.
- Whether to fit the LEDs before or after the switch plate: depends on the plate and the LED through-board fit (measure on board 1).
