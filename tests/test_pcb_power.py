"""Power integrity (`pcb/tools/check_power.py`): IPC-2221 widths, the resistive drop to the sensors and the MCU, decoupling
placement and the per-sensor filter parts.  The drop comes from a solved resistor network of the real copper (tracks, vias,
meshed zones); its negative controls are synthetic boards with a hand-computable answer."""
import os
import sys
import unittest

from common import KICAD, TOOLS, board, pcbnew
from synth import Synth

sys.path.insert(0, TOOLS)
PCB_FILE = os.path.join(KICAD, "steno.kicad_pcb")
THICK = {"F.Cu": 0.035, "B.Cu": 0.035, "In1.Cu": 0.0152, "In2.Cu": 0.0152}


def cp():
    pcbnew()
    import check_power
    return check_power


class Formulas(unittest.TestCase):
    def test_ipc_2221_one_amp_on_one_ounce_external_copper_needs_0_30_mm(self):
        """I = 0.048 dT^0.44 A^0.725 (A mil^2), dT 10 C, 35 um: 1 A needs 11.8 mil = 0.30 mm (IPC-2221 chart value ~ 10-12 mil)"""
        self.assertAlmostEqual(cp().ipc_width_mm(1.0, 0.035), 0.30, delta=0.02)

    def test_internal_layers_need_twice_the_area_per_amp(self):
        """k 0.024 internal against 0.048 external: at the same thickness an internal track needs 2^(1/0.725) = 2.6 x the width"""
        c = cp()
        self.assertAlmostEqual(c.ipc_width_mm(1.0, 0.035, internal=True) / c.ipc_width_mm(1.0, 0.035), 2 ** (1 / 0.725), delta=0.01)

    def test_width_and_current_are_inverse(self):
        c = cp()
        for a in (0.1, 0.5, 2.0):
            self.assertAlmostEqual(c.ipc_current_a(c.ipc_width_mm(a, 0.035), 0.035), a, delta=a * 0.01)

    def test_half_an_amp_needs_only_0_11_mm_so_the_vbus_tracks_have_a_wide_margin(self):
        self.assertAlmostEqual(cp().ipc_width_mm(0.5, 0.035), 0.114, delta=0.01)


