#!/usr/bin/env python3
"""Manufacturability audit beyond check_spec.py: drills, annular rings, solder-mask webs, acid traps, outline, export.

    python3 tools/check_mfg.py [--pcb kicad/steno.kicad_pcb] [--export]

Limits come from `pcb/fab_spec.json` ("mfg" section, each with its source); all in mm:
 * drills: every plated hole >= `min_plated_drill`, every unplated hole >= `min_npth_drill`, none above `max_drill`, at
   most `max_drill_sizes` distinct (diameter, slot) tools on the board.
 * annular ring of plated component holes (through-hole pads, not vias; vias are in check_spec): (pad - drill) / 2 >=
   `min_pth_ring` on the smaller pad dimension.
 * solder-mask web: KiCad's DRC with the board's solder-mask minimum web set to `min_mask_bridge` (the fab's bridge for
   black mask): no `solder_mask_bridge` between apertures of different nets.
 * acid traps: two segments of one net meeting at less than `min_junction_angle` degrees (end to end or end onto the side
   of another) leave a wedge of copper that traps etchant; fully overlapping stacked segments (< 1 degree) are reported
   as redundant copper, not as a trap.
 * hand soldering: no via hole closer than `min_via_hole_to_pad` to the copper of a pad (solder wicks down the barrel),
   and no pad joined to a zone without thermal relief.
 * the board outline (Edge.Cuts) is closed: pcbnew builds exactly one outline polygon from it (plus any slot cut-outs).
 * with --export: kicad-cli writes Gerbers (all copper layers, mask, silk, edge) and Excellon drills to a temp folder,
   and the hit count of the drill files = vias + plated and unplated round holes + slots of the board.
Findings listed in pcb/audit_known.json (known, explained, not fixed) do not fail the run unless --strict.
Exit 1 on any other finding; one summary line."""
import argparse
import collections
import glob
import json
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbq  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402


def spec(path=None):
    with open(path or os.path.join(pcbq.PCB_DIR, "fab_spec.json")) as f:
        return json.load(f)["mfg"]


# ---------------------------------------------------------------- drills
def holes(b):
    """[(kind, d1, d2, x, y, ref)] kind 'via' | 'pth' | 'npth' ; d1 x d2 = drill size (d2 != d1 for a slot), mm"""
    out = []
    segs, vias = pcbq.tracks(b)
    for v in vias:
        d = v.GetDrillValue() / M
        out.append(("via", d, d, v.GetPosition().x / M, v.GetPosition().y / M, v.GetNetname()))
    for f in b.GetFootprints():
        for p in f.Pads():
            sz = p.GetDrillSize()
            if sz.x <= 0:
                continue
            kind = "npth" if p.GetAttribute() == pcbnew.PAD_ATTRIB_NPTH else "pth"
            out.append((kind, sz.x / M, sz.y / M, p.GetPosition().x / M, p.GetPosition().y / M, f.GetReference()))
    return out


def check_drills(b, s):
    prob = []
    hs = holes(b)
    for kind, d1, d2, x, y, ref in hs:
        d = min(d1, d2)
        lo = s["min_npth_drill"] if kind == "npth" else s["min_plated_drill"]
        if d < lo - 1e-6:
            prob.append("%s hole %.3f mm at (%.2f, %.2f) %s below the fab minimum %.2f" % (kind, d, x, y, ref, lo))
        if max(d1, d2) > s["max_drill"] + 1e-6:
            prob.append("%s hole %.3f mm at (%.2f, %.2f) %s above %.1f mm" % (kind, max(d1, d2), x, y, ref, s["max_drill"]))
    sizes = {(k == "npth", round(a, 3), round(c, 3)) for k, a, c, *_ in hs}
    if len(sizes) > s["max_drill_sizes"]:
        prob.append("%d distinct drill tools (limit %d): %s" % (len(sizes), s["max_drill_sizes"], sorted(sizes)))
    return prob, len(hs), len(sizes)


