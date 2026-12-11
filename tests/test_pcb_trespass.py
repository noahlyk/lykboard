"""No trespassing (`pcb/tools/check_trespass.py`): copper of a net must not run between or under the pads of a 2-pad part it
does not belong to.  The definition and its exceptions are in that script's docstring; the numbers are `house.part_keepout_*`
in `pcb/fab_spec.json`.  Negative controls are synthetic boards: a track that threads the two pads fails, the same track
on the other side of the part passes, an own-net track passes, and each exception is pinned both ways."""
import json
import os
import subprocess
import sys
import tempfile
import unittest

from common import PCB, TOOLS, board, jload, pcbnew
from synth import Synth

sys.path.insert(0, TOOLS)

# a 0603-like part at (30, 30) on B.Cu: pads 0.8 x 0.95 mm, centres 1.6 mm apart (gap between the pads 0.8 mm);
# hull x 28.8 .. 31.2, y 29.525 .. 30.475
PADS = [("1", (-0.8, 0), (0.8, 0.95), "P"), ("2", (0.8, 0), (0.8, 0.95), "Q")]


def ct():
    pcbnew()
    import check_trespass
    return check_trespass


def part(s, ref="C1", xy=(30, 30), pads=PADS, layer="B.Cu"):
    return s.part(ref, "100n", xy, pads, layer=layer)


def found(s):
    return [(f["ref"], f["net"], f["kind"], f["zone"]) for f in ct().trespassers(s.b)]


class Definition(unittest.TestCase):
    def test_the_numbers_come_from_the_fab_spec_and_are_sane(self):
        h = jload(os.path.join(PCB, "fab_spec.json"))["house"]
        self.assertEqual(ct().house()["part_keepout_margin"], h["part_keepout_margin"])
        self.assertGreaterEqual(h["part_keepout_margin"], h["clearance"], "never looser than the house clearance")
        self.assertLessEqual(h["part_keepout_margin"], 0.3, "a wider margin starts to fence in the neighbouring parts")
        self.assertIn("C", h["part_keepout_refs"])
        self.assertIn("R", h["part_keepout_refs"])

    def test_the_keepout_is_the_convex_hull_of_the_pads_per_layer(self):
        s = Synth(size=60)
        part(s)
        ko = ct().keepouts(s.b)
        self.assertEqual([(k["ref"], k["layer"], k["nets"]) for k in ko], [("C1", "B.Cu", ["P", "Q"])])
        xs, ys = [p[0] for p in ko[0]["hull"]], [p[1] for p in ko[0]["hull"]]
        self.assertAlmostEqual(min(xs), 28.8, delta=0.01)             # outer pad edges: 30 -+ (0.8 + 0.4)
        self.assertAlmostEqual(max(xs), 31.2, delta=0.01)
        self.assertAlmostEqual(max(ys) - min(ys), 0.95, delta=0.01)


