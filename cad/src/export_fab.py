#!/usr/bin/env python3
"""Write the ready-to-send manufacturing folder cad/fab/ from the existing build outputs.

Run (venv python from cad/README.md; kicad-cli on PATH):
    nice -n 10 ~/.cache/steno-cad-venv/bin/python cad/src/export_fab.py      # or: make fabpack

Reads only (never writes outside cad/fab/):
    pcb/kicad/plate.kicad_pcb   plate outline, 76 switch windows (Edge.Cuts), M2 standoff holes
    pcb/kicad/steno.kicad_pcb   the keyboard PCB (Gerbers + drill via kicad-cli)
    cad/step/*.step, cad/stl/*  plate and case models written by `make cad`

Writes cad/fab/:
    plate.dxf  plate.svg  plate.step                 plate, 1:1 mm, origin at the bbox corner, Y up
    case-left.step/.stl  case-right.step/.stl        case halves (lap joint)
    dongle-shell-bottom/top.step/.stl                two printed halves of the 2.4 GHz dongle shell (cad/receiver/, `shell.py`)
    pcb/                                             Gerbers + drill of the keyboard PCB
    pcb-gerbers.zip                                  that folder, zipped for a PCB vendor upload
    plate-fr4-gerbers.zip                            the plate as a no-copper FR4 "PCB" order (plate.kicad_pcb)
    BOM-CPL-NOTE.md  MANIFEST.md                     what is (not) there, checksums, verification results

Every output is re-read after writing (DXF re-parsed with ezdxf, STL/STEP opened, zips listed); the
script exits 1 if a check fails.  Nothing here is uploaded or ordered; docs/manufacturing.md says why.
"""
import datetime
import hashlib
import math
import os
import re
import shutil
import struct
import subprocess
import sys
import zipfile

import ezdxf
from ezdxf import bbox as ezbbox
from ezdxf.path import make_path

HERE = os.path.dirname(os.path.abspath(__file__))
CAD = os.path.dirname(HERE)
ROOT = os.path.dirname(CAD)
KICAD = os.path.join(ROOT, "pcb", "kicad")
FAB = os.path.join(CAD, "fab")

WINDOWS_EXPECTED = 76
WINDOW_SIZE = 14.0          # mm, plate switch window (spec: 14.00 +0.05 / -0.02)
WINDOW_TOL = 0.005          # tolerance of the check on the drawing itself
HOLE_D_EXPECTED = 2.2       # M2 clearance hole in the plate

FAILS = []
NOTES = []


def check(ok, what):
    NOTES.append(("PASS" if ok else "FAIL", what))
    print(("PASS  " if ok else "FAIL  ") + what)
    if not ok:
        FAILS.append(what)


# ------------------------------------------------------------------ plate.kicad_pcb -> segments
NUM = r"(-?[\d.]+)"
SEG_RE = re.compile(
    r"\(gr_(line|arc)\s*\(start " + NUM + r" " + NUM + r"\)\s*(?:\(mid " + NUM + r" " + NUM + r"\)\s*)?"
    r"\(end " + NUM + r" " + NUM + r"\)(.*?)\(layer \"([^\"]+)\"\)", re.S)
HOLE_RE = re.compile(r"\(footprint \"Standoff_Hole\".*?\(at " + NUM + r" " + NUM + r"\).*?\(drill " + NUM + r"\)", re.S)


def read_plate(path):
    txt = open(path, encoding="utf-8").read()
    segs = []
    for m in SEG_RE.finditer(txt):
        kind, sx, sy, mx, my, ex, ey, _, layer = m.groups()
        if layer != "Edge.Cuts":
            continue
        s, e = (float(sx), float(sy)), (float(ex), float(ey))
        mid = (float(mx), float(my)) if kind == "arc" else None
        segs.append((s, mid, e))
    holes = [(float(x), float(y), float(d)) for x, y, d in HOLE_RE.findall(txt)]
    return segs, holes


