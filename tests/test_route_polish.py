"""Route polish (`pcb/tools/route_polish.py`): tidy copper without changing what is connected and without ever making
copper too close.  Synthetic boards (made with the helper of test_fab_spec) show each step working and, as negative
controls, that it refuses a change when a neighbour is in the way.  The last class gates the real board: no odd angles,
no stubs, no duplicate segments, spec clean."""
import os
import subprocess
import sys
import tempfile
import unittest

from common import KICAD, TOOLS, pcbnew
from test_fab_spec import M, make_board, need_kicad_cli, run_check

POLISH = os.path.join(TOOLS, "route_polish.py")
QUALITY = os.path.join(TOOLS, "route_quality.py")


def polish(src, out):
    r = subprocess.run([sys.executable, "-I", POLISH, "--in", src, "--out", out], capture_output=True, text=True)
    assert r.returncode == 0, r.stderr[-500:]


def segs(path):
    b = pcbnew().LoadBoard(path)
    return [(t.GetNetname(), t.GetLayerName(), t.GetStart().x / M, t.GetStart().y / M, t.GetEnd().x / M, t.GetEnd().y / M)
            for t in b.GetTracks() if t.GetClass() != "PCB_VIA"]


class Polish(unittest.TestCase):
    def setUp(self):
        need_kicad_cli()
        self.t = tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR"))
        self.dir = self.t.name

    def tearDown(self):
        self.t.cleanup()

    def run_polish(self, **kw):
        src, out = os.path.join(self.dir, "in.kicad_pcb"), os.path.join(self.dir, "out.kicad_pcb")
        make_board(src, **kw)
        polish(src, out)
        return out

    def test_an_odd_angle_run_becomes_straight_plus_45_with_the_same_ends(self):
        out = self.run_polish(tracks=[("A", "F.Cu", (10, 10), (20, 14), 0.2)])
        s = segs(out)
        self.assertGreaterEqual(len(s), 2)
        for _, _, x1, y1, x2, y2 in s:
            dx, dy = abs(x2 - x1), abs(y2 - y1)
            self.assertTrue(dx < 1e-3 or dy < 1e-3 or abs(dx - dy) < 1e-3, "segment at an odd angle: %s" % ((x1, y1, x2, y2),))
        pts = {(round(x1, 3), round(y1, 3)) for _, _, x1, y1, _, _ in s} | {(round(x2, 3), round(y2, 3)) for *_, x2, y2 in s}
        self.assertIn((10.0, 10.0), pts)
        self.assertIn((20.0, 14.0), pts)
        self.assertEqual(run_check(out)["violations"], [])

    def test_it_takes_the_other_dogleg_when_one_is_blocked(self):
        # the 45-first bend would pass 0.05 mm from track B; the straight-first one is clear
        out = self.run_polish(tracks=[("A", "F.Cu", (10, 10), (20, 14), 0.2), ("B", "F.Cu", (12.2, 10.0 + 2.5), (14, 12.5), 0.2)])
        self.assertEqual(run_check(out)["violations"], [])
        for n, _, x1, y1, x2, y2 in segs(out):
            if n == "A":
                dx, dy = abs(x2 - x1), abs(y2 - y1)
                self.assertTrue(dx < 1e-3 or dy < 1e-3 or abs(dx - dy) < 1e-3)

    def test_it_never_creates_a_violation_even_when_both_doglegs_are_blocked(self):
        # negative control: a blocker on each of the two possible bends (the original run is clear of both): the odd run stays, nothing gets closer than the spec
        blockers = [("B", "F.Cu", (12.3, 12.4), (12.6, 12.4), 0.2), ("C", "F.Cu", (16.7, 10.9), (17.1, 10.9), 0.2)]
        src, out = os.path.join(self.dir, "in.kicad_pcb"), os.path.join(self.dir, "out.kicad_pcb")
        make_board(src, tracks=[("A", "F.Cu", (10, 10), (20, 14), 0.2)] + blockers)
        polish(src, out)
        self.assertEqual(run_check(src)["violations"], [], "the blockers themselves must be legal")
        self.assertEqual(run_check(out)["violations"], [])
        self.assertEqual([x for x in segs(out) if x[0] == "A"], [x for x in segs(src) if x[0] == "A"])

    STAIRS = [("A", "F.Cu", (10, 10), (14, 10), 0.2), ("A", "F.Cu", (14, 10), (14, 10.2), 0.2), ("A", "F.Cu", (14, 10.2), (18, 10.2), 0.2),
              ("A", "F.Cu", (18, 10.2), (18, 10.4), 0.2), ("A", "F.Cu", (18, 10.4), (22, 10.4), 0.2)]

    def test_a_staircase_of_nubs_becomes_one_bend(self):
        out = self.run_polish(tracks=self.STAIRS)
        a = [x for x in segs(out) if x[0] == "A" and abs(x[2] - x[4]) + abs(x[3] - x[5]) > 1e-3]
        self.assertLessEqual(len(a), 2, a)
        xs = {(round(x[2], 2), round(x[3], 2)) for x in a} | {(round(x[4], 2), round(x[5], 2)) for x in a}
        self.assertIn((10.0, 10.0), xs)
        self.assertIn((22.0, 10.4), xs)
        for _, _, x1, y1, x2, y2 in a:
            dx, dy = abs(x2 - x1), abs(y2 - y1)
            self.assertTrue(dx < 1e-3 or dy < 1e-3 or abs(dx - dy) < 1e-3)
        self.assertEqual(run_check(out)["violations"], [])

    def test_blocked_one_bend_routes_are_not_used_and_nothing_gets_too_close(self):
        # negative control: one blocker 0.1 mm off each of the two one-bend routes (the staircase itself is clear of both)
        blockers = [("B", "F.Cu", (15.5, 9.7), (16.5, 9.7), 0.2), ("C", "F.Cu", (11.5, 10.7), (12.5, 10.7), 0.2)]
        src, out = os.path.join(self.dir, "in.kicad_pcb"), os.path.join(self.dir, "out.kicad_pcb")
        make_board(src, tracks=self.STAIRS + blockers)
        polish(src, out)
        self.assertEqual(run_check(src)["violations"], [], "the blockers themselves must be legal")
        self.assertEqual(run_check(out)["violations"], [])
        n = len([x for x in segs(out) if x[0] == "A" and abs(x[2] - x[4]) + abs(x[3] - x[5]) > 1e-3])
        self.assertGreaterEqual(n, 3, "a 2-segment route would pass 0.1 mm from a blocker")         # a longer detour is fine, a 2-segment route is not
        self.assertLessEqual(n, 5)

    def test_zero_length_stubs_and_duplicate_segments_are_removed(self):
        out = self.run_polish(tracks=[("A", "F.Cu", (10, 10), (20, 10), 0.2), ("A", "F.Cu", (10, 10), (20, 10), 0.2),
                                      ("A", "F.Cu", (20, 10), (20.001, 10), 0.2), ("A", "F.Cu", (20, 10), (20, 15), 0.2)])
        s = segs(out)
        horizontal = [x for x in s if abs(x[3] - x[5]) < 1e-3 and abs(x[2] - x[4]) > 1]
        self.assertEqual(len(horizontal), 1, s)
        self.assertEqual([x for x in s if abs(x[2] - x[4]) < 0.01 and abs(x[3] - x[5]) < 0.01], [])

    def test_collinear_segments_in_a_plain_joint_are_merged(self):
        out = self.run_polish(tracks=[("A", "F.Cu", (10, 10), (15, 10), 0.2), ("A", "F.Cu", (15, 10), (20, 10), 0.2)])
        self.assertEqual(len(segs(out)), 1)