class NegativeControls(unittest.TestCase):
    def test_a_track_between_the_two_pads_with_clearance_is_allowed(self):
        s = Synth(size=60)
        part(s)
        s.track("X", "B.Cu", (30, 20), (30, 40), 0.2)              # 0.3 mm to either pad
        self.assertEqual(found(s), [])

    def test_a_track_between_the_pads_but_too_close_to_one_fails(self):
        s = Synth(size=60)
        part(s)
        s.track("X", "B.Cu", (30.15, 20), (30.15, 40), 0.2)        # 0.15 mm to pad 2
        self.assertEqual(found(s), [("C1", "X", "track", "ring")])

    def test_a_sensitive_net_between_the_pads_fails(self):
        s = Synth(size=60)
        part(s)
        s.track("QSPI_CLK", "B.Cu", (30, 20), (30, 40), 0.2)
        self.assertEqual(found(s), [("C1", "QSPI_CLK", "track", "core")])

    def test_the_same_track_on_the_other_side_of_the_part_passes(self):
        s = Synth(size=60)
        part(s)
        s.track("X", "B.Cu", (33, 20), (33, 40), 0.2)             # 1.8 mm beside the hull
        s.track("X", "B.Cu", (20, 33), (40, 33), 0.2)             # 2.5 mm below it
        self.assertEqual(found(s), [])

    def test_a_track_of_one_of_the_parts_own_nets_may_pass_between_its_pads(self):
        s = Synth(size=60)
        part(s)
        s.track("P", "B.Cu", (30, 20), (30, 40), 0.2)
        s.track("Q", "B.Cu", (30.2, 20), (30.2, 40), 0.2)
        self.assertEqual(found(s), [])

    def test_the_other_copper_layer_is_not_covered(self):
        s = Synth(size=60)
        part(s)
        s.track("X", "F.Cu", (30, 20), (30, 40), 0.2)
        self.assertEqual(found(s), [])

    def test_the_margin_is_measured_to_the_copper_edge(self):
        s = Synth(size=60)
        part(s)
        h = ct().house()
        top = 30 - 0.475                                          # hull edge (y = 29.525)
        s.track("X", "B.Cu", (20, top - h["part_keepout_margin"] - 0.1 + 0.03), (40, top - h["part_keepout_margin"] - 0.1 + 0.03), 0.2)
        self.assertEqual(found(s), [("C1", "X", "track", "ring")], "copper edge 0.03 mm inside the margin")
        s2 = Synth(size=60)
        part(s2)
        s2.track("X", "B.Cu", (20, top - h["part_keepout_margin"] - 0.1 - 0.03), (40, top - h["part_keepout_margin"] - 0.1 - 0.03), 0.2)
        self.assertEqual(found(s2), [], "copper edge 0.03 mm outside the margin")

    def test_a_via_in_the_gap_or_next_to_the_pads_fails_a_via_beyond_the_margin_passes(self):
        s = Synth(size=60)
        part(s)
        s.via("X", (30, 30))
        s.via("Y", (30, 31.0))                                    # 0.525 mm below the hull edge, minus the 0.3 radius: copper edge 0.225 away
        s.via("W", (34.2, 30))                                    # 3 mm beside the hull: far
        s.via("V", (30, 30.9))                                    # copper edge 0.125 from the hull: inside the margin
        s.via("Z", (30, 34))
        got = found(s)
        self.assertIn(("C1", "X", "via", "core"), got)
        self.assertIn(("C1", "V", "via", "ring"), got)
        self.assertEqual({g[1] for g in got}, {"X", "V"}, "Y (0.225 mm), W and Z are outside the 0.2 mm margin")

    def test_a_rotated_part_is_covered_by_its_true_hull_not_by_a_box(self):
        s = Synth(size=60)
        part(s, pads=[("1", (-1.0, -1.0), (0.8, 0.8), "P"), ("2", (1.0, 1.0), (0.8, 0.8), "Q")])        # 45 degree part
        s.track("X", "B.Cu", (28.0, 32.0), (28.6, 32.0), 0.2)       # in the empty corner of the bounding box, outside the hull
        self.assertEqual(found(s), [])
        s.track("X", "B.Cu", (28.0, 32.0), (32.0, 28.0), 0.2)       # through the middle of the hull
        self.assertEqual([g[1] for g in found(s)], ["X"])


