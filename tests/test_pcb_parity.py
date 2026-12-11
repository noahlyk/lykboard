"""Schematic / board parity (`pcb/tools/check_parity.py`): the netlist kicad-cli exports from `steno.kicad_sch` equals the
nets on `steno.kicad_pcb`, footprint for footprint and pad for pad.  Negative controls edit an in-memory copy of the real
board and the fault must be reported."""
import functools
import os
import shutil
import sys
import unittest

from common import KICAD, TOOLS, pcbnew

sys.path.insert(0, TOOLS)


@functools.lru_cache(maxsize=None)
def netlist():
    if not shutil.which("kicad-cli"):
        raise unittest.SkipTest("kicad-cli not found")
    pcbnew()
    import check_parity
    return check_parity.schematic_netlist(os.path.join(KICAD, "steno.kicad_sch"))


def fresh():
    return pcbnew().LoadBoard(os.path.join(KICAD, "steno.kicad_pcb"))


def compare(b):
    import check_parity
    comps, pins = netlist()
    return check_parity.compare(b, comps, pins)


class Parity(unittest.TestCase):
    def test_the_board_matches_the_schematic_netlist(self):
        """606 components, 1819 schematic pins: 0 differences"""
        comps, pins = netlist()
        self.assertEqual((len(comps), len(pins)), (606, 1819))     # rev C: +34 parts, +116 pins for the charger, radio, power switch and their passives; LEDs: +163 parts (76 LEDs, 76 caps, 9 in the 5 V / data chain, TP19-20), +483 pins
        self.assertEqual(compare(fresh()), [])

    def test_a_pad_on_the_wrong_net_is_reported(self):
        b = fresh()
        p = next(p for p in b.FindFootprintByReference("R1").Pads() if p.GetNumber() == "1")
        p.SetNet(b.FindNet("GND"))
        d = compare(b)
        self.assertEqual(len(d), 1, d)
        self.assertIn("R1 pad 1", d[0])

    def test_a_pad_that_lost_its_net_is_reported(self):
        b = fresh()
        p = b.FindFootprintByReference("C1").Pads()[0]
        p.SetNetCode(0)
        self.assertEqual(len(compare(b)), 1)

    def test_a_missing_footprint_is_reported(self):
        b = fresh()
        b.Remove(b.FindFootprintByReference("U300"))
        self.assertTrue(any("missing footprint U300" in x for x in compare(b)))

    def test_an_extra_footprint_is_reported_but_the_switches_and_standoffs_are_not(self):
        b = fresh()
        f = pcbnew().FOOTPRINT(b)
        f.SetReference("R999")
        b.Add(f)
        d = compare(b)
        self.assertEqual(d, ["extra footprint R999 (on the board, not in the schematic)"])

    def test_a_swapped_footprint_is_reported(self):
        b = fresh()
        f = b.FindFootprintByReference("C1")
        f.SetFPID(pcbnew().LIB_ID("Capacitor_SMD", "C_1206_3216Metric"))
        self.assertTrue(any("C1 footprint" in x for x in compare(b)))


if __name__ == "__main__":
    unittest.main()
