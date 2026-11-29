"""Unit tests for pcb/tools/diffpair.py (the 2D field solver that sizes the USB pair): coarse grids, seconds."""
import math
import os
import sys
import unittest

from common import TOOLS, jload, skip_unless_slow

try:
    sys.path.insert(0, TOOLS)
    import diffpair as dp
except ImportError as e:                                  # numpy missing
    dp = None
    _why = str(e)

COARSE = dict(cell=0.025, iters=1200)
STACK = dict(h=0.2104, t=0.035, er=4.4)                    # the 4-layer prepreg used for the USB pair


@unittest.skipIf(dp is None, "diffpair needs numpy")
class Solver(unittest.TestCase):
    def test_single_matches_closed_form(self):
        # thin (t = 0 is not allowed by the grid, so use one cell) microstrip: within 10 % of Hammerstad
        for w in (0.3, 0.5):
            z, _ = dp.z_single(w, 0.2, 0.025, 4.4, **COARSE)
            zh, _ = dp.hammerstad(w, 0.2, 4.4)
            self.assertLess(abs(z - zh) / zh, 0.10, (w, z, zh))

    def test_hammerstad_known_values(self):
        z, ee = dp.hammerstad(1.0, 1.0, 4.4)               # w/h = 1, FR4: about 71 ohm
        self.assertAlmostEqual(z, 70.8, delta=2)
        self.assertTrue(1 < ee < 4.4)
        z, _ = dp.hammerstad(3.0, 1.0, 4.4)                # wide trace: lower than the narrow one
        self.assertLess(z, 70.8)

    def test_monotonic_trends(self):
        base = dp.z_diff(0.2, 0.2, **STACK, **COARSE)[0]
        self.assertGreater(dp.z_diff(0.2, 0.4, **STACK, **COARSE)[0], base, "wider gap -> higher Zdiff")
        self.assertLess(dp.z_diff(0.3, 0.2, **STACK, **COARSE)[0], base, "wider trace -> lower Zdiff")
        lowk = dict(STACK, er=3.5)
        self.assertGreater(dp.z_diff(0.2, 0.2, **lowk, **COARSE)[0], base, "lower er -> higher Zdiff")

    def test_diff_below_twice_single_and_er_eff_in_range(self):
        zd, ee = dp.z_diff(0.2, 0.2, **STACK, **COARSE)
        zs, _ = dp.z_single(0.2, STACK["h"], STACK["t"], STACK["er"], **COARSE)
        self.assertLess(zd, 2 * zs)                        # coupling lowers the differential impedance
        self.assertGreater(zd, zs)
        self.assertTrue(1.0 < ee < STACK["er"])

    def test_mask_raises_effective_permittivity(self):
        bare = dp.z_diff(0.2, 0.2, **STACK, **COARSE)
        masked = dp.z_diff(0.2, 0.2, **STACK, mask=0.0254, **COARSE)
        self.assertLess(masked[0], bare[0])

    @skip_unless_slow
    def test_fit_width_picks_a_multiple_of_step(self):
        w, z = dp.fit_width(0.15, 0.2104, 0.035, 4.4, 0.01524, fast=True)
        self.assertAlmostEqual(w / 0.01, round(w / 0.01), places=3)
        self.assertLess(abs(z - 90), 6)


@unittest.skipIf(dp is None, "diffpair needs numpy")
class UsbPairCache(unittest.TestCase):
    """tools/usb_pair.json is the committed result of the slow solve: every entry must be plausible."""

    def test_cache_entries(self):
        cache = jload(os.path.join(TOOLS, "usb_pair.json"))
        self.assertTrue(cache)
        for key, v in cache.items():
            self.assertTrue(0.10 <= v["width"] <= 0.8, (key, v))
            self.assertAlmostEqual(v["zdiff"], 90.0, delta=2.0, msg=key)   # fit target is 90 ohm
            self.assertAlmostEqual(v["width"] / 0.01, round(v["width"] / 0.01), places=3, msg=key)

    def test_pair_for_hits_cache_without_solving(self):
        cache = jload(os.path.join(TOOLS, "usb_pair.json"))
        key = "h%.4f_er%.2f_t%.3f_m%.5f_s%.3f_z%g" % (0.2104, 4.4, 0.035, 0.01524, 0.15, 90)    # the cache key format
        self.assertIn(key, cache)
        w, z = dp.pair_for("test", 0.15, 0.2104, 0.035, 4.4, 0.01524)[:2]   # cached: instant
        self.assertEqual(w, cache[key]["width"])


if __name__ == "__main__":
    unittest.main()
