#!/usr/bin/env python3
"""Freerouting round trip for the steno board (system python with pcbnew; Java 25 for the jar).

    python3 tools/fr_roundtrip.py [--in kicad/steno.kicad_pcb] [--out ~/.cache/steno-fr/routed.kicad_pcb]
                                  [--passes 5] [--threads 4] [--keep-tracks] [--work DIR]

 1. copy the board to a scratch dir, optionally keep existing (locked) tracks as fixed copper,
 2. GND is NOT given to Freerouting: GND pads/tracks become net-less obstacles and the zones are
    removed from the copy (Freerouting would treat the whole GND pour as a plane on both layers and
    could not route on B.Cu); GND is handled by vias into the pour afterwards,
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
ap.add_argument("--keep-tracks", action="store_true", help="keep existing tracks/vias as fixed copper")
ap.add_argument("--timeout", type=int, default=3600)
a = ap.parse_args()
for f in (JAR, JAVA):
    if not os.path.exists(f):
        sys.exit("missing %s (see the docstring: download + checksum)" % f)
os.makedirs(a.work, exist_ok=True)
name = os.path.splitext(os.path.basename(a.src))[0]
pcb = os.path.join(a.work, name + ".kicad_pcb")
dsn, ses = os.path.join(a.work, name + ".dsn"), os.path.join(a.work, name + ".ses")

if os.environ.get("FR_DSN_ONLY"):
    # child process: DSN copy with GND released and no zones (removing zones in the process that later
    # imports the SES breaks pcbnew with SWIG SwigPyObject errors)
    d = pcbnew.LoadBoard(pcb)
    gnd = d.FindNet("GND").GetNetCode()
    for fp in d.GetFootprints():
        for p in fp.Pads():
            if p.GetNetCode() == gnd:
                p.SetNetCode(0)
    for t in list(d.GetTracks()):
        if t.GetNetCode() == gnd:
            t.SetNetCode(0)
    for z in list(d.Zones()):
        d.Remove(z)
    assert pcbnew.ExportSpecctraDSN(d, dsn)
    sys.exit(0)

shutil.copy(a.src, pcb)
pro = os.path.splitext(a.src)[0] + ".kicad_pro"       # net classes (widths, clearances) come from the project
if os.path.exists(pro):
    shutil.copy(pro, os.path.join(a.work, name + ".kicad_pro"))
for f in (dsn, ses):
    if os.path.exists(f):
        os.remove(f)
b = pcbnew.LoadBoard(pcb)
if not a.keep_tracks:
    for t in list(b.GetTracks()):
        if t.Type() != pcbnew.PCB_VIA_T or t.GetNetname() != "GND":       # keep the GND rim stitching vias
            b.Remove(t)
for t in b.GetTracks():
    t.SetLocked(True)                                                       # (type protect) in the DSN
b.Save(pcb)
del b
subprocess.run([sys.executable] + sys.argv, env=dict(os.environ, FR_DSN_ONLY="1"), check=True)

cmd = ["nice", "-n", "10", JAVA, "-Djava.awt.headless=true", "-Xmx" + a.heap, "-jar", JAR, "--gui.enabled=false",
       "-de", dsn, "-do", ses, "-mp", str(a.passes), "-mt", str(a.threads)]
print("running:", " ".join(cmd), flush=True)
t0 = time.time()
r = subprocess.run(cmd, capture_output=True, text=True, timeout=a.timeout)
open(os.path.join(a.work, "freerouting.log"), "w").write(r.stdout + r.stderr)
print("freerouting exit %d in %.0f s; log %s" % (r.returncode, time.time() - t0, os.path.join(a.work, "freerouting.log")))
if not os.path.exists(ses):
    sys.exit("no SES written")

b = pcbnew.LoadBoard(pcb)
assert pcbnew.ImportSpecctraSES(b, ses)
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
