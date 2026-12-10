#!/usr/bin/env python3
"""LED daisy-chain order: a snake over all 76 keys, row 6 (front) to row 1 (back), alternating direction.

    python3 pcb/tools/led_chain.py            # rewrite pcb/led-chain.json
    python3 pcb/tools/led_chain.py --check    # exit 1 if the committed file differs from what the layout gives

Order: the thumbs T3, T2, T1 first (T3 is next to the data shifter), then R6C3, R6C2, R6C1, row 5 left to right
(with a loop through T4 and the right end of row 6), then rows 4 (right to left), 3 (left to right), 2 (right to left)
and 1 (left to right, ending at R1C13).  Chain index 0 is the LED fed by the data shifter; the last LED's DOUT is open.

`ref` is LED<n> with n = the key's position in layout order sorted by (row, x, y) + 1, the number the sensor U<n>, R<n>
and C<n> of the same key carry (generate.py KEYS); `key_number` is the key's position in layout.json (what firmware/common
keygen.rs and libhmk-analog.json call the key number), 1-based.  generate.py imports `chain()` so the board and the file
cannot drift apart (tests/test_led_chain.py).
"""
import json
import os
import sys

NO_LED = ()      # keys without an LED: none (every key is lit; docs/leds.md)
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
    seq = ["T3", "T2", "T1", "R6C3", "R6C2", "R6C1"]
    r5 = cols[5]
    cut = r5.index("R5C9") + 1
    seq += r5[:cut] + ["T4", "R6C10", "R5C10", "R5C11", "R6C11", "R6C12", "R6C13"] + [r5[-1], r5[-2]]      # a loop through T4 and the right end of row 6; R5C13, R5C12 on the way back
    seq += list(reversed(cols[4]))                                      # row 4 right to left
    seq += cols[3]                                                      # row 3 left to right
    seq += list(reversed(cols[2]))
    seq += cols[1]
    seq = [i for i in seq if i not in NO_LED]
    assert len(seq) == len(set(seq)) and set(seq) <= ids, seq
    # every key that is not in NO_LED is in the chain exactly once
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