def check_rings(b, s):
    """annular ring of the plated through-hole pads"""
    prob, n = [], 0
    for f in b.GetFootprints():
        for p in f.Pads():
            if p.GetAttribute() != pcbnew.PAD_ATTRIB_PTH or p.GetDrillSize().x <= 0:
                continue
            n += 1
            dx, dy = p.GetDrillSize().x / M, p.GetDrillSize().y / M
            sx, sy = p.GetSizeX() / M, p.GetSizeY() / M
            # the pad copper may be rotated with the footprint: compare along the same axes by sorting
            ring = (min(sx, sy) - min(dx, dy)) / 2
            if ring < s["min_pth_ring"] - 1e-6:
                prob.append("%s pad %s ring %.3f mm < %.2f (pad %.2f x %.2f, drill %.2f x %.2f)" % (
                    f.GetReference(), p.GetNumber(), ring, s["min_pth_ring"], sx, sy, dx, dy))
    return prob, n


# ---------------------------------------------------------------- solder mask
def mask_bridges(pcb, web, tmp=None):
    """[(x, y, description)] solder_mask_bridge violations at the given minimum web (mm), by KiCad's DRC on a private copy"""
    with tempfile.TemporaryDirectory(dir=tmp or os.environ.get("TMPDIR") or os.path.expanduser("~/.cache/tmp")) as t:
        dst = os.path.join(t, "m.kicad_pcb")
        txt = open(pcb).read()
        txt = re.sub(r"\(solder_mask_min_width [0-9.]+\)\s*", "", txt)
        txt, n = re.subn(r"\(pad_to_mask_clearance [-0-9.]+\)", lambda m: m.group(0) + "\n\t\t(solder_mask_min_width %.4f)" % web, txt, count=1)
        if not n:
            raise RuntimeError("no (pad_to_mask_clearance) line in the board setup to hang the mask web setting on")
        open(dst, "w").write(txt)
        out = os.path.join(t, "d.json")
        r = subprocess.run(["kicad-cli", "pcb", "drc", "--severity-all", "--format", "json", "-o", out, dst], capture_output=True, text=True)
        if not os.path.exists(out):
            raise RuntimeError("kicad-cli drc failed: " + (r.stdout + r.stderr)[-300:])
        rep = json.load(open(out))
    res = []
    for v in rep.get("violations", []):
        if v["type"] == "solder_mask_bridge":
            it = v["items"][0]
            res.append((it["pos"]["x"], it["pos"]["y"], " | ".join(i["description"] for i in v["items"])[:120]))
    return res


# ---------------------------------------------------------------- acid traps
def junction_angles(b, tol_nm=4000):
    """[(net, layer, x, y, angle deg, kind)] angle between two same-net same-layer segments meeting at an end point (kind
    'end') or an end touching the side of another segment (kind 'side').  Angle 0 = stacked / folded back."""
    segs, _ = pcbq.tracks(b)
    byk = collections.defaultdict(list)
    for t in segs:
        if t.GetLength() > 0:
            byk[(t.GetLayer(), t.GetNetname())].append(t)
    out = []
    for (layer, net), l in byk.items():
        for a in l:
            for p, q in ((a.GetStart(), a.GetEnd()), (a.GetEnd(), a.GetStart())):
                for c in l:
                    if c is a:
                        continue
                    cs, ce = c.GetStart(), c.GetEnd()
                    dx, dy = ce.x - cs.x, ce.y - cs.y
                    t = ((p.x - cs.x) * dx + (p.y - cs.y) * dy) / float(dx * dx + dy * dy)
                    d_s, d_e = math.hypot(p.x - cs.x, p.y - cs.y), math.hypot(p.x - ce.x, p.y - ce.y)
                    if min(d_s, d_e) <= tol_nm:
                        if id(a) > id(c):
                            continue                                     # report an end-to-end pair once
                        far = ce if d_s <= d_e else cs
                        near = cs if d_s <= d_e else ce
                        ang = pcbq.ang_between((q.x - p.x, q.y - p.y), (far.x - near.x, far.y - near.y))
                        out.append((net, b.GetLayerName(layer), p.x / M, p.y / M, ang, "end"))
                    elif 0 < t < 1 and math.hypot(p.x - (cs.x + t * dx), p.y - (cs.y + t * dy)) <= tol_nm:
                        a1 = pcbq.ang_between((q.x - p.x, q.y - p.y), (dx, dy))
                        out.append((net, b.GetLayerName(layer), p.x / M, p.y / M, min(a1, 180 - a1), "side"))
    return out


def acid_traps(b, min_angle):
    return [j for j in junction_angles(b) if 1.0 <= j[4] < min_angle - 0.5]


