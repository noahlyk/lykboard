#!/usr/bin/env python3
"""Small, local, scripted fixes for findings of the audit checkers (`check_mfg.py`, `check_connectivity.py`).

    python3 tools/audit_fix.py [--pcb kicad/steno.kicad_pcb] [--dry-run] STEP...

Steps (each is idempotent and prints what it changed):
  j2-relief     the 5 plated pads of J2 (the SWD pad row) get a per-pad thermal relief instead of the solid connection of
                the outer pours: they are hand-soldered pins (a header or wires) and a solid 4-layer connection steals the heat
  dedupe-stacked delete a segment lying entirely inside another of the same net / layer (doubled copper, 13 of them: 0.37 mm
                GND bars stacked on the 1.64 mm bars of the mux GND pins)
  vias-off-pads move every via whose drilled hole breaks into a pad (check_mfg.via_holes_near_pads) away from the pad by the
                overlap plus 0.02 mm, carrying the track ends that sit on the via centre; J1's shield pad is skipped
  c314          (datasheet audit) C314, the 2.2 uF on VDD12OTGHS, next to U300 pin 55: one B.Cu track, no via (was 13 mm and
                2 vias); the pin 54 +3V3 stub and the R330 GND via make room.  route_delta.sh runs it on the rev A board.
  u401          (datasheet audit) copper around U401 for the longer pads: C410 0.4 mm west, the QSPI_IO0 via out of the pads'
                way, the QSPI_IO1 via from under the package to beside pad 2
  u401-pads     U401's pin pads 0.5 mm past the body (tools/footprints.py); run after u401, in its own process
  vspi          the flash cannot run through the ESP32-S3's 14 ohm VDD_SPI switch: net BRAIN_VSPI becomes +3V3B, joined by a
                2.2 mm 0.4 mm F.Cu tie beside U400 pin 29 (schematic: generate.py)
  u400-silk     U400's small library pin-1 triangle goes: tools/silk.py draws the big dot in that spot
After a run: kicad-cli DRC, tools/check_spec.py, check_usb.py and the tests have to stay green (the caller runs them).
Needs python pcbnew; `git checkout kicad/steno.kicad_pro` after KiCad tools ran."""
import argparse
import math
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import pcbq  # noqa: E402
import check_mfg  # noqa: E402
import footprints  # noqa: E402
from pcbq import pcbnew, M  # noqa: E402


def j2_relief(b):
    n = 0
    f = b.FindFootprintByReference("J2")
    for p in f.Pads():
        if p.GetLocalZoneConnection() != pcbnew.ZONE_CONNECTION_THT_THERMAL:
            p.SetLocalZoneConnection(pcbnew.ZONE_CONNECTION_THT_THERMAL)
            n += 1
    return "J2: %d pad(s) set to thermal relief" % n


SKIP = ("J1", "U300", "Y1", "PP2")           # crowded fan-out and crystal area: not moved by script (see report)
SKIP_PADS = (("U202", "10"), ("U203", "11"), ("U203", "7"))   # U202 10: the nudge turns the 45 degree jog into an odd angle (test_route_polish); U203: next to the MUX_S0 column at x 252.25: moving either via breaks the 0.15 mm clearance (DRC) or shorts into a GND via


def vias_off_pads(b, margin=0.02):
    segs, vias = pcbq.tracks(b)
    done = []
    for _ in range(3):
        hits = [h for h in check_mfg.via_holes_near_pads(b, 0.0) if h[3] not in SKIP and (h[3], h[4]) not in SKIP_PADS]
        if not hits:
            break
        for net, x, y, ref, num, gap in hits:
            v = next((v for v in vias if abs(v.GetPosition().x / M - x) < 1e-3 and abs(v.GetPosition().y / M - y) < 1e-3), None)
            if v is None:
                continue
            pad = next(p for p in b.FindFootprintByReference(ref).Pads() if p.GetNumber() == num)
            bb = pad.GetBoundingBox()
            old = v.GetPosition()
            cx = min(max(old.x, bb.GetLeft()), bb.GetRight())                      # nearest point of the pad's box
            cy = min(max(old.y, bb.GetTop()), bb.GetBottom())
            dx, dy = old.x - cx, old.y - cy
            d = math.hypot(dx, dy)
            if d == 0:
                continue                                                           # centre inside the pad: not a nudge
            step = (-gap + margin) * M
            new = pcbnew.VECTOR2I(int(old.x + dx / d * step), int(old.y + dy / d * step))
            for t in segs:
                if t.GetNetname() == v.GetNetname():
                    if abs(t.GetStart().x - old.x) < 2000 and abs(t.GetStart().y - old.y) < 2000:
                        t.SetStart(new)
                    if abs(t.GetEnd().x - old.x) < 2000 and abs(t.GetEnd().y - old.y) < 2000:
                        t.SetEnd(new)
            v.SetPosition(new)
            done.append((net, old.x / M, old.y / M, new.x / M, new.y / M, ref, num))
    return done


