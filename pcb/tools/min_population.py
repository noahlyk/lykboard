#!/usr/bin/env python3
"""Minimum-population guide for the rev C lykboard: the fewest parts for ONE key plus its LED over USB-C only.

    python3 pcb/tools/min_population.py list    [--plan b|a] [--markdown]   fit list, rail and pin checks
    python3 pcb/tools/min_population.py svg     [--plan b|a] [--out docs/img]  where each part goes (bottom view)
    python3 pcb/tools/min_population.py minimal-pcb [--plan b|a]   write pcb/kicad/steno-minimal.kicad_pcb (+ .kicad_pro, .kicad_dru)
    python3 pcb/tools/min_population.py stage-real [--out FILE]    how the Stage field could be added to the real board (writes a COPY)

Read-only on pcb/kicad/steno.kicad_pcb, bom.csv, led-chain.json.  Nothing here changes the board or the order files.

How the fit list is derived (nothing is guessed from the schematic picture): the board file gives, for every pad, its net.
The block definitions below name the ICs and the passives chosen for each; `checks()` then walks the nets of the fitted
parts and reports (a) every rail with its source pin and its fitted loads, (b) every pin of every fitted IC that is not tied
to a rail and has no fitted part to terminate it.  A new gap shows up there.  What is NOT derived: datasheet behaviour
(BQ24075 without a cell, SYSOFF, TS); the doc marks those as unverified.  Nothing is hardware verified.

Plans:
  b (default, fewest parts): key R1C1 (the bootloader key, read through U201) and its own LED1; LED1 is chain index 63, so the data
    line is carried to it by one flying wire from R504 pad 2 (LED_DIN0) to LED1 pad 2 (LED_LINK62).
  a (no wire): key T3 and its LED71 (chain index 0, next to the shifter); R1C1 stage + U201 are still fitted as the boot key.
"""
import argparse
import csv
import hashlib
import json
import math
import os
import re
import shutil
import sys
import uuid

ROOT = os.path.normpath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
KICAD = os.path.join(ROOT, "pcb", "kicad")
PCB = os.path.join(KICAD, "steno.kicad_pcb")
BOM = os.path.join(KICAD, "bom.csv")
CHAIN = os.path.join(ROOT, "pcb", "led-chain.json")

