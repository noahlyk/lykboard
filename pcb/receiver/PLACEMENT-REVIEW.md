# Receiver v3: placement for review (not routed)

Branch `wireless-receiver-v3`. Nothing is routed, no gerbers regenerated (`fab/` is still the E73 v2 pack and is stale). Routing starts after your yes.

![top 3D](../../docs/img/receiver-v3-3d-top.png)
![bottom 3D](../../docs/img/receiver-v3-3d-bottom.png)
![side](../../docs/img/receiver-v3-3d-side.png)
![top 2D with ratsnest-free courtyards](../../docs/img/receiver-v3-2d-top.png)
![bottom 2D (mirrored)](../../docs/img/receiver-v3-2d-bottom.png)
Old board for scale: `docs/img/receiver-v2-3d-top.png`.

## Size

| | v2 (E73) | v3 (BC840M) |
|---|---|---|
| Board | 14.6 x 30.6 x 0.8 (447 mm2) | **11.4 x 17.35 x 0.8 (198 mm2)** |
| Module | 13 x 18, antenna on the board | 7.0 x 12.02, antenna block hangs 5.5 mm past the board end |
| Shell (estimate, not built) | 16.9 x 6.0 x 45.15 | **13.6 x 4.9 x 37.5** |
| Case pocket (estimate, not edited) | 17.1 x 6.15 x 45.3 | 13.8 x 5.05 x 37.7 |

Plug unchanged (HRO TYPE-C-31-G-03, no shorter usable plug found: see docs/wireless.md section 7, "Board v3 shrink study").

## Parts (LCSC, read 2026-12-15 by `tools/parts.py`)

Per dongle about **$12.03** (v2 about $9.2): module $10.63 (+$2.85). Full list `parts.csv`. U1 BC840M C5447804 is **0 stock at LCSC**; Mouser showed 2,203 on a search page (price not captured). Changed to 0402: C1 C52923, C2, C3/C5 C23733, C4 C1525, R1 C25905, R2/R3 C25092, R4 C11702 (all stocked). Kept: AP2112K C51118, USBLC6 C7519, FB1 C160973, D2 C82044, SW1 C720477, D1 C2286, J1 C840338.

## Verified (run) and only read

| Item | Status |
|---|---|
| `tools/check.py` placement mode | run: 0 DRC violations, 0 footprint errors, 30 unconnected (the ratsnest, expected), courtyards clean, pad gaps >= 0.2 (smallest about 0.37), models inside their datasheet envelope, antenna block hang 5.5 |
| kicad-cli DRC `--severity-all --refill-zones` | run, as above. Two real findings fixed on the way: S1 ears too close to the corner arcs (plug-end corners now square), starved thermal on S1 (solid connection) |
| 3D models | HRO plug and BC840M rebuilt from the drawings with build123d (`tools/models.py`); bounding boxes match the drawings (10.10 ears, 13.55 tip to tail, sunk 0.95, 2.40 high). Rendered and looked at. EasyEDA / LCSC 3D download was blocked (Cloudflare), so no maker model. **BC840M can height and layout are estimates** (the datasheet gives outline, pad grid, 1.5 mm height only) |
| Library models (caps, SOT-23s, SOD-523, LED, TS-1088) | looked at in the render: seated, right way up. Pin-1 / polarity of D1 and D2 not checked against the real parts |
| Old shell script | run: it fails on the new board (plug model reaches under the edge; the old saddle also hits the real plug housing: the old block model was 0.55 mm too low). Not updated, change list in docs/wireless.md |
| Not run | `fab.py` (would write gerbers), `walls.py` (shell unchanged), RF, certification, print fit |

## Open choices for you

1. **BC840M footprint orientation (must confirm before any fab).** I used Fanstel's "top view" drawing as the plan view without mirroring. If it is a view through the module from its top, a real footprint is the same; if it is a bottom view, every pad is mirrored. Check against Fanstel's EV-BC840M Gerber or their library part. Cheapest check: one blank board and a module, or the Gerber.
2. Pad size 0.3 round (as the module; leaves 0.5 between pads so one 0.2 track passes) vs 0.4 (stronger joint, no track between).
3. Module near the left edge (0.26 mm to the edge, antenna block centered 0.44 left): keeps the right strip for the button. Alternative: centre it and move the button to the plug band.
4. Button SW1 is 2.0 tall and sets the shell thickness (4.9); a 1.5 mm button gives about 4.4.
5. LED 0603 vs 0402 (stock not checked); LDO AP2112K vs TLV75533 X2SON (2 mm shorter, harder soldering).
6. Board width 11.4 (ears 10.1 plus the 3 mm button column); 11.1 is the minimum for the ears alone.
7. Which module to order: HJ-840 ($8, 34 at LCSC) has no certificate I can point to and an unlabeled land pattern; ISP1807 $12, not stocked.