def dedupe_stacked(b):
    """delete a track segment that lies entirely inside another segment of the same net, layer and direction (and is no
    wider): it adds no copper and only a redundant, doubled stub.  Returns [(net, layer, x, y, length mm)]"""
    segs, _ = pcbq.tracks(b)
    out, gone = [], set()
    for a in segs:
        for c in segs:
            if a is c or id(c) in gone or a.GetNetname() != c.GetNetname() or a.GetLayer() != c.GetLayer() or a.GetWidth() > c.GetWidth():
                continue
            cs, ce = c.GetStart(), c.GetEnd()
            dx, dy = ce.x - cs.x, ce.y - cs.y
            L2 = float(dx * dx + dy * dy)
            if not L2:
                continue
            ok = True
            for p in (a.GetStart(), a.GetEnd()):
                u = ((p.x - cs.x) * dx + (p.y - cs.y) * dy) / L2
                if not -1e-9 <= u <= 1 + 1e-9 or math.hypot(p.x - (cs.x + u * dx), p.y - (cs.y + u * dy)) > 2000:
                    ok = False
            if ok:
                out.append((a.GetNetname(), b.GetLayerName(a.GetLayer()), a.GetStart().x / M, a.GetStart().y / M, a.GetLength() / M))
                gone.add(id(a))
                b.Remove(a)
                break
    return out


def _pt(x, y):
    return pcbnew.VECTOR2I(int(round(x * M)), int(round(y * M)))


def _path(b, net, pts, w, layer="B.Cu"):
    for a, c in zip(pts, pts[1:]):
        t = pcbnew.PCB_TRACK(b)
        t.SetStart(_pt(*a)); t.SetEnd(_pt(*c)); t.SetWidth(int(round(w * M))); t.SetLayer(b.GetLayerID(layer))
        t.SetNet(b.FindNet(net)); t.SetLocked(True)
        b.Add(t)


def _via(b, net, x, y):
    v = pcbnew.PCB_VIA(b)
    v.SetPosition(_pt(x, y)); v.SetDrill(int(0.3 * M)); v.SetWidth(int(0.6 * M)); v.SetNet(b.FindNet(net)); v.SetLocked(True)
    b.Add(v)


def _ends(t):
    return [(p.x / M, p.y / M) for p in (t.GetStart(), t.GetEnd())]


def _in(box):
    return lambda p: box[0] <= p[0] <= box[2] and box[1] <= p[1] <= box[3]


def _pick(b, net, box, both=False):
    """tracks and vias of `net` with an end (or both ends) in box (x0, y0, x1, y1)"""
    f = all if both else any
    return [t for t in b.GetTracks() if t.GetNetname() == net and f(map(_in(box), _ends(t)))]


def c314(b):
    cap = b.FindFootprintByReference("C314")
    if abs(cap.GetPosition().x / M - 170.65) < 0.01:
        return "C314: already beside pin 55"
    gone = [t for t in b.GetTracks() if t.GetNetname() == "VDD12OTGHS"]
    gone += _pick(b, "+3V3", (165.7, 139.8, 167.9, 141.45), both=True)          # pin 54's stub under R330.1
    gone += _pick(b, "GND", (168.4, 140.45, 170.2, 141.3))                       # R330.2 / C314.2 stubs and their via
    cap.SetPosition(_pt(170.65, 141.18))      # pads 0.2 mm above USB_DM (trespass margin)
    cap.SetOrientationDegrees(0)
    # tight but at house spec: 0.2 mm off R330's pads (trespass), 0.15 between +3V3, VDD12OTGHS and USB_DM
    _path(b, "+3V3", [(165.75, 141.05), (165.98, 141.05), (166.245, 141.315), (167.35, 141.315), (167.55, 141.115)], 0.18)
    _path(b, "+3V3", [(167.55, 141.115), (167.55, 139.85)], 0.35)
    _path(b, "VDD12OTGHS", [(164.825, 141.5), (165.9, 141.5), (166.035, 141.635), (169.6, 141.635), (169.875, 141.36)], 0.16)
    _path(b, "GND", [(168.425, 140.55), (169.0, 140.55), (169.35, 140.2)], 0.3)
    _via(b, "GND", 169.35, 140.2)
    _path(b, "GND", [(171.425, 141.18), (172.35, 141.18)], 0.3)
    _via(b, "GND", 172.35, 141.18)
    for t in gone:
        b.Remove(t)
    return "C314: moved beside pin 55 (%d tracks / vias replaced)" % len(gone)