# --------------------------------------------------------------------------------------------------------------------
# Block definitions: (stage, title, [(ref, why)]).  Stage names are the values of the `Stage` field in the minimal board.
# --------------------------------------------------------------------------------------------------------------------
POWER = [
    ("U700", "BQ24075 charger / power path: IN=VBUS, OUT=SYS (the 5 V rail); QFN-16 3x3, hot air"),
    ("C700", "IN pin decoupling (VBUS)"),
    ("C701", "OUT pin (SYS) bulk"),
    ("C702", "BAT pin cap: with no cell this is the only thing on BAT (unverified: TI wants a cap on BAT)"),
    ("R700", "ISET 2.2 k (charge current; no cell, but an open ISET is a fault input: unverified, so fit)"),
    ("R701", "ILIM 2.2 k (input current limit; pin must not float: unverified)"),
    ("R702", "TS 10 k to GND = 'TS not used' (TI), else TS is a fault input"),
    ("R703", "EN1 to VBUS: EN2 EN1 = 0 1 is USB500; without it both are 0 = USB100 (100 mA, the board needs more)"),
    ("Q701", "2N7002: VBUS pulls SYSOFF low (normal operation); without a pull SYSOFF is undefined (unverified internal pull)"),
    ("F1", "PTC 0.75 A, 1206, in series with VBUS"),
    ("C330", "VBUS 1 uF at the connector side of F1"),
]
V3V3 = [
    ("U301", "AP2114H-3.3 LDO: SYS -> +3V3 (SOT-223)"),
    ("C301", "LDO input 4.7 uF (SYS)"),
    ("C303", "LDO output 10 uF (+3V3; AP2114 needs a cap here for stability)"),
    ("FB1", "ferrite +3V3 -> FB_MID (first half of the VDDA filter: without it VDDA has no supply)"),
    ("R333", "0.47 ohm FB_MID -> +3V3A (second half of the VDDA filter)"),
    ("C304", "+3V3A 10 uF (filter)"),
    ("C305", "+3V3A 100 nF"),
]
MCU = [
    ("U300", "STM32F723VET6 LQFP-100 (hot air or drag)"),
    ("C310", "VDD 100 nF, nearest to pin 75"), ("C311", "VDD 100 nF, nearest to pins 50 and 54"),
    ("C320", "VDD 100 nF, nearest to pin 100"), ("C321", "VDD 100 nF, nearest to pins 6 and 11"),
    ("C322", "VDD 100 nF, nearest to pin 27"),
    ("C319", "VDD bulk 4.7 uF"),
    ("C314", "VDD12OTGHS 2.2 uF (HS USB PHY core supply)"),
    ("C315", "VCAP2 2.2 uF (required: core regulator)"), ("C316", "VCAP1 2.2 uF (required: core regulator)"),
    ("C324", "VDDA 100 nF (pins 20 and 21)"), ("C325", "VDDA 100 nF"), ("C317", "VDDA 1 uF"),
    ("C326", "NRST 100 nF"),
    ("Y1", "25 MHz crystal (HSE: the ROM loader and the HS PHY need it)"),
    ("C327", "HSE load 12 pF"), ("C328", "HSE load 12 pF"),
    ("R330", "USB_REXT 3 k 0.1 % (HS PHY reference resistor)"),
    ("R331", "BOOT0 pull-down 5.1 k (BOOT0 must not float; also drives the U304 select)"),
    ("R332", "BOOT0 470 ohm to the PP1 pad (the first flash bridges PP1)"),
    ("R340", "mux select S0 pull-down: holds every mux on Y0 at reset (the bootloader reads R1C1 on Y0)"),
    ("R341", "mux select S1 pull-down"), ("R342", "mux select S2 pull-down"),
]
USB = [
    ("J1", "USB-C receptacle USB4105-GF-A-060"),
    ("R301", "CC1 5.1 k (without CC pull-downs a C-to-C cable gives no VBUS)"),
    ("R302", "CC2 5.1 k"),
    ("U304", "FSUSB42MUX: routes J1 D+/D- to the HS PHY (BOOT0 low) or PA11/PA12 for the ROM DFU (BOOT0 high); MSOP-10, iron"),
    ("C331", "U304 VCC 100 nF"),
]
KEY_R1C1 = [
    ("U201", "SN74LV4051A mux: Y0 = R1C1 -> MUX0_OUT -> PA0 (the boot key is read here)"),
    ("C201", "U201 VCC 100 nF"),
    ("U1", "SC4702 Hall sensor of R1C1 (SOT-23)"),
    ("C1", "U1 VDD 100 nF"),
    ("R1", "2.2 k sensor output filter"),
    ("C101", "22 nF sensor filter cap (SENSE_R1C1)"),
]
KEY_T3 = [
    ("U207", "SN74LV4051A mux of key T3 (Y3 -> MUX6_OUT -> PC4)"),
    ("C207", "U207 VCC 100 nF"),
    ("U71", "SC4702 Hall sensor of T3"),
    ("C71", "U71 VDD 100 nF"),
    ("R71", "2.2 k sensor output filter"),
    ("C171", "22 nF sensor filter cap (SENSE_T3)"),
]
LED_RAIL = [
    ("U500", "TPS2553 load switch: SYS -> LED_5V (no boost: 5 V minus the PTC and charger drop); SOT-23-6"),
    ("R500", "ILIM 75 k (about 350 mA limit)"),
    ("R501", "EN pull-down 100 k (the LED supply stays off until the firmware drives PB8)"),
    ("C500", "SYS side 100 nF"),
    ("C502", "LED_5V 100 nF"),
    ("U501", "SN74LV1T34: 3.3 V data from PB5 -> 5 V data (powered from LED_5V)"),
    ("R503", "shifter input pull-down 100 k (PB5 floats at reset)"),
    ("R504", "330 ohm series into the first LED"),
]
LED1 = [("LED1", "SK6812MINI-E of R1C1 (chain index 63; reverse mounted, lens through the window)"),
        ("C601", "LED1 5 V 100 nF")]
LED71 = [("LED71", "SK6812MINI-E of T3 (chain index 0, first in the chain)"),
         ("C671", "LED71 5 V 100 nF")]

# Optional / left empty on purpose, with the reason (they stay DNP in the minimal view, Stage 'min-optional').
OPTIONAL = [
    ("Q703", "sensor-rail switch: replaced by one wire across pads 2 and 3 (+3V3A to +3V3S); or fit Q703 + R713 + R714 (+ C704)"),
    ("R713", "Q703 gate series 10 k (only with Q703)"),
    ("R714", "SENS_OFF 1 M pull-down: makes the gate default ON before the firmware runs (only with Q703)"),
    ("C704", "Q703 gate soft-start 4.7 nF (only with Q703)"),
    ("D300", "TVS on VBUS: protection only, the BQ24075 takes 28 V"),
    ("U303", "USBLC6 ESD: the D+/D- nets already connect J1 and U304 by copper, U303 is only a clamp"),
    ("R705", "VBUS 10 k to GND: keeps Q701 off on battery (was 100 k, too weak), not needed without a cell"),
    ("R706", "SYSOFF pull-up to VBAT: only matters with a cell and no USB"),
    ("C323", "second +3V3 bulk 4.7 uF"), ("C313", "spare VDD 100 nF"), ("C312", "VDD 1 uF"), ("C318", "VDDA 1 uF"),
    ("C501", "LED_5V 47 uF reservoir (76 LEDs; one LED does not need it)"),
    ("PP2", "NRST to GND pad pair (a reset by tweezers)"),
    ("J2", "SWD pads 1x5 (not fitted on the full board either)"),
]


