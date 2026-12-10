#!/usr/bin/env python3
"""JLCPCB assembly (PCBA) upload files from the KiCad board and pcb/kicad/bom.csv.  Offline; uploads nothing.

    python3 pcb/tools/make_jlc_assembly.py [--out cad/fab/jlc] [--exclude REF_OR_LCSC ...] [--basic-only]
                                          [--origin pads|footprint] [--pcb ...] [--bom ...]

Writes (default cad/fab/jlc/, git-ignored with the rest of cad/fab/):
  bom-jlcpcb.csv   Comment, Designator, Footprint, LCSC Part #        (one row per LCSC number, designators comma-separated)
  cpl-jlcpcb.csv   Designator, Mid X, Mid Y, Layer, Rotation          (bottom side; every populated part)
  CPL-CHECK.md     per footprint family: count, pin 1 position, applied rotation correction, what to check in JLC's 3D
                   viewer; solder-joint counts; parts left out and why

--exclude takes designators or LCSC numbers the owner will hand-solder (left out of both files).  --basic-only
leaves out every part that pcb/jlc_parts.json says is not in JLC's Basic library (hybrid option C in docs/shopping-list.md).

Conventions (all parts of this board are on the BOTTOM side; the board is one sided for assembly):
  Mid X / Mid Y  board coordinates in mm, the same origin as the Gerbers (kicad-cli plots with the page origin, aux origin is 0),
                 X as KiCad has it (NOT mirrored), Y negated (KiCad's Y points down, Gerber and JLC's Y point up).
                 The point is the centre of the soldered pads (like the kicad-jlcpcb-tools plugin) unless --origin footprint.
  Rotation       bottom parts: (180 - KiCad orientation + per-footprint correction) mod 360.  The 180 - angle is the mirror
                 of a part seen from the top; the plugin kicad-jlcpcb-tools writes the same.  The per-footprint correction
                 (ROT_FIX below) turns KiCad's pin 1 convention into the one of JLC's part library footprint.  The values come
                 from the community databases (Fabrication-Toolkit transformations.csv, JLCKicadTools cpl_rotations_db.csv,
                 read 2026-12-06), which DISAGREE for QFN (90 vs 270) and SOT-23 (180 vs -90): every family flagged "CHECK"
                 below must be looked at in JLC's 3D / DFM viewer before paying.  Nothing here was verified against JLC.
"""
import argparse, csv, json, os, re, sys
from collections import OrderedDict, defaultdict

sys.path.insert(0, "/usr/lib/python3/site-packages")
HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
MECH = ("SW", "H", "PP", "TP")                    # switches, standoff holes, solder-pad pairs, test pads: never assembled

# (regex on the KiCad footprint name, correction in degrees, source / what to check)
ROT_FIX = [
    (r"^QFN-56", 90, "CHECK: Fabrication-Toolkit '^QFN-' 90, JLCKicadTools 'RP2040-QFN-56' 270 (same 7x7 QFN-56): 180 apart"),
    (r"^WSON-8", 270, "CHECK: JLCKicadTools '^WSON-8-1EP_6x5mm' -90 (this is the 8x6 variant, assumed the same)"),
    (r"^SOT-223", 180, "Fabrication-Toolkit '^SOT-223' 180; JLCKicadTools 180"),
    (r"^SOT-23-6", 180, "Fabrication-Toolkit '^SOT-23' 180 (JLCKicadTools -90): CHECK"),
    (r"^SOT-23$", 180, "CHECK: Fabrication-Toolkit '^SOT-23' 180, JLCKicadTools -90 (270). 76 Hall sensors: pin 1 = VDD, pin 3 = GND, a wrong turn swaps them"),
    (r"^TSSOP-16", 270, "CHECK: Fabrication-Toolkit '^TSSOP-' 270 (assumed; look at pin 1 in the JLC 3D viewer)"),
    (r"^SOIC-16", 270, "Fabrication-Toolkit '^SOIC-16_' 270; JLCKicadTools '^SOIC-' 270"),
    (r"^LQFP-", 270, "Fabrication-Toolkit '^LQFP-' 270; JLCKicadTools 270"),
    (r"^Crystal_SMD_3225", 0, "no database entry: CHECK pin 1 (a 180 turn only swaps pads 1/3 and 2/4, both crystal pads, harmless electrically)"),
    (r"^USB_C_Receptacle_GCT_USB4105", 0, "no database entry: CHECK the mouth faces the board edge, the 4 shield stakes line up and the Y position (pad centre is 1.3 mm off the footprint origin, JLC may place by the part body centre)"),
    (r"^D_SOD-123F", 0, "no database entry: CHECK cathode side (polarised)"),
]
CHECK_RE = re.compile(r"CHECK")