def stacked(b):
    return [j for j in junction_angles(b) if j[4] < 1.0 and j[5] == "end"]


# ---------------------------------------------------------------- hand soldering
def via_holes_near_pads(b, min_gap):
    """[(net, x, y, ref, pad, gap mm)] vias whose drilled hole comes closer than min_gap to the copper of a pad: solder
    from a hand-soldered joint runs down the barrel (a starved joint and a hole full of solder).  Negative gap = the
    hole breaks into the pad."""
    _, vias = pcbq.tracks(b)
    pads = [p for p in pcbq.all_pads(b) if p.IsOnLayer(pcbnew.F_Cu) or p.IsOnLayer(pcbnew.B_Cu)]
    out = []
    for v in vias:
        vp = v.GetPosition()
        r = v.GetDrillValue() // 2
        reach = r + int(min_gap * M)
        for p in pads:
            c = p.GetPosition()
            if abs(c.x - vp.x) > 4e6 or abs(c.y - vp.y) > 4e6:
                continue
            for layer in (pcbnew.B_Cu, pcbnew.F_Cu):
                if p.IsOnLayer(layer) and p.GetEffectiveShape(layer).Collide(vp, reach):
                    d = 0
                    while d < reach and not p.GetEffectiveShape(layer).Collide(vp, d):
                        d += 5000
                    out.append((v.GetNetname(), vp.x / M, vp.y / M, p.GetParentFootprint().GetReference(), p.GetNumber(), (d - r) / M))
                    break
    return out


# plated through-hole pads that stay solid on purpose: the USB-C shield stakes (generate.py: "a thermal relief starves
# there": the 0.6 x 1.4 mm stake slot leaves no room for two spokes; the shell is soldered on the pad ring by the maker's reflow)
SOLID_PTH_OK = {("J1", "SH"), ("U400", "57")}     # U400 57: the ESP32-S3 exposed pad's 9 vias (its only GND, and its heat path): solid on purpose


def solid_pads(b):
    """[(ref, pad, net, layer, is_through_hole)] pads joined to a zone of their net with a SOLID connection (no thermal relief) on a layer
    where they have copper: hard to hand-solder (the plane carries the heat away) and prone to tombstoning"""
    zs = pcbq.by_net(pcbq.zones(b))
    out = []
    for f in b.GetFootprints():
        for p in f.Pads():
            n = p.GetNetname()
            for z in zs.get(n, ()):
                for layer in pcbq.cu_layers(b):
                    if not (p.IsOnLayer(layer) and z.IsOnLayer(layer)):
                        continue
                    conn = p.GetLocalZoneConnection()
                    if conn in (-1, 0):                         # inherited from the zone
                        conn = z.GetPadConnection()
                    if conn == pcbnew.ZONE_CONNECTION_FULL:
                        out.append((f.GetReference(), p.GetNumber(), n, b.GetLayerName(layer), p.GetAttribute() == pcbnew.PAD_ATTRIB_PTH))
    return out


# ---------------------------------------------------------------- outline / export
def outline_loops(b):
    """number of closed outline polygons pcbnew can build from Edge.Cuts, or 0 when the edge is not closed"""
    ps = pcbnew.SHAPE_POLY_SET()
    try:
        ok = b.GetBoardPolygonOutlines(ps, False)
    except Exception:
        return 0
    return ps.OutlineCount() if ok else 0