def u401(b):
    cap = b.FindFootprintByReference("C410")
    x, y = cap.GetPosition().x / M, cap.GetPosition().y / M
    if abs(x - 209.24) < 0.01:
        return "U401 surroundings: already done"
    assert abs(x - 209.64) < 0.01 and abs(y - 151.795) < 0.01, (x, y)
    gone = _pick(b, "GND", (208.3, 151.7, 209.3, 151.9))                          # C410's GND stub and via
    vcc = cap.FindPadByNumber("1").GetNetname()            # BRAIN_VSPI then, +3V3B since the vspi step
    gone += _pick(b, vcc, (210.0, 151.7, 211.3, 151.9), both=True)
    gone += [t for t in _pick(b, "QSPI_IO0", (210.4, 154.7, 211.1, 155.6)) if max(p[1] for p in _ends(t)) > 154.9]
    gone += _pick(b, "QSPI_IO1", (217.3, 153.1, 217.6, 153.4))
    cap.SetPosition(_pt(209.24, 151.795))
    _path(b, vcc, [(211.25, 151.795), (209.72, 151.795)], 0.2)
    _path(b, vcc, [(209.95, 151.55), (209.72, 151.78), (209.72, 151.795)], 0.25)
    _path(b, "GND", [(208.76, 151.795), (208.76, 151.46), (208.3, 151.0)], 0.3)
    _via(b, "GND", 208.3, 151.0)
    _path(b, "QSPI_IO0", [(210.65, 148.05), (210.65, 154.4), (210.35, 154.7), (210.05, 154.7)], 0.25, "F.Cu")
    _path(b, "QSPI_IO0", [(210.05, 154.7), (210.95, 155.6)], 0.2)
    _via(b, "QSPI_IO0", 210.05, 154.7)
    _path(b, "QSPI_IO1", [(214.95, 155.75), (219.25, 155.75), (220.0, 155.0), (220.0, 153.065)], 0.25, "F.Cu")
    _path(b, "QSPI_IO1", [(220.0, 153.065), (218.75, 153.065)], 0.2)
    _via(b, "QSPI_IO1", 220.0, 153.065)
    gone += [t for t in _pick(b, "QSPI_IO0", (210.6, 147.9, 210.7, 148.2)) if t.GetLayerName() == "F.Cu"
             and sorted(round(p[1], 2) for p in _ends(t)) == [148.05, 154.85]]
    for t in gone:
        b.Remove(t)
    return "U401 surroundings: C410 and two QSPI vias moved (%d tracks / vias replaced)" % len(gone)


def u401_pads(b):
    footprints.wson_hand_solder(b.FindFootprintByReference("U401"))
    return "U401: pin pads %.1f mm past the body" % footprints.WSON_TOE


def u400_silk(b):
    footprints.drop_pin1_triangle(b.FindFootprintByReference("U400"))
    return "U400: library pin-1 triangle removed"


def vspi(b):
    b.FindFootprintByReference("U401").SetValue("W25Q01JVZEIQ")      # the 128 MB part (generate.py FLASH_PART)
    old = b.FindNet("BRAIN_VSPI")
    if old is None or not any(p.GetNetname() == "BRAIN_VSPI" for f in b.GetFootprints() for p in f.Pads()):
        return "BRAIN_VSPI: already part of +3V3B"
    new = b.FindNet("+3V3B")
    n = 0
    for it in [p for f in b.GetFootprints() for p in f.Pads()] + list(b.GetTracks()):
        if it.GetNetname() == "BRAIN_VSPI":
            it.SetNet(new)
            n += 1
    # the tie: from the +3V3B column at x 205.05 to the former VDD_SPI column at x 207.25, both split at the junction
    y, gone = 144.5, []
    for x in (205.05, 207.25):
        t = next(t for t in b.GetTracks() if t.GetClass() == "PCB_TRACK" and t.GetLayerName() == "F.Cu"
                 and all(abs(p[0] - x) < 0.001 for p in _ends(t)) and min(p[1] for p in _ends(t)) < y < max(p[1] for p in _ends(t)))
        a, c = _ends(t)
        _path(b, "+3V3B", [a, (x, y), c], t.GetWidth() / M, "F.Cu")
        gone.append(t)
    _path(b, "+3V3B", [(205.05, y), (207.25, y)], 0.4, "F.Cu")
    for t in gone:
        b.Remove(t)
    return "BRAIN_VSPI -> +3V3B: %d pads / tracks / vias, 2.2 mm tie at y %.1f" % (n, y)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--pcb", default=pcbq.DEFAULT_PCB)
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("steps", nargs="+", choices=["j2-relief", "vias-off-pads", "dedupe-stacked", "c314", "u401", "u401-pads", "u400-silk", "vspi", "pour-relief"])
    a = ap.parse_args()
    b = pcbq.load(a.pcb)
    for s in a.steps:
        if s in ("c314", "u401", "u401-pads", "u400-silk", "vspi"):
            print({"c314": c314, "u401": u401, "u401-pads": u401_pads, "u400-silk": u400_silk, "vspi": vspi}[s](b))
        elif s == "pour-relief":
            import pour_relief
            print("%d zone(s) set to thermal relief, %d pad(s) set solid" % pour_relief.apply(b))
        elif s == "j2-relief":
            print(j2_relief(b))
        elif s == "dedupe-stacked":
            for d in dedupe_stacked(b):
                print("removed %s %s (%.3f, %.3f) %.2f mm: inside another segment" % d)
        else:
            for d in vias_off_pads(b):
                print("via %s (%.3f, %.3f) -> (%.3f, %.3f) away from %s pad %s" % d)
    if not a.dry_run:
        b.Save(a.pcb)


if __name__ == "__main__":
    main()