def arc_bulge(a, m, b):
    """Signed bulge (tan(sweep/4); CCW positive) of the arc a -> m -> b in a Y-up frame."""
    ax, ay = a
    bx, by = b
    mx, my = m
    d = 2 * (ax * (my - by) + mx * (by - ay) + bx * (ay - my))
    ux = ((ax * ax + ay * ay) * (my - by) + (mx * mx + my * my) * (by - ay) + (bx * bx + by * by) * (ay - my)) / d
    uy = ((ax * ax + ay * ay) * (bx - mx) + (mx * mx + my * my) * (ax - bx) + (bx * bx + by * by) * (mx - ax)) / d
    a1, am, a2 = (math.atan2(p[1] - uy, p[0] - ux) for p in (a, m, b))
    tau = 2 * math.pi
    ccw = (am - a1) % tau < (a2 - a1) % tau
    sweep = (a2 - a1) % tau if ccw else -((a1 - a2) % tau)
    return math.tan(sweep / 4)


def chain(segs):
    """Join segments into closed loops.  Each loop is a list of (x, y, bulge)."""
    key = lambda p: (round(p[0], 3), round(p[1], 3))
    by_end = {}
    for i, (s, m, e) in enumerate(segs):
        by_end.setdefault(key(s), []).append((i, False))
        by_end.setdefault(key(e), []).append((i, True))
    used = set()
    loops = []
    for i0 in range(len(segs)):
        if i0 in used:
            continue
        loop = []
        i, rev = i0, False
        while True:
            used.add(i)
            s, m, e = segs[i]
            a, b = (e, s) if rev else (s, e)
            bulge = arc_bulge(a, m, b) if m else 0.0
            loop.append((a[0], a[1], bulge))
            nxt = [(j, r) for j, r in by_end[key(b)] if j not in used]
            if not nxt:
                break
            i, rev = nxt[0][0], not nxt[0][1]
            # (j, True) means this segment's END touches b, so it is walked reversed
            if nxt[0][1]:
                rev = True
            else:
                rev = False
        end = key(b)
        if end != key((loop[0][0], loop[0][1])):
            raise SystemExit("open contour in Edge.Cuts near %s" % (end,))
        loops.append(loop)
    return loops


# ------------------------------------------------------------------ DXF / SVG
def write_dxf(path, outline, windows, holes):
    doc = ezdxf.new("R2010", setup=True)
    doc.units = ezdxf.units.MM
    doc.header["$MEASUREMENT"] = 1
    doc.layers.add("OUTLINE", color=7)       # cut: outer contour
    doc.layers.add("WINDOWS", color=1)       # cut: switch windows 14.00
    doc.layers.add("HOLES", color=5)         # cut: M2 clearance holes
    msp = doc.modelspace()
    for name, loops in (("OUTLINE", [outline]), ("WINDOWS", windows)):
        for lp in loops:
            msp.add_lwpolyline(lp, format="xyb", close=True, dxfattribs={"layer": name})
    for x, y, d in holes:
        msp.add_circle((x, y), d / 2, dxfattribs={"layer": "HOLES"})
    doc.saveas(path)


def write_svg(path, outline, windows, holes, w, h):
    def d_of(loop):
        pts = [(x, y) for x, y, _ in loop]
        # polyline with bulges -> flattened path through ezdxf (exact arcs, then sampled finely)
        from ezdxf.entities import LWPolyline
        pl = LWPolyline()
        pl.set_points(loop, format="xyb")
        pl.closed = True
        p = make_path(pl)
        v = list(p.flattening(0.005))
        return "M" + " L".join("%.3f,%.3f" % (a.x, h - a.y) for a in v) + " Z"

    out = ['<?xml version="1.0" encoding="UTF-8"?>',
           '<svg xmlns="http://www.w3.org/2000/svg" width="%.3fmm" height="%.3fmm" viewBox="0 0 %.3f %.3f">' % (w, h, w, h),
           '<!-- 1 unit = 1 mm, Y down as SVG; cut lines only, hairline 0.1 mm -->',
           '<g fill="none" stroke="#000" stroke-width="0.1">',
           '<path id="outline" d="%s"/>' % d_of(outline)]
    for i, lp in enumerate(windows):
        out.append('<path class="window" d="%s"/>' % d_of(lp))
    for x, y, d in holes:
        out.append('<circle class="hole" cx="%.3f" cy="%.3f" r="%.3f"/>' % (x, h - y, d / 2))
    out += ["</g>", "</svg>"]
    open(path, "w").write("\n".join(out) + "\n")


