# Per-key RGB LEDs (experimental branch `leds-pcb`)

Status: experimental. Nothing is ordered or built; everything below is read from datasheets and drawings or measured on the board files
by scripts. "Proven" means a script run on this branch; "assumed" means not proven. To get the no-LED board back: `git checkout main`
(or `leds-experimental`'s parent) and use `pcb/kicad/` from there; the LED work is additive (section 10).

## 0. For firmware (read this first)

| | |
|---|---|
| Data pin | **PB5 = SPI1_MOSI, LQFP-100 pin 91**, net `LED_DATA3V3`, through a 74AHCT1G125 to 5 V and 330 ohm into the first LED. SPI1 TX DMA: DMA2 stream 3 or 5 (the ADCs use 0, 2, 4). `pins.rs` is unchanged: PB5 was free. |
| Enable | **PB8 = pin 95** (the firmware agent's choice, free), net `LED_EN`, 100 k pull-down on the board: LEDs are off at reset and while the pin is not driven high. High = 5 V on. |
| Fault | PB7 = pin 93, net `LED_FAULT`, open drain, active low, no external pull-up (enable the internal one). The firmware does not read it; it is wired anyway. |
| Chain | `pcb/led-chain.json`, 60 entries `{index, key, ref, key_number, x, y}`, index 0 = nearest the shifter (T1). **16 of the 76 keys have no LED** (section 2.3): treat them as "no LED". Unchanged since commit `be1aba6`. |
| LED | SK6812MINI-E-012: 12 mA per colour (36 mA white), 0.6 mA quiescent, 800 kbit/s, 24 bit per LED, 60 LEDs = 1440 bits = 1.8 ms per frame plus 80 us reset. VIH is 0.65 x VDD, so the shifter is required. |
| Current | the load switch limits at 314 / 352 / 397 mA (min / nominal / max). Full white on all 60 would ask for 2.2 A: the switch clamps and the rail sags (see 5.3). Keep the firmware cap (250 mA). |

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
window (the way Gateron's own LED window is meant to be used) would put 60 parts on the top face and break "only switches and standoff holes on
the top" and the plate/PCB stack; it is the fallback if the upside-down lead soldering fails (same part, same cut-out, pads on the top face instead).

**Assumed, not proven:** that the leads' *upper* faces (the faces away from the part's normal solder side) take solder. Leadframes are normally
plated all round, the datasheet shows flat leads, and the pads are 1.3 mm long so a fillet forms on the lead's end and side, but only a real sample proves it.
Test it first (section 8).

### 2.3 Keys without an LED (measured on the routed board)

16 keys have something fixed in their window area (cut-out 3.6 x 3.2 mm, pads out to 3.4 mm, with margins), found with the real geometry on the committed board
and asserted by `generate.py` from the placed parts:

| Keys | Why |
|---|---|
| R1C7 | the only switch not turned 180 degrees besides the thumbs and it sits in front of the USB-C: its window is on J1's contact pads |
| R1C4 R1C9 R1C12 R2C2 R2C6 R3C11 R4C8 R5C2 R5C5 R5C11 | the ten SN74LV4051A muxes U201 to U210 sit in the band under those keys |
| T2 T3 | the STM32 (U300) and its decoupling caps C310 C315 C319 C320 C321 |
| T4 | J400 (unfitted dev-board pad row) |
| R5C7 R6C10 | C316, TP11, TP12 and TP17, TP18 (test pads) |

Moving the muxes (and the test pads) would free all but the T keys and R1C7, but each mux carries 12 nets and the board is routed: that is a
re-route, not a delta. Not done. The lit keys are 60 of 76.

## 3. The circuit

```
VBUS -(C500 100n)- U500 TPS2553DBV IN ... OUT = LED_5V -(C501 47 u)-+- C502 100n + U501 VCC
                   EN <- LED_EN (PB8), R501 100k to GND            +- 60 x [LED VDD + its 100 nF C6xx]
                   ILIM - R500 75k - GND, FAULT -> LED_FAULT (PB7)
PB5 -(R503 100k to GND)- U501 74AHCT1G125 A, /OE = GND, Y -(R504 330)- LED_DIN0 -> LED T1 DIN ... DOUT -> DIN ... (60 LEDs)
```

* **Load switch** TPS2553DBVR (TI SLVS841E, LCSC C55266, $0.54, in stock 18.4 k): 85 mohm, 2.5 .. 6.5 V, soft start (rise 0.2 .. 1.5 ms, 1 uF / 100 ohm), current limit
  `IOS = 23950 / RILIM^0.977` mA nominal (max `22980 / R^0.94`, min `25230 / R^1.016`, R in kohm): **R500 = 75 k gives 314 / 352 / 397 mA**,
  reverse-voltage block, thermal shutdown, FAULT open drain. Chosen over the TPS22810 (no current limit) and the SY6280 (fixed 2 A) because the limit is what
  makes a software or hardware fault harmless to the rest of the board.
* **Level shifter** SN74AHCT1G125DBVR (C7484, $0.126, 25 k): VIH 2 V, powered from the switched rail so it draws nothing when the LEDs are off; /OE tied low; 100 k
  pull-down on A so the chain input is low when PB5 floats (reset, analog mode). **Firmware: keep PB5 low while PB8 is low** (a high input into an unpowered 74AHCT leaks through its input diode).
* **330 ohm** R504 after the shifter: damps the edge into the 20+ mm first hop (about 10 pF: 3 ns, negligible against the 1.25 us bit).
* **Reservoir** C501 47 uF X5R 10 V 1206 (C96123, basic): 25 .. 30 uF left at 5 V DC bias (typical, not checked against the curve), against the inrush of 47 uF + 60 x 0.1 uF = 53 uF at the limit
  0.31 A: 5 V in about 1 ms.
* **Decoupling: one 100 nF 0603 per LED** (C601 .. C676, numbered like the key). Why not fewer: the per-LED current steps (36 mA, edges of 18 / 22 ns per the SK6812
  datasheet) are small, and a shared 19 mm trunk (about 10 nH) would only give tens of millivolts, far inside the 0.65 VDD data margin, so electrically a cap per
  4 LEDs would work. The cap per LED is for the **noise** argument (section 6): it keeps the pulse loop to a few mm instead of a rail length. Cost: 60 x 0.002 USD; room: there is.
  The caps sit beside each LED's VDD pad on its own row (59 of 60) or beyond it (1).

## 4. The board

* Parts (all bottom): 60 LEDs, 60 caps, U500, U501, C500, C501, C502, R500, R501, R503, R504, TP19 (LED_5V), TP20 (LED data after the 330). 540 parts, was 409.
* Footprint `LED_SK6812MINI-E_ThroughBoard` (generated, `steno_fp.pretty`): four 1.3 x 0.82 pads at x = +-2.75, y = +-0.75, **the cut-out (Edge.Cuts, 3.6 x 3.2 mm, corner R 0.5)
  inside the footprint**, a silk dot at pad 1 (GND). 0.30 mm from every pad to the cut-out edge, 0.30 mm to any other copper (`check_leds.py`).
  JLC routes slots with a 0.8 mm tool at +-0.2 mm: the body 3.2 x 2.8 sits 0.2 / 0.2 mm in the cut-out with the tolerance used up: **ask the fab to confirm the routing tolerance** (section 9).
* The 4 pads per LED: GND and the cap's GND get a via each (into the In1 ground plane), VDD joins its cap by a short track, DIN/DOUT chain through `LED_LINK<i>` nets.
  The LED is turned 0 or 180 degrees so DIN faces the previous LED and DOUT the next (`generate.py` chooses by distance).
* Placement is a **delta**, not a regenerate: `pcb/tools/route_leds.sh` (generate, `add_parts.py`, `led_delta.py`: site copper and rip-up where a cut-out
  touches copper, `qfn_fanout.py` for the three MCU pins, the Rust router in locked stages, the same clean-up as `route_delta.sh`). The router got two options: `--bcu-extra`
  (penalty on B.Cu, used for the 5 V rails) and `--connect-limit`; `export_board.py` now writes board cut-outs as obstacles. Routed result and DRC: section 7.
* Supply/shifter parts sit in free B.Cu spots measured on the routed board (`placement.json` "leds").

## 5. Power

### 5.1 What the board looks like today (from `pcb/README.md` 5.4)

VBUS_RAW -> PTC F1 (0.75 A hold) -> VBUS (TVS D300 SMF5.0A, 1 + 4.7 uF) -> U301 3.3 V LDO and the brain LDO U402. Typical load 229 mA (333 mA planning; 330 / 530 mA with the brain). The LEDs
branch from VBUS after the PTC and the TVS, so the TVS protects the TPS2553 (abs max 7 V on IN).

### 5.2 Budget

LED supply: 250 mA firmware cap (about 7 LEDs at full white, or all 60 at about 20 %), 352 mA hard limit (397 mA worst case). Total VBUS: 330 + 250 = 580 mA typical,
530 + 397 = 930 mA worst. **This is above the 500 mA of USB 2.0** and above the PTC's hold current when warm (the Bourns MF-NSMF075-2 holds 0.75 A at 23 C
and about 0.5 A at 60 C, from its derating curve, not measured): a hot PTC can trip with the LEDs on. Not changed here. If bring-up shows it: swap F1 for a 1.1 A part of the
same 1206 footprint (MF-NSMF110-2 class, check 6 V rating and stock) or lower the firmware cap. Everything above the 500 mA is a host-port question: see `docs/bringup.md` B2 (measure).

### 5.3 What happens at the worst case

All LEDs asked at full white (2.2 A): the TPS2553 goes into constant-current at 314 .. 397 mA, the LED rail sags (LEDs dim, data may glitch below 3.7 V),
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
* **Return currents at the cut-outs:** each cut-out is a hole in all four layers. In1 and In2 get a 3.6 x 3.2 mm hole (0.3 mm clearance); ground return currents of nearby traces detour around it. 60 holes: about 0.8 % of the board area. Not simulated.

## 7. Routing and check results

(filled in after the last run: see the end of this file.)

## 8. Hand assembly

* 60 LEDs and 60 caps (0603) more than the no-LED board; 14 more parts. Order: solder the LEDs with hot air or a stencil while the board is bare (**upside down relative to a normal part**: the board lies bottom-up, the LED is placed lens-down
  into the cut-out with the lead faces on the pads; paste, then hot air at the usual profile; the part sits in the hole by itself). Pitch is 1.5 mm between pads, 0.68 mm gaps: bridges are the risk; inspect. Pin 1 = GND = silk dot beside the pad.
* Do a **test strip first**: three LEDs on a scrap board with the same cut-out (or the first real board, LEDs before everything else) and check the lead solder fillets, the
  light through a real Jade (window alignment, brightness, colour mixing through the cyan/transparent housing) and that the lens clears the switch. Only then solder the rest.
* About 60 LEDs: 1 to 2 hours with hot air and paste; 76 caps more with the usual hand work.
* Silk label: after the last commit run `python3 tools/relabel.py`; the label must name a real commit (`pcb/README.md`).

## 9. Cost (LCSC, 2026-12-09, from `docs/order/lcsc.csv`)

(filled in below with the generated numbers.)

## 10. Risks and what only a real board proves

1. **Upside-down lead soldering** of the SK6812MINI-E (section 2.2): unproven. Fallback: LED on the top face over a cut-out sink.
2. **RGB window depth, alignment and light output** through the Jade: only the window outline is in the drawing.
3. **Fab tolerance** on the 3.6 x 3.2 cut-out (+-0.2 mm routing) against a 3.2 x 2.8 body; ask JLC for +-0.1 mm routing or widen the cut-out by 0.2 mm (then pads move out 0.2 mm).
4. **PTC trip** with LEDs on when warm; USB 500 mA (5.2).
5. **Noise** into the sensors: unmeasured (section 6).
6. **16 keys without LED.**
7. Not run: JLC assembly files for the LEDs (hand-built plan), the 3D models for KiCad (the LED has none).

## 11. To revert to the no-LED board

`git checkout main -- pcb/kicad pcb/tools pcb/router cad` (or build from `main`). The LED commits only add files and extend the generators; `pcb/led-chain.json` and `docs/leds.md` can stay.
