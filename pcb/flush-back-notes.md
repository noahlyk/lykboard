# Flush back edge: measurements and conclusions (2026-11-27)

**Status: applied** to the generator and router at the 19.29 mm pitch (strip 13.74 mm, routed; BUILD-REPORT "Phase 4e"). The text below is the 18 mm investigation; `flush-back.patch` is history (its constants are for 18 mm).

Context: board at commit 10a5312 / cf015b0 (18.0 mm pitch, 2 layers, back strip `BACK_DEPTH` 15.74 mm). Goal was a back
edge close to the key area. Work stopped when the pitch changed. The tool changes are kept as an untracked
patch `flush-back.patch` (git diff of `tools/generate.py` and `tools/route.py`); the tracked files were restored to the
last commit. Nothing was routed with Freerouting. All numbers below were measured with pcbnew on the generated boards.
Coordinates: key-area mm, y = 0 is the top line of the key area, negative y is the back strip.

## Result reached (scripted copper only)

- `BACK_DEPTH` 15.74 -> **13.74 mm** (board 237.0 x 135.5 mm), `MCU_PROTRUDE` 3.0 -> 5.0.
- Generated board: 0 courtyard overlaps, silk 410 texts, 0 missing.
- Scripted copper (`route.py --scripted-only`) DRC with `--refill-zones`: 0 clearance, 0 shorts, 26 unconnected. These
  are left for Freerouting, against 24 on the old board.
- **Not done:** Freerouting, check_usb, ERC, plate, renders.

## What sets the back depth (the floor)

`BACK_DEPTH = MCU courtyard (18.14, LQFP-100 with 0.3 mm toes) + MCU_BACK_GAP 0.6 - MCU_PROTRUDE`.

- **The MCU is the limit.** Every other strip item fits in about 13 mm.
- **The MCU must stay next to the centred USB-C.** The USB HS pair has to stay short.
- **There is no 18 mm free square near the back in the key grid.** The MCU can only stick forward into the band in front
  of the strip:
  - Row-1 sensor courtyards start at y 7.26. Their pads start at 7.75 (sensor at key centre +-0.95, 0.6 mm pads).
  - So the absolute floor on any layer count is about 18.74 - 7.2 = **11.5 mm**. This only works if no sense line passes
    in front of the MCU.
- **The lane bundles block the MCU from going that far forward.** Each column's sense lanes run in the web left of the
  column, at local x -7.4 to -9.65. The gap between two bundles is only about 15.75 mm, at any pitch:
  - The gap is pitch - 2.25 mm. At 19.29 mm pitch it is about 17.0 mm, still less than 18.14.
  - So the MCU always covers one column's lanes (column 9 at x 143.8-145.6). That column's lines must pass between the
    MCU front and the row-1 sensors.
  - Column 9 has 5 lines at 0.35 mm pitch. This gives P max of about 5.0-5.6 on 2 layers.
- **On 4 layers** the band river could use an inner layer. P can then reach about 7.2, so the floor is about 11.5 mm,
  2.2 mm better than 2 layers. That is not material, and 4-layer cost was not checked. Recommendation: stay on 2 layers.
- **Getting to 6-8 mm would need the MCU away from the USB-C.** The only places it fits are the thumb pockets, which
  have free squares of 19 x 19 and 21 x 21 mm. The USB HS pair would then be about 110-135 mm long and run through the
  key area, which has no coplanar ground channel there. This was rejected.
- **The USB-C (GCT USB4085) alone needs about 5-7 mm:**
  - Its through-hole pads reach 6.45 mm from the edge.
  - Its bottom courtyard reaches 7.21 mm from the edge.
- Optional extra saving: `MCU_TOE_EXTRA` 0.3 -> 0 saves 0.6 mm. It was not used, for hand soldering.

## Free space measured (18 mm pitch; add 1.05 mm per pitch step where the value scales with the pitch)

| Space | Size | Notes |
|---|---|---|
| Band in front of the strip | y 0 to 7.26 | Row-1 sensor courtyard. Carries the river (one jog per sense line). |
| River levels | 0.6 + 0.35 i | Extending `LANE_TOP`/`BAND_Y1` to 7.3 gives levels up to 7.25, with 0.4 mm to the sensor pads. That is 20 levels; the old board used 19. |
| Per column, between rows | about 9.4 x 10.5 mm | Between the lanes (local x -7.4) and the +3V3A trunk (+3.0), from the passives row (local y 5.9) to the next sensor (local y 16.4). Fits a SOIC-16, not the MCU. |
| Web channel | local x 5.8-8.35, 2.55 mm | Between the switch peg (+5, 0, r 0.8) and the next column's lanes. Peg holes are still a placeholder (M1). |
| Gaps in the mux row (left) | x 13.9-20.8, 32.4-41.8, 53.4-65.6 (H1 standoff at 59) | Used for TP4 and TP11. |
| Gaps in the mux row (right) | x 181.7-193.0 (J2), 204.4-212.3 (H2) | |

## Changes that made 13.74 mm work (all in `flush-back.patch`)

