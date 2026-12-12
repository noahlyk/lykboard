"""tools/check_orientation.py: every orientable part's footprint pin 1, silk pin-1 mark, JLC CPL rotation, 3D model and nets agree."""
import os
import subprocess
import sys
import unittest

from common import TOOLS, pcbnew


class Orientation(unittest.TestCase):
    def test_every_polarised_part_agrees_with_its_cpl_rotation_mark_model_and_nets(self):
        pcbnew()
        r = subprocess.run([sys.executable, "-I", os.path.join(TOOLS, "check_orientation.py")], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout[-1500:])
        self.assertIn("0 mismatch", r.stdout)


if __name__ == "__main__":
    unittest.main()
