"""Manufacturing spec: copper has to be a regular distance from other copper, holes and the board edge.

`pcb/tools/check_spec.py` runs KiCad's DRC with the house rules from `pcb/fab_spec.json` (stricter than the fab's
absolute minimums, with sources) and lists every violation.  The synthetic boards here are the negative controls: copper
that is far too close MUST be reported, a clean board must pass, and the boundary sits where the spec says.  The last
test is the real board.  Needs python pcbnew and kicad-cli (skips without them).
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

from common import KICAD, PCB, TOOLS, jload, pcbnew

CHECK = os.path.join(TOOLS, "check_spec.py")
SPEC = os.path.join(PCB, "fab_spec.json")
M = 1e6


def need_kicad_cli():
    if not shutil.which("kicad-cli"):
        raise unittest.SkipTest("kicad-cli not found")


def run_check(board_path):
    r = subprocess.run([sys.executable, "-I", CHECK, "--pcb", board_path, "--json"], capture_output=True, text=True)
    assert r.stdout.strip(), "check_spec.py printed nothing (exit %s): %s" % (r.returncode, r.stderr[-400:])
    out = json.loads(r.stdout)
    out["exit"] = r.returncode
    return out


def make_board(path, tracks=(), vias=(), size=40.0, rule_area=None):
    """A bare 2-layer board with a square outline, the given tracks and vias.
    tracks: (net, layer name, (x1, y1), (x2, y2), width mm); vias: (net, (x, y), diameter mm, drill mm)."""
    p = pcbnew()
    b = p.BOARD()
    b.SetCopperLayerCount(2)
    nets = {}
    for n in {t[0] for t in tracks} | {v[0] for v in vias}:
        ni = p.NETINFO_ITEM(b, n)
        b.Add(ni)
        nets[n] = ni
    pt = lambda x, y: p.VECTOR2I(int(x * M), int(y * M))  # noqa: E731
    for a, c in (((0, 0), (size, 0)), ((size, 0), (size, size)), ((size, size), (0, size)), ((0, size), (0, 0))):
        s = p.PCB_SHAPE(b)
        s.SetShape(p.SHAPE_T_SEGMENT)
        s.SetLayer(p.Edge_Cuts)
        s.SetStart(pt(*a))
        s.SetEnd(pt(*c))
        s.SetWidth(int(0.1 * M))
        b.Add(s)
    for net, layer, a, c, w in tracks:
        t = p.PCB_TRACK(b)
        t.SetLayer(b.GetLayerID(layer))
        t.SetStart(pt(*a))
        t.SetEnd(pt(*c))
        t.SetWidth(int(w * M))
        t.SetNet(nets[net])
        b.Add(t)
    if rule_area:                      # the named rule area "mcu_escape" (x0, y0, x1, y1) on both copper layers
        z = p.ZONE(b)
        z.SetIsRuleArea(True)
        z.SetZoneName("mcu_escape")
        z.SetLayerSet(p.LSET.AllCuMask())
        for flag in ("SetDoNotAllowZoneFills", "SetDoNotAllowTracks", "SetDoNotAllowVias", "SetDoNotAllowPads", "SetDoNotAllowFootprints"):
            getattr(z, flag)(False)
        x0, y0, x1, y1 = rule_area
        ol = z.Outline()
        ol.NewOutline()
        for xy in ((x0, y0), (x1, y0), (x1, y1), (x0, y1)):
            ol.Append(int(xy[0] * M), int(xy[1] * M))
        b.Add(z)
    for net, xy, dia, drill in vias:
        v = p.PCB_VIA(b)
        v.SetPosition(pt(*xy))
        v.SetViaType(p.VIATYPE_THROUGH)
        v.SetDrill(int(drill * M))
        v.SetWidth(int(dia * M))
        v.SetNet(nets[net])
        b.Add(v)
    b.Save(path)


class Synthetic(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        need_kicad_cli()
        pcbnew()
        cls.tmp = tempfile.mkdtemp(prefix="steno-spec-", dir=os.environ.get("TMPDIR"))

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def result(self, name, **kw):
        path = os.path.join(self.tmp, name + ".kicad_pcb")
        make_board(path, **kw)
        return run_check(path)

    @staticmethod
    def rules(res):
        return {v["rule"] for v in res["violations"]}

    def two_tracks(self, gap, w=0.2):
        """two parallel 10 mm tracks of different nets, `gap` mm of clear space between their edges"""
        y2 = 10 + w + gap
        return dict(tracks=[("A", "F.Cu", (10, 10), (20, 10), w), ("B", "F.Cu", (10, y2), (20, y2), w)])

    def test_clean_board_passes(self):
        res = self.result("clean", **self.two_tracks(0.30))
        self.assertEqual(res["violations"], [], res["violations"])
        self.assertEqual(res["exit"], 0)

    def test_tracks_far_too_close_are_reported(self):
        """the negative control: 0.05 mm between two nets is a short waiting to happen"""
        res = self.result("too-close", **self.two_tracks(0.05))
        self.assertIn("clearance", self.rules(res))
        self.assertEqual(res["exit"], 1)
        worst = min(v["gap"] for v in res["violations"] if v["rule"] == "clearance")
        self.assertAlmostEqual(worst, 0.05, delta=0.01)

    def test_clearance_boundary_is_the_spec_value(self):
        limit = jload(SPEC)["house"]["clearance"]
        self.assertEqual(self.result("just-ok", **self.two_tracks(limit + 0.01))["violations"], [])
        self.assertIn("clearance", self.rules(self.result("just-bad", **self.two_tracks(limit - 0.02))))

    def test_the_mcu_escape_exception_is_limited_to_its_rule_area(self):
        """inside the "mcu_escape" rule area the fab's regular 0.127 mm is allowed (the LQFP-100 escape pocket); outside the house 0.15 holds"""
        exc = jload(SPEC)["exceptions"]["mcu_escape"]
        gap = exc["clearance"] + 0.005
        cy = (15.0, 5.0, 25.0, 15.0)                      # rule area box; tracks at y 10 inside it, at y 30 outside it
        inside = lambda g: dict(tracks=[("A", "B.Cu", (17, 10), (23, 10), 0.2), ("B", "B.Cu", (17, 10.2 + g), (23, 10.2 + g), 0.2)], rule_area=cy)  # noqa: E731
        outside = lambda g: dict(tracks=[("A", "B.Cu", (17, 30), (23, 30), 0.2), ("B", "B.Cu", (17, 30.2 + g), (23, 30.2 + g), 0.2)], rule_area=cy)  # noqa: E731
        self.assertEqual(self.result("exc-in-ok", **inside(gap))["violations"], [], "0.132 mm inside the rule area must pass")
        self.assertIn("clearance", self.rules(self.result("exc-in-bad", **inside(0.10))), "0.10 mm inside the rule area must still fail")
        self.assertIn("clearance", self.rules(self.result("exc-out-bad", **outside(gap))), "0.132 mm outside the rule area must fail")

    def test_track_narrower_than_spec_is_reported(self):
        res = self.result("narrow", tracks=[("A", "F.Cu", (10, 10), (20, 10), 0.10)])
        self.assertIn("track_width", self.rules(res))

    def test_via_with_too_little_ring_is_reported(self):
        res = self.result("ring", tracks=[("A", "F.Cu", (10, 10), (15, 10), 0.2)], vias=[("A", (15, 10), 0.40, 0.30)])
        self.assertTrue(self.rules(res) & {"via_diameter", "annular_width"}, res["violations"])

    def test_good_via_passes(self):
        res = self.result("via", tracks=[("A", "F.Cu", (10, 10), (15, 10), 0.2)], vias=[("A", (15, 10), 0.60, 0.30)])
        self.assertEqual(res["violations"], [], res["violations"])

    def test_copper_too_close_to_the_board_edge_is_reported(self):
        res = self.result("edge", tracks=[("A", "F.Cu", (10, 0.15), (20, 0.15), 0.2)])
        self.assertIn("copper_edge_clearance", self.rules(res))

    def test_via_hole_too_close_to_a_track_is_reported(self):
        res = self.result("hole", tracks=[("A", "F.Cu", (10, 10), (20, 10), 0.2), ("B", "F.Cu", (10, 12), (20, 12), 0.2)],
                          vias=[("B", (15, 10.45), 0.6, 0.3)])
        self.assertTrue(self.rules(res) & {"hole_clearance", "clearance"}, res["violations"])