def plan_blocks(plan):
    blocks = [
        ("min-power", "1. USB-C 5 V to SYS (power path, no cell)", POWER),
        ("min-3v3", "2. SYS to +3V3 and +3V3A", V3V3),
        ("min-mcu", "3. MCU, clock, boot straps", MCU),
        ("min-usb", "4. USB-C and the D+/D- switch", USB),
    ]
    if plan == "b":
        blocks += [("min-key-R1C1", "5. Key R1C1 (boot key) sensor stage and mux", KEY_R1C1),
                   ("min-led", "6. LED supply, data shifter, LED1", LED_RAIL + LED1)]
    else:
        blocks += [("min-key-R1C1", "5. Boot key R1C1 sensor stage and mux (needed so PA0 is defined)", KEY_R1C1),
                   ("min-key-T3", "6. Key T3 sensor stage and mux", KEY_T3),
                   ("min-led", "7. LED supply, data shifter, LED71", LED_RAIL + LED71)]
    return blocks


# --------------------------------------------------------------------------------------------------------------------
# Board reading (line scan of a KiCad 10 .kicad_pcb: footprints, layers, pad nets and positions)
# --------------------------------------------------------------------------------------------------------------------
def read_board(path=PCB):
    parts, cur, outline = {}, None, []
    cur_gr = None
    for line in open(path, encoding="utf-8"):
        if cur is None:
            if line.startswith("\t(footprint "):
                cur = {"fp": line.split('"')[1], "pads": {}, "pos": {}, "layer": None, "uuid": None, "_pad": None}
            elif re.match(r"\t\(gr_(line|arc)\b", line):
                cur_gr = {"kind": line.split()[0][1:], "pts": []}
            elif cur_gr is not None:
                m = re.match(r"\t\t\((start|mid|end) (\S+) (\S+)\)", line)
                if m:
                    cur_gr["pts"].append((float(m.group(2)), float(m.group(3))))
                elif '(layer "Edge.Cuts")' in line:
                    cur_gr["edge"] = True
                elif line.startswith("\t)"):
                    if cur_gr.get("edge"):
                        outline.append(cur_gr)
                    cur_gr = None
            continue
        s = line.strip()
        if line.startswith("\t)") and not line.startswith("\t\t"):
            if cur.get("ref"):
                parts[cur["ref"]] = cur
            cur = None
            continue
        if line.startswith("\t\t(layer ") and cur["layer"] is None:
            cur["layer"] = s.split('"')[1]
        elif line.startswith("\t\t(uuid ") and cur["uuid"] is None:
            cur["uuid"] = s.split('"')[1]
        elif line.startswith("\t\t(at ") and "x" not in cur:
            v = s[4:-1].split()
            cur["x"], cur["y"], cur["rot"] = float(v[0]), float(v[1]), float(v[2]) if len(v) > 2 else 0.0
        elif s.startswith('(property "Reference"'):
            cur["ref"] = s.split('"')[3]
        elif line.startswith("\t\t(pad "):
            cur["_pad"] = s.split('"')[1]
        elif cur["_pad"] is not None and line.startswith("\t\t\t(at "):
            v = s[4:-1].split()
            cur["pos"][cur["_pad"]] = (float(v[0]), float(v[1]))
        elif cur["_pad"] is not None and s.startswith("(net "):
            m = re.match(r'\(net (?:\d+ )?"([^"]*)"', s)
            if m:
                cur["pads"][cur["_pad"]] = m.group(1)
            cur["_pad"] = None
    return parts, outline


def pad_xy(f, pad):
    x, y = f["pos"][pad]
    t = math.radians(f["rot"])
    return f["x"] + x * math.cos(t) + y * math.sin(t), f["y"] - x * math.sin(t) + y * math.cos(t)


def read_bom():
    info = {}
    for r in csv.DictReader(open(BOM, encoding="utf-8")):
        for ref in r["refs"].split():
            info[ref] = r
    return info


# --------------------------------------------------------------------------------------------------------------------
# Plan resolution
# --------------------------------------------------------------------------------------------------------------------
def key_of_sensor(P, uref):
    """Key id of a Hall sensor from its OUT net (RAW_<id>), and the mux it ends on, traced through R -> SENSE net."""
    raw = P[uref]["pads"]["2"]
    key = raw[4:]
    sense = "SENSE_" + key
    mux = [(r, p) for r, f in P.items() for p, n in f["pads"].items() if n == sense and re.match(r"U2\d\d$", r)]
    return key, (mux[0] if mux else None)


def sensor_ref_of_key(P, key):
    for r, f in P.items():
        if re.match(r"U\d+$", r) and f["pads"].get("2") == "RAW_" + key:
            return r