class RealBoard(unittest.TestCase):
    def test_the_routed_board_is_tidy(self):
        need_kicad_cli()
        import json
        r = subprocess.run([sys.executable, "-I", QUALITY, "--pcb", os.path.join(KICAD, "steno.kicad_pcb"), "--json"], capture_output=True, text=True)
        q = json.loads(r.stdout)
        self.assertEqual(q["angles"].get("odd", 0), 0, "segments at odd angles")
        self.assertEqual(q["stubs_under_0.01mm"], 0)
        self.assertEqual(q["duplicate_segments"], 0)
        self.assertLessEqual(q["acute_bends_off_pads"], 1)
        self.assertLessEqual(q["jogs_under_0.05mm_off_pads"], 14, "tiny jogs left by the router (the polish collapses what it safely can)")
        self.assertLessEqual(sum(q["tracks"].values()), 3173, "segment count: every extra segment is a bend (was 3260 before the chain re-router, 2769 before it learned to pass its own tight segments; rev A 2394, + 431 for the rev B brain, + 306 for the stubs and bends of the 519 vias moved off the SMD pads, tools/via_off_pads.py)")
        self.assertLessEqual(q["length_under_0.2mm_wide_non_usb_mm"], 208, "copper thinner than 0.2 mm (the pad-escape squeezes; was 1171 mm at 0.15 before the width pass; rev B adds the 0.15 mm comb stubs of the ESP32-S3, longer since the combs beside the decoupling caps spread one-sided: 177 -> 184; + 6 for C314 beside pin 55: VDD12OTGHS 0.16 and the pin 54 +3V3 0.18 between R330 and USB_DM; + 17 on the routed runs of the USB switch)")
        self.assertGreaterEqual(q["power_length_at_0.4mm"], 370, "power (+3V3, VBUS) runs at 0.4 mm wherever there is room")
        self.assertLessEqual(q["segments_0.01_to_0.2mm"], 180, "tiny segments (the rest are pad-to-via stubs and dodges around other copper; was 359; 140 on rev A, + the rev B comb stubs; 157 -> 179 with the short extensions to the moved vias)")
        self.assertLessEqual(q["clearance_under_0.2mm"], 258, "spots closer than 0.2 mm (ratchet: it only goes down; 207 -> 243 once, when the vias left the SMD pads for the room between tracks, all still >= the house 0.15; + 6 for the tight spots at C314 / R330 beside U300 pin 55 and the vias moved at U401; + 16 for the USB switch runs)")


if __name__ == "__main__":
    unittest.main()