class NetworkSolver(unittest.TestCase):
    """synthetic: pad A -- copper -- pad B, 0.1 A drawn at B, 1.72e-8 ohm m copper"""

    def run_case(self, width, length=100.0, zone=False):
        c = cp()
        s = Synth(size=max(length + 20, 40))
        s.part("U301", "ldo", (5, 10), [("2", (0, 0), (1, 1), "N")])
        s.part("LOAD", "x", (5 + length, 10), [("1", (0, 0), (1, 1), "N")])
        if zone:
            s.zone("N", "B.Cu", (4, 5, 6 + length, 15))
            s.fill()
        else:
            s.track("N", "B.Cu", (5, 10), (5 + length, 10), width)
        n, drop, cur, tags, loads, unreach = c.rail_solution(s.b, THICK, "N", {("U301", "2")}, lambda ref, q: 0.1 if ref == "LOAD" else 0)
        return n, drop, loads, unreach, cur, tags

    def test_a_thin_long_track_drops_what_ohms_law_says(self):
        """100 mm x 0.1 mm x 35 um at 0.1 A: R = 1.72e-8 x 0.1 / (0.1e-3 x 35e-6) = 0.491 ohm -> 49.1 mV"""
        n, drop, loads, unreach, cur, tags = self.run_case(0.1)
        self.assertEqual(unreach, [])
        (k,) = loads
        self.assertAlmostEqual(drop[n.find(k)] * 1e3, 49.1, delta=1.5)

    def test_a_ten_times_wider_track_drops_a_tenth(self):
        n, drop, loads, unreach, cur, tags = self.run_case(1.0)
        (k,) = loads
        self.assertAlmostEqual(drop[n.find(k)] * 1e3, 4.91, delta=0.2)

    def test_a_meshed_zone_strip_drops_its_squares_times_the_sheet_resistance(self):
        """100 mm x 10 mm of 35 um copper = 10 squares x 0.49 mohm = 4.9 mohm -> 0.49 mV at 0.1 A (1 mm cells, the load pad is 1 mm: +-30 %)"""
        n, drop, loads, unreach, cur, tags = self.run_case(0.2, zone=True)
        (k,) = loads
        self.assertGreater(drop[n.find(k)] * 1e3, 0.30)
        self.assertLess(drop[n.find(k)] * 1e3, 0.80)

    def test_the_current_in_the_track_is_the_load_and_the_width_check_flags_a_too_narrow_one(self):
        c = cp()
        n, drop, loads, unreach, cur, tags = self.run_case(0.05)
        self.assertAlmostEqual(max(a for t, a in cur if t is not None), 0.1, delta=0.001)
        s = Synth()
        s.part("U301", "ldo", (5, 10), [("2", (0, 0), (1, 1), "N")])
        s.part("LOAD", "x", (25, 10), [("1", (0, 0), (1, 1), "N")])
        s.track("N", "B.Cu", (5, 10), (25, 10), 0.01)
        n, drop, cur, tags, loads, unreach = c.rail_solution(s.b, THICK, "N", {("U301", "2")}, lambda ref, q: 0.5 if ref == "LOAD" else 0)
        bad = c.check_widths(s.b, THICK, cur, tags)
        self.assertEqual(len(bad), 1)
        self.assertAlmostEqual(bad[0][6], 0.5, delta=0.01)                       # 0.5 A through a 0.01 mm track

    def test_a_wide_enough_track_is_not_flagged(self):
        c = cp()
        s = Synth()
        s.part("U301", "ldo", (5, 10), [("2", (0, 0), (1, 1), "N")])
        s.part("LOAD", "x", (25, 10), [("1", (0, 0), (1, 1), "N")])
        s.track("N", "B.Cu", (5, 10), (25, 10), 0.4)
        n, drop, cur, tags, loads, unreach = c.rail_solution(s.b, THICK, "N", {("U301", "2")}, lambda ref, q: 0.5 if ref == "LOAD" else 0)
        self.assertEqual(c.check_widths(s.b, THICK, cur, tags), [])

    def test_a_load_with_no_copper_to_the_source_is_reported_unreachable(self):
        c = cp()
        s = Synth()
        s.part("U301", "ldo", (5, 10), [("2", (0, 0), (1, 1), "N")])
        s.part("LOAD", "x", (25, 10), [("1", (0, 0), (1, 1), "N")])
        s.track("N", "B.Cu", (5, 10), (15, 10), 0.4)                             # stops 10 mm short of the load
        n, drop, cur, tags, loads, unreach = c.rail_solution(s.b, THICK, "N", {("U301", "2")}, lambda ref, q: 0.1 if ref == "LOAD" else 0)
        self.assertEqual(len(unreach), 1)

    def test_a_via_joins_two_layers_in_the_network(self):
        c = cp()
        s = Synth()
        s.part("U301", "ldo", (5, 10), [("2", (0, 0), (1, 1), "N")])
        s.part("LOAD", "x", (25, 10), [("1", (0, 0), (1, 1), "N")], layer="F.Cu")
        s.track("N", "B.Cu", (5, 10), (15, 10), 0.4)
        s.via("N", (15, 10))
        s.track("N", "F.Cu", (15, 10), (25, 10), 0.4)
        n, drop, cur, tags, loads, unreach = c.rail_solution(s.b, THICK, "N", {("U301", "2")}, lambda ref, q: 0.1 if ref == "LOAD" else 0)
        self.assertEqual(unreach, [])
        (k,) = loads
        self.assertAlmostEqual(drop[n.find(k)] * 1e3, 1.72e-8 * 0.020 / (0.4e-3 * 35e-6) * 0.1 * 1e3, delta=0.5)   # 20 mm of 0.4 mm: 2.46 mV + via


