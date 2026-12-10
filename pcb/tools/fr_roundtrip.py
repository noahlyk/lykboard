#!/usr/bin/env python3
"""Freerouting round trip for the lykboard (system python with pcbnew; Java 25 for the jar).

    python3 tools/fr_roundtrip.py [--in kicad/steno.kicad_pcb] [--out ~/.cache/steno-fr/routed.kicad_pcb]
                                  [--passes 5] [--threads 4] [--keep-tracks] [--work DIR]

 1. copy the board to a scratch dir, optionally keep existing (locked) tracks as fixed copper,
 2. 2 layers: the zones are removed from the copy (Freerouting would treat the whole GND pour as a plane on
    both layers and could not route B.Cu) and the GND net class "Ground" is not routed (-inc Ground): GND
    copper stays an obstacle, GND reaches the pours through the vias route.py places.  (Releasing GND to
    net-less copper, the earlier trick, lets Freerouting route through those vias: shorts.)
    4 layers (--planes): the same, plus the F.Cu +3V3A pour stays as a plane; In1/In2 are not routed, In2 is (route.py keeps it out of the key area),
 3. export Specctra DSN (pcbnew.ExportSpecctraDSN), run the Freerouting 2.5.0 JAR headless on Java 25,
 4. import the SES into the ORIGINAL copy (pcbnew.ImportSpecctraSES), refill the zones, print the
    pcbnew ratsnest and the unconnected nets, save to --out.
It never writes into kicad/ unless you point --out there.

Why the jar and Java 25: the native freerouting-cli 2.5.0 dies in BoardSnapshotManager.serialize
(GraalVM SerializationConstructorAccessor missing for ComponentOutline) and then hangs; the jar is
class version 69 so it needs Java 25 (the system jre21 gives UnsupportedClassVersionError).
Tools (user space, checksums verified): ~/.local/share/freerouting/2.5.0/freerouting-2.5.0.jar
(sha256 f6f51bb0...e3c7, GitHub asset digest) and ~/.local/share/freerouting/jre25 (Temurin 25.0.5.1,
sha256 2edef9e4...acf from the Adoptium API).  Flags that matter: -Djava.awt.headless=true
--gui.enabled=false (without them the jar opens GUI classes and aborts after the fanout stage).
"""
import argparse, collections, os, shutil, subprocess, sys, time
import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
FR = os.path.expanduser("~/.local/share/freerouting")
JAR = os.path.join(FR, "2.5.0", "freerouting-2.5.0.jar")
JAVA = os.path.join(FR, "jre25", "bin", "java")

ap = argparse.ArgumentParser()
ap.add_argument("--in", dest="src", default=os.path.join(ROOT, "kicad", "steno.kicad_pcb"))
ap.add_argument("--out", default=os.path.expanduser("~/.cache/steno-fr/routed.kicad_pcb"))
ap.add_argument("--work", default=os.path.expanduser("~/.cache/steno-fr/work"))
ap.add_argument("--passes", type=int, default=5)
ap.add_argument("--threads", type=int, default=4)
ap.add_argument("--heap", default="3g")
ap.add_argument("--resume", action="store_true", help="keep existing tracks as they are (locked ones stay fixed, the rest may be rerouted)")
ap.add_argument("--keep-tracks", action="store_true", help="keep existing tracks/vias as fixed copper")
ap.add_argument("--planes", action="store_true", help="4 layers: keep GND on In1/In2 and the F.Cu +3V3A pour as "
                "planes (Freerouting fans out to them) instead of releasing GND")
ap.add_argument("--timeout", type=int, default=3600)
ap.add_argument("--job-timeout", default="", help="Freerouting's own limit (hh:mm:ss): it stops and still writes the session")
a = ap.parse_args()
for f in (JAR, JAVA):
    if not os.path.exists(f):
        sys.exit("missing %s (see the docstring: download + checksum)" % f)
os.makedirs(a.work, exist_ok=True)
name = os.path.splitext(os.path.basename(a.src))[0]
pcb = os.path.join(a.work, name + ".kicad_pcb")
dsn, ses = os.path.join(a.work, name + ".dsn"), os.path.join(a.work, name + ".ses")

