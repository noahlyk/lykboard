#!/usr/bin/env python3
"""LED daisy-chain order: a snake over the 75 keys that have an LED, row 6 (front) to row 1 (back), alternating direction.

    python3 pcb/tools/led_chain.py            # rewrite pcb/led-chain.json
    python3 pcb/tools/led_chain.py --check    # exit 1 if the committed file differs from what the layout gives

R1C7 has no LED: its switch is the one not turned (the Hall sensor faces the front), so the switch's RGB window faces the back edge and
sits exactly on the USB-C receptacle's contact pads (J1, directly behind the key); there is no room for a PCB cut-out and an LED
there.  The chain therefore has 75 LEDs (NO_LED below); firmware must treat R1C7 as "no LED" (docs/leds.md).

Row 6 runs left to right (R6C1, R6C2, R6C3, T1..T4, R6C10..R6C13), row 5 right to left, row 4 left to right, and so on
to row 1 (right to left, ending at R1C1).  Within a row the keys are ordered by x, so the four tilted thumb keys sit between
R6C3 and R6C10.  Chain index 0 is the LED fed by the data shifter (DIN); the last index's DOUT is left open.

`ref` is LED<n> with n = the key's position in layout order sorted by (row, x, y) + 1, the number the sensor U<n>, R<n>
and C<n> of the same key carry (generate.py KEYS); `key_number` is the key's position in layout.json (what firmware/common
keygen.rs and libhmk-analog.json call the key number), 1-based.  generate.py imports `chain()` so the board and the file
cannot drift apart (tests/test_led_chain.py).
"""
import json
import os
import sys

NO_LED = ("R1C7",)                 # keys without an LED (see the docstring)
HERE = os.path.dirname(os.path.abspath(__file__))
PCB = os.path.dirname(HERE)
OUT = os.path.join(PCB, "led-chain.json")


def load_layout():
    return json.load(open(os.path.join(PCB, "layout.json")))


def chain(layout=None):
    layout = layout or load_layout()
    keys = layout["keys"]
    sorted_keys = sorted(keys, key=lambda k: (k["row"], k["x"], k["y"]))
    n_of = {k["id"]: i + 1 for i, k in enumerate(sorted_keys)}
    knum = {k["id"]: i + 1 for i, k in enumerate(keys)}
    rows = sorted({k["row"] for k in keys}, reverse=True)           # front row first
    out = []
    for r_i, row in enumerate(rows):
        ks = sorted((k for k in keys if k["row"] == row and k["id"] not in NO_LED), key=lambda k: (k["x"], k["y"]))
        if r_i % 2 == 1:
            ks.reverse()                                            # right to left
        for k in ks:
            out.append({"index": len(out), "key": k["id"], "ref": "LED%d" % n_of[k["id"]],
                        "key_number": knum[k["id"]], "x": round(k["x"], 3), "y": round(k["y"], 3)})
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