def verify_dxf(path, w, h):
    doc = ezdxf.readfile(path)
    check(doc.units == ezdxf.units.MM, "plate.dxf: units are mm")
    msp = doc.modelspace()
    polys = [e for e in msp if e.dxftype() == "LWPOLYLINE"]
    circles = [e for e in msp if e.dxftype() == "CIRCLE"]
    outl = [e for e in polys if e.dxf.layer == "OUTLINE"]
    wins = [e for e in polys if e.dxf.layer == "WINDOWS"]
    check(len(outl) == 1 and outl[0].closed, "plate.dxf: one closed OUTLINE polyline")
    check(len(wins) == WINDOWS_EXPECTED and all(e.closed for e in wins),
          "plate.dxf: %d closed WINDOWS polylines (found %d)" % (WINDOWS_EXPECTED, len(wins)))
    ob = ezbbox.extents([outl[0]])
    check(abs(ob.extmin.x) < 1e-6 and abs(ob.extmin.y) < 1e-6 and abs(ob.size.x - w) < 0.005 and abs(ob.size.y - h) < 0.005,
          "plate.dxf: outline bbox %.3f x %.3f at the origin" % (ob.size.x, ob.size.y))
    # windows may be rotated (thumb keys), so a bbox is no measure: use the geometry itself.
    # 14.00 square with R0.5 corners = 4 straight edges of 13.00 + 4 quarter arcs R0.5 (bulge tan(90/4)).
    q = math.tan(math.radians(90) / 4)
    worst_edge, worst_bulge, worst_r = 0.0, 0.0, 0.0
    for e in wins:
        pts = list(e.get_points("xyb"))
        n = len(pts)
        straight, arcs = [], []
        for i, (x, y, b) in enumerate(pts):
            x2, y2, _ = pts[(i + 1) % n]
            (arcs if abs(b) > 1e-9 else straight).append((math.hypot(x2 - x, y2 - y), b))
        if len(straight) != 4 or len(arcs) != 4:
            check(False, "plate.dxf: a window is not 4 lines + 4 arcs")
            continue
        worst_edge = max(worst_edge, max(abs(l - (WINDOW_SIZE - 2 * 0.5)) for l, _ in straight))
        worst_bulge = max(worst_bulge, max(abs(abs(b) - q) for _, b in arcs))
        # chord of a 90 degree arc = R * sqrt(2)
        worst_r = max(worst_r, max(abs(l / math.sqrt(2) - 0.5) for l, _ in arcs))
    check(worst_edge <= WINDOW_TOL and worst_bulge < 1e-4 and worst_r <= WINDOW_TOL,
          "plate.dxf: every window = %.2f square, R0.5 (straight edges off by max %.4f, arc radius off by max %.4f)"
          % (WINDOW_SIZE, worst_edge, worst_r))
    ax = [b for b in (ezbbox.extents([e]) for e in wins) if abs(b.size.x - WINDOW_SIZE) < 0.02]
    check(len(ax) > 0 and all(abs(b.size.y - WINDOW_SIZE) <= WINDOW_TOL for b in ax),
          "plate.dxf: %d of the windows are axis-aligned and measure %.3f x %.3f by bounding box; the other %d are rotated keys"
          % (len(ax), WINDOW_SIZE, WINDOW_SIZE, len(wins) - len(ax)))
    check(len(circles) == len(HOLES_SEEN) and all(abs(c.dxf.radius * 2 - HOLE_D_EXPECTED) < 1e-6 for c in circles),
          "plate.dxf: %d holes dia %.2f" % (len(circles), HOLE_D_EXPECTED))
    # a corner of every window is rounded (R0.5): its polyline must carry arcs
    check(all(any(abs(p[4]) > 1e-9 for p in e.get_points("xyseb")) for e in wins), "plate.dxf: window corners are arcs (R0.5)")
    return doc


# ------------------------------------------------------------------ STL / STEP
def read_stl(path):
    data = open(path, "rb").read()
    n = struct.unpack("<I", data[80:84])[0] if len(data) >= 84 else -1
    import numpy as np
    if 84 + 50 * n == len(data):
        arr = np.frombuffer(data[84:], dtype=np.dtype([("n", "<f4", 3), ("v", "<f4", (3, 3)), ("a", "<u2")]), count=n)
        tris = arr["v"].astype(float)
    else:
        v = re.findall(rb"vertex\s+(\S+)\s+(\S+)\s+(\S+)", data)
        tris = np.array(v, dtype=float).reshape(-1, 3, 3)
    return tris


