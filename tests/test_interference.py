"""Interference / geometry checks of the CAD (cad/src/check.py, 45+ checks on the assembled model).

* The full check takes minutes (`make cad`, run by `make test-all`); the fast tests read its committed report
  cad/out/check-report.txt and fail on any FAIL line.
* A negative test proves the overlap logic really catches a deliberately interfering synthetic part.
"""
import json
import math
import os
import re
import shutil
import subprocess
import unittest

from common import CAD, CAD_PY, ROOT, need_cad_venv, run, skip_unless_slow

REPORT = os.path.join(CAD, "out", "check-report.txt")


class Report(unittest.TestCase):
    def setUp(self):
        if not os.path.exists(REPORT):
            self.skipTest("cad/out/check-report.txt missing: run `make cad`")
        self.rows = [l.rstrip("\n") for l in open(REPORT)]

    def test_no_fail_lines(self):
        fails = [l for l in self.rows if l.startswith("FAIL")]
        self.assertEqual(fails, [], "CAD checks failed:\n" + "\n".join(fails))

    def test_summary_line_says_zero_fail(self):
        self.assertRegex(self.rows[-1], r"^0 FAIL, \d+ WARN$")

    def test_report_has_the_full_set_of_checks(self):
        n = sum(1 for l in self.rows if l.startswith("PASS"))
        self.assertGreaterEqual(n, 45, "report has only %d PASS rows: a check was dropped or the report is partial" % n)

    def test_key_interference_checks_present_and_passing(self):
        text = "\n".join(self.rows)
        for name in ("no part overlaps", "switch pegs / post fit the PCB holes", "caps at bottom-out", "cap gap >= 0.99 mm",
                     "lower standoffs vs bottom parts", "upper spacers vs switch housings", "parts present",
                     "plate cut-outs at switch centres", "plate holes = PCB holes", "standoff vs PCB contact",
                     "lower standoffs vs copper pads", "hardware is standard sizes", "PCB model is current"):
            self.assertRegex(text, r"(?m)^PASS %s\b" % re.escape(name), name)
        # the wireless case uses 8 mm standoffs: the floor pocket is off there (INFO), on in the wired case (PASS)
        self.assertRegex(text, r"(?m)^(PASS|INFO) USB-C floor pocket\b")


class NegativeControl(unittest.TestCase):
    """The checker's own primitives, on synthetic solids with known answers."""

    @classmethod
    def setUpClass(cls):
        need_cad_venv()
        r = run([CAD_PY, os.path.join(os.path.dirname(os.path.abspath(__file__)), "_cad_probe.py")], timeout=120)
        if r.returncode != 0:
            raise AssertionError("probe failed: " + r.stderr[-800:])
        cls.p = json.loads(r.stdout.strip().splitlines()[-1])

    def test_deliberate_overlap_is_caught(self):
        self.assertTrue(self.p["overlap_bb"])
        self.assertAlmostEqual(self.p["overlap_vol"], 100.0, delta=0.5)
        self.assertGreater(self.p["overlap_vol"], self.p["vol_eps"])

    def test_contact_is_not_an_overlap(self):
        self.assertLess(self.p["touch_vol"], self.p["vol_eps"])

    def test_distant_parts_do_not_overlap(self):
        self.assertFalse(self.p["far_bb"])

    def test_pin_through_a_plate_needs_its_hole(self):
        self.assertAlmostEqual(self.p["pin_no_hole_vol"], math.pi * 1.0 ** 2 * 2.0, delta=0.1)
        self.assertLess(self.p["pin_in_hole_vol"], self.p["vol_eps"])

    def test_only_intended_pairs_are_allowed_to_interpenetrate(self):
        self.assertLessEqual(self.p["allowed_pairs"], 4, "ALLOWED grew: justify each new exemption in check.py")  # 3 screw/standoff/spacer fits + the receiver pocket crush ribs


@skip_unless_slow
class FullCadCheck(unittest.TestCase):
    def test_make_cad(self):
        """rebuild the whole model and run every check (about 5-10 minutes).  `make cad` rewrites tracked outputs
        (params.json, step/, stl/, renders/): they are saved and put back, so the test leaves the tree as it was
        (cad/out/check-report.txt, untracked, keeps the fresh result)."""
        need_cad_venv()
        keep = os.path.expanduser("~/.cache/steno-test-cad-backup")
        shutil.rmtree(keep, ignore_errors=True)
        items = ["params.json", "step", "stl", "renders"]
        os.makedirs(keep)
        for it in items:
            src = os.path.join(CAD, it)
            if os.path.isdir(src):
                shutil.copytree(src, os.path.join(keep, it))
            else:
                shutil.copy2(src, os.path.join(keep, it))
        try:
            r = run(["nice", "-n", "10", "make", "-C", ROOT, "cad", "CAD_PY=" + CAD_PY], timeout=3600)
        finally:
            for it in items:
                dst = os.path.join(CAD, it)
                if os.path.isdir(dst):
                    shutil.rmtree(dst)
                    shutil.copytree(os.path.join(keep, it), dst)
                else:
                    shutil.copy2(os.path.join(keep, it), dst)
            shutil.rmtree(keep, ignore_errors=True)
        tail = "\n".join((r.stdout + r.stderr).splitlines()[-15:])
        self.assertEqual(r.returncode, 0, tail)
        self.assertIn("ALL CHECKS PASSED", r.stdout)


if __name__ == "__main__":
    unittest.main()