class Fixer(unittest.TestCase):
    """tools/spec_fix.py nudges copper that is a little too close, widens narrow tracks and enlarges small vias, without
    changing what is connected; each case is checked with check_spec.py afterwards"""

    @classmethod
    def setUpClass(cls):
        need_kicad_cli()
        pcbnew()
        cls.tmp = tempfile.mkdtemp(prefix="steno-specfix-", dir=os.environ.get("TMPDIR"))

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def fix(self, name, **kw):
        src = os.path.join(self.tmp, name + ".kicad_pcb")
        dst = os.path.join(self.tmp, name + "-fixed.kicad_pcb")
        make_board(src, **kw)
        before = run_check(src)
        r = subprocess.run([sys.executable, "-I", os.path.join(TOOLS, "spec_fix.py"), "--in", src, "--out", dst],
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr[-400:])
        return before, run_check(dst), dst

    def test_parallel_tracks_a_little_too_close_are_pushed_apart(self):
        kw = dict(tracks=[("A", "F.Cu", (10, 10), (20, 10), 0.2), ("B", "F.Cu", (10, 10.33), (20, 10.33), 0.2)])
        before, after, dst = self.fix("push", **kw)
        self.assertIn("clearance", {v["rule"] for v in before["violations"]})
        self.assertEqual(after["violations"], [], after["violations"])
        b = pcbnew().LoadBoard(dst)
        self.assertEqual(sum(1 for t in b.GetTracks()), 2, "nothing added or removed")

    def test_narrow_track_is_widened(self):
        before, after, _ = self.fix("widen", tracks=[("A", "F.Cu", (10, 10), (20, 10), 0.10)])
        self.assertIn("track_width", {v["rule"] for v in before["violations"]})
        self.assertEqual(after["violations"], [], after["violations"])

    def test_small_via_is_enlarged(self):
        before, after, _ = self.fix("via", tracks=[("A", "F.Cu", (10, 10), (15, 10), 0.2)], vias=[("A", (15, 10), 0.40, 0.30)])
        self.assertTrue({v["rule"] for v in before["violations"]} & {"via_diameter", "annular_width"})
        self.assertEqual(after["violations"], [], after["violations"])

    def test_already_clean_board_is_not_changed(self):
        kw = dict(tracks=[("A", "F.Cu", (10, 10), (20, 10), 0.2), ("B", "F.Cu", (10, 11), (20, 11), 0.2)])
        _, after, dst = self.fix("clean", **kw)
        self.assertEqual(after["violations"], [])
        b = pcbnew().LoadBoard(dst)
        ys = sorted(round(t.GetStart().y / M, 3) for t in b.GetTracks())
        self.assertEqual(ys, [10.0, 11.0], "clean tracks stay where they are")


class Spec(unittest.TestCase):
    def test_spec_is_sourced_and_stricter_than_the_fab_minimums(self):
        s = jload(SPEC)
        self.assertTrue(s["source"].startswith("https://"))
        for key in ("clearance", "track_width"):
            self.assertGreaterEqual(s["house"][key], s["fab_minimum"][key], key)
        self.assertGreaterEqual(s["house"]["via_annular"], s["fab_minimum"]["via_annular"])
        self.assertGreaterEqual(s["house"]["edge_clearance"], s["fab_minimum"]["edge_clearance"])
        self.assertGreaterEqual(s["house"]["hole_clearance"], s["fab_minimum"]["hole_to_track"])


class RealBoard(unittest.TestCase):
    def test_the_routed_board_meets_the_spec(self):
        need_kicad_cli()
        res = run_check(os.path.join(KICAD, "steno.kicad_pcb"))
        by = {}
        for v in res["violations"]:
            by[v["rule"]] = by.get(v["rule"], 0) + 1
        self.assertEqual(res["violations"], [], "spec violations by rule: %s (first: %s)" % (by, res["violations"][:3]))


if __name__ == "__main__":
    unittest.main()
