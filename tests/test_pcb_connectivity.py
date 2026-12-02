"""Connectivity audit (`pcb/tools/check_connectivity.py`): the routed board has nothing open, nothing dangling, no stub
via and no floating zone piece.  Negative controls: each fault is built into a synthetic board and must be reported."""
import os
import subprocess
import sys
import unittest

from common import TOOLS, board, pcbnew
from synth import Synth

sys.path.insert(0, TOOLS)


def cc():
    pcbnew()
    import check_connectivity
    return check_connectivity


def two_resistors():
    s = Synth()
    s.part("R1", "1k", (10, 10), [("1", (-1, 0), (0.8, 0.8), "A"), ("2", (1, 0), (0.8, 0.8), "B")])
    s.part("R2", "1k", (20, 10), [("1", (-1, 0), (0.8, 0.8), "A"), ("2", (1, 0), (0.8, 0.8), "B")])
    return s


class RealBoard(unittest.TestCase):
    def test_every_net_is_one_piece_of_copper(self):
        """0 unrouted connections in pcbnew's ratsnest (2669+ segments, 723+ vias)"""
        self.assertEqual(cc().unrouted(board()), 0)

    def test_no_track_end_dangles(self):
        """every end of every track touches another track, a pad, a via or a zone of its net: 0 free ends"""
        self.assertEqual(cc().dangling_ends(board()), [])

    def test_no_via_is_connected_on_fewer_than_two_layers(self):
        """a via with copper of its net on one layer only is a stub: 0 of them"""
        self.assertEqual(cc().stub_vias(board()), [])

    def test_no_floating_zone_pieces(self):
        """every filled piece of a net zone holds a pad, via or track of that net: 0 islands"""
        self.assertEqual(cc().zone_islands(board()), [])

    def test_standalone_script_passes(self):
        r = subprocess.run([sys.executable, "-I", os.path.join(TOOLS, "check_connectivity.py")], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr[-300:])
        self.assertIn("0 unrouted, 0 dangling ends, 0 stub vias, 0 zone islands", r.stdout)


class NegativeControls(unittest.TestCase):
    def test_a_missing_connection_is_unrouted(self):
        s = two_resistors()
        s.track("A", "B.Cu", (9, 10), (19, 10), 0.2)             # net A routed, net B (pad 2 to pad 2) not
        self.assertEqual(cc().unrouted(s.b), 1)

    def test_a_clean_routed_pair_has_no_findings(self):
        s = two_resistors()
        s.track("A", "B.Cu", (9, 10), (19, 10), 0.2)
        s.track("B", "B.Cu", (11, 10), (21, 10), 0.2)
        self.assertEqual(cc().unrouted(s.b), 0)
        self.assertEqual(cc().dangling_ends(s.b), [])

    def test_a_stub_track_is_a_dangling_end(self):
        s = two_resistors()
        s.track("A", "B.Cu", (9, 10), (19, 10), 0.2)
        s.track("A", "B.Cu", (15, 10), (15, 14), 0.2)            # T-joined at (15, 10) and free at (15, 14)
        d = cc().dangling_ends(s.b)
        self.assertEqual([(n, round(x, 1), round(y, 1)) for n, _, x, y in d], [("A", 15.0, 14.0)])

    def test_a_via_used_on_one_layer_is_a_stub(self):
        s = two_resistors()
        s.track("A", "B.Cu", (9, 10), (19, 10), 0.2)
        s.via("A", (14, 10))                                     # sits on the B.Cu track, nothing on any other layer
        self.assertEqual(len(cc().stub_vias(s.b)), 1)
        s.track("A", "F.Cu", (14, 10), (14, 20), 0.2)             # now used on a second layer
        s.via("A", (14, 20))                                     # ... but this one is a stub at the free end
        self.assertEqual([round(v[2]) for v in cc().stub_vias(s.b)], [20])

    def test_a_zone_piece_with_nothing_in_it_is_an_island(self):
        s = two_resistors()
        s.track("A", "B.Cu", (9, 10), (19, 10), 0.2)
        s.zone("A", "B.Cu", (25, 25, 30, 30))                    # no pad / via / track of A inside
        s.fill()
        isl = cc().zone_islands(s.b)
        self.assertEqual(len(isl), 1)
        self.assertAlmostEqual(isl[0][4], 25.0, delta=0.5)


if __name__ == "__main__":
    unittest.main()
