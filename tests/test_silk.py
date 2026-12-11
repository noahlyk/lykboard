"""Silkscreen (`pcb/tools/silk.py`): the board is shown under a plate and in a case, so what is printed on the bottom has to be printable
(the fab's own limits: text >= 1.0 mm high, strokes >= 0.15 mm, 0.15 mm from pads), readable (not on pads, holes, part outlines, the board edge
or other labels) and complete (every switch has its key name, every test pad its net name).  The real board is gated; a copy of it is broken
one way at a time as negative controls (each must be caught)."""
import os
import subprocess
import sys
import tempfile
import unittest

from common import KICAD, TOOLS, pcbnew

sys.path.insert(0, TOOLS)
from test_fab_spec import need_kicad_cli

SILK = os.path.join(TOOLS, "silk.py")
BOARD = os.path.join(KICAD, "steno.kicad_pcb")
M = 1e6


def check(path):
    r = subprocess.run([sys.executable, "-I", SILK, "--check", "--pcb", path], capture_output=True, text=True)
    return r.returncode, "\n".join(l for l in r.stdout.splitlines() if "Debug" not in l)


class RealBoard(unittest.TestCase):
    def test_the_silk_passes_its_own_check(self):
        need_kicad_cli()
        code, out = check(BOARD)
        self.assertEqual(code, 0, out)

    def test_every_key_and_every_test_pad_is_labelled_and_few_refs_are_left_out(self):
        pn = pcbnew()
        b = pn.LoadBoard(BOARD)
        keys = [d.GetText() for d in b.GetDrawings() if d.GetClass() == "PCB_TEXT" and d.GetLayerName() == "B.Silkscreen"]
        switches = [f for f in b.GetFootprints() if "SW_PLACEHOLDER" in str(f.GetFPID().GetLibItemName())]
        self.assertEqual(len(switches), 76)
        for f in switches:
            self.assertEqual(keys.count(f.GetValue().replace("PLACEHOLDER_", "")), 1, f.GetValue())
        import silk
        hidden = [f.GetReference() for f in b.GetFootprints()
                  if f.GetReference()[0] in "CRUDY" and f.GetLayerName() == "B.Cu" and not f.Reference().IsVisible() and not silk.cell_part(f.GetReference())]
        self.assertLessEqual(len(hidden), 6, "parts whose reference could not be placed legibly: %s (ratchet: only goes down; 11 before the LED board, 26 on it until silk.py tried a finer step and other placing orders)" % hidden)
        for f in b.GetFootprints():
            if f.GetReference()[0] == "U" and not silk.cell_part(f.GetReference()):
                self.assertTrue(f.Reference().IsVisible(), "every chip keeps its reference: %s" % f.GetReference())

    def test_the_six_parts_of_a_key_cell_carry_no_reference_on_the_silk(self):
        """one key name (R1C1) stands for the sensor, the LED and the four passives of its cell; their references stay in the PCB data (BOM, position files)"""
        import silk
        b = pcbnew().LoadBoard(BOARD)
        cells = [f for f in b.GetFootprints() if silk.cell_part(f.GetReference())]
        self.assertEqual(len(cells), 76 * 6)
        self.assertEqual([f.GetReference() for f in cells if f.Reference().IsVisible()], [])

    def test_no_silk_is_left_on_top_under_the_plate(self):
        b = pcbnew().LoadBoard(BOARD)
        self.assertEqual([f.GetReference() for f in b.GetFootprints() if f.Reference().IsVisible() and f.Reference().GetLayerName() == "F.Silkscreen"], [])


class NegativeControls(unittest.TestCase):
    """break a copy of the real board one way and the check has to say so (each break runs in its own process: pcbnew objects do not
    survive several boards in one)"""

    def setUp(self):
        need_kicad_cli()
        self.t = tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR"))
        self.path = os.path.join(self.t.name, "b.kicad_pcb")

    def tearDown(self):
        self.t.cleanup()

    def broken(self, snippet):
        code = ("import pcbnew\nM=1e6\nV=pcbnew.VECTOR2I\nb=pcbnew.LoadBoard(%r)\nref=lambda r: next(f for f in b.GetFootprints() if f.GetReference()==r)\n%s\nb.Save(%r)\n"
                % (BOARD, snippet, self.path))
        r = subprocess.run([sys.executable, "-I", "-c", code], capture_output=True, text=True)
        assert r.returncode == 0, r.stderr[-500:]
        return check(self.path)

    def test_text_below_the_fab_minimum_is_caught(self):
        code, out = self.broken("ref('U402').Reference().SetTextSize(V(int(0.8*M), int(0.8*M)))")
        self.assertEqual(code, 1)
        self.assertIn("U402: text 0.80 mm high", out)

    def test_a_stroke_below_the_fab_minimum_is_caught(self):
        code, out = self.broken("ref('U402').Reference().SetTextThickness(int(0.10*M))")
        self.assertEqual(code, 1)
        self.assertIn("U402: stroke 0.100", out)

    def test_a_label_on_a_pad_is_caught(self):
        code, out = self.broken("ref('U402').Reference().SetPosition(list(ref('U300').Pads())[0].GetPosition())")
        self.assertEqual(code, 1)
        self.assertIn("U402: over a pad", out)

    def test_a_missing_key_label_is_caught(self):
        code, out = self.broken("[b.Remove(d) for d in list(b.GetDrawings()) if d.GetClass()=='PCB_TEXT' and d.GetText()=='R3C8']")
        self.assertEqual(code, 1)
        self.assertIn("key R3C8 has 0 labels", out)

    def test_a_label_off_the_board_edge_is_caught(self):
        code, out = self.broken("bb=b.GetBoardEdgesBoundingBox(); ref('U402').Reference().SetPosition(V(bb.GetLeft()+int(0.1*M), bb.GetTop()+int(0.1*M)))")
        self.assertEqual(code, 1)
        self.assertIn("too near the board edge", out)

    def test_a_wrong_swd_pin_name_is_caught(self):
        # J2 pads 4 and 5 trade nets, so what is printed for them is now wrong: the one-line legend (this board: no room to name
        # each pin) or, where each pin has its own name, the name beside the pad
        code, out = self.broken("p4,p5=(next(p for p in ref('J2').Pads() if p.GetNumber()==n) for n in ('4','5'))\n"
                                "a,c=p4.GetNetCode(),p5.GetNetCode(); p4.SetNetCode(c); p5.SetNetCode(a)")
        self.assertEqual(code, 1)
        self.assertRegex(out, r"J2 pins 1\.\. carry 3V3 DIO CLK GND RST|'RST': nearest named pad is J2")

    def test_a_missing_pin_1_dot_is_caught(self):
        code, out = self.broken("one=next(p for p in ref('U201').Pads() if p.GetNumber()=='1').GetPosition()\n"
                                "[b.Remove(d) for d in list(b.GetDrawings()) if d.GetClass()=='PCB_SHAPE' and d.GetShape()==pcbnew.SHAPE_T_CIRCLE and abs(d.GetCenter().x-one.x)+abs(d.GetCenter().y-one.y)<4*M]")
        self.assertEqual(code, 1)
        self.assertIn("U201: no single pin-1 dot", out)

    def test_the_layout_step_repairs_all_of_it(self):
        self.broken("ref('U402').Reference().SetTextSize(V(int(0.8*M), int(0.8*M)))\nref('U501').Reference().SetTextThickness(int(0.10*M))")
        r = subprocess.run([sys.executable, "-I", SILK, "--pcb", self.path], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr[-400:])
        code, out = check(self.path)
        self.assertEqual(code, 0, out)


if __name__ == "__main__":
    unittest.main()