def mm(v):
    return v / 1e6


def pcbnew():
    import pcbnew as p
    return p


def read_bom(path):
    return [r for r in csv.DictReader(open(path))]


def rot_fix(fp):
    for rx, deg, note in ROT_FIX:
        if re.search(rx, fp):
            return deg, note
    return 0, ""


def soldered_pads(f):
    """Pads that make a joint: numbered, not NPTH; the exposed-pad via barrel copies (same number, plated) count once."""
    seen, out = set(), []
    for p in f.Pads():
        n = p.GetNumber()
        if not n or int(p.GetAttribute()) == 3:             # unnumbered (paste segments) / NPTH
            continue
        if int(p.GetAttribute()) == 0 and ("EP" in str(f.GetFPID().GetLibItemName())) and n in seen:
            continue                                        # thermal via barrels under an exposed pad
        seen.add(n)
        out.append(p)
    return out


def pin1(f):
    for p in f.Pads():
        if p.GetNumber() in ("1", "A1"):
            return p.GetPosition()
    return None


def collect(pcb_path, bom_path, exclude=(), basic_only=False, origin="pads"):
    """-> (rows, left_out).  rows: dicts per assembled part; left_out: (ref, pn, why)."""
    p = pcbnew()
    board = p.LoadBoard(pcb_path)
    by_ref = {f.GetReference(): f for f in board.GetFootprints()}
    parts = {}
    if basic_only:
        parts = json.load(open(os.path.join(ROOT, "pcb", "jlc_parts.json")))["parts"]
    rows, left = [], []
    for r in read_bom(bom_path):
        pn = (r["supplier_pn"].split() or [""])[0]
        for ref in r["refs"].split():
            if r["populate"].strip().lower() != "yes":
                left.append((ref, pn, "DNP in bom.csv"))
            elif not re.match(r"C\d+$", pn):
                left.append((ref, "", "no LCSC number: the owner buys and solders it (bom.csv note)"))
            elif ref in exclude or pn in exclude:
                left.append((ref, pn, "hand-soldered by the owner (--exclude)"))
            elif basic_only and not (parts.get(pn) and parts[pn]["type"] == "base"):
                left.append((ref, pn, "not a Basic part (--basic-only)"))
            else:
                f = by_ref[ref]
                if f.GetLayer() != p.B_Cu:
                    raise SystemExit("%s is not on the bottom side: the CPL layer logic assumes an all-bottom board" % ref)
                pads = soldered_pads(f)
                if origin == "pads" and pads:
                    xs = [q.GetPosition().x for q in pads]
                    ys = [q.GetPosition().y for q in pads]
                    cx, cy = (min(xs) + max(xs)) / 2, (min(ys) + max(ys)) / 2
                else:
                    cx, cy = f.GetPosition().x, f.GetPosition().y
                fp = str(f.GetFPID().GetLibItemName())
                orient = f.GetOrientationDegrees()
                fix, note = rot_fix(fp)
                p1 = pin1(f)
                rows.append(dict(ref=ref, pn=pn, value=r["value"], fp=fp, x=mm(cx), y=-mm(cy), orient=orient,
                                 rot=(180 - orient + fix) % 360, fix=fix, note=note, joints=len(pads),
                                 dx=mm(cx - f.GetPosition().x), dy=-mm(cy - f.GetPosition().y),
                                 pin1=(mm(p1.x), -mm(p1.y)) if p1 else None,
                                 thru=sum(1 for q in pads if int(q.GetAttribute()) == 0 and "EP" not in fp)))
    return rows, left


def ref_key(ref):
    m = re.match(r"([A-Za-z]+)(\d+)", ref)
    return (m.group(1), int(m.group(2)))