if os.environ.get("FR_DSN_ONLY"):
    # child process: DSN copy without zones (removing zones in the process that later imports the SES, or
    # touching footprints after removing them, breaks pcbnew's SWIG proxies)
    d = pcbnew.LoadBoard(pcb)
    # GND stays a net (its pads, vias and tracks are obstacles) but is not routed (-inc Ground): route.py puts a
    # GND via at every GND pad.  All GND pours go (as planes they would block a whole layer, and Freerouting
    # flags every other-net via through an inner GND plane as a violation and crawls).  --planes (4 layers): the
    # F.Cu +3V3A pour stays (as a plane), In1/In2 are marked power layers (not routed).
    # keep-outs the router must respect (Freerouting does not know them): no tracks on the inner planes, none within
    # 0.75 mm of the board edge (vias may pass)
    ol = pcbnew.SHAPE_POLY_SET(); d.GetBoardPolygonOutlines(ol, True)
    inn = pcbnew.SHAPE_POLY_SET(ol); inn.Inflate(-pcbnew.FromMM(0.75), pcbnew.CORNER_STRATEGY_ROUND_ALL_CORNERS, pcbnew.FromMM(0.05))
    band = pcbnew.SHAPE_POLY_SET(ol); band.BooleanSubtract(inn); band.Simplify()
    # (no keep-out on In1/In2: they are exported as (type power) layers, and a keep-out there makes Freerouting
    # flag every through via as a violation, which cripples the run)
    for lay, shape in ((pcbnew.F_Cu, band), (pcbnew.B_Cu, band)):
        ek = pcbnew.ZONE(d)
        ek.SetIsRuleArea(True); ek.SetLayer(lay)
        ek.SetDoNotAllowTracks(True); ek.SetDoNotAllowVias(False); ek.SetDoNotAllowPads(False)
        ek.SetDoNotAllowZoneFills(False); ek.SetDoNotAllowFootprints(False)
        ek.Outline().Append(pcbnew.SHAPE_POLY_SET(shape))
        d.Add(ek)
    # mounting holes: no tracks / vias within 1.6 mm of the centre: 0.5 mm of covered land beyond the 1.1 mm hole radius (tracks may pass under a standoff head, mask-covered)
    import math
    for fp_ in d.GetFootprints():
        if not fp_.GetReference().startswith("H"):
            continue
        c_ = fp_.GetPosition()
        circ = pcbnew.SHAPE_POLY_SET(); circ.NewOutline()
        for k_ in range(24):
            a_ = 2 * math.pi * k_ / 24
            circ.Append(int(c_.x + pcbnew.FromMM(1.6) * math.cos(a_)), int(c_.y + pcbnew.FromMM(1.6) * math.sin(a_)))
        for lay in (pcbnew.F_Cu, pcbnew.B_Cu):
            ek = pcbnew.ZONE(d)
            ek.SetIsRuleArea(True); ek.SetLayer(lay)
            ek.SetDoNotAllowTracks(True); ek.SetDoNotAllowVias(True); ek.SetDoNotAllowPads(False)
            ek.SetDoNotAllowZoneFills(False); ek.SetDoNotAllowFootprints(False)
            ek.Outline().Append(pcbnew.SHAPE_POLY_SET(circ))
            d.Add(ek)
    # board cut-outs (the LED windows): copper stays 0.3 mm off their edges
    for i_ in range(ol.HoleCount(0)):
        h_ = ol.Hole(0, i_)
        xs = [h_.CPoint(j).x for j in range(h_.PointCount())]; ys = [h_.CPoint(j).y for j in range(h_.PointCount())]
        x0, y0, x1, y1 = min(xs) - pcbnew.FromMM(0.24), min(ys) - pcbnew.FromMM(0.24), max(xs) + pcbnew.FromMM(0.24), max(ys) + pcbnew.FromMM(0.24)
        for lay in (pcbnew.F_Cu, pcbnew.B_Cu):
            ek = pcbnew.ZONE(d)
            ek.SetIsRuleArea(True); ek.SetLayer(lay)
            ek.SetDoNotAllowTracks(True); ek.SetDoNotAllowVias(True); ek.SetDoNotAllowPads(False)
            ek.SetDoNotAllowZoneFills(False); ek.SetDoNotAllowFootprints(False)
            rect = pcbnew.SHAPE_POLY_SET(); rect.NewOutline()
            for x_, y_ in ((x0, y0), (x1, y0), (x1, y1), (x0, y1)):
                rect.Append(x_, y_)
            ek.Outline().Append(rect)
            d.Add(ek)
    for z in list(d.Zones()):             # same for an In1/In2 keep-out already in the input board
        if z.GetIsRuleArea() and z.GetLayer() in (pcbnew.In1_Cu, pcbnew.In2_Cu):
            d.Remove(z)
    for z in list(d.Zones()):
        if z.GetIsRuleArea() and z.GetZoneName() == "mcu_escape":     # DRC scope only, not a keep-out
            d.Remove(z)
    for z in list(d.Zones()):
        if not z.GetIsRuleArea():              # all pours / planes: the router sees only pads, vias, tracks
            d.Remove(z)
    assert pcbnew.ExportSpecctraDSN(d, dsn)
    # KiCad 10 writes multi-class names ("Ground,Default"): -inc Ground only matches the bare name, so without
    # this rename Freerouting routes GND (hundreds of stray GND tracks, some at the board edge)
    import re
    t = open(dsn).read()
    # KiCad 10 writes multi-class names ("Ground,Default"): -inc matches only bare names
    t = re.sub(r"\(class (Ground|Analog_3V3A|USB_HS)[^ ]* ", r"(class \1 ", t)
    t = re.sub(r"\(layer (In\d\.Cu)(\s*)\(type signal\)", r"(layer \1\2(type power)", t)      # inner planes: never routed
    # no via closer than 0.2 mm to an SMD pad of another net (KiCad exports no such rule; fab_spec via_pad.gap_other)
    t = t.replace("(clearance 37.5 (type smd_smd))", "(clearance 37.5 (type smd_smd))\n      (clearance 200 (type via_smd))", 1)
    assert "(type via_smd)" in t
    assert "(class Ground " in t
    # Freerouting gets a TWO-layer board: In1 (solid GND) and In2 (planes) are taken out of the DSN altogether.  Marking
    # them (type power) does not stop Freerouting 2.5 from routing on them, and a keep-out on them blocks every via.
    # (Through vias still connect F.Cu and B.Cu; the planes' own copper is not in the DSN.)
    def drop(text, start):            # remove every s-expression that starts with a match of `start`
        out, i = [], 0
        for m in re.finditer(start, text):
            if m.start() < i:
                continue
            depth, j = 0, m.start()
            while True:
                depth += {"(": 1, ")": -1}.get(text[j], 0)
                j += 1
                if not depth:
                    break
            out.append(text[i:m.start()])
            i = j
        return "".join(out) + text[i:]
    t = drop(t, r"\(layer In\d\.Cu\s+\(type")
    for kind in ("shape", "keepout", "wire_keepout", "via_keepout", "wire", "plane"):
        t = drop(t, r'\(%s (?:"[^"]*" )?\((?:circle|path|polygon|rect) In\d\.Cu' % kind)
    assert not re.search(r"\((?:circle|path|polygon|rect) In\d\.Cu", t)
    open(dsn, "w").write(t)
    sys.exit(0)