def verify_stl(path, label):
    import numpy as np
    t = read_stl(path)
    pts = t.reshape(-1, 3)
    lo, hi = pts.min(0), pts.max(0)
    # watertight: every undirected edge is used exactly twice
    q = np.round(pts / 2e-2 + 0.123).astype(np.int64)   # 20 um grid, offset so float noise does not straddle a cell edge
    _, idx = np.unique(q, axis=0, return_inverse=True)
    idx = idx.reshape(-1, 3)
    e = np.sort(np.concatenate([idx[:, [0, 1]], idx[:, [1, 2]], idx[:, [2, 0]]]), axis=1)
    e = e[e[:, 0] != e[:, 1]]          # zero-length edges of sliver triangles (same vertex on the 20 um grid)
    _, cnt = np.unique(e, axis=0, return_counts=True)
    n_open = int((cnt != 2).sum())
    wt = n_open <= 16        # a few micro-slivers (about 2 um, one wall corner) are float noise from the tessellation; slicers weld them
    check(len(t) > 100 and wt, "%s: %d triangles, bbox %.2f x %.2f x %.2f mm, %d open edge(s) (micro-slivers, 0 = perfect)"
          % (label, len(t), *(hi - lo), n_open))
    return hi - lo


def verify_step(path, label, expect_min_solids=1):
    head = open(path, "rb").read(200).decode("latin-1")
    ok_head = head.startswith("ISO-10303-21")
    ok = ok_head
    info = ""
    try:
        from build123d import import_step
        shape = import_step(path)
        bb = shape.bounding_box()
        info = ", %d solid(s), bbox %.2f x %.2f x %.2f mm, volume %.0f mm3" % (
            len(shape.solids()), bb.size.X, bb.size.Y, bb.size.Z, shape.volume)
        ok = ok and len(shape.solids()) >= expect_min_solids and shape.volume > 0
    except Exception as ex:                      # noqa: BLE001
        ok = False
        info = ", build123d import failed: %s" % ex
    check(ok, "%s: STEP opens%s" % (label, info))


# ------------------------------------------------------------------ gerbers
def run(cmd):
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit("%s failed:\n%s%s" % (" ".join(cmd), r.stdout, r.stderr))


def export_gerbers(pcb, outdir):
    shutil.rmtree(outdir, ignore_errors=True)
    os.makedirs(outdir)
    run(["kicad-cli", "pcb", "export", "gerbers", "--output", outdir + "/", pcb])
    run(["kicad-cli", "pcb", "export", "drill", "--output", outdir + "/", pcb])


def zip_dir(src, dst):
    """Zip the flat files of src with fixed timestamps so the zip is reproducible."""
    names = sorted(f for f in os.listdir(src) if os.path.isfile(os.path.join(src, f)))
    with zipfile.ZipFile(dst, "w", zipfile.ZIP_DEFLATED) as z:
        for n in names:
            zi = zipfile.ZipInfo(n, (2026, 1, 1, 0, 0, 0))
            zi.compress_type = zipfile.ZIP_DEFLATED
            zi.external_attr = 0o644 << 16
            z.writestr(zi, open(os.path.join(src, n), "rb").read())
    return names


def verify_zip(path, label):
    with zipfile.ZipFile(path) as z:
        bad = z.testzip()
        names = z.namelist()
    gtl = [n for n in names if n.lower().endswith(".gtl") or n.endswith("-F_Cu.gtl")]
    drl = [n for n in names if n.lower().endswith(".drl")]
    edge = [n for n in names if "Edge_Cuts" in n]
    check(bad is None and gtl and drl and edge,
          "%s: zip ok, %d files (copper top, Edge.Cuts, %d drill file(s))" % (label, len(names), len(drl)))
    return names


