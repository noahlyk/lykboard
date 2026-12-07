"""JLCPCB assembly files (pcb/tools/make_jlc_assembly.py): headers, coverage, coordinate and rotation convention, exclusions,
and the committed parts snapshot (pcb/jlc_parts.json) covers every LCSC number of the BOM.  Offline; nothing is uploaded."""
import csv
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

from common import KICAD, PCB, ROOT, TOOLS, jload, pcbnew

sys.path.insert(0, TOOLS)
MADE = []


def tearDownModule():
    for d in MADE:
        shutil.rmtree(d, ignore_errors=True)


def run(*args):
    d = tempfile.mkdtemp(prefix="jlcasm-")
    MADE.append(d)
    r = subprocess.run([sys.executable, "-I", os.path.join(TOOLS, "make_jlc_assembly.py"), "--out", d, *args],
                       capture_output=True, text=True)
    assert r.returncode == 0, r.stderr[-400:]
    return d


def rd(d, name):
    return list(csv.DictReader(open(os.path.join(d, name))))


class JlcAssembly(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        pcbnew()
        cls.d = run()

    def test_headers_are_jlcs(self):
        self.assertEqual(open(os.path.join(self.d, "bom-jlcpcb.csv")).readline().strip(),
                         '"Comment","Designator","Footprint","LCSC Part #"')
        self.assertEqual(open(os.path.join(self.d, "cpl-jlcpcb.csv")).readline().strip(),
                         "Designator,Mid X,Mid Y,Layer,Rotation")

    def test_cpl_covers_every_populated_part_and_nothing_else(self):
        bom = list(csv.DictReader(open(os.path.join(KICAD, "bom.csv"))))
        want = {ref for r in bom if r["populate"] == "yes" and r["supplier_pn"].startswith("C") for ref in r["refs"].split()}
        self.assertEqual([r["refs"] for r in bom if r["populate"] == "yes" and not r["supplier_pn"].startswith("C")], ["U304", "U401"], "the parts bought outside LCSC")
        cpl = rd(self.d, "cpl-jlcpcb.csv")
        got = [r["Designator"] for r in cpl]
        self.assertEqual(len(got), len(set(got)))
        self.assertEqual(set(got), want)
        self.assertFalse({"J400", "J2"} & set(got), "DNP rows are excluded")
        self.assertFalse([g for g in got if re.match(r"(SW|H|PP|TP)\d", g)], "switches, holes, pad pairs, test pads are not assembled")
        self.assertEqual({r["Layer"] for r in cpl}, {"Bottom"})

    def test_bom_matches_cpl(self):
        bom = rd(self.d, "bom-jlcpcb.csv")
        refs = [x for r in bom for x in r["Designator"].split(",")]
        self.assertEqual(sorted(refs), sorted(r["Designator"] for r in rd(self.d, "cpl-jlcpcb.csv")))
        for r in bom:
            self.assertRegex(r["LCSC Part #"], r"^C\d+$")

    def test_coordinates_and_rotation_convention(self):
        """Mid X = board X (unmirrored), Mid Y = -KiCad Y, rotation = 180 - orientation (+ family correction), against pcbnew."""
        import make_jlc_assembly as m
        p = pcbnew()
        b = p.LoadBoard(os.path.join(KICAD, "steno.kicad_pcb"))
        cpl = {r["Designator"]: r for r in rd(self.d, "cpl-jlcpcb.csv")}
        for ref in ("R1", "C1", "U1", "U201", "U300", "U400", "J1"):
            f = b.FindFootprintByReference(ref)
            fix, _ = m.rot_fix(str(f.GetFPID().GetLibItemName()))
            self.assertAlmostEqual(float(cpl[ref]["Rotation"]), (180 - f.GetOrientationDegrees() + fix) % 360, places=3, msg=ref)
            # pad-centre vs footprint origin differ by at most a few mm; same sign convention as KiCad's own position file
            self.assertAlmostEqual(float(cpl[ref]["Mid X"]), f.GetPosition().x / 1e6, delta=3.0, msg=ref)
            self.assertAlmostEqual(float(cpl[ref]["Mid Y"]), -f.GetPosition().y / 1e6, delta=3.0, msg=ref)
        # passives: no correction, pad centre = origin
        self.assertAlmostEqual(float(cpl["R1"]["Mid X"]), b.FindFootprintByReference("R1").GetPosition().x / 1e6, places=3)

    def test_exclude_and_basic_only(self):
        d = run("--exclude", "U300", "C5270022", "Y1")
        got = {r["Designator"] for r in rd(d, "cpl-jlcpcb.csv")}
        self.assertFalse({"U300", "Y1"} & got)
        d2 = run("--basic-only")
        snap = jload(os.path.join(PCB, "jlc_parts.json"))["parts"]
        for r in rd(d2, "bom-jlcpcb.csv"):
            self.assertEqual(snap[r["LCSC Part #"]]["type"], "base", r["LCSC Part #"])

    def test_parts_snapshot_covers_the_bom(self):
        snap = jload(os.path.join(PCB, "jlc_parts.json"))["parts"]
        pns = {(r["supplier_pn"].split() or [""])[0] for r in csv.DictReader(open(os.path.join(KICAD, "bom.csv")))
               if r["populate"] == "yes" and r["supplier_pn"].startswith("C")}
        self.assertEqual(pns - set(snap), set())
        self.assertEqual({p: snap[p]["type"] for p in ("C1729", "C28323", "C19666", "C38523")}, {p: "base" for p in ("C1729", "C28323", "C19666", "C38523")})
        self.assertTrue(all(snap[p] for p in pns | {"C1729"}), "every BOM part is in JLC's library")


if __name__ == "__main__":
    unittest.main()
