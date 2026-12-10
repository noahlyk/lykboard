# Per-key RGB LEDs (experimental branch `leds-76-wip`)

Status: experimental. Nothing is ordered or built; everything below is read from datasheets and drawings or measured on the board files
by scripts. "Proven" means a script run on this branch; "assumed" means not proven. To get the no-LED board back: `git checkout main`
(or `leds-experimental`'s parent) and use `pcb/kicad/` from there; the LED work is additive (section 10).

## Status (branch `leds-76-wip`)

| Gate | State |
|---|---|
| LEDs | 76 of 76 placed (generator and `check_leds.py`) |
| Switch orientation | all 76 the same way: Hall sensor SOUTH (toward the typist), LED window NORTH (toward the USB-C); thumbs with their 20 degree tilt; no exceptions (asserted in `generate.py`, `check_leds.py`, CAD check) |
| Layers | 4 (JLC04121H-7628), In1 solid GND |
| Routing | in progress |

## Switch orientation (hard rule)

Every key: Hall sensor south of the switch centre, LED window and cut-out north of it. Fit every switch the same way round;
there is no exception. The LED sits 4.95 mm north of the centre, on the clear light opening (3.95 .. 5.93 mm on Gateron's
600 dpi drawing). Which side of the housing the sensor window is on is read from the drawing, not from a sample
(`bringup.md` A1).

## 0. For firmware (read this first)

| | |
|---|---|
| Data pin | **PB5 = SPI1_MOSI, LQFP-100 pin 91**, net `LED_DATA3V3`, through a 74AHCT1G125 to 5 V and 330 ohm into the first LED. SPI1 TX DMA: DMA2 stream 3 or 5 (the ADCs use 0, 2, 4). `pins.rs` is unchanged: PB5 was free. |
| Enable | **PB8 = pin 95** (the firmware agent's choice, free), net `LED_EN`, 100 k pull-down on the board: LEDs are off at reset and while the pin is not driven high. High = 5 V on. |
| Fault | PB7 = pin 93, net `LED_FAULT`, open drain, active low, no external pull-up (enable the internal one). The firmware does not read it; it is wired anyway. |
| Chain | `pcb/led-chain.json`, 76 entries `{index, key, ref, key_number, x, y}`, one per key, index 0 = T3 (next to the shifter). The order changed with the 76-LED layout: firmware built from the 60-entry file must be rebuilt. |
| LED | SK6812MINI-E-012: 12 mA per colour (36 mA white), 0.6 mA quiescent, 800 kbit/s, 24 bit per LED, 76 LEDs = 1824 bits = 2.3 ms per frame plus 80 us reset. VIH is 0.65 x VDD, so the shifter is required. |
| Current | the load switch limits at 314 / 352 / 397 mA (min / nominal / max). Full white on all 76 would ask for 2.8 A: the switch clamps and the rail sags (see 5.3). Keep the firmware cap (250 mA). |

## 1. The decision in one paragraph

**Option A, with a change to how the LED is mounted.** Gateron's own drawing shows an "RGB hole" (RGB孔) in the underside of the switch, on the
side opposite the Hall sensor, so the switch passes light up through its transparent top cover (BOM item 2, "Transparent"). The LED therefore
goes under that hole. No reverse-mount addressable LED is stocked at LCSC/JLC (section 2.2), so the LED is an SK6812MINI-E soldered **upside
down to the underside of the board, lens up through a routed cut-out** (3.6 x 3.2 mm) under the window: the part's leads sit 0.94 mm above the
bottom of its body, so its 0.84 mm lens fits inside the 1.2 mm board and the lead faces rest on pads around the cut-out. Everything stays on
the underside; nothing is added on top or pokes through it. Option B (underglow) is rejected: the case is a closed tray with 2 mm walls, so light
shining down would never be seen.

## 2. Evidence

### 2.1 The window (verified from the drawing, measured)

Gateron KS-33CF10B030NW-D272 v2 (2024-08-08), sheet 1, bottom view of the switch: a rectangular opening labelled "RGB孔", on the axis through the
two pegs' perpendicular, opposite the sensor pocket. Measured on a 500 dpi render with the 10.15 mm peg spacing as scale (48.1 px/mm), centre of the
Ø5.20 hole as origin: window x -2.18 .. +2.85 mm (5.03 wide, 0.33 mm off the axis; the drawing is a view from below, so whether the offset is to the
left or right on the PCB is not known, the LED sits on the axis so both readings fit), y 3.85 .. 6.86 mm from the centre (3.00 tall, centre 5.35 mm),
on the side opposite the sensor (sensor pocket 2.5 .. 5.9 mm on the other side). **Not in the drawing:** the window's depth, the light-guiding
of the cover, brightness. The cover is "Transparent" (BOM), the case (lower body) "Cyan". The depth matters for a top-mounted LED, not for ours: the
lens is 0.36 mm below the board top, in the cut-out, under the window.

### 2.2 The part

SK6812MINI-E (OPSCO datasheet SK6812MINI-E-012 rev B/1, p.4): body 3.2 x 2.8 mm, four flat leads that leave the body 0.94 mm above its bottom and extend
1.34 mm each side (5.88 mm over the leads), total height 1.78 mm: 0.84 mm lens part above the lead plane, 0.94 mm below. Mounted normally the lower
part sinks into a cut-out; mounted upside down the lens part goes up into the cut-out. Pads from the datasheet's "BOTTOM VIEW" (what you see from
below the board): 1 GND, 2 DIN, 3 VDD, 4 DOUT. LCSC C5149201: 263 665 in stock, $0.0805, pack of 5, JLC "Extended". Datasheet VIH = 0.65 x VDD = 3.25 V at 5 V: a 3.3 V GPIO is not enough, hence the shifter.

Alternatives looked at (LCSC/JLC API, 2026-12-09): the SK6812MINI-RV (C7279958, 3.7 x 3.5) and -HS-RVA are ordinary top-mount parts ("RV" is
an internal code, datasheet p.4: pads and lens on opposite faces; VIH 2.6 V, which would allow 3.3 V drive); SK6812SIDE-A-RVS (4 x 2 mm, 50 k in stock) is
side-emitting; the true reverse-mount "6028" addressable parts exist only as C99xxxxxxx placeholders with zero stock. A top-side LED in the
window (the way Gateron's own LED window is meant to be used) would put 76 parts on the top face and break "only switches and standoff holes on
the top" and the plate/PCB stack; it is the fallback if the upside-down lead soldering fails (same part, same cut-out, pads on the top face instead).

**Assumed, not proven:** that the leads' *upper* faces (the faces away from the part's normal solder side) take solder. Leadframes are normally
plated all round, the datasheet shows flat leads, and the pads are 1.3 mm long so a fillet forms on the lead's end and side, but only a real sample proves it.
Test it first (section 8).

### 2.3 Every key has an LED

76 of 76. The first LED design applied the LEDs to the routed no-LED board and left 16 keys dark (muxes, MCU and test pads sat in
their windows). This board is a fresh placement and route with the 76 cut-outs reserved first:

* the switch orientation rule below puts every LED on the north side of its key;
* the muxes are TSSOP-16 (SN74LV4051APWR, C7793, same pinout as the SOIC-16) in the band between a row's sensor stages and
  the next row's LED windows;
* the MCU keeps its place in the middle, its courtyard drawn as the package really is (the four corners are empty), between
  the thumb keys' LEDs; its capacitors and crystal are placed by search around it;
* the USB-C sits at x = 115.74, in line with the gap between the middle thumbs; its ESD part is below standoff H22.

## 3. The circuit

```
VBUS -(C500 100n)- U500 TPS2553DBV IN ... OUT = LED_5V -(C501 47 u)-+- C502 100n + U501 VCC
                   EN <- LED_EN (PB8), R501 100k to GND            +- 76 x [LED VDD + its 100 nF C6xx]
                   ILIM - R500 75k - GND, FAULT -> LED_FAULT (PB7)
PB5 -(R503 100k to GND)- U501 74AHCT1G125 A, /OE = GND, Y -(R504 330)- LED_DIN0 -> LED T1 DIN ... DOUT -> DIN ... (76 LEDs)
```

* **Load switch** TPS2553DBVR (TI SLVS841E, LCSC C55266, $0.54, in stock 18.4 k): 85 mohm, 2.5 .. 6.5 V, soft start (rise 0.2 .. 1.5 ms, 1 uF / 100 ohm), current limit
  `IOS = 23950 / RILIM^0.977` mA nominal (max `22980 / R^0.94`, min `25230 / R^1.016`, R in kohm): **R500 = 75 k gives 314 / 352 / 397 mA**,
  reverse-voltage block, thermal shutdown, FAULT open drain. Chosen over the TPS22810 (no current limit) and the SY6280 (fixed 2 A) because the limit is what
  makes a software or hardware fault harmless to the rest of the board.
* **Level shifter** SN74AHCT1G125DBVR (C7484, $0.126, 25 k): VIH 2 V, powered from the switched rail so it draws nothing when the LEDs are off; /OE tied low; 100 k
  pull-down on A so the chain input is low when PB5 floats (reset, analog mode). **Firmware: keep PB5 low while PB8 is low** (a high input into an unpowered 74AHCT leaks through its input diode).
* **330 ohm** R504 after the shifter: damps the edge into the 20+ mm first hop (about 10 pF: 3 ns, negligible against the 1.25 us bit).
* **Reservoir** C501 47 uF X5R 10 V 1206 (C96123, basic): 25 .. 30 uF left at 5 V DC bias (typical, not checked against the curve), against the inrush of 47 uF + 76 x 0.1 uF = 55 uF at the limit
  0.31 A: 5 V in about 1 ms.
* **Decoupling: one 100 nF 0603 per LED** (C601 .. C676, numbered like the key). Why not fewer: the per-LED current steps (36 mA, edges of 18 / 22 ns per the SK6812
  datasheet) are small, and a shared 19 mm trunk (about 10 nH) would only give tens of millivolts, far inside the 0.65 VDD data margin, so electrically a cap per
  4 LEDs would work. The cap per LED is for the **noise** argument (section 6): it keeps the pulse loop to a few mm instead of a rail length. Cost: 76 x 0.002 USD; room: there is.
  The caps sit beside each LED's VDD pad on its own row or beyond it in y.

## 4. The board

* Parts (all bottom): 76 LEDs with their 100 nF, U500, U501, C500, C501, C502, R500, R501, R503, R504, TP19 (LED_5V), TP20 (LED data
  after the 330 ohm).
* Footprint `LED_SK6812MINI-E_ThroughBoard` (generated, `steno_fp.pretty`): four 1.3 x 0.82 pads at x = +-2.75, y = +-0.75, **the
  cut-out (Edge.Cuts, 3.6 x 3.2 mm, corner R 0.5) inside the footprint**, a silk dot at pad 1 (GND). 0.30 mm from every pad to the
  cut-out edge, 0.30 mm from any other copper (`check_leds.py`). JLC routes slots with a 0.8 mm tool at +-0.2 mm: the 3.2 x 2.8
  body sits 0.2 / 0.2 mm inside with the tolerance used up: **ask the fab to confirm the routing tolerance**.
* **5 V rails** (`tools/route.py` `rails()`): one 0.5 mm F.Cu rail per row just north of its LEDs and two vertical trunks, over the
  solid In1 ground; each LED's capacitor taps it through a short B.Cu stub and a via. The thumbs are joined by the router.
* Chain order: `pcb/led-chain.json` (76 entries, index 0 = T3, next to the shifter).

## 5. Power

### 5.1 What the board looks like today (from `pcb/README.md` 5.4)

VBUS_RAW -> PTC F1 (0.75 A hold) -> VBUS (TVS D300 SMF5.0A, 1 + 4.7 uF) -> U301 3.3 V LDO and the brain LDO U402. Typical load 229 mA (333 mA planning; 330 / 530 mA with the brain). The LEDs
branch from VBUS after the PTC and the TVS, so the TVS protects the TPS2553 (abs max 7 V on IN).

### 5.2 Budget

LED supply: 250 mA firmware cap (about 7 LEDs at full white, or all 76 at about 16 %), 352 mA hard limit (397 mA worst case). Total VBUS: 330 + 250 = 580 mA typical,
530 + 397 = 930 mA worst. **This is above the 500 mA of USB 2.0** and above the PTC's hold current when warm (the Bourns MF-NSMF075-2 holds 0.75 A at 23 C
and about 0.5 A at 60 C, from its derating curve, not measured): a hot PTC can trip with the LEDs on. Not changed here. If bring-up shows it: swap F1 for a 1.1 A part of the
same 1206 footprint (MF-NSMF110-2 class, check 6 V rating and stock) or lower the firmware cap. Everything above the 500 mA is a host-port question: see `docs/bringup.md` B2 (measure).