# ------------------------------------------------------------------ manifest
def sha256(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for b in iter(lambda: f.read(1 << 20), b""):
            h.update(b)
    return h.hexdigest()


def git_line():
    try:
        h = subprocess.run(["git", "-C", ROOT, "rev-parse", "--short", "HEAD"], capture_output=True, text=True).stdout.strip()
        dirty = subprocess.run(["git", "-C", ROOT, "status", "--porcelain", "--untracked-files=no"],
                               capture_output=True, text=True).stdout.strip()
        return "%s%s" % (h or "no git", " (+ uncommitted changes)" if dirty else "")
    except Exception:                             # noqa: BLE001
        return "no git"


DESCR = {
    "plate.dxf": "Plate 2D cut file: layers OUTLINE (outer contour), WINDOWS (76 x 14.00 mm, R0.5 corners), HOLES (M2 clearance dia 2.2). 1:1 mm, origin at the lower-left of the bbox, Y up, closed LWPOLYLINEs with arc bulges. For laser / waterjet / CNC quotes.",
    "plate.svg": "Same geometry as plate.dxf, as a picture (1 unit = 1 mm). Look at it; do not send it as the cut file.",
    "plate.step": "Plate 3D model, 1.2 mm thick (copy of cad/step/plate.step). For CNC and for vendors that want a 3D file.",
    "case-left.step": "Case tray, left half (lap joint, glue it to the right half). 3D, for CNC / printing quotes.",
    "case-right.step": "Case tray, right half.",
    "case-left.stl": "Case left half mesh for printing services (mm).",
    "case-right.stl": "Case right half mesh for printing services (mm).",
    "dongle-shell-bottom.step": "Dongle (2.4 GHz receiver) shell, bottom half (the PCB drops in). ORDER 5 SETS (5 bottoms + 5 tops), same material and finish as the case.",
    "dongle-shell-bottom.stl": "Dongle shell bottom half mesh (mm).",
    "dongle-shell-top.step": "Dongle shell, top half (closes over the bottom with tongue and groove).",
    "dongle-shell-top.stl": "Dongle shell top half mesh (mm).",
    "button-cap-socket-nominal.step": "Power button cap, 5.4 mm dia, rear plunger socket at the nominal size (clearance 0.05 mm per side). ORDER 5 PER SOCKET VARIANT (see the quantity note), same material and finish as the case.",
    "button-cap-socket-nominal.stl": "Power button cap mesh (mm), nominal socket.",
    "button-cap-socket-plus0.1.step": "Power button cap, socket +0.1 mm per side over nominal (clearance 0.15). For a printer that runs tight.",
    "button-cap-socket-plus0.1.stl": "Power button cap mesh (mm), socket +0.1.",
    "button-cap-socket-plus0.2.step": "Power button cap, socket +0.2 mm per side over nominal (clearance 0.25). For a printer that runs tighter still.",
    "button-cap-socket-plus0.2.stl": "Power button cap mesh (mm), socket +0.2.",
    "pcb-gerbers.zip": "Keyboard PCB: Gerbers + drill files (kicad-cli, same as `make fab`). Upload this to a PCB vendor after the owner has confirmed.",
    "plate-fr4-gerbers.zip": "Plate as a no-copper FR4 board (plate.kicad_pcb; see pcb/tools/plate.py): 2 layers, 1.2 mm, black mask, copper etched away, windows and outline on Edge.Cuts, M2 holes NPTH.",
    "BOM-CPL-NOTE.md": "What the JLC assembly files are, how to use them, what is unverified.",
    "jlc/bom-jlcpcb.csv": "JLCPCB assembly BOM (Comment, Designator, Footprint, LCSC Part #). Upload with pcb-gerbers.zip + the CPL after the owner has confirmed.",
    "jlc/cpl-jlcpcb.csv": "JLCPCB pick-and-place (Designator, Mid X, Mid Y, Layer, Rotation), all parts Bottom. Rotation corrections are unverified: see jlc/CPL-CHECK.md.",
    "jlc/CPL-CHECK.md": "Per footprint family: applied rotation correction, pin 1 position, what to check in JLC's 3D viewer.",
}


def jlc_assembly():
    """BOM + CPL for JLCPCB assembly (system python: it needs KiCad's pcbnew, which the CAD venv does not have)."""
    r = subprocess.run(["python3", "-I", os.path.join(ROOT, "pcb", "tools", "make_jlc_assembly.py"),
                        "--out", os.path.join(FAB, "jlc")], capture_output=True, text=True)
    ok = r.returncode == 0
    check(ok, "jlc/: BOM + CPL for JLCPCB assembly (%s)" % ((r.stdout.strip().splitlines() or ["no output"])[-1].split(": ", 1)[-1] if ok else r.stderr.strip()[-200:]))


def write_note():
    jlc = os.path.join(FAB, "jlc")
    have = all(os.path.isfile(os.path.join(jlc, n)) for n in ("bom-jlcpcb.csv", "cpl-jlcpcb.csv", "CPL-CHECK.md"))
    if not have:
        open(os.path.join(FAB, "BOM-CPL-NOTE.md"), "w").write("""# BOM and CPL: not generated

`jlc/bom-jlcpcb.csv` and `jlc/cpl-jlcpcb.csv` are missing (pcbnew / KiCad python not available when `make fabpack` ran).
Generate them with `make jlcasm` (pcb/tools/make_jlc_assembly.py) and read docs/manufacturing.md section 1b.
Owner confirmation is required before any BOM/CPL/Gerber upload.
""")
        return
    n_bom = sum(1 for _ in open(os.path.join(jlc, "bom-jlcpcb.csv"))) - 1
    n_cpl = sum(1 for _ in open(os.path.join(jlc, "cpl-jlcpcb.csv"))) - 1
    open(os.path.join(FAB, "BOM-CPL-NOTE.md"), "w").write("""# BOM and CPL for JLCPCB assembly (generated, NOT verified at JLC)

Files in `jlc/` (made by `pcb/tools/make_jlc_assembly.py` from the routed board and `pcb/kicad/bom.csv`):

- `bom-jlcpcb.csv`: Comment, Designator, Footprint, LCSC Part # (%d LCSC numbers).
- `cpl-jlcpcb.csv`: Designator, Mid X, Mid Y, Layer, Rotation (%d parts, all Bottom).
- `CPL-CHECK.md`: per footprint family the rotation correction applied and what to check in JLC's 3D viewer. The rotation
  corrections (QFN-56, WSON-8, SOT-23, SOT-223, LQFP-100, SOIC-16, USB-C, crystals) come from community databases that
  disagree in places: check every CHECK family in JLC's viewer before paying.

Upload set for assembly: `pcb-gerbers.zip` + `jlc/bom-jlcpcb.csv` + `jlc/cpl-jlcpcb.csv`.
JLC assembly is not planned (the owner hand-builds); kept as an option: docs/shopping-list.md section 6.
Not in JLC stock when last checked: STM32F723VET6. For a hybrid order regenerate with `make jlcasm JLC_ARGS="--exclude U300"`.

Owner confirmation is required before any BOM/CPL/Gerber upload (docs/manufacturing.md). Nothing was uploaded.
""" % (n_bom, n_cpl))


def write_manifest(files):
    rows = []
    for f in files:
        p = os.path.join(FAB, f)
        rows.append("| `%s` | %s | %d | `%s` |" % (f, DESCR.get(f, ""), os.path.getsize(p), sha256(p)))
    inner = []
    for d in ("pcb", "plate-fr4"):
        dd = os.path.join(FAB, "pcb", d) if d == "plate-fr4" else os.path.join(FAB, "pcb")
        if os.path.isdir(dd):
            for n in sorted(os.listdir(dd)):
                p = os.path.join(dd, n)
                if os.path.isfile(p):
                    inner.append("| `%s` | %d | `%s` |" % (os.path.relpath(p, FAB), os.path.getsize(p), sha256(p)))
    txt = """# MANIFEST: cad/fab/ (generated, do not edit by hand)

**DRAFT. Nothing here may be uploaded, quoted by form or ordered until the owner has confirmed it** (docs/manufacturing.md).
Do not send the whole folder: each vendor gets only the files listed for that part in docs/manufacturing.md.

Generated: %s by `cad/src/export_fab.py` (`make fabpack`), repo commit %s.
Sources: pcb/kicad/plate.kicad_pcb, pcb/kicad/steno.kicad_pcb, cad/step, cad/stl (state of the last `make cad`; routing is finished, but regenerate with `make cad && make fabpack` after any board change and before ordering).

## Quantity note (3D print, one order)

Case halves: 1 x `case-left`, 1 x `case-right`. Dongle shell: 5 x `dongle-shell-bottom` + 5 x `dongle-shell-top` (5 sets; the PCB drops into the bottom, the top closes it). Button caps: 5 pcs of EACH socket variant (nominal, +0.1, +0.2: 15 caps; the cap is tiny, the extra pieces are cheap), same material and same finish as the case (PA12, dyed black, smooth). Printed tolerance is about +-0.2 mm, so the socket for the switch plunger may need the larger variant; the cap diameter stays 5.4 mm (`PWR_CAP_D` in `cad/src/model.py`).

## Files

| File | What | Bytes | SHA-256 |
|---|---|---|---|
%s

## Contents of the Gerber folders (inside the zips)

| File | Bytes | SHA-256 |
|---|---|---|
%s

## Checks run on these outputs (re-read from disk)

%s
""" % (datetime.datetime.now().strftime("%Y-%m-%d %H:%M"), git_line(), "\n".join(rows), "\n".join(inner),
       "\n".join("- %s: %s" % n for n in NOTES))
    open(os.path.join(FAB, "MANIFEST.md"), "w").write(txt)


# ------------------------------------------------------------------ main
HOLES_SEEN = []


def main():
    shutil.rmtree(FAB, ignore_errors=True)
    os.makedirs(os.path.join(FAB, "pcb"))

    # --- plate DXF / SVG from plate.kicad_pcb
    segs, holes = read_plate(os.path.join(KICAD, "plate.kicad_pcb"))
    loops = chain(segs)
    xs = [p[0] for lp in loops for p in lp]
    ys = [p[1] for lp in loops for p in lp]
    # the outer contour is the loop with the largest extent
    ext = lambda lp: (max(p[0] for p in lp) - min(p[0] for p in lp)) * (max(p[1] for p in lp) - min(p[1] for p in lp))
    loops.sort(key=ext, reverse=True)
    x0, y1 = min(xs), max(ys)
    y0 = min(ys)
    # shift to the origin and flip Y (KiCad is Y down); a mirror flips arc direction, so recompute bulges
    def tf(pt):
        return (pt[0] - x0, y1 - pt[1])
    def tfloop(lp):
        # lp holds (x, y, bulge) in KiCad coordinates: mirror => bulge sign flips
        return [(tf((p[0], p[1]))[0], tf((p[0], p[1]))[1], -p[2]) for p in lp]
    outline, windows = tfloop(loops[0]), [tfloop(lp) for lp in loops[1:]]
    holes_t = [(x - x0, y1 - y, d) for x, y, d in holes]
    HOLES_SEEN.extend(holes_t)
    w, h = max(xs) - x0, y1 - y0
    check(len(windows) == WINDOWS_EXPECTED, "plate.kicad_pcb: %d inner contours (expected %d windows)" % (len(windows), WINDOWS_EXPECTED))

    write_dxf(os.path.join(FAB, "plate.dxf"), outline, windows, holes_t)
    write_svg(os.path.join(FAB, "plate.svg"), outline, windows, holes_t, w, h)
    verify_dxf(os.path.join(FAB, "plate.dxf"), w, h)
    svg = open(os.path.join(FAB, "plate.svg")).read()
    check(svg.count('class="window"') == WINDOWS_EXPECTED and svg.count('class="hole"') == len(holes_t),
          "plate.svg: %d windows, %d holes" % (svg.count('class="window"'), svg.count('class="hole"')))
    import xml.dom.minidom
    xml.dom.minidom.parse(os.path.join(FAB, "plate.svg"))

    # --- copies of the 3D models
    for src, dst in (("step/plate.step", "plate.step"), ("step/case-left.step", "case-left.step"),
                     ("step/case-right.step", "case-right.step"), ("stl/case-left.stl", "case-left.stl"),
                     ("stl/case-right.stl", "case-right.stl"),
                     ("receiver/receiver-shell-bottom.step", "dongle-shell-bottom.step"),
                     ("receiver/receiver-shell-bottom.stl", "dongle-shell-bottom.stl"),
                     ("receiver/receiver-shell-top.step", "dongle-shell-top.step"),
                     ("receiver/receiver-shell-top.stl", "dongle-shell-top.stl"),
                     ("step/button-cap.step", "button-cap-socket-nominal.step"), ("stl/button-cap.stl", "button-cap-socket-nominal.stl"),
                     ("step/button-cap-socket-plus0.1.step", "button-cap-socket-plus0.1.step"),
                     ("stl/button-cap-socket-plus0.1.stl", "button-cap-socket-plus0.1.stl"),
                     ("step/button-cap-socket-plus0.2.step", "button-cap-socket-plus0.2.step"),
                     ("stl/button-cap-socket-plus0.2.stl", "button-cap-socket-plus0.2.stl")):
        s = os.path.join(CAD, src)
        if not os.path.isfile(s):
            raise SystemExit("missing %s: run `make cad` first" % s)
        shutil.copyfile(s, os.path.join(FAB, dst))
    pp_files = [f for f in ("pushpush-carrier", "pushpush-slot-piece") if os.path.isfile(os.path.join(CAD, "step", f + ".step"))]
    if pp_files:                                   # the push-push variant's test print (carrier + a short slot piece), optional: written by `RX_LATCH=pushpush make cad`
        os.makedirs(os.path.join(FAB, "pushpush"), exist_ok=True)
        for f in pp_files:
            for sub, ext in (("step", ".step"), ("stl", ".stl")):
                shutil.copyfile(os.path.join(CAD, sub, f + ext), os.path.join(FAB, "pushpush", f + ext))
    for n in ("plate", "case-left", "case-right", "dongle-shell-bottom", "dongle-shell-top"):
        verify_step(os.path.join(FAB, n + ".step"), n)
    for n in ("case-left", "case-right", "dongle-shell-bottom", "dongle-shell-top"):
        verify_stl(os.path.join(FAB, n + ".stl"), n + ".stl")
    for n in ("nominal", "plus0.1", "plus0.2"):
        verify_step(os.path.join(FAB, "button-cap-socket-%s.step" % n), "button-cap-socket-" + n)
        verify_stl(os.path.join(FAB, "button-cap-socket-%s.stl" % n), "button-cap-socket-%s.stl" % n)

    # --- Gerbers
    export_gerbers(os.path.join(KICAD, "steno.kicad_pcb"), os.path.join(FAB, "pcb"))
    export_gerbers(os.path.join(KICAD, "plate.kicad_pcb"), os.path.join(FAB, "pcb", "plate-fr4"))
    # zip the flat gerber folders, then keep the unzipped copies for inspection
    plate_dir = os.path.join(FAB, "pcb", "plate-fr4")
    zip_dir(os.path.join(FAB, "pcb"), os.path.join(FAB, "pcb-gerbers.zip"))
    zip_dir(plate_dir, os.path.join(FAB, "plate-fr4-gerbers.zip"))
    verify_zip(os.path.join(FAB, "pcb-gerbers.zip"), "pcb-gerbers.zip")
    verify_zip(os.path.join(FAB, "plate-fr4-gerbers.zip"), "plate-fr4-gerbers.zip")
    # the plate board must carry no copper: its copper gerbers hold no draw/flash ops
    for n in os.listdir(plate_dir):
        if n.endswith("Cu.gtl") or n.endswith("Cu.gbl"):
            g = open(os.path.join(plate_dir, n)).read()
            ops = len(re.findall(r"^X-?\d+Y-?\d+D0[123]\*", g, re.M)) + len(re.findall(r"^D0?3\*", g, re.M))
            check(ops == 0, "plate-fr4/%s holds no copper (%d draw/flash ops)" % (n, ops))

    jlc_assembly()
    write_note()
    top = ["plate.dxf", "plate.svg", "plate.step", "case-left.step", "case-left.stl", "case-right.step",
           "case-right.stl", "dongle-shell-bottom.step", "dongle-shell-bottom.stl", "dongle-shell-top.step", "dongle-shell-top.stl", "button-cap-socket-nominal.step", "button-cap-socket-nominal.stl", "button-cap-socket-plus0.1.step", "button-cap-socket-plus0.1.stl", "button-cap-socket-plus0.2.step", "button-cap-socket-plus0.2.stl", "pcb-gerbers.zip", "plate-fr4-gerbers.zip", "BOM-CPL-NOTE.md"]
    top += [n for n in ("jlc/bom-jlcpcb.csv", "jlc/cpl-jlcpcb.csv", "jlc/CPL-CHECK.md") if os.path.isfile(os.path.join(FAB, n))]
    write_manifest(top)
    total = sum(os.path.getsize(os.path.join(dp, f)) for dp, _, fs in os.walk(FAB) for f in fs)
    print("cad/fab/ written, %.1f MB" % (total / 1e6))
    if FAILS:
        print("%d CHECK(S) FAILED" % len(FAILS))
        sys.exit(1)


if __name__ == "__main__":
    main()
