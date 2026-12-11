"""`pcb/tools/straighten.py` on synthetic boards: a staircase with changing widths becomes one clean run, and
`route_quality.midrun` (limited by check_routing.py) sees the mess before and not after."""
import os
import subprocess
import sys
import tempfile
import unittest

from common import TOOLS, pcbnew
from test_fab_spec import M, make_board

STRAIGHTEN = os.path.join(TOOLS, "straighten.py")


class Straighten(unittest.TestCase):
    def setUp(self):
        self.t = tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR"))
        self.src, self.out = os.path.join(self.t.name, "in.kicad_pcb"), os.path.join(self.t.name, "out.kicad_pcb")

    def tearDown(self):
        self.t.cleanup()

    def midrun(self, path):
        sys.path.insert(0, TOOLS)
        import route_quality
        return route_quality.midrun(pcbnew().LoadBoard(path))

    def test_a_lumpy_staircase_becomes_one_run_of_one_width(self):
        pts = [(10, 10), (12, 10), (12.1, 10.1), (12.4, 10.1), (12.5, 10.2), (15, 10.2)]
        widths = [0.2, 0.25, 0.2, 0.25, 0.2]
        make_board(self.src, tracks=[("A", "F.Cu", a, c, w) for a, c, w in zip(pts, pts[1:], widths)])
        self.assertGreater(sum(self.midrun(self.src)[:2]), 0)
        r = subprocess.run([sys.executable, "-I", STRAIGHTEN, self.src, self.out], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr[-500:])
        segs = pcbnew().LoadBoard(self.out).GetTracks()
        self.assertLessEqual(len(segs), 3)
        self.assertEqual(len({t.GetWidth() for t in segs}), 1)
        self.assertEqual(self.midrun(self.out), (0, 0, 0, 0))
        ends = {(round(p.x / M, 3), round(p.y / M, 3)) for t in segs for p in (t.GetStart(), t.GetEnd())}
        self.assertTrue({(10.0, 10.0), (15.0, 10.2)} <= ends, ends)

    def test_right_angles_become_two_45_degree_bends(self):
        make_board(self.src, tracks=[("A", "F.Cu", (10, 10), (20, 10), 0.2), ("A", "F.Cu", (20, 10), (20, 20), 0.2),
                                     ("B", "F.Cu", (10, 30), (20, 30), 0.2), ("B", "F.Cu", (20, 30), (30, 30), 0.2),
                                     ("B", "F.Cu", (20, 30), (20, 36), 0.2)])
        self.assertEqual(self.midrun(self.src)[2:], (1, 1))
        r = subprocess.run([sys.executable, "-I", STRAIGHTEN, self.src, self.out, "--chamfer-only"], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr[-500:])
        self.assertEqual(self.midrun(self.out)[2:], (0, 0))


if __name__ == "__main__":
    unittest.main()