def led_info(P, key):
    chain = json.load(open(CHAIN))
    e = next(x for x in chain if x["key"] == key)
    return e["ref"], e["index"]


def resolve(plan, P):
    """Return dict with blocks, optional, wire, notes after checking the chosen parts against the board."""
    blocks = plan_blocks(plan)
    notes = {}
    # the key stage parts named above must match what the board's nets say
    for ref, key, mux in [("U1", "R1C1", "U201")] + ([("U71", "T3", "U207")] if plan == "a" else []):
        k, m = key_of_sensor(P, ref)
        assert k == key and m and m[0] == mux, f"{ref}: net trace gives key {k}, mux {m}, expected {key}, {mux}"
    led_key = "R1C1" if plan == "b" else "T3"
    led_ref, idx = led_info(P, led_key)
    assert led_ref == ("LED1" if plan == "b" else "LED71")
    wire = None
    if idx != 0:
        din = P[led_ref]["pads"]["2"]
        first = P["R504"]["pads"]["2"]
        wire = {"from": ("R504", "2", first), "to": (led_ref, "2", din), "len_mm": math.dist(pad_xy(P["R504"], "2"), pad_xy(P[led_ref], "2"))}
    rail_bridge = {"part": "Q703", "pads": ("2", "3"), "nets": (P["Q703"]["pads"]["2"], P["Q703"]["pads"]["3"])}
    return {"blocks": blocks, "led": (led_ref, idx), "wire": wire, "bridge": rail_bridge}


# --------------------------------------------------------------------------------------------------------------------
# Checks by net tracing
# --------------------------------------------------------------------------------------------------------------------
RAILS = {  # rail: source "ref.pin" (the part/pin that makes it) or None for an external source
    "VBUS_RAW": "J1.A4", "VBUS": "F1.2", "SYS": "U700.10", "+3V3": "U301.2", "+3V3A": "R333.2",
    "+3V3S": "BRIDGE Q703 pads 2-3 (or Q703.3)", "LED_5V": "U500.6", "GND": None,
}


def checks(P, R):
    fitted = {r for _, _, items in R["blocks"] for r, _ in items}
    out = []
    # rails: each rail has a source pin on the right net, and which fitted ICs load it
    out.append("Rails (source pin read from the board, loads = fitted parts with a pin on the net):")
    for rail, src in RAILS.items():
        if rail == "GND":
            continue
        loads = sorted(r for r in fitted if rail in P[r]["pads"].values() and not re.match(r"[CR]\d|FB", r))
        srcs = ""
        if src and re.match(r"[A-Z]+\d+\.\w+$", src):
            ref, pin = src.split(".")
            srcs = f"{src} on net {P[ref]['pads'].get(pin)}" + ("" if P[ref]["pads"].get(pin) == rail else "  <-- MISMATCH") + ("" if ref in fitted else "  <-- NOT FITTED")
        else:
            srcs = src or ""
        out.append(f"  {rail:9s} source {srcs}; loads: {' '.join(loads)}")
    # pins of fitted ICs that are neither on a rail nor tied to a fitted part
    out.append("")
    out.append("Pins of fitted ICs with no fitted partner on the net (so open, or driven/read by an unfitted part):")
    by_net = {}
    for r, f in P.items():
        for p, n in f["pads"].items():
            by_net.setdefault(n, []).append((r, p))
    ics = [r for r in fitted if re.match(r"(U|J|LED|Y|Q)\d+$", r)]
    for ic in sorted(ics, key=lambda x: (re.sub(r"\d", "", x), int(re.sub(r"\D", "", x)))):
        loose = []
        for pin, net in sorted(P[ic]["pads"].items(), key=lambda kv: (len(kv[0]), kv[0])):
            if net in ("GND",) or net in RAILS:
                continue
            others = [(r, p) for r, p in by_net[net] if r != ic and r in fitted]
            if not others:
                peers = [f"{r}.{p}" for r, p in by_net[net] if r != ic][:4]
                loose.append(f"{pin}:{net}" + (f"(->{','.join(peers)})" if peers else "(no other pin)"))
        if loose:
            out.append(f"  {ic}: " + "  ".join(loose))
    # supply pins of U300 and the nearest fitted cap
    out.append("")
    out.append("U300 supply pins, nearest fitted decoupling cap on the same net (mm):")
    for pin in sorted((p for p, n in P["U300"]["pads"].items() if n in ("+3V3", "+3V3A", "VCAP1", "VCAP2", "VDD12OTGHS")), key=int):
        net = P["U300"]["pads"][pin]
        a = pad_xy(P["U300"], pin)
        best = sorted((min(math.dist(a, pad_xy(P[r], p)) for p, n in P[r]["pads"].items() if n == net), r)
                      for r in fitted if r.startswith("C") and net in P[r]["pads"].values())
        out.append(f"  U300.{pin:>3s} {net:10s} " + (f"{best[0][1]} {best[0][0]:.1f}" if best else "NONE"))
    return out