### 5.3 What happens at the worst case

All LEDs asked at full white (2.8 A): the TPS2553 goes into constant-current at 314 .. 397 mA, the LED rail sags (LEDs dim, data may glitch below 3.7 V),
the 5 V (VBUS) input is not pulled down by more than the limit, and the 3.3 V LDO (dropout 0.15 V at 0.33 A, input at least 4.5 V with the PTC drop) stays in regulation. Held in the limit with a large drop the switch heats
(P = I x (5 - VOUT), up to 1.4 W in a SOT-23: it cycles on thermal shutdown); only a firmware bug causes it. No brown-out of the 3.3 V rail from the LED side: **assumed** from the arithmetic, proven only on a board.
Sag below 3.7 V also drops the shifter's VCC (it needs 4.5 V min): LED data stops, no damage.

### 5.4 Suspend

The load switch is off (EN pull-down) and the shifter unpowered: the LED branch adds the TPS2553's off leakage (about 1 uA) and the 100 k pull-downs on 3.3 V only when driven high. The 60 x 0.6 mA = 36 mA
quiescent of the LEDs would break the 2.5 mA suspend limit, which is why they are switched off (the board's 53 mA of sensors already breaks it, `STATUS.md` 2.5).

## 6. Noise next to 76 Hall sensors

* **The 5 V rails ride on F.Cu where they can.** F.Cu sits 0.21 mm over In1 (solid GND), so the 36 mA PWM loops of each LED return through the ground plane under the rail and never
  touch the +3V3A plane (In2) that feeds the sensors and the ADC reference. A rail on B.Cu would sit 0.21 mm over In2 and drive its return into +3V3A. The router was told to prefer F.Cu
  for `LED_5V` (`--bcu-extra 1.5`). Result: section 7 (share on B.Cu). The data nets are on whatever layer the router chose (section 7).
* **Ratiometric ADC:** the sensors' supply and the ADC reference are the same +3V3A, so common supply noise cancels in the ratio; what does not cancel is ground bounce and magnetic pickup of the sense lines.
* **PWM:** the LED drivers run at 4 kHz (SK6812 datasheet), 12 mA steps. The 4 kHz line and its harmonics fall inside the sensor filter's pass band (3.3 kHz) only at the fundamental; the 8 kHz USB-frame ripple
  is the same problem the board already has (`STATUS.md` 3, SOF alignment).
* **Data edges:** the chain data is 800 kbit/s with about 20 ns edges, a few mA of charging current per edge into 20 mm of trace, 5 V swing, 330 ohm in front. The LED's own driver re-times it at every hop, so the edges seen along the chain are the LEDs' (about 20 ns), not the MCU's.
  The 3.3 V stage (PB5 -> shifter) is short and uses a slow GPIO speed setting (firmware: set PB5 to low or medium speed). **What firmware can do if noise shows:** blank the LED update (hold the SPI quiet, LEDs keep their last frame) during the 48 us ADC scan windows:
  one frame is 1.8 ms and a scan 48 us every 125 us, so updating in the gaps would need the frame split; or run the LEDs at a lower PWM load. Needs a measurement (`bringup.md`: scope TP3 with and without LED traffic, and
  `lykboard-calib` noise with LEDs at 0 / 25 / 100 %).
* **Return currents at the cut-outs:** each cut-out is a hole in all four layers. In1 and In2 get a 3.6 x 3.2 mm hole (0.3 mm clearance); ground return currents of nearby traces detour around it. 76 holes: about 1 % of the board area. Not simulated.

## 7. Routing and check results

(filled in after the last run: see the end of this file.)

## 8. Hand assembly

* 76 LEDs and 76 caps (0603) more than the no-LED board, plus the supply and data parts. Order: solder the LEDs with hot air or a stencil while the board is bare (**upside down relative to a normal part**: the board lies bottom-up, the LED is placed lens-down
  into the cut-out with the lead faces on the pads; paste, then hot air at the usual profile; the part sits in the hole by itself). Pitch is 1.5 mm between pads, 0.68 mm gaps: bridges are the risk; inspect. Pin 1 = GND = silk dot beside the pad.
* Do a **test strip first**: three LEDs on a scrap board with the same cut-out (or the first real board, LEDs before everything else) and check the lead solder fillets, the
  light through a real Jade (window alignment, brightness, colour mixing through the cyan/transparent housing) and that the lens clears the switch. Only then solder the rest.
* About 76 LEDs: 2 to 3 hours with hot air and paste; 76 caps more with the usual hand work.
* Silk label: after the last commit run `python3 tools/relabel.py`; the label must name a real commit (`pcb/README.md`).

## 9. Cost (LCSC, 2026-12-09, from `docs/order/lcsc.csv`)

(filled in below with the generated numbers.)

## 10. Risks and what only a real board proves

1. **Upside-down lead soldering** of the SK6812MINI-E (section 2.2): unproven. Fallback: LED on the top face over a cut-out sink.
2. **RGB window depth, alignment and light output** through the Jade: only the window outline is in the drawing.
3. **Fab tolerance** on the 3.6 x 3.2 cut-out (+-0.2 mm routing) against a 3.2 x 2.8 body; ask JLC for +-0.1 mm routing or widen the cut-out by 0.2 mm (then pads move out 0.2 mm).
4. **PTC trip** with LEDs on when warm; USB 500 mA (5.2).
5. **Noise** into the sensors: unmeasured (section 6).
6. **The route** is a different one from the main board (placement, mux sites, MCU surroundings, USB path): nothing carries over from checks done on that copper.
7. Not run: JLC assembly files for the LEDs (hand-built plan), the 3D models for KiCad (the LED has none).

## 11. To revert to the no-LED board

`git checkout main -- pcb/kicad pcb/tools pcb/router cad` (or build from `main`). The LED commits only add files and extend the generators; `pcb/led-chain.json` and `docs/leds.md` can stay.
