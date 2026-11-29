"""Pin / pad wiring that the firmware and the bring-up docs rely on, and the 'nothing through the top' check itself."""
import os
import subprocess
import sys
import unittest

from common import KICAD, TOOLS, board

PINS = {"USB_FS_DP": "71", "USB_FS_DM": "70", "UART_RX": "69", "UART_TX": "68", "USB_DP": "57", "USB_DM": "56"}


class PadWiring(unittest.TestCase):
    def test_mcu_pins_for_usb_and_uart(self):
        """USB_FS_DP/DM (first flash with the ROM loader) are PA12/PA11 = pins 71/70, UART RX/TX are PA10/PA9 = 69/68,
        the connector's data pair is on PB15/PB14 = 57/56."""
        u = board().FindFootprintByReference("U300")
        for net, pin in PINS.items():
            self.assertEqual(u.FindPadByNumber(pin).GetNetname(), net, "pin %s" % pin)

    def test_first_flash_pads_exist_on_the_bottom(self):
        """FS+ / FS- (TP13 / TP14), VBUS (TP1) and a GND pad are test points on the bottom side."""
        b = board()
        want = {"TP13": "USB_FS_DP", "TP14": "USB_FS_DM", "TP1": "VBUS", "TP4": "GND", "TP15": "UART_RX", "TP16": "UART_TX"}
        for ref, net in want.items():
            f = b.FindFootprintByReference(ref)
            self.assertIsNotNone(f, ref)
            self.assertEqual([p.GetNetname() for p in f.Pads()], [net], ref)
            self.assertEqual(f.GetLayerName(), "B.Cu", ref)

    def test_boot_and_reset_pads(self):
        b = board()
        for ref in ("PP1", "PP2", "J2"):
            self.assertIsNotNone(b.FindFootprintByReference(ref), ref)


class ThroughTopCheck(unittest.TestCase):
    def run_check(self, allow):
        env = dict(os.environ, STENO_THT_ALLOW=allow)
        return subprocess.run([sys.executable, "-I", os.path.join(TOOLS, "check_tht_tops.py"),
                               os.path.join(KICAD, "steno.kicad_pcb")], capture_output=True, text=True, env=env)

    def test_passes_with_the_documented_exception(self):
        self.assertEqual(self.run_check("").returncode, 0)

    def test_fails_when_the_exception_is_removed(self):
        """negative control: the USB-C's through-hole stakes / locating holes do lie under the column-7 switch, so with the
        allow-list emptied the check must fail (proves it can see a bottom-side part under a switch)."""
        r = self.run_check("none")
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        self.assertIn("under a switch", r.stdout)


if __name__ == "__main__":
    unittest.main()