# --------------------------------------------------------------------------------------------------------------------
# Output: list
# --------------------------------------------------------------------------------------------------------------------
def short_fp(fp):
    m = re.match(r"^[CRL]_(\d{4})_\d+Metric", fp)
    if m:
        return m.group(1)
    fp = re.sub(r"_(HandSolder|ExtPads|ThroughBoard).*$", "", fp)
    return fp.split("_P")[0][:34]


def fit_rows(plan, P, B):
    R = resolve(plan, P)
    rows = []
    for stage, title, items in R["blocks"]:
        for ref, why in items:
            b = B.get(ref, {})
            f = P[ref]
            rows.append({"stage": stage, "title": title, "ref": ref, "value": b.get("value", ""), "fp": short_fp(b.get("footprint", f["fp"].split(":")[-1])),
                         "lcsc": b.get("supplier_pn", ""), "x": f["x"], "y": f["y"], "why": why})
    return R, rows


def cmd_list(a):
    P, _ = read_board()
    B = read_bom()
    R, rows = fit_rows(a.plan, P, B)
    if a.markdown:
        last = None
        for r in rows:
            if r["title"] != last:
                print(f"\n**{r['title']}**\n\n| Ref | Value | Package | LCSC | x, y (mm) | Why |\n|---|---|---|---|---|---|")
                last = r["title"]
            print(f"| {r['ref']} | {r['value']} | {r['fp']} | {r['lcsc']} | {r['x']:.1f}, {r['y']:.1f} | {r['why']} |")
        return
    last = None
    for r in rows:
        if r["title"] != last:
            print(f"\n== {r['title']}")
            last = r["title"]
        print(f"  {r['ref']:6s} {r['value']:<22s} {r['fp'].replace('_Metric',''):<26s} {r['lcsc']:<10s} ({r['x']:6.1f},{r['y']:6.1f})  {r['why']}")
    n = len(rows)
    print(f"\nplan {a.plan}: {n} parts to fit; optional (left empty): {' '.join(r for r, _ in OPTIONAL)}")
    if R["wire"]:
        w = R["wire"]
        print(f"wire: {w['from'][0]} pad {w['from'][1]} ({w['from'][2]}) -> {w['to'][0]} pad {w['to'][1]} ({w['to'][2]}), about {w['len_mm']:.0f} mm as the crow flies")
    print(f"bridge: {R['bridge']['part']} pads {R['bridge']['pads']} = nets {R['bridge']['nets']}")
    print("\n" + "\n".join(checks(P, R)))
    full = sum(int(r["qty"]) for r in csv.DictReader(open(BOM, encoding="utf-8")))
    print(f"\nfull board: {full} parts in bom.csv ({len(P)} footprints incl. switches, standoffs, test pads)")


# --------------------------------------------------------------------------------------------------------------------
# Stage classification of every footprint (for the minimal copy)
# --------------------------------------------------------------------------------------------------------------------
def classify(ref, P, min_stage, optional):
    if ref in min_stage:
        return min_stage[ref]
    if ref in optional:
        return "min-optional"
    f = P[ref]
    n = int(re.sub(r"\D", "", ref) or 0)
    if re.match(r"SW\d+$", ref) and n <= 76 or ref.startswith(("H", "MH")) or "Standoff" in f["fp"] or "SW_PLACEHOLDER" in f["fp"]:
        return "mechanical"
    if re.match(r"TP\d+$", ref):
        return "testpoint"
    if re.match(r"LED\d+$", ref) or (re.match(r"C\d+$", ref) and 601 <= n <= 676):
        return "later-leds"
    if re.match(r"U2(0[1-9]|10)$", ref) or (re.match(r"C\d+$", ref) and 201 <= n <= 210):
        return "later-mux"
    if (re.match(r"[URC]\d+$", ref) and 1 <= n <= 76 and ref[0] in "UR") or (ref[0] == "C" and (1 <= n <= 76 or 101 <= n <= 176)):
        return "later-sensors"
    if re.match(r"(U40\d|Y400|J400)$", ref) or (re.match(r"[CR]4\d\d$", ref)):
        return "later-brain"
    if re.match(r"(U800|Y800|J800)$", ref) or re.match(r"C80\d$", ref):
        return "later-wireless"
    if re.match(r"(J700|Q700|Q702|SW700)$", ref) or ref in ("R707", "R708", "R709", "R710", "C703"):
        return "later-battery"
    return "other"


def stage_map(plan, P):
    R = resolve(plan, P)
    min_stage = {r: s for s, _, items in R["blocks"] for r, _ in items}
    optional = {r for r, _ in OPTIONAL}
    # PP1 is a bridge, not a part: it is the pad pair for the first flash
    min_stage["PP1"] = "min-mcu"
    return R, {r: classify(r, P, min_stage, optional) for r in P}, min_stage