class RealBoard(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.b = board()
        cls.r = cp().analyse(cls.b, PCB_FILE)

    def test_vbus_tracks_are_wide_enough_for_the_port_limit(self):
        """VBUS_RAW / VBUS tracks (0.15-0.4 mm) against IPC-2221 for 0.5 A, dT 10 C: needs 0.114 mm"""
        self.assertEqual(cp().check_vbus(self.b, THICK), [])

    def test_the_sensor_rail_copper_drop_is_below_10_mv(self):
        """+3V3A from R333 / FB1 to the farthest of 76 sensors at 1.4 mA each: 0.42 mV (U13) against 10 mV (the 2-layer board accepted 9 mV, pcb/HISTORY.md 3)"""
        self.assertLess(self.r["info"]["sensor_drop_mv"], 10.0)
        self.assertLess(self.r["info"]["vdda_drop_mv"], 10.0)

    def test_the_mcu_rail_copper_drop_is_below_one_percent(self):
        """+3V3 from the LDO tab to the farthest MCU VDD pin at 220 mA total: 30.3 mV against 33 mV (1 % of 3.3 V). Tight: a worse route fails"""
        self.assertLess(self.r["info"]["mcu_drop_mv"], 33.0)

    def test_no_power_track_is_narrower_than_ipc_2221_for_its_solved_current(self):
        self.assertEqual([p for p in self.r["problems"] if "segment" in p], [])

    def test_every_load_is_connected_to_its_source(self):
        self.assertEqual([p for p in self.r["problems"] if "not connected" in p], [])

    def test_every_sensor_has_its_100n_2k2_and_22n(self):
        """76 sensors: 100 nF +3V3A-GND within 5 mm of the supply pad, 2.2 k RAW-SENSE, 22 nF SENSE-GND, pad 3 on GND"""
        self.assertEqual([p for p in self.r["problems"] if p.startswith("U") and ":" in p], [])
        self.assertEqual(self.r["info"]["sensors_ok"], 76)

    def test_the_mcu_supply_pins_that_have_a_cap_close_enough_are_pinned(self):
        """9 supply pins (VDD, VDDA, VCAP) are within 5 mm of a capacitor of their net; the three that are not are the open finding below"""
        bad, ok = cp().mcu_supply_caps(self.b)
        self.assertEqual(sorted(p for p, n, c, d in bad), ["11", "50", "55"])
        self.assertEqual(ok, 9)

    @unittest.expectedFailure
    def test_every_mcu_supply_pin_has_its_capacitor_within_5_mm(self):
        """OPEN FINDING (improvement): pin 11 (+3V3) is 6.2 mm from C320, pin 50 (+3V3) 5.6 mm from C311, pin 55 (VDD12OTGHS)
        6.9 mm from C314 (pad centre to pad centre); ~1 nH/mm of trace puts 6 mm at ~8 ohm at 216 MHz.  Fix: move or add a
        100 nF beside pins 10-11 and 50, and put C314 against pin 55: needs a re-placement of the MCU cluster, not a local edit"""
        bad, ok = cp().mcu_supply_caps(self.b)
        self.assertEqual(bad, [])


class DecouplingNegativeControls(unittest.TestCase):
    def mcu(self, cap_at):
        s = Synth(size=60)
        s.part("U300", "mcu", (30, 30), [("11", (0, 0), (0.3, 1.5), "+3V3")])
        s.part("C1", "100n", cap_at, [("1", (-0.5, 0), (0.6, 0.6), "+3V3"), ("2", (0.5, 0), (0.6, 0.6), "GND")])
        return s

    def test_a_cap_12_mm_away_is_reported_and_one_2_mm_away_is_not(self):
        c = cp()
        far, ok = c.mcu_supply_caps(self.mcu((42, 30)).b)
        self.assertEqual([(p, round(d)) for p, n, cap, d in far], [("11", 12)])
        near, ok = c.mcu_supply_caps(self.mcu((32, 30)).b)
        self.assertEqual((near, ok), ([], 1))

    def test_a_cap_whose_other_pad_is_not_ground_does_not_count(self):
        c = cp()
        s = Synth(size=60)
        s.part("U300", "mcu", (30, 30), [("11", (0, 0), (0.3, 1.5), "+3V3")])
        s.part("C1", "100n", (32, 30), [("1", (-0.5, 0), (0.6, 0.6), "+3V3"), ("2", (0.5, 0), (0.6, 0.6), "OTHER")])
        far, ok = c.mcu_supply_caps(s.b)
        self.assertEqual(len(far), 1)


class SensorPartsNegativeControls(unittest.TestCase):
    def sensor(self, drop=()):
        s = Synth(size=60)
        s.part("U1", "SC4702SO-N-TR", (30, 30), [("1", (0, -1), (0.6, 0.6), "+3V3A"), ("2", (0, 1), (0.6, 0.6), "RAW_K"), ("3", (-1, 0), (0.6, 0.6), "GND")])
        if "c100" not in drop:
            s.part("C1", "100n", (34, 28), [("1", (-0.5, 0), (0.6, 0.6), "+3V3A"), ("2", (0.5, 0), (0.6, 0.6), "GND")])
        if "r" not in drop:
            s.part("R1", "2.2k", (34, 33), [("1", (-0.5, 0), (0.6, 0.6), "RAW_K"), ("2", (0.5, 0), (0.6, 0.6), "SENSE_K")])
        if "c22" not in drop:
            s.part("C101", "22n", (38, 33), [("1", (-0.5, 0), (0.6, 0.6), "GND"), ("2", (0.5, 0), (0.6, 0.6), "SENSE_K")])
        return s

    def test_a_complete_sensor_stage_passes(self):
        prob, ok = cp().check_sensor_parts(self.sensor().b)
        self.assertEqual((prob, ok), ([], 1))

    def test_each_missing_part_is_reported(self):
        for part, text in (("c100", "no 100n"), ("r", "2.2k"), ("c22", "22n")):
            prob, ok = cp().check_sensor_parts(self.sensor(drop=(part,)).b)
            self.assertEqual(ok, 0, part)
            self.assertTrue(any(text in p for p in prob), (part, prob))

    def test_a_100n_too_far_from_the_supply_pad_is_reported(self):
        s = self.sensor(drop=("c100",))
        s.part("C1", "100n", (50, 28), [("1", (-0.5, 0), (0.6, 0.6), "+3V3A"), ("2", (0.5, 0), (0.6, 0.6), "GND")])
        prob, ok = cp().check_sensor_parts(s.b)
        self.assertTrue(any("no 100n" in p for p in prob), prob)


if __name__ == "__main__":
    unittest.main()