def write(rows, left, out):
    os.makedirs(out, exist_ok=True)
    g = OrderedDict()
    for r in sorted(rows, key=lambda r: (r["pn"], ref_key(r["ref"]))):
        g.setdefault(r["pn"], []).append(r)
    with open(os.path.join(out, "bom-jlcpcb.csv"), "w", newline="") as f:
        w = csv.writer(f, quoting=csv.QUOTE_ALL)
        w.writerow(["Comment", "Designator", "Footprint", "LCSC Part #"])
        for pn, rs in g.items():
            w.writerow([rs[0]["value"], ",".join(r["ref"] for r in rs), rs[0]["fp"], pn])
    with open(os.path.join(out, "cpl-jlcpcb.csv"), "w", newline="") as f:
        w = csv.writer(f)
        w.writerow(["Designator", "Mid X", "Mid Y", "Layer", "Rotation"])
        for r in sorted(rows, key=lambda r: ref_key(r["ref"])):
            w.writerow([r["ref"], "%.4f" % r["x"], "%.4f" % r["y"], "Bottom", "%g" % r["rot"]])
    fam = OrderedDict()
    for r in sorted(rows, key=lambda r: ref_key(r["ref"])):
        fam.setdefault(r["fp"], []).append(r)
    lines = ["# JLC assembly check list (generated by pcb/tools/make_jlc_assembly.py; do not edit)", "",
             "%d parts in the CPL, %d LCSC numbers in the BOM, %d solder joints per board (%d through-hole shield stakes)."
             % (len(rows), len(g), sum(r["joints"] for r in rows), sum(r["thru"] for r in rows)), "",
             "Rotation = (180 - KiCad orientation + correction) mod 360, bottom side, X not mirrored, Y negated.  "
             "**Nothing below was verified against JLC.** Open the order's 3D / DFM preview and compare pin 1 on every CHECK family before paying; "
             "a wrong family means editing the correction in `ROT_FIX` (or the CPL) and re-uploading.", "",
             "| Footprint | n | KiCad orientations | correction | sample (ref, pin 1 x/y mm, CPL rot) | centre offset from origin (mm) | note |",
             "|---|---|---|---|---|---|---|"]
    for fp, rs in fam.items():
        s = rs[0]
        ors = sorted({round(r["orient"]) % 360 for r in rs})
        off = max(rs, key=lambda r: abs(r["dx"]) + abs(r["dy"]))
        lines.append("| `%s` | %d | %s | %d | %s, %s, %g | %.2f / %.2f | %s |" % (
            fp, len(rs), " ".join(map(str, ors)), s["fix"], s["ref"],
            "%.2f/%.2f" % s["pin1"] if s["pin1"] else "-", s["rot"], off["dx"], off["dy"], s["note"] or "standard passive, no correction"))
    lines += ["", "Families to look at first in JLC's viewer: QFN-56 (U400), WSON-8 (U401), SOT-23 (U1-U76), SOT-223 (U301, U402), "
              "LQFP-100 (U300), TSSOP-16 (U201-U210), USB-C (J1), crystals (Y1, Y400).  Polarised: D300 (TVS) and the SOT/IC pin 1s; all caps are MLCC (no polarity).", "",
              "Left out of the files:", ""]
    cnt = defaultdict(list)
    for ref, pn, why in left:
        cnt[(pn, why)].append(ref)
    for (pn, why), refs in sorted(cnt.items()):
        lines.append("- %s %s: %s" % (pn if re.fullmatch(r"C\d+", pn) else "", " ".join(refs[:8]) + (" ..." if len(refs) > 8 else ""), why))
    lines.append("- Not in bom.csv by design: switches SW, standoff holes H, solder-pad pairs PP, test pads TP.")
    open(os.path.join(out, "CPL-CHECK.md"), "w").write("\n".join(lines) + "\n")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=os.path.join(ROOT, "pcb", "kicad", "steno.kicad_pcb"))
    ap.add_argument("--bom", default=os.path.join(ROOT, "pcb", "kicad", "bom.csv"))
    ap.add_argument("--out", default=os.path.join(ROOT, "cad", "fab", "jlc"))
    ap.add_argument("--exclude", nargs="*", default=[])
    ap.add_argument("--basic-only", action="store_true")
    ap.add_argument("--origin", choices=("pads", "footprint"), default="pads")
    a = ap.parse_args()
    rows, left = collect(a.pcb, a.bom, set(a.exclude), a.basic_only, a.origin)
    write(rows, left, a.out)
    print("JLC files in %s: %d parts, %d BOM lines, %d joints, %d left out"
          % (a.out, len(rows), len({r["pn"] for r in rows}), sum(r["joints"] for r in rows), len(left)))


if __name__ == "__main__":
    main()