class Exceptions(unittest.TestCase):
    """a track that has to reach a foreign pad of an adjacent part is not trespassing on this part unless it crosses its keepout"""

    def board(self):
        s = Synth(size=60)
        part(s)
        # a 1-pad part of net Y whose pad sits 0.4 mm below the hull: its copper is inside the margin ring of C1
        s.part("TP9", "tp", (30, 31.3), [("1", (0, 0), (0.6, 0.6), "Y")], layer="B.Cu")
        return s

    def test_an_escape_track_that_starts_in_its_own_pad_may_sit_in_the_ring(self):
        s = self.board()
        s.track("Y", "B.Cu", (30, 31.3), (36, 31.3), 0.2)          # leaves the pad sideways, 0.55 mm below the hull edge
        self.assertEqual(found(s), [])

    def test_the_same_track_without_an_end_in_a_pad_of_its_net_is_reported(self):
        s = self.board()
        s.track("Y", "B.Cu", (32.5, 30.95), (36, 30.95), 0.2)      # the same lane, but it only passes by (copper edge 0.375 .. ring)
        s.track("Y", "B.Cu", (24, 30.9), (28.5, 30.9), 0.2)
        self.assertEqual(found(s), [], "outside the margin: passes")
        s.track("Y", "B.Cu", (24, 30.7), (36, 30.7), 0.2)          # 0.125 mm of copper edge to the pads, no end in a Y pad
        self.assertEqual([g[3] for g in found(s)], ["ring"])

    def test_an_escape_track_may_run_through_the_gap_but_never_onto_a_pad(self):
        s = self.board()
        s.track("Y", "B.Cu", (30, 31.3), (30, 20), 0.2)            # starts in its pad and runs up through the gap of C1
        self.assertEqual(found(s), [])
        s.track("Y", "B.Cu", (30, 31.3), (30.8, 30), 0.2)          # onto C1's pad 2
        self.assertEqual([g[3] for g in found(s)], ["core"])

    def test_a_net_may_enter_the_keepout_of_a_part_it_connects_to(self):
        s = self.board()
        s.track("P", "B.Cu", (29.2, 28), (29.2, 32), 0.2)          # P is a net of C1: allowed on C1 (and TP9 is a 1-pad part, no keepout)
        self.assertEqual(found(s), [])

    def test_parts_with_3_or_more_pads_are_not_covered(self):
        s = Synth(size=60)
        s.part("U1", "ic", (30, 30), [("1", (-0.8, 0), (0.8, 0.95), "P"), ("2", (0.8, 0), (0.8, 0.95), "Q"), ("3", (0, 1.5), (0.8, 0.95), "R")])
        s.track("X", "B.Cu", (30, 20), (30, 40), 0.2)
        self.assertEqual(found(s), [], "pads of ICs are policed by DRC clearance, not by this rule")

    def test_a_single_test_pad_has_no_gap_to_thread_but_a_group_has(self):
        s = Synth(size=60)
        s.part("TP1", "tp", (30, 30), [("1", (0, 0), (1.0, 1.0), "A")], layer="B.Cu")
        s.track("X", "B.Cu", (30, 20), (30, 40), 0.2)
        self.assertEqual(found(s), [], "lone test pad: track passes through its body? it is the pad's own area, DRC handles it")
        s2 = Synth(size=60)
        s2.part("TP1", "tp", (29.2, 30), [("1", (0, 0), (1.0, 1.0), "A")], layer="B.Cu")
        s2.part("TP2", "tp", (30.8, 30), [("1", (0, 0), (1.0, 1.0), "B")], layer="B.Cu")
        s2.track("X", "B.Cu", (30, 20), (30, 40), 0.2)             # between the two test pads
        self.assertEqual(found(s2), [("TP1+TP2", "X", "track", "core")])


class Script(unittest.TestCase):
    def run_script(self, s, *extra):
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR") or os.path.expanduser("~/.cache/tmp")) as d:
            p = os.path.join(d, "t.kicad_pcb")
            s.save(p)
            return subprocess.run([sys.executable, "-I", os.path.join(TOOLS, "check_trespass.py"), "--pcb", p, *extra],
                                  capture_output=True, text=True)

    def test_exit_code_and_one_line_summary(self):
        bad = Synth(size=60)
        part(bad)
        bad.track("X", "B.Cu", (30.15, 20), (30.15, 40), 0.2)
        r = self.run_script(bad)
        self.assertEqual(r.returncode, 1, r.stdout)
        self.assertRegex(r.stdout.strip().splitlines()[-1], r"^trespass: 1 trespassers \(\d+ keepouts, margin 0\.20 mm, 0 known\)$")
        good = Synth(size=60)
        part(good)
        good.track("X", "B.Cu", (33, 20), (33, 40), 0.2)
        r = self.run_script(good)
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertTrue(r.stdout.strip().startswith("trespass: 0 trespassers"))


