"""Signal integrity (`pcb/tools/check_si.py`, plus the USB pair's `check_usb.py`): analog nets against noisy neighbours, the
crystal keep-out, the ground reference under analog tracks, and the USB pair's length match and plane.  Negative controls
are synthetic boards with the fault built in."""
import os
import re
import subprocess
import sys
import unittest

from common import TOOLS, board, pcbnew
from synth import Synth

sys.path.insert(0, TOOLS)


def si():
    pcbnew()
    import check_si
    return check_si


class RealBoard(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.b = board()
        cls.m = si()

    def test_the_known_long_parallel_runs_are_pinned(self):
        """4 victims run more than 5 mm beside a noisy net today (SENSE_R4C2 23 mm, MUX4_OUT 11.7, MUX0_OUT 11.1, SENSE_T4 6.1);
        a new one fails this test"""
        got = sorted(v for v, s, a in self.m.long_parallels(self.b))
        self.assertEqual(got, ["MUX0_OUT", "MUX4_OUT", "SENSE_R4C2", "SENSE_T4"])

    @unittest.expectedFailure
    def test_no_analog_net_runs_more_than_5_mm_beside_a_noisy_net(self):
        """OPEN FINDING (improvement): SENSE_R4C2 runs 23.1 mm, MUX4_OUT 11.7 mm and MUX0_OUT 11.1 mm beside the MUX_S2 / MUX_S0
        select lines and SENSE_T4 6.1 mm beside MUX_S2, edge gap < 0.45 mm on one layer.  Mitigation already there: the select
        lines are static while a channel is sampled and SENSE_* sits behind a 2.2 k / 22 nF filter, so the real exposure is the
        settle time after a select change.  Fix: re-route those four lanes one track pitch away, or accept and document"""
        self.assertEqual(self.m.long_parallels(self.b), [])

    def test_nothing_but_the_crystals_own_signal_nets_is_next_to_it(self):
        """0 foreign signal tracks, vias or pads within 0.5 mm of the Y1 body on its own layer (GND, +3V3 and NRST excepted)"""
        self.assertEqual(self.m.crystal_intruders(self.b), [])

    def test_every_analog_track_has_a_continuous_reference_plane(self):
        """0 analog track runs with more than 1 mm over a hole in the adjacent GND (F.Cu -> In1) / +3V3A (B.Cu -> In2) plane"""
        self.assertEqual(self.m.reference_gaps(self.b), [])

    def test_the_standalone_script_passes_with_the_known_list_and_fails_without_it(self):
        """pcb/audit_known.json carries the 4 known victims: the script passes; --strict reports them (exit 1)"""
        script = os.path.join(TOOLS, "check_si.py")
        ok = subprocess.run([sys.executable, "-I", script], capture_output=True, text=True)
        self.assertEqual(ok.returncode, 0, ok.stdout)
        self.assertIn("si: 0 victims too long", ok.stdout)
        strict = subprocess.run([sys.executable, "-I", script, "--strict"], capture_output=True, text=True)
        self.assertEqual(strict.returncode, 1)
        self.assertIn("4 victims too long", strict.stdout)

    def test_the_usb_pair_is_length_matched_and_over_an_unbroken_plane(self):
        """check_usb.py: D+/D- mismatch <= 0.15 mm (0.049 mm today, ~0.3 ps), every sample point of the pair over filled GND"""
        r = subprocess.run([sys.executable, "-I", os.path.join(TOOLS, "check_usb.py")], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout[-800:])
        mism = float(re.search(r"length mismatch ([\d.]+) mm", r.stdout).group(1))
        self.assertLessEqual(mism, 0.15)
        m = re.search(r"reference plane: (\d+) of (\d+) sample points", r.stdout)
        self.assertEqual(m.group(1), m.group(2))
        self.assertGreater(int(m.group(2)), 150)


class ParallelNegativeControls(unittest.TestCase):
    def runs(self, gap, layer2="B.Cu", angle=False, length=12.0):
        s = Synth(size=60)
        s.track("SENSE_X", "B.Cu", (10, 20), (10 + length, 20), 0.2)
        if angle:
            s.track("USB_DP", layer2, (10, 20 + gap), (10 + length * 0.9, 20 + gap + length * 0.5), 0.2)
        else:
            s.track("USB_DP", layer2, (10, 20 + gap), (10 + length, 20 + gap), 0.2)
        return si().parallel_runs(s.b)

    def test_a_12_mm_run_at_0_3_mm_edge_gap_is_found(self):
        r = self.runs(0.5)                                       # centre 0.5, widths 0.2: edge gap 0.3 < 0.45
        self.assertAlmostEqual(r[("SENSE_X", "USB_DP")], 12.0, delta=0.3)

    def test_the_same_run_at_1_mm_is_not(self):
        self.assertEqual(self.runs(1.0), {})

    def test_the_other_outer_layer_is_not_adjacent(self):
        self.assertEqual(self.runs(0.5, layer2="F.Cu"), {})

    def test_a_diverging_track_is_not_a_parallel_run(self):
        self.assertEqual(self.runs(0.5, angle=True), {})

    def test_the_total_per_victim_is_what_is_limited(self):
        m = si()
        s = Synth(size=80)
        s.track("SENSE_X", "B.Cu", (10, 20), (14, 20), 0.2)
        s.track("USB_DP", "B.Cu", (10, 20.5), (14, 20.5), 0.2)
        s.track("SENSE_X", "B.Cu", (20, 20), (24, 20), 0.2)
        s.track("MUX_S0", "B.Cu", (20, 20.5), (24, 20.5), 0.2)
        self.assertEqual([(v, round(t)) for v, t, a in m.long_parallels(s.b)], [("SENSE_X", 8)])      # 4 + 4 mm > 5 mm


class CrystalNegativeControls(unittest.TestCase):
    def test_a_foreign_signal_beside_the_crystal_is_reported(self):
        s = Synth(size=60)
        s.part("Y1", "25 MHz", (30, 30), [("1", (1, 1), (1.5, 1.5), "HSE_IN"), ("2", (-1, 1), (1.5, 1.5), "GND"),
                                           ("3", (-1, -1), (1.5, 1.5), "HSE_OUT"), ("4", (1, -1), (1.5, 1.5), "GND")])
        s.track("MUX_S0", "B.Cu", (27, 31), (33, 31), 0.2)       # through the crystal body
        got = si().crystal_intruders(s.b)
        self.assertEqual([g[0] for g in got], ["MUX_S0"])

    def test_the_crystals_own_nets_ground_and_dc_rails_are_allowed(self):
        s = Synth(size=60)
        s.part("Y1", "25 MHz", (30, 30), [("1", (1, 1), (1.5, 1.5), "HSE_IN"), ("2", (-1, 1), (1.5, 1.5), "GND"),
                                           ("3", (-1, -1), (1.5, 1.5), "HSE_OUT"), ("4", (1, -1), (1.5, 1.5), "GND")])
        for i, n in enumerate(("HSE_IN", "GND", "+3V3")):
            s.track(n, "B.Cu", (27, 30.5 + i * 0.3), (33, 30.5 + i * 0.3), 0.1)
        self.assertEqual(si().crystal_intruders(s.b), [])

    def test_a_signal_track_on_the_other_side_of_the_board_is_not_next_to_it(self):
        s = Synth(size=60)
        s.part("Y1", "25 MHz", (30, 30), [("1", (1, 1), (1.5, 1.5), "HSE_IN"), ("2", (-1, 1), (1.5, 1.5), "GND")])
        s.track("MUX_S0", "F.Cu", (27, 31), (33, 31), 0.2)       # 1.2 mm of board and two planes away
        self.assertEqual(si().crystal_intruders(s.b), [])


class ReferenceNegativeControls(unittest.TestCase):
    def build(self, gnd_rect):
        s = Synth(size=60)
        s.track("SENSE_X", "F.Cu", (10, 30), (40, 30), 0.2)
        if gnd_rect:
            s.zone("GND", "In1.Cu", gnd_rect)
        s.fill()
        return s

    def test_a_track_over_a_full_plane_is_referenced(self):
        self.assertEqual(si().reference_gaps(self.build((2, 2, 58, 58)).b), [])

    def test_a_track_over_a_plane_with_a_gap_is_reported(self):
        got = si().reference_gaps(self.build((2, 2, 25, 58)).b)             # the plane ends at x = 25, 15 mm short of the track end
        self.assertEqual(len(got), 1)
        self.assertAlmostEqual(got[0][2], 15.0, delta=0.6)

    def test_a_track_with_no_plane_at_all_is_reported(self):
        got = si().reference_gaps(self.build(None).b)
        self.assertEqual(len(got), 1)
        self.assertAlmostEqual(got[0][2], 30.0, delta=0.6)

    def test_a_via_of_the_net_may_open_the_plane_for_up_to_the_skip_radius(self):
        s = Synth(size=60)
        s.track("SENSE_X", "F.Cu", (10, 30), (40, 30), 0.2)
        s.zone("GND", "In1.Cu", (2, 2, 58, 58))
        s.via("SENSE_X", (25, 30))
        s.fill()
        self.assertEqual(si().reference_gaps(s.b), [])


if __name__ == "__main__":
    unittest.main()
