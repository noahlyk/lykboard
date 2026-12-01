"""Electrical-quality gates on the real board (what makes it perform, not just manufacturable): every decoupling
capacitor has a GND via right at its GND pad (short return loop), no via sits inside an SMD pad (hand soldering wicks the
solder away), the inner GND plane is still a plane (not shredded by via clearances), tracks keep to the house width, and
every signal via is the house size.  Numbers measured on 2026-11-30 are pinned so a worse routing fails."""
import math
import os
import unittest

from common import KICAD, pcbnew

M = 1e6
POWER = {"+3V3", "+3V3A", "VCAP1", "VCAP2", "VDD12OTGHS"}


def board():
    return pcbnew().LoadBoard(os.path.join(KICAD, "steno.kicad_pcb"))


class Performance(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.b = board()

    def test_every_decoupling_cap_has_a_gnd_via_within_1_5_mm_of_its_gnd_pad(self):
        gv = [(v.GetPosition().x / M, v.GetPosition().y / M) for v in self.b.GetTracks() if v.GetClass() == "PCB_VIA" and v.GetNetname() == "GND"]
        far = []
        for f in self.b.GetFootprints():
            if not f.GetReference().startswith("C"):
                continue
            nets = {p.GetNetname(): p for p in f.Pads()}
            if "GND" in nets and POWER & set(nets):
                p = nets["GND"].GetPosition()
                d = min(math.hypot(p.x / M - x, p.y / M - y) for x, y in gv)
                if d > 1.5:
                    far.append((f.GetReference(), round(d, 2)))
        self.assertEqual(far, [])

    def test_no_via_sits_inside_an_smd_pad(self):
        bad = []
        for v in self.b.GetTracks():
            if v.GetClass() != "PCB_VIA":
                continue
            pos = v.GetPosition()
            for f in self.b.GetFootprints():
                for p in f.Pads():
                    if p.GetAttribute() in (pcbnew().PAD_ATTRIB_SMD, pcbnew().PAD_ATTRIB_CONN) and p.HitTest(pos):
                        bad.append((f.GetReference(), p.GetNumber()))
        self.assertEqual(bad, [])

    def test_every_signal_track_is_at_least_the_house_width_and_every_via_the_house_size(self):
        narrow = [t.GetNetname() for t in self.b.GetTracks() if t.GetClass() != "PCB_VIA" and t.GetWidth() / M < 0.15 - 1e-6]
        small = [v.GetNetname() for v in self.b.GetTracks() if v.GetClass() == "PCB_VIA" and (v.GetWidth(pcbnew().F_Cu) / M < 0.5 - 1e-6 or v.GetDrillValue() / M < 0.3 - 1e-6)]
        self.assertEqual((narrow, small), ([], []))

    def test_the_inner_gnd_plane_keeps_most_of_the_board_area(self):
        # the filled GND zone on In1.Cu covers at least 80 % of the board (via clearances and cut-outs do not shred it)
        ol = pcbnew().SHAPE_POLY_SET()
        self.b.GetBoardPolygonOutlines(ol, True)
        area = ol.Area() / M / M
        best = 0.0
        for z in self.b.Zones():
            if not z.GetIsRuleArea() and z.GetNetname() == "GND" and z.IsOnLayer(pcbnew().In1_Cu):
                fp = z.GetFilledPolysList(pcbnew().In1_Cu)
                best = max(best, fp.Area() / M / M)
        self.assertGreater(best / area, 0.80, "GND plane covers %.0f %% of the board" % (100 * best / area))


if __name__ == "__main__":
    unittest.main()
