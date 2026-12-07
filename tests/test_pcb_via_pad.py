"""tools/check_via_pad.py (solder-mask dam between every via and every SMD pad) and tools/via_off_pads.py (the pipeline step
that moves the offenders).  Negative controls on synthetic boards: a via against its pad is reported, then moved and passes."""
import contextlib
import io
import os
import sys
import unittest

from common import TOOLS, board, pcbnew
from synth import Synth


def tools():
    pcbnew()
    if TOOLS not in sys.path:
        sys.path.insert(0, TOOLS)
    import check_via_pad
    return check_via_pad


class RealBoard(unittest.TestCase):
    def test_no_via_is_closer_than_the_dam_to_an_smd_pad(self):
        """all 0.15 mm but the pads listed in fab_spec via_pad.tight (>= 0.10) and the ESP32-S3 exposed pad's own vias"""
        c = tools()
        prob, tight, fpv = c.violations(board())
        self.assertEqual(prob, [])
        self.assertEqual(tight, set(c.rule()["tight"]))
        self.assertEqual(fpv, set(c.rule()["footprint_vias"]))


class NegativeControls(unittest.TestCase):
    def board(self, x):
        s = Synth(layers=2)
        s.part("C1", "100n", (10, 10), [("1", (-0.8, 0), (0.8, 0.9), "A"), ("2", (0.8, 0), (0.8, 0.9), "GND")])
        pad = max((p for p in s.b.FindFootprintByReference("C1").Pads()), key=lambda p: p.GetNetname() == "GND")
        px, py = pad.GetPosition().x / 1e6, pad.GetPosition().y / 1e6
        out = 1 if px > 10 else -1
        s.via("GND", (px + out * x, py))
        s.track("GND", "B.Cu", (px, py), (px + out * x, py), 0.25)
        return s

    def test_ring_against_the_pad_is_reported_ring_beyond_the_dam_is_not(self):
        c = tools()
        s = {"gap": 0.15, "gap_min": 0.1, "tight": {}, "footprint_vias": {}}
        self.assertEqual(len(c.violations(self.board(0.75).b, s)[0]), 1)      # ring 0.05 mm from the pad end
        self.assertEqual(c.violations(self.board(0.86).b, s)[0], [])          # 0.16 mm
        s["tight"] = {"C1 2": "test"}
        self.assertEqual(c.violations(self.board(0.82).b, s)[0], [])          # 0.12 mm, excepted
        self.assertEqual(len(c.violations(self.board(0.75).b, s)[0]), 1)      # an exception never goes below gap_min

    def test_the_fix_moves_the_via_out_and_keeps_it_connected(self):
        c = tools()
        import via_off_pads
        import tempfile
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:
            src, dst = os.path.join(t, "a.kicad_pcb"), os.path.join(t, "b.kicad_pcb")
            self.board(0.7).save(src)
            argv, sys.argv = sys.argv, ["via_off_pads.py", src, dst]
            try:
                with contextlib.redirect_stdout(io.StringIO()):
                    via_off_pads.main()
            finally:
                sys.argv = argv
            b = pcbnew().LoadBoard(dst)
            self.assertEqual(c.violations(b, dict(c.rule(), tight={}, footprint_vias={}))[0], [])
            via = [x for x in b.GetTracks() if x.GetClass() == "PCB_VIA"][0]
            ends = [e for x in b.GetTracks() if x.GetClass() != "PCB_VIA" for e in (x.GetStart(), x.GetEnd())]
            self.assertIn((via.GetPosition().x, via.GetPosition().y), [(e.x, e.y) for e in ends])


if __name__ == "__main__":
    unittest.main()
