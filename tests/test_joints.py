"""`pcb/tools/joints.py` on synthetic boards: each kind of flaw is found, and the clean form of the same board passes."""
import os
import sys
import tempfile
import unittest

from common import TOOLS, pcbnew
from test_fab_spec import make_board


class Joints(unittest.TestCase):
    def kinds(self, tracks, vias=()):
        sys.path.insert(0, TOOLS)
        import joints
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:
            path = os.path.join(t, "j.kicad_pcb")
            make_board(path, tracks=[("A", "F.Cu", a, c, w) for a, c, w in tracks], vias=[("A", xy, 0.6, 0.3) for xy in vias])
            return sorted({f[0] for f in joints.flaws(pcbnew().LoadBoard(path))})

    def test_a_clean_run_between_vias_passes(self):
        self.assertEqual(self.kinds([((10, 10), (14, 10), 0.2), ((14, 10), (15, 11), 0.2)], vias=[(10, 10), (15, 11)]), [])

    def test_two_ends_that_only_overlap(self):
        self.assertIn("overlap", self.kinds([((10, 10), (12, 10), 0.2), ((12.1, 10), (14, 10), 0.2)]))

    def test_a_wide_end_pokes_past_a_narrow_track(self):
        through = [((10, 10), (12, 10), 0.2), ((12, 10), (14, 10), 0.2)]
        self.assertIn("stickout", self.kinds(through + [((12, 8), (12, 10), 0.5)]))
        self.assertNotIn("stickout", self.kinds(through + [((12, 8), (12, 10), 0.2)]))

    def test_a_jog_is_short_a_chamfer_is_not(self):
        jog = [((10, 10), (12, 10), 0.2), ((12, 10), (12.1, 10.1), 0.2), ((12.1, 10.1), (14, 10.1), 0.2)]
        self.assertIn("short", self.kinds(jog))
        chamfer = [((10, 10), (12, 10), 0.2), ((12, 10), (12.1, 10.1), 0.2), ((12.1, 10.1), (12.1, 12), 0.2)]
        self.assertNotIn("short", self.kinds(chamfer))

    def test_a_track_into_a_via_off_centre(self):
        self.assertIn("via", self.kinds([((10, 10), (15, 10), 0.2)], vias=[(15, 10.2)]))


if __name__ == "__main__":
    unittest.main()
