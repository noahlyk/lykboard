# cad: 3D model of the whole keyboard and a printable case

Script-driven, reproducible from the KiCad files. PCB and plate geometry come from `pcb/kicad/*.kicad_pcb`; everything else is built from the parameter block at the top of `model.py`.

## Run

```
# once: a throwaway venv (Python 3.12; build123d has no wheels for the system 3.14)
uv venv ~/.cache/steno-cad-venv --python 3.12
VIRTUAL_ENV=~/.cache/steno-cad-venv uv pip install -r cad/requirements.txt

make cad          # = build.py (about 45 s) then check.py (about 50 s); exit 1 on a failed check
```

`build.py` also needs the system `python3` with KiCad's `pcbnew` (for `extract.py`; set `KICAD_PYTHON` to use another one) and `kicad-cli`. It only reads `pcb/`.

## Files

| Path | What |
|---|---|
| `model.py` | **parameters** (top of the file) and every part |
| `extract.py` | reads outline, holes, switch footprints, USB-C and bottom-part courtyards from KiCad (pcbnew) |
| `build.py` | one command: extract, `kicad-cli pcb export step`, build, write STEP / STL / PNG |
| `check.py` | geometry checks (below); report also in `out/check-report.txt` |
| `render.py`, `stepasm.py` | matplotlib renderer (no OpenGL), STEP assembly writer with instancing |
| `step/steno-board-assembly.step` | everything, named and coloured, switches / caps / screws as instances (5.7 MB) |
| `step/pcb.step`, `step/plate.step` | boards at their full 1.2 mm thickness (kicad-cli exports only the 1.13 / 1.10 mm dielectric, so its body face is re-extruded: same outline, arcs and holes) |
| `step/case.step`, `stl/case.stl` | one-piece tray |
| `step/case-left.step`, `step/case-right.step`, `stl/case-left.stl`, `stl/case-right.stl` | tray in two halves for smaller printers |
| `renders/` | `top`, `front-three-quarter`, `back-usb`, `back-usb-closeup`, `exploded`, `section` |
| `out/` | intermediate files (board JSON, raw KiCad STEP, `summary.json`, check report); git-ignored |

Coordinates: mm, X right, Y towards the back (USB-C side), Z up, origin at the front-left corner of the PCB, **Z 0 = PCB top face**. KiCad (x, y) maps to X = x - 40, Y = 185.645 - y.

## Stack (current parameters)

| Z (mm) | Level |
|---|---|
| +13.40 | cap top (F5, 3.8 mm) |
| +9.60 | cap skirt at rest |
| +6.00 | switch housing top |
| +3.00 | plate top |
| +1.80 | plate underside = standoff top = case wall top |
| 0.00 | PCB top |
| -1.20 | PCB bottom (bosses carry it here) |
| -5.60 | case floor top (4.4 mm gap: tallest bottom part, the USB-C at 3.31, + 1.0) |
| -7.60 | case floor bottom |
| -9.60 | rubber feet |

Overall 23.0 mm with feet (21.0 without). Case 263.8 x 152.5 x 9.4 mm, about 122 cm3 of plastic.

## Design

- **Case**: filleted rectangle round the board (`CASE_MARGIN` 0.5, `CASE_WALL` 3.0, `CASE_CORNER_R` 6). The cavity follows the board outline + margin, so everything the outline leaves out (the front corners, the pockets beside the thumb pairs, the V between the middle thumbs) is solid up to the wall top. The walls stop at the plate underside; the plate (same outline as the PCB) sits inside the walls on the standoffs, its 1.2 mm edge above the wall top.
- **Screws**: top M2 low button head (ISO 7380) through the plate into the standoff; bottom M2 from **under the case floor** (counterbored) through boss and PCB into the same standoff, so it also holds the case. Without a case the bottom screw is a short one under the PCB.
- **Bosses**: 6 mm round, from the floor to the PCB bottom. The nearest bottom part is 3.77 mm from any hole centre (R36), so no boss needs a neck (the code adds a narrow neck automatically if a part comes closer).
- **USB-C opening**: 12.5 x 7.0 mm, R 3, centred on the connector (X and Z from the PCB footprint); the receptacle mouth sits 0.99 mm behind the outer wall face.
- **Split**: plane at board centre + `SPLIT_X_OFFSET` (-16 mm). The centre line itself cuts the USB-C opening and the bosses of H4 / H13 in half; -16 keeps the joint 2.8 mm from the nearest boss and 1.6 mm from the opening. Halves 123.9 x 152.5 and 147.7 x 152.5 mm (fit a 180 x 180 bed). Alignment: a lap joint (`SPLIT_LAP` 8 mm): the left half's lower floor half and outer wall halves reach under / outside the right half, with `SPLIT_FIT_GAP` 0.15. Glue the lap; the PCB screws then hold both halves.