def export_and_count(b, pcb):
    """Gerber + drill export into a temp folder; returns (problems, n gerber files, n drill hits)"""
    prob = []
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR") or os.path.expanduser("~/.cache/tmp")) as t:
        g = os.path.join(t, "g") + os.sep
        os.makedirs(g)
        r = subprocess.run(["kicad-cli", "pcb", "export", "gerbers", "-o", g, "--board-plot-params", pcb], capture_output=True, text=True)
        r2 = subprocess.run(["kicad-cli", "pcb", "export", "drill", "-o", g, "--format", "excellon", "--excellon-separate-th",
                             "--drill-origin", "absolute", pcb], capture_output=True, text=True)
        files = [os.path.basename(p) for p in glob.glob(g + "*")]
        want = ["-F_Cu.gbr", "-In1_Cu.gbr", "-In2_Cu.gbr", "-B_Cu.gbr", "-F_Mask.gbr", "-B_Mask.gbr", "-F_Silkscreen.gbr",
                "-B_Silkscreen.gbr", "-Edge_Cuts.gbr"]
        gb = [f for f in files if f.endswith(".gbr")]
        for w in want:
            if not any(f.endswith(w) for f in files):
                prob.append("Gerber layer %s missing (%d files: %s)" % (w, len(files), (r.stdout + r.stderr)[-120:]))
        drl = sorted(glob.glob(g + "*.drl"))
        if len(drl) < 2:
            prob.append("expected a plated and an unplated drill file, got %s %s" % ([os.path.basename(d) for d in drl], (r2.stdout + r2.stderr)[-120:]))
        hits = 0
        for d in drl:
            for line in open(d):
                if re.match(r"^X-?[\d.]+Y-?[\d.]+", line):
                    hits += 1                                                   # a routed slot (G85) is two coordinates on one line = one hole
        # holes that a footprint declares: vias + round pad holes + slotted pad holes
        want_hits = len(holes(b))
        if hits != want_hits:
            prob.append("drill files have %d hits, the board has %d holes (vias %d, pad holes %d)" % (
                hits, want_hits, sum(1 for h in holes(b) if h[0] == "via"), sum(1 for h in holes(b) if h[0] != "via")))
    return prob, len(gb), hits


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=pcbq.DEFAULT_PCB)
    ap.add_argument("--export", action="store_true", help="also run the Gerber / drill export and count the drill hits (about 10 s)")
    ap.add_argument("--strict", action="store_true", help="ignore the known-open baseline pcb/audit_known.json")
    ap.add_argument("--strict-smd", action="store_true", help="also fail on SMD pads that are solid to a pour (documented choice, see tests)")
    a = ap.parse_args()
    s = spec()
    b = pcbq.load(a.pcb)
    prob = []
    p, nh, nt = check_drills(b, s)
    prob += p
    p, nr = check_rings(b, s)
    prob += p
    mb = mask_bridges(a.pcb, s["min_mask_bridge"])
    prob += ["mask web < %.2f mm at (%.2f, %.2f): %s" % (s["min_mask_bridge"], x, y, d) for x, y, d in mb]
    at = acid_traps(b, s["min_junction_angle"])
    if len(at) > (0 if a.strict else pcbq.known("mfg", "acid_traps_max", 0)):
        prob += ["acid trap %s %s (%.3f, %.3f) %.0f deg (%s)" % (n, l, x, y, ang, k) for n, l, x, y, ang, k in at]
    vh = via_holes_near_pads(b, s["min_via_hole_to_pad"])
    ok_vh = set() if a.strict else set(pcbq.known("mfg", "via_hole_in_pad", []))
    prob += ["via hole %s (%.3f, %.3f) %.3f mm from %s pad %s copper (min %.2f)" % (n, x, y, g, r, pn, s["min_via_hole_to_pad"])
             for n, x, y, r, pn, g in vh if "%s %s" % (r, pn) not in ok_vh]
    sp = solid_pads(b)
    bad = sorted({(r, pn, n) for r, pn, n, l, tht in sp if tht and (r, pn) not in SOLID_PTH_OK})
    prob += ["solid (no thermal relief) through-hole pad %s %s (%s)" % x for x in bad]
    smd_solid = len({(r, pn) for r, pn, n, l, tht in sp if not tht})
    if a.strict_smd and smd_solid:
        prob.append("%d SMD pads are joined solid to a pour (no thermal relief)" % smd_solid)
    n_out = outline_loops(b)
    if n_out != 1:
        prob.append("Edge.Cuts forms %d closed outline(s), expected exactly 1" % n_out)
    msg = "%d holes in %d tools, %d THT rings, %d mask bridges < %.2f, %d acid traps, %d stacked overlaps, %d via holes near pads, %d solid TH pads, %d solid SMD pads, %d outline" % (
        nh, nt, nr, len(mb), s["min_mask_bridge"], len(at), len(stacked(b)), len(vh), len(bad), smd_solid, n_out)
    if a.export:
        p, ng, hits = export_and_count(b, a.pcb)
        prob += p
        msg += ", export %d gerbers / %d drill hits" % (ng, hits)
    pcbq.finish("mfg", prob, msg)


if __name__ == "__main__":
    main()