# --------------------------------------------------------------------------------------------------------------------
# SVG (bottom view: the parts are on B.Cu, so x is mirrored)
# --------------------------------------------------------------------------------------------------------------------
COLORS = {"min-power": "#d62728", "min-3v3": "#ff7f0e", "min-mcu": "#1f77b4", "min-usb": "#17becf", "min-key-R1C1": "#2ca02c",
          "min-key-T3": "#8c564b", "min-led": "#9467bd"}


def svg(plan, P, outline, R, stages, min_stage, region=None, only=None):
    xs = [x for e in outline for x, _ in e["pts"]]
    ys = [y for e in outline for _, y in e["pts"]]
    x0, x1, y0, y1 = min(xs), max(xs), min(ys), max(ys)
    mx = lambda x: x1 + x0 - x  # bottom view: mirror x
    pad = 4
    vb = (x0 - pad, y0 - pad, x1 - x0 + 2 * pad, y1 - y0 + 2 * pad)
    if region:  # (xmin,xmax,ymin,ymax) in board mm
        rx0, rx1, ry0, ry1 = region
        vb = (mx(rx1), ry0, rx1 - rx0, ry1 - ry0)
    fs = max(vb[2], vb[3]) / 60 if not region else max(vb[2], vb[3]) / 52
    o = [f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb[0]:.1f} {vb[1]:.1f} {vb[2]:.1f} {vb[3]:.1f}" font-family="sans-serif">',
         f'<rect x="{vb[0]:.1f}" y="{vb[1]:.1f}" width="{vb[2]:.1f}" height="{vb[3]:.1f}" fill="#fafafa"/>']
    path = ""
    for e in outline:
        pts = [(mx(x), y) for x, y in e["pts"]]
        if e["kind"] == "gr_line":
            path += f"M{pts[0][0]:.2f} {pts[0][1]:.2f}L{pts[-1][0]:.2f} {pts[-1][1]:.2f}"
        else:
            (ax, ay), (bx, by), (cx, cy) = pts[0], pts[1], pts[2]
            d = 2 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by))
            if abs(d) < 1e-9:
                path += f"M{ax:.2f} {ay:.2f}L{cx:.2f} {cy:.2f}"
                continue
            ux = ((ax * ax + ay * ay) * (by - cy) + (bx * bx + by * by) * (cy - ay) + (cx * cx + cy * cy) * (ay - by)) / d
            uy = ((ax * ax + ay * ay) * (cx - bx) + (bx * bx + by * by) * (ax - cx) + (cx * cx + cy * cy) * (bx - ax)) / d
            rad = math.hypot(ax - ux, ay - uy)
            cross = (bx - ax) * (cy - by) - (by - ay) * (cx - bx)
            path += f"M{ax:.2f} {ay:.2f}A{rad:.2f} {rad:.2f} 0 0 {1 if cross > 0 else 0} {cx:.2f} {cy:.2f}"
    o.append(f'<path d="{path}" fill="none" stroke="#444" stroke-width="0.4"/>')

    def box(ref):
        pts = [pad_xy(P[ref], p) for p in P[ref]["pos"]] or [(P[ref]["x"], P[ref]["y"])]
        a = [p[0] for p in pts]
        b = [p[1] for p in pts]
        return mx(max(a)) - 0.7, min(b) - 0.7, max(a) - min(a) + 1.4, max(b) - min(b) + 1.4

    for ref in P:
        if ref in min_stage or P[ref]["layer"] != "B.Cu" or ref.startswith("TP"):
            continue
        x, y, w, h = box(ref)
        o.append(f'<rect x="{x:.2f}" y="{y:.2f}" width="{w:.2f}" height="{h:.2f}" fill="#d8d8d8" stroke="none"/>')
    labels = []
    for ref, stage in sorted(min_stage.items()):
        if ref not in P or (only and stage not in only):
            continue
        x, y, w, h = box(ref)
        c = COLORS.get(stage, "#000")
        o.append(f'<rect x="{x:.2f}" y="{y:.2f}" width="{w:.2f}" height="{h:.2f}" fill="{c}" fill-opacity="0.55" stroke="{c}" stroke-width="0.3"/>')
        if region or ref[0] in "UJYQF" or ref.startswith("LED"):
            labels.append((ref, x + w / 2, y, c))
    for ref, cx, y, c in labels:
        o.append(f'<text x="{cx:.2f}" y="{y - 0.4:.2f}" font-size="{fs:.2f}" text-anchor="middle" fill="{c}" stroke="#fff" stroke-width="{fs / 5:.2f}" paint-order="stroke">{ref}</text>')
    if R["wire"] and not only:
        a = pad_xy(P["R504"], "2")
        b = pad_xy(P[R["wire"]["to"][0]], "2")
        o.append(f'<line x1="{mx(a[0]):.2f}" y1="{a[1]:.2f}" x2="{mx(b[0]):.2f}" y2="{b[1]:.2f}" stroke="#9467bd" stroke-width="0.5" stroke-dasharray="2 1.2"/>')
        o.append(f'<text x="{(mx(a[0]) + mx(b[0])) / 2:.1f}" y="{(a[1] + b[1]) / 2 - 2:.1f}" font-size="{fs * 1.1:.2f}" fill="#9467bd">flying wire R504.2 to {R["wire"]["to"][0]}.2</text>')
    q = P["Q703"]
    qx, qy = mx(q["x"]), q["y"]
    o.append(f'<circle cx="{qx:.1f}" cy="{qy:.1f}" r="3.2" fill="none" stroke="#ff7f0e" stroke-width="0.5" stroke-dasharray="1.5 1"/>')
    o.append(f'<text x="{qx:.1f}" y="{qy + 6:.1f}" font-size="{fs:.2f}" text-anchor="middle" fill="#ff7f0e">Q703 pads 2-3: bridge</text>')
    if not region:
        y = y0 - 1.5
        for i, (k, c) in enumerate(c for c in COLORS.items() if c[0] in {s for s, _, _ in R["blocks"]}):
            o.append(f'<rect x="{vb[0] + 3 + i * 40:.1f}" y="{y0 - 3.4:.1f}" width="3" height="3" fill="{c}"/><text x="{vb[0] + 7 + i * 40:.1f}" y="{y0 - 0.9:.1f}" font-size="{fs:.2f}">{k}</text>')
    o.append("</svg>")
    return "\n".join(o)