shutil.copy(a.src, pcb)
pro = os.path.splitext(a.src)[0] + ".kicad_pro"       # net classes (widths, clearances) come from the project
if os.path.exists(pro):
    shutil.copy(pro, os.path.join(a.work, name + ".kicad_pro"))
for f in (dsn, ses):
    if os.path.exists(f):
        os.remove(f)
b = pcbnew.LoadBoard(pcb)
if not a.keep_tracks and not a.resume:
    for t in list(b.GetTracks()):
        if t.Type() != pcbnew.PCB_VIA_T or t.GetNetname() != "GND":       # keep the GND rim stitching vias
            b.Remove(t)
if not a.resume:
    for t in b.GetTracks():
        t.SetLocked(True)                                                       # (type protect) in the DSN
b.Save(pcb)
del b
subprocess.run([sys.executable] + sys.argv, env=dict(os.environ, FR_DSN_ONLY="1"), check=True)

cmd = ["nice", "-n", "10", JAVA, "-Djava.awt.headless=true", "-Xmx" + a.heap, "-jar", JAR, "--gui.enabled=false",
       "-de", dsn, "-do", ses, "-mp", str(a.passes), "-mt", str(a.threads)] + ["-inc", "Ground,Analog_3V3A,USB_HS"]
if a.job_timeout:
    cmd.append("--router.job_timeout=" + a.job_timeout)
if a.resume:
    cmd.append("--router.fanout.enabled=false")      # already fanned out; the stage costs 1-2 minutes of every run
print("running:", " ".join(cmd), flush=True)
t0 = time.time()
with open(os.path.join(a.work, "freerouting.log"), "w") as log:            # streamed: watch it while it runs
    r = subprocess.run(cmd, stdout=log, stderr=subprocess.STDOUT, timeout=a.timeout)
print("freerouting exit %d in %.0f s; log %s" % (r.returncode, time.time() - t0, os.path.join(a.work, "freerouting.log")))
if not os.path.exists(ses):
    sys.exit("no SES written")

b = pcbnew.LoadBoard(pcb)
assert pcbnew.ImportSpecctraSES(b, ses)
for v in b.GetTracks():        # the DSN had two layers, so the session's vias come back as "buried" F.Cu - B.Cu ones
    if v.Type() == pcbnew.PCB_VIA_T:
        v.SetViaType(pcbnew.VIATYPE_THROUGH)
        v.SetLayerPair(pcbnew.F_Cu, pcbnew.B_Cu)
for z in b.Zones():
    z.SetIslandRemovalMode(pcbnew.ISLAND_REMOVAL_MODE_ALWAYS)
pcbnew.ZONE_FILLER(b).Fill(b.Zones())
c = b.GetConnectivity()
c.RecalculateRatsnest()
print("ratsnest (pcbnew):", c.GetUnconnectedCount(False))
trk = list(b.GetTracks())
print("tracks %d, vias %d" % (sum(t.Type() == pcbnew.PCB_TRACE_T for t in trk), sum(t.Type() == pcbnew.PCB_VIA_T for t in trk)))
b.Save(a.out)
print("saved", a.out, "(run kicad-cli pcb drc on it; GND pads still need vias into the pour)")