class RealBoard(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.b = board()

    def test_no_copper_trespasses_on_a_part_except_the_documented_known_findings(self):
        """0 trespassers on the routed board beyond pcb/audit_known.json "trespass" (each listed finding is explained there)"""
        m = ct()
        known = set(jload(os.path.join(PCB, "audit_known.json")).get("trespass", {}).get("findings", []))
        got = {"%s %s" % (f["ref"], f["net"]) for f in m.trespassers(self.b)}
        self.assertEqual(got - known, set(), "new trespassers")
        self.assertEqual(known - got, set(), "a known finding that is gone: remove it from audit_known.json")

    def test_the_standalone_script_passes_and_the_strict_run_reports_the_known_ones(self):
        script = os.path.join(TOOLS, "check_trespass.py")
        ok = subprocess.run([sys.executable, "-I", script], capture_output=True, text=True)
        self.assertEqual(ok.returncode, 0, ok.stdout)
        self.assertIn("trespass: 0 trespassers", ok.stdout)
        known = jload(os.path.join(PCB, "audit_known.json")).get("trespass", {}).get("findings", [])
        strict = subprocess.run([sys.executable, "-I", script, "--strict"], capture_output=True, text=True)
        self.assertEqual(strict.returncode, 1 if known else 0)

    def test_the_part_keepouts_cover_every_two_pad_passive(self):
        ko = ct().keepouts(self.b)
        refs = {k["ref"] for k in ko}
        self.assertGreater(len(ko), 250, "186 caps, 85 resistors, diode, fuse, ferrite, 2 jumper pads")
        for must in ("C150", "C163", "R17", "FB1"):
            self.assertIn(must, refs)

    def test_check_all_runs_it(self):
        with open(os.path.join(TOOLS, "check_all.sh")) as f:
            self.assertIn("check_trespass.py", f.read())


class ExporterAgreesWithTheChecker(unittest.TestCase):
    """the Rust router gets its keep-outs from export_board.py: same hulls, same nets, same margin as the checker"""

    def test_the_exported_keepouts_are_the_checkers(self):
        m = ct()
        b = board()
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR") or os.path.expanduser("~/.cache/tmp")) as d:
            out = os.path.join(d, "board.json")
            r = subprocess.run([sys.executable, "-I", os.path.join(PCB, "router", "export_board.py"),
                                os.path.join(PCB, "kicad", "steno.kicad_pcb"), out], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stderr[-600:])
            j = jload(out)
        self.assertEqual(j["keepout_margin"], m.house()["part_keepout_margin"])
        mine = m.keepouts(b)
        # rev C: the exporter also lists the radio's antenna keep-out zone (a rule area, one per copper layer); it is not a part keep-out
        exported = [k for k in j["keepouts"] if k["ref"] != "antenna keep-out"]
        self.assertEqual(len(j["keepouts"]) - len(exported), 2)
        self.assertEqual(len(exported), len(mine))
        for a, c in zip(exported, mine):
            self.assertEqual((a["ref"], a["layer"]), (c["ref"], c["layer"]))
            self.assertEqual(a["nets"], c["codes"])
            self.assertEqual(len(a["hull"]), len(c["hull"]))
            for p, q in zip(a["hull"], c["hull"]):
                self.assertAlmostEqual(p[0], q[0], places=5)
                self.assertAlmostEqual(p[1], q[1], places=5)


if __name__ == "__main__":
    unittest.main()
