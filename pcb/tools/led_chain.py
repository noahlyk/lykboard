#!/usr/bin/env python3
"""LED daisy-chain order: a snake over the 60 keys that have an LED, row 6 (front) to row 1 (back), alternating direction.

    python3 pcb/tools/led_chain.py            # rewrite pcb/led-chain.json
    python3 pcb/tools/led_chain.py --check    # exit 1 if the committed file differs from what the layout gives

16 keys have no LED because something fixed already sits where the switch's RGB window and the PCB cut-out for its LED would go
(measured on the routed board with the real cut-out geometry; generate.py asserts the same list from the placed parts):
  R1C7: J1, the USB-C pads (the one switch not turned 180 degrees, so its window faces the back edge);
  R1C4 R1C9 R1C12 R2C2 R2C6 R3C11 R4C8 R5C2 R5C5 R5C11: the ten SN74LV4051A muxes U201-U210 (each hangs over one key's window);
  T2 T3: the STM32 U300 and its decoupling (the thumb keys' windows face the MCU window); T4: the J400 pad row;
  R5C7: C316, TP11, TP12;  R6C10: TP17, TP18 (test pads).
The chain therefore has 60 LEDs (NO_LED below); firmware treats these keys as "no LED" (docs/leds.md).

Order (as the board allows, row by row): the thumb key T1 first (nearest the MCU, so the 3.3 V data trace to the shifter is short),
then R6C3, R6C2, R6C1 (left), up to row 5 and left to right (R5C1 ... R5C10), a dip into the right end of row 6 (R6C11, R6C12,
R6C13), back up to R5C13, R5C12, then rows 4 (right to left), 3 (left to right), 2 (right to left) and 1 (left to right, ending at
R1C13).  Keys in NO_LED are skipped.  Longest hop 38 mm (R5C6 to R5C8 across the dark R5C7); the chain index 0 is the LED fed by
the data shifter (DIN); the last LED's DOUT is left open.

`ref` is LED<n> with n = the key's position in layout order sorted by (row, x, y) + 1, the number the sensor U<n>, R<n>
and C<n> of the same key carry (generate.py KEYS); `key_number` is the key's position in layout.json (what firmware/common
keygen.rs and libhmk-analog.json call the key number), 1-based.  generate.py imports `chain()` so the board and the file
cannot drift apart (tests/test_led_chain.py).
"""
import json
import os
import sys

NO_LED = ("R1C7", "T2", "T3",
          )     # keys without an LED (see the docstring)
NO_LED_60 = ("R1C4", "R1C7", "R1C9", "R1C12", "R2C2", "R2C6", "R3C11", "R4C8", "R5C2", "R5C5", "R5C7", "R5C11", "R6C10", "T2", "T3", "T4")   # the first design: 16 dark keys
HERE = os.path.dirname(os.path.abspath(__file__))
PCB = os.path.dirname(HERE)
OUT = os.path.join(PCB, "led-chain.json")


def load_layout():
    return json.load(open(os.path.join(PCB, "layout.json")))


def order(layout=None):
    """key ids of the chain, front to back (NO_LED removed)"""
    layout = layout or load_layout()
    ids = {k["id"] for k in layout["keys"]}
    cols = {r: [k["id"] for k in sorted(layout["keys"], key=lambda k: k["x"]) if k.get("row") == r and k["kind"] == "grid"]
            for r in range(1, 7)}
    seq = ["T1", "R6C3", "R6C2", "R6C1"]
    r5 = cols[5]
    cut = r5.index("R5C9") + 1
    seq += r5[:cut] + ["T4", "R6C10", "R5C10", "R5C11", "R6C11", "R6C12", "R6C13"] + [r5[-1], r5[-2]]      # a loop through T4 and the right end of row 6; R5C13, R5C12 on the way back
    seq += list(reversed(cols[4]))                                      # row 4 right to left
    seq += cols[3]                                                      # row 3 left to right
    seq += list(reversed(cols[2]))
    seq += cols[1]
    seq = [i for i in seq if i not in NO_LED]
    assert len(seq) == len(set(seq)) and set(seq) <= ids, seq
    # every key that is not in NO_LED is in the chain exactly once, except R5C11 / R5C12 handled above
    missing = ids - set(seq) - set(NO_LED)
    assert not missing, missing
    return seq


def chain(layout=None):
    layout = layout or load_layout()
    keys = layout["keys"]
    sorted_keys = sorted(keys, key=lambda k: (k["row"], k["x"], k["y"]))
    n_of = {k["id"]: i + 1 for i, k in enumerate(sorted_keys)}
    knum = {k["id"]: i + 1 for i, k in enumerate(keys)}
    by_id = {k["id"]: k for k in keys}
    out = []
    for kid in order(layout):
        k = by_id[kid]
        out.append({"index": len(out), "key": kid, "ref": "LED%d" % n_of[kid], "key_number": knum[kid],
                    "x": round(k["x"], 3), "y": round(k["y"], 3)})
    assert len(out) == len(keys) - len(NO_LED) == len({o["ref"] for o in out})
    return out


def main():
    text = json.dumps(chain(), indent=1) + "\n"
    if "--check" in sys.argv:
        if not os.path.exists(OUT) or open(OUT).read() != text:
            sys.exit("pcb/led-chain.json is out of date: run python3 pcb/tools/led_chain.py")
        print("led-chain.json ok (%d LEDs)" % len(chain()))
        return
    open(OUT, "w").write(text)
    print("wrote", OUT)


if __name__ == "__main__":
    main()
