"""Slow wrappers (minutes), enabled by STENO_SLOW=1 (`make test-all`): the PCB check script and the firmware tests.
The CAD rebuild + checks live in test_interference.FullCadCheck."""
import os
import re
import shutil
import unittest

from common import PCB, ROOT, pcbnew, run, skip_unless_slow


@skip_unless_slow
class CheckAll(unittest.TestCase):
    def test_check_all_sh(self):
        """pcb/tools/check_all.sh: DRC, ERC, plate DRC, USB pair, bottom holes, tht tops, standoffs, outline, BOM"""
        if not shutil.which("kicad-cli"):
            self.skipTest("kicad-cli not installed: check_all.sh needs it for ERC and the plate DRC")
        pcbnew()
        scratch = os.path.expanduser("~/.cache/steno-test-tmp")
        os.makedirs(scratch, exist_ok=True)
        try:
            r = run(["nice", "-n", "10", "sh", os.path.join(PCB, "tools", "check_all.sh")], timeout=1800,
                    env=dict(os.environ, TMPDIR=scratch))
        finally:
            shutil.rmtree(scratch, ignore_errors=True)
        self.assertEqual(r.returncode, 0, r.stdout[-2500:] + r.stderr[-500:])
        self.assertIn("ALL CHECKS PASSED", r.stdout)
        self.assertGreaterEqual(len(re.findall(r"(?m)^[A-Z].*?ok {3}\S", r.stdout)), 9, r.stdout)


@skip_unless_slow
class Firmware(unittest.TestCase):
    def test_cargo_test_host_crates(self):
        """firmware host crates (common, calib, bench); build dir kept outside the repo and out of /tmp"""
        if not shutil.which("cargo"):
            self.skipTest("cargo not installed")
        target = os.environ.get("CARGO_TARGET_DIR", os.path.expanduser("~/.cache/steno-fw-target"))
        env = dict(os.environ, CARGO_TARGET_DIR=target, CARGO_BUILD_JOBS=os.environ.get("CARGO_BUILD_JOBS", "2"))
        r = run(["nice", "-n", "10", "cargo", "test", "--locked", "--", "--test-threads=4"],
                timeout=3600, cwd=os.path.join(ROOT, "firmware"), env=env)
        self.assertEqual(r.returncode, 0, (r.stdout + r.stderr)[-3000:])


if __name__ == "__main__":
    unittest.main()
