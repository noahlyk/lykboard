"""The firmware's brain link matches the routed board.

`pcb/brain-pins.md` is the pin map the PCB is routed to (nets in `pcb/kicad/netlist.md`); the F723 firmware takes its
pins from `firmware/board/src/brain_link.rs` (`brain_link_pins!`) and the brain from `firmware/brain/src/main.rs`.
A pin moved on one side and not the other fails here, as does a DMA stream shared by two requests.
"""
import os
import re
import unittest

from common import KICAD, PCB, ROOT

FW = os.path.join(ROOT, "firmware")
LINK = os.path.join(FW, "board", "src", "brain_link.rs")
BRAIN = os.path.join(FW, "brain", "src", "main.rs")
STENO = os.path.join(FW, "app", "src", "steno.rs")
MAIN = os.path.join(FW, "app", "src", "main.rs")

# brain-pins.md signal row -> (macro slot in brain_link_pins!, ESP32-S3 peripheral in brain/src/main.rs or None)
ROWS = {
    "SPI chip select": (6, "with_cs"),
    "SPI clock": (1, "with_sck"),
    "SPI MISO": (3, "with_miso"),
    "SPI MOSI": (2, "with_mosi"),
    "Brain → F723 data ready": (7, "irq_out"),
    "F723 → brain": (9, "f723_irq"),
    "Brain enable": (10, None),
    "Brain boot strap": (11, None),
    "F723 TX → brain RX": (14, None),
    "Brain TX → F723 RX": (13, None),
}
# STM32F72x DMA1 requests the link uses: (peripheral signal) -> allowed (stream, channel) per RM0431 / stm32-metapac 21
DMA1_REQ = {
    "SPI3_RX": {(0, 0), (2, 0)},
    "SPI3_TX": {(5, 0), (7, 0)},
    "USART2_RX": {(5, 4)},
    "USART2_TX": {(6, 4)},
}


def read(p):
    with open(p, encoding="utf-8") as f:
        return f.read()


def pin_table():
    rows = {}
    for line in read(os.path.join(PCB, "brain-pins.md")).splitlines():
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) == 7 and cells[0] in ROWS:
            rows[cells[0]] = cells
    return rows


def macro_slots():
    body = re.search(r"macro_rules! brain_link_pins \{.*?=> \{\s*\((.*?)\)\s*\};", read(LINK), re.S).group(1)
    return [s.strip().removeprefix("$p.") for s in body.split(",") if s.strip()]


class BrainPins(unittest.TestCase):
    def test_table_complete(self):
        self.assertEqual(set(pin_table()), set(ROWS))

    def test_f723_pins(self):
        slots = macro_slots()
        self.assertEqual(len(slots), 17, slots)
        for name, cells in pin_table().items():
            pin = re.search(r"\bP[A-H]\d+\b", cells[1]).group(0)
            self.assertEqual(slots[ROWS[name][0]], pin, name)
        self.assertEqual(slots[0], "SPI3")
        self.assertEqual(slots[12], "USART2")

    def test_netlist(self):
        """Each link net reaches the F723 pin number and the ESP32-S3 pin number in the table."""
        nets = {}
        for line in read(os.path.join(KICAD, "netlist.md")).splitlines():
            m = re.match(r"\| (\S+) \| (.*) \|$", line)
            if m:
                nets[m.group(1)] = m.group(2)
        for name, cells in pin_table().items():
            net = cells[3].strip("`")
            f_pin = cells[1].split()[0]
            e_pin = cells[4].split()[0]
            self.assertIn("U300.%s," % f_pin, nets[net] + ",", name)
            self.assertIn("U400.%s," % e_pin, nets[net] + ",", name)

    def test_brain_side(self):
        src = read(BRAIN)
        for name, cells in pin_table().items():
            what = ROWS[name][1]
            if what is None:
                continue
            gpio = re.search(r"GPIO\d+", cells[5] if cells[5].startswith("GPIO") else cells[4]).group(0)
            if what.startswith("with_"):
                self.assertRegex(src, r"\.%s\(peripherals\.%s\)" % (what, gpio), name)
            else:
                self.assertRegex(src, r"let (mut )?%s = \w+::new\(\s*peripherals\.%s," % (what, gpio), name)

    def test_dma(self):
        slots = macro_slots()
        streams = {
            "SPI3_TX": slots[4],
            "SPI3_RX": slots[5],
            "USART2_TX": slots[15],
            "USART2_RX": slots[16],
        }
        used = []
        for req, ch in streams.items():
            m = re.fullmatch(r"DMA1_CH(\d)", ch)
            self.assertIsNotNone(m, (req, ch))
            s = int(m.group(1))
            self.assertIn(s, {st for st, _ in DMA1_REQ[req]}, req)
            used.append(s)
        self.assertEqual(len(set(used)), len(used), "two requests on one DMA1 stream: %s" % streams)
        # brain-pins.md names the same streams
        doc = read(os.path.join(PCB, "brain-pins.md"))
        for req, ch in streams.items():
            self.assertRegex(doc, r"%s\**\s+\**DMA1 stream %s" % (req, ch[-1]), req)
        # every stream has its interrupt bound, the USART's too
        irqs = read(STENO)
        for ch in streams.values():
            self.assertIn("DMA1_STREAM%s => dma::InterruptHandler<peripherals::%s>" % (ch[-1], ch), irqs)
        self.assertIn("USART2 => usart::InterruptHandler<peripherals::USART2>", irqs)
        # the scan stays on DMA2
        self.assertIn("scan::Scanner::new(p.ADC1, p.ADC2, p.ADC3, p.DMA2)", read(MAIN))


if __name__ == "__main__":
    unittest.main()