1. **MCU 2 mm further into the band (P = 5.0).** Column 9's lines become "two-jog" lines (`route.py` 3b):
   - First leg: at levels from 5.15 up (MCU front pads end at 4.705), east past C322.
   - Turn: at XT0 = C322 pad edge + 0.6, nested 0.4 mm apart.
   - Second leg: a normal river level, about 3.05-4.45.
   - Without the second jog, column 10's lines would need levels south of column 9's, and there are not enough levels.
   - River `ymin` per line now comes from obstacles: B.Cu pads reaching into the band, plus the VDDA via, with 0.17 mm
     clearance. This replaces the fixed y >= 3.0 rule.
   - The river takes a per-line source y (`ys`).
2. **Column 7/8 nest.** The MCU west column moved forward with the MCU, and C312's pad bottom is now at 2.905, so
   column 8 lines need y >= 3.4. Column 7 then needs levels up to 7.25, which is why `LANE_TOP` = `BAND_Y1` = 7.3.
   - C312 was turned 180 degrees. Its +3V3 pad is now east, so the +3V3 spine to pin 50 (y 3.33) stays clear of the
     column 8 lanes. Before this, a short was found.
3. **Strip behind the muxes freed for the power row:**
   - The F.Cu +3V3A rail moved from behind the muxes (y -10.55) to y -6.0. That is between the COM vias and lines
     (front) and the S0 line (pin 11).
   - Mux 100 nF is turned to rot 270 (+3V3A pad front), at `MUX_CAP_DY` -3.55. Its rail via is at (pad x + 0.1, -6.45).
   - Spare-pin GND via moved to (mx + 3.95, -5.2).
   - The left selects now turn into the band east of the rail end (`SEL_TURN0` = mux 5 cap via + 0.7).
   - Standoffs H1 and H2 moved to y -3.6, clear of the rail.
4. **+3V3 corridor** (F.Cu, y -10.45) runs behind the S2 line. It passes between the USB-C shell legs (gap -11.15 to
   -9.82) and starts from a via right behind LDO pin 2. The LDO centre is at y -5.8.
5. **Power row** at 2.0 mm from the back edge, with courtyards 0.18 mm behind the mux row:
   - The PTC changed from 1812 to **1206 MF-NSMF050-2** (LCSC C75464, 49k in stock, $0.05, same 0.5 A hold / 1 A trip).
     The 1812 is 4 mm tall.
   - Parts are spaced about 1.3 mm apart so their silk references fit between them.
   - VBUS and +3V3 test pads moved to the gap between the LDO and mux 3.
   - VBUS_RAW runs on B.Cu between the shell legs at `LEG_Y`, then down to F1.
6. **BOOT0/NRST:**
   - The BOOT0 F.Cu run is at the via y (-10.3). The old -12 would sit on the right S2 line after the shift.
   - BOOT0_PAD runs on B.Cu at y -10.6 behind the right muxes.
   - PP1, PP2 and J2 sit behind the right muxes, at 1.95 / 2.2 mm from the edge.
   - The NRST F.Cu run moves with the MCU to y -3.57. It keeps 0.17 mm to the right COM vias, which is the tightest
     point.
7. **MCU-relative constants in route.py** are now offset by `DYM` (MCU shift), and edge-relative ones by `DYB`. This
   covers `VIA_Y`, fan start, `rv_y`, `SPINE_Y`, the +3V3 mesh points, the C322 hop and `VDDA_V`.
   - `BUS_Y0` = 0.6 + DYM keeps the F.Cu bus in the same place relative to the MCU. The VSS 49 via needs this.
   - `P3A_Y` moved 4.6 -> 6.9.
   - C316 (VCAP1) is horizontal right in front of pin 48. TP10 sits in front of pin 40.
   - VSS 10 via goes inside the +3V3 loop (pins 6/11).
   - The strip GND-via search threshold moved from y <= 4 to y <= 7.
8. **Silk:**
   - A big part's label keepout is now its courtyard less 0.4 mm.
   - A fine fallback search was added for rotated references beside crowded parts.
   - TP12 (GND) moved in front of the connector, south of the USB pair (124.0, 1.5).
   - The board label is placed relative to BY.

Pitfalls found:

- `kxy(p.GetBoundingBox().GetOrigin())` returns garbage, because the SWIG temporary box dies. Hold the box in a
  variable first.
- `GetCourtyard()` on a footprint loaded from file can be empty. Use the pad extents instead.

Cost of the change:

- LDO thermal vias dropped from 26 to 17, and the F.Cu heat island got 0.5 mm shorter, because the rail crosses the LDO
  island. Estimate: +1-2 C, not measured.
- The F.Cu GND under the band is cut a bit more, by the rail at y -6 across the mux row.

## Advice for a wider pitch (written before the 19.29 mm pitch was chosen)

- **Same limit at the new pitch.** The MCU is 18.14 mm square and the gap between lane bundles is about 16.8 mm, so the
  floor is still about 11.5 mm (any layer count) and about 13.7 mm on 2 layers.
- **The patch's ideas carry over; its constants do not.** Re-apply the ideas, not the hard numbers:
  - two-jog lines in front of the MCU
  - rail moved forward
  - corridor behind S2
  - power row behind the muxes with the 1206 PTC
  - obstacle-based river `ymin`
- **Gain at the new pitch:** the wider pitch adds about 1 mm of band per column web, but not depth in front of row 1.
  Expect about -2 mm (15.74 -> about 13.7).