## Parameters to change when samples arrive

All in `model.py`. The ones marked UNVERIFIED there are placeholders:

| Parameter | Now | Source / status |
|---|---|---|
| `SW_TOP_W`, `SW_ABOVE_PLATE`, `SW_BOTTOM_W`, `SW_BELOW_PLATE_TOP`, `SW_CAP_SEAT`, `SW_STEM_*`, `SW_PEG_*` | 15.0, 3.0, 13.8, 3.0, 3.6, MX cross, 1.5 x 2.6 | **UNVERIFIED**: Gateron KS-33 stand-ins (12.2 mm total, Ergonaut), no Jade drawing exists |
| `STANDOFF_HEIGHT` | 1.8 = `SW_BELOW_PLATE_TOP` - `PLATE_T` | **must equal the real switch**: PCB top to plate underside. `check.py` fails if it does not match the switch numbers. Measure the Jade (plate top to its foot) and set both |
| `SW_TRAVEL` | 3.5 | Gateron product page (research.md) |
| `CAP_W`, `CAP_H` | 18.29, 3.8 | SP Keyboards F5 listing; corner radius, wall, socket **UNVERIFIED** |
| `PART_HEIGHT["USB_C_Receptacle_GCT_USB4085"]` | 3.31 | **UNVERIFIED** (GCT drawing not read); it sets the floor gap |
| other `PART_HEIGHT` | datasheet maxima | plan view = KiCad courtyard (conservative) |
| `FOOT_D`, `FOOT_H` | 10 x 2 | **UNVERIFIED**, any adhesive bumper |
| `CASE_*`, `BOSS_*`, `USB_CUTOUT_*`, `SPLIT_*` | see file | design choices |

Not modelled: USB-C through-hole tails on the top side (expected well under the 1.8 mm standoff gap, unverified), switch clips, cap legends, the J2 SWD header (DNP; a fitted 1.27 mm header is about 4 mm tall, too close to the 4.4 mm floor gap: flash through the pads or pogo pins).

## Checks (`check.py`, last run)

All passed, 1 warning:

- PCB and plate outline = Edge.Cuts (error 3e-12 mm); 189 round PCB holes match the KiCad pads one to one (+4 USB-C slots); 16 plate holes on the 16 PCB holes; 76 plate cut-outs on the 76 switches; switches match `pcb/layout.json` (0.0000 mm, 0.0000 deg).
- Standoff height = switch geometry (placeholders, 0.00 mm).
- Case walls 0.500 mm from the PCB and the plate.
- No overlaps between 671 parts (1124 touching pairs intersected); only the intended screw-in-standoff thread fits (0.9 mm3 each).
- Caps and stems moved down by the 3.5 mm travel touch nothing; caps clear the housing by 0.10 mm at bottom-out (placeholder numbers, the F5/Jade question in `docs/keycaps.md`).
- Cap gap min 1.000 mm (>= 0.99), including the four 20 degree thumb keys.
- USB-C opening centred on the connector (dX 0.0000 mm, from the shell pins), probes inside empty, wall solid either side; connector body 1.09 mm from the case.
- 16 boss holes on the KiCad holes (0.0000 mm).
- Bottom parts: lowest Z -4.51, floor top -5.60, 1.09 mm air.
- Split: halves do not overlap, volumes add up (55.9 + 66.1 cm3; 0.25 cm3 removed by the fit gap), no boss cut.
- Case, left and right half: valid solids, STL closed (every edge shared by two triangles).
- **WARN screws**: with the 1.8 mm placeholder standoff the two screws share 1.8 mm of thread: 0.8 mm each (2 threads), lengths M2x2.0 top and M2x7.1 bottom (a stock M2x6 bottom screw would engage 0 mm; M2x8 would hit the top screw; stock lengths not checked against a supplier). Too weak as it stands. Once the real switch height is known: either the standoff is tall enough (about 3 mm or more), or use one M2 through-bolt from the top (plate, plain spacer, PCB, boss) into a heat-set insert or nut in the case floor.