def cmd_svg(a):
    P, outline = read_board()
    R, stages, min_stage = stage_map(a.plan, P)
    os.makedirs(a.out, exist_ok=True)
    tag = "" if a.plan == "b" else "-planA"
    files = [(f"min-overview{tag}.svg", svg(a.plan, P, outline, R, stages, min_stage))]
    # one crop per area
    def bbox(stgs, extra=()):
        rs = [r for r, s in min_stage.items() if (s in stgs or r in extra) and r in P and P[r]["layer"] == "B.Cu"]
        pts = [pad_xy(P[r], p) for r in rs for p in P[r]["pos"]]
        return min(p[0] for p in pts) - 6, max(p[0] for p in pts) + 6, min(p[1] for p in pts) - 6, max(p[1] for p in pts) + 6
    led_ref = R["led"][0]
    led_cap = "C6%02d" % int(led_ref[3:]) if int(led_ref[3:]) < 77 else None
    for name, stgs, extra in [("power", ("min-power", "min-3v3"), ()), ("mcu", ("min-mcu", "min-usb"), ()),
                              ("key", ("min-key-R1C1", "min-key-T3"), (led_ref, led_cap))]:
        if not any(s in {b[0] for b in R["blocks"]} for s in stgs):
            continue
        reg = bbox(stgs, extra)
        files.append((f"min-{name}{tag}.svg", svg(a.plan, P, outline, R, stages, min_stage, region=reg, only=set(stgs) | ({"min-led"} if extra else set()))))
    for fn, text in files:
        open(os.path.join(a.out, fn), "w", encoding="utf-8").write(text)
        print("wrote", os.path.join(a.out, fn), len(text), "bytes")


# --------------------------------------------------------------------------------------------------------------------
# Minimal copy: Stage field on every footprint, DNP on everything outside the minimum, one PCB group
# --------------------------------------------------------------------------------------------------------------------
def prop_block(stage, flipped, seed):
    layer = "B.Fab" if flipped else "F.Fab"
    mirror = "\t\t\t\t(justify mirror)\n" if flipped else ""
    u = uuid.uuid5(uuid.NAMESPACE_URL, "lykboard-stage/" + seed)
    return (f'\t\t(property "Stage" "{stage}"\n\t\t\t(at 0 0 0)\n\t\t\t(layer "{layer}")\n\t\t\t(hide yes)\n\t\t\t(uuid "{u}")\n'
            f'\t\t\t(effects\n\t\t\t\t(font\n\t\t\t\t\t(size 1 1)\n\t\t\t\t\t(thickness 0.15)\n\t\t\t\t)\n{mirror}\t\t\t)\n\t\t)\n')


def apply_stage(src, dst, stages, dnp_refs, group_refs, group_name="minimum-build"):
    """Write dst = src with a Stage property on every footprint, `dnp` added to the attr of every ref in dnp_refs, and one group.
    Nothing else changes; the full board file is only read."""
    out = []
    cur = None  # (ref, buffer lines)
    n_prop = n_dnp = 0
    members = []
    buf = []
    with open(src, encoding="utf-8") as fh:
        lines = fh.readlines()
    i = 0
    while i < len(lines):
        line = lines[i]
        if line.startswith("\t(footprint "):
            j = i + 1
            while not (lines[j].startswith("\t)") and not lines[j].startswith("\t\t")):
                j += 1
            block = lines[i:j + 1]
            ref = next(re.search(r'\(property "Reference" "([^"]*)"', l).group(1) for l in block if '(property "Reference"' in l)
            fuuid = next(re.search(r'"([^"]+)"', l).group(1) for l in block if l.startswith("\t\t(uuid "))
            layer = next(re.search(r'"([^"]+)"', l).group(1) for l in block if l.startswith("\t\t(layer "))
            nb = []
            placed = False
            for l in block:
                m = re.match(r"\t\t\(attr (.*)\)\n$", l)
                if m and not placed:
                    attrs = m.group(1)
                    if ref in dnp_refs and "dnp" not in attrs.split():
                        l = f"\t\t(attr {attrs} dnp)\n"
                        n_dnp += 1
                    nb.append(prop_block(stages[ref], layer.startswith("B."), ref))
                    n_prop += 1
                    placed = True
                nb.append(l)
            if not placed:  # no attr line: put the field before the first pad/model/embedded item and add attr when DNP
                k = next((q for q, l in enumerate(nb) if l.startswith("\t\t(pad ") or l.startswith("\t\t(model ") or l.startswith("\t\t(embedded")), len(nb) - 1)
                add = [prop_block(stages[ref], layer.startswith("B."), ref)]
                n_prop += 1
                if ref in dnp_refs:
                    add.append("\t\t(attr dnp)\n")
                    n_dnp += 1
                nb[k:k] = add
            if ref in group_refs:
                members.append(fuuid)
            out.extend(nb)
            i = j + 1
            continue
        out.append(line)
        i += 1
    # the board ends with a lone ")" line: put the group before it
    while out and out[-1].strip() == "":
        out.pop()
    assert out[-1] == ")\n" or out[-1] == ")", repr(out[-1])
    gu = uuid.uuid5(uuid.NAMESPACE_URL, "lykboard-group/" + group_name)
    grp = f'\t(group "{group_name}"\n\t\t(uuid "{gu}")\n\t\t(members\n' + "".join(f'\t\t\t"{m}"\n' for m in members) + "\t\t)\n\t)\n"
    if members:
        out.insert(len(out) - 1, grp)
    with open(dst, "w", encoding="utf-8") as fh:
        fh.write("".join(out))
    return n_prop, n_dnp, len(members)


def cmd_minimal(a):
    P, _ = read_board()
    R, stages, min_stage = stage_map(a.plan, P)
    dst = os.path.join(KICAD, "steno-minimal.kicad_pcb")
    keep = set(min_stage)  # PP1 included: it is a pad pair, not a part, DNP there is harmless but keep it visible
    dnp = {r for r in P if r not in keep and stages[r] not in ("testpoint",)}
    # copy the project and rule files so KIPRJMOD and the rules resolve next to 3d/
    for ext in ("kicad_pro", "kicad_dru"):
        shutil.copyfile(os.path.join(KICAD, "steno." + ext), os.path.join(KICAD, "steno-minimal." + ext))
    npro, ndnp, ngrp = apply_stage(PCB, dst, stages, dnp, keep)
    models = sorted(set(re.findall(r'\$\{KIPRJMOD\}/(3d/[^"]+)', open(dst, encoding="utf-8").read())))
    missing = [m for m in models if not os.path.isfile(os.path.join(KICAD, m))]
    print(f"3D models via KIPRJMOD: {len(models)} files, missing: {missing or 'none'}")
    counts = {}
    for r, s in stages.items():
        counts[s] = counts.get(s, 0) + 1
    print(f"wrote {dst}: Stage on {npro} footprints, DNP on {ndnp}, group 'minimum-build' with {ngrp} members")
    for s in sorted(counts):
        print(f"  {s:16s} {counts[s]}")


def cmd_stage_real(a):
    P, _ = read_board()
    R, stages, min_stage = stage_map(a.plan, P)
    dst = a.out or os.path.join(os.path.expanduser("~/.cache/tmp"), "steno-stage-only.kicad_pcb")
    n = apply_stage(PCB, dst, stages, set(), set(), group_name="unused")
    print(f"wrote a COPY with the Stage field only (no DNP, no group content) to {dst}: {n}; the real board is untouched")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("cmd", choices=["list", "svg", "minimal-pcb", "stage-real"])
    ap.add_argument("--plan", choices=["a", "b"], default="b")
    ap.add_argument("--markdown", action="store_true")
    ap.add_argument("--out", default=os.path.join(ROOT, "docs", "img"))
    a = ap.parse_args()
    if a.cmd == "stage-real" and a.out == os.path.join(ROOT, "docs", "img"):
        a.out = None
    {"list": cmd_list, "svg": cmd_svg, "minimal-pcb": cmd_minimal, "stage-real": cmd_stage_real}[a.cmd](a)


if __name__ == "__main__":
    sys.exit(main())
