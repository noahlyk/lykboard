#!/usr/bin/env python3
"""Push-push eject for the dongle pocket: spring loads at the three states, spring buckling check, pocket depth.

    python3 cad/src/pushpush.py

The numbers are NOT duplicated: they are read from cad/src/model.py (PP_* constants, parsed with ast, so no build123d is needed), the single source
the CAD model, the checks and cad/ASSEMBLY.md use.  The free stretches of the back wall are in rx_search.py, the carrier test print in fab/pushpush/.

CALCULATED ONLY: nothing here is tested on a print.  Cam friction, spring set and print tolerance are the open points (see docs/wireless.md)."""
import ast
import math
import os

SRC = os.path.dirname(os.path.abspath(__file__))


def _model_constants():
    """PP_* / RX_* literals from model.py (module level assignments only; tuples and dicts of numbers)"""
    out = {}
    tree = ast.parse(open(os.path.join(SRC, "model.py")).read())
    for node in tree.body:
        if isinstance(node, ast.Assign):
            try:
                v = node.value
                if isinstance(v, ast.Call) and getattr(v.func, "id", "") == "dict":      # dict(od=3.56, ...)
                    val = {k.arg: ast.literal_eval(k.value) for k in v.keywords}
                else:
                    val = ast.literal_eval(v)
            except Exception:
                continue
            for t in node.targets:
                names = t.elts if isinstance(t, ast.Tuple) else [t]
                vals = val if isinstance(t, ast.Tuple) else [val]
                for n, v in zip(names, vals):
                    if isinstance(n, ast.Name):
                        out[n.id] = v
    return out


M = _model_constants()
PROUD, PUSH = M["PP_PROUD"], M["PP_PUSH"]
STROKE = PROUD + PUSH
CARRIER_L, CARRIER_W, CARRIER_H = M["PP_CARRIER_L"], M["PP_CARRIER_W"], M["PP_CARRIER_H"]
SP = M["PP_SPRING"]
D_WIRE, OD, FREE, NA, G = SP["wire"], SP["od"], SP["free"], SP["na"], SP["g"]
PRELOAD = M["PP_PRELOAD"]                        # compression at the ejected position
DM = OD - D_WIRE
RATE = G * D_WIRE ** 4 / (8 * DM ** 3 * NA)      # N/mm
SOLID = (NA + 2) * D_WIRE
E_WIRE = 207000.0                                # N/mm2, music wire (G above is 79300)
BOSS = M.get("PP_GUIDE_L", 2.0)                  # carrier's guide pin inside the spring (pp.py), mm of spring it guides
SEAT = M.get("PP_SEAT_L", 2.0)                   # seat boss on the end wall, mm of spring it guides
U_WALL = FREE - PRELOAD + (CARRIER_L - PROUD)    # same as model.PP_U_WALL
SLOT_DEPTH = round(M["RX_L"] - M["RX_NOSE"] + U_WALL, 3) if "RX_L" in M and "RX_NOSE" in M else None


def spring():
    rows = []
    c = DM / D_WIRE
    kw = (4 * c - 1) / (4 * c - 4) + 0.615 / c
    for name, comp in (("ejected", PRELOAD), ("latched", PRELOAD + PROUD), ("pushed in", PRELOAD + STROKE)):
        F = RATE * comp
        tau = 8 * F * DM / (math.pi * D_WIRE ** 3) * kw
        rows.append((name, FREE - comp, comp, F, tau, FREE - comp - SOLID))
    return rows


def buckling():
    """Shigley 'absolute stability' and critical deflection for a compression spring.
    alpha = end condition: 0.5 both ends on flat parallel seats (guided, no tilt), 0.707 one end flat, one tilting/pivoting, 1.0 one end free (no guide)."""
    c1 = E_WIRE / (2 * (E_WIRE - G))
    c2 = 2 * math.pi ** 2 * (E_WIRE - G) / (2 * E_WIRE + G)
    rows = []
    for label, alpha, l0 in (("both ends flat + 2 mm boss guide", 0.5, FREE), ("one end tilts (no guide)", 0.707, FREE), ("one end free (no guide, worst)", 1.0, FREE),
                             ("boss guide leaves free length", 0.707, FREE - BOSS)):
        lam = alpha * l0 / DM
        stable_l0 = 2.63 * DM / alpha
        arg = 1 - c2 / lam ** 2
        crit = c1 * (1 - math.sqrt(arg)) if arg > 0 else None      # None: stable at any deflection
        rows.append((label, alpha, l0, lam, stable_l0, crit))
    return rows


def guided_spans():
    """v2: the spring runs on a pin on the carrier (BOSS long) and on a seat boss on the end wall (SEAT long): what is left unguided at each state is the span
    between them; it is stable if shorter than 2.63 Dm / alpha (alpha 1.0 = worst, both ends of that span free)"""
    rows = []
    for name, comp in (("ejected", PRELOAD), ("latched", PRELOAD + PROUD), ("pushed in", PRELOAD + STROKE)):
        length = FREE - comp
        span = max(length - BOSS - SEAT, 0.0)
        rows.append((name, length, span, 2.63 * DM / 1.0, span < 2.63 * DM / 1.0))
    return rows


def arm():
    """snap arm of the carrier on the dongle's side-wall notch (numbers as in wireless_checks.pocket_pp): stiffness, strain, insertion and pull-out force"""
    t, h, bend = M["PP_ARM_T"], M["PP_ARM_H"], M["PP_ARM_BEND"]
    notch_at = M.get("RX_NOTCH_AT", 2.2)
    L = CARRIER_L - 1.6 + notch_at
    E, mu = 1300.0, 0.3
    k = 3 * E * (h * t ** 3 / 12) / L ** 3
    F = k * bend
    b = M["PP_BUMP"]
    a_in = math.atan(b["h"] / ((b["base"] - b["tip"]) / 2))
    a_out = math.atan(0.55 / ((2.4 - 1.3) / 2))
    f_in = F * (math.tan(a_in) + mu) / (1 - mu * math.tan(a_in))
    f_out = F * (math.tan(a_out) + mu) / (1 - mu * math.tan(a_out))
    return dict(L=L, k=k, F=F, eps=1.5 * t * bend / L ** 2, f_in=f_in, f_out=f_out, a_in=math.degrees(a_in), a_out=math.degrees(a_out))


def depth_behind_latched_nose():
    """slot length behind the dongle's nose when it is latched: the push distance, the carrier, the spring at its shortest, one end wall"""
    return PUSH + CARRIER_L + (FREE - (PRELOAD + STROKE))


def report():
    print("push-push eject, calculated (numbers read from cad/src/model.py)")
    print("  stroke %.1f = %.1f out + %.1f push; carrier %.1f x %.1f x %.1f; spring OD %.2f x wire %.2f x free %.0f, %d active coils, rate %.2f N/mm, solid %.2f"
          % (STROKE, PROUD, PUSH, CARRIER_L, CARRIER_W, CARRIER_H, OD, D_WIRE, FREE, NA, RATE, SOLID))
    print("  %-10s %7s %9s %7s %9s %12s" % ("state", "length", "compress", "force N", "stress", "to solid"))
    rows = spring()
    for n, L, comp, F, tau, gap in rows:
        print("  %-10s %7.1f %9.1f %7.2f %7.0f MPa %9.2f mm" % (n, L, comp, F, tau, gap))
    print("  music wire 0.36 mm: tensile about 2000 MPa, so the latched stress is %.0f %% of it (set is a problem above about 45 %%: margin %.1fx)"
          % (100 * rows[1][4] / 2000, 0.45 * 2000 / rows[1][4]))
    cam = math.cos(math.radians(30)) * 0.3
    print("  holding: spring %.1f N at latched vs a 3 g dongle (0.03 N) and a 10 g knock (0.3 N) and the rib friction (about 0.5 N): the cam notch holds it" % rows[1][3])
    print("  ejecting: at release the spring pushes with %.1f N against rib friction about 0.5 N and cam friction (mu 0.3 on a 30 deg ramp: %.1f N): net %.1f N"
          % (rows[2][3], rows[2][3] * cam, rows[2][3] - 0.5 - rows[2][3] * cam))
    if SLOT_DEPTH:
        print("  slot behind the latched nose: %.1f push + %.1f carrier + %.1f spring at its shortest = %.1f; pocket depth %.2f from the wall face (model RX_SLOT_DEPTH)"
              % (PUSH, CARRIER_L, FREE - PRELOAD - STROKE, depth_behind_latched_nose(), SLOT_DEPTH))
    a = arm()
    print("  snap arm (carrier -> dongle notch): free length %.1f, %.2f N/mm, bends %.1f mm = %.1f N sideways, strain %.1f %% (PETG about 3); push-in over the bump %.1f N (%.0f deg), "
          "pull-out of the dongle %.1f N (%.0f deg flank); the carrier front face pushes the dongle out, the bump only holds it in"
          % (a["L"], a["k"], M["PP_ARM_BEND"], a["F"], 100 * a["eps"], a["f_in"], a["a_in"], a["f_out"], a["a_out"]))
    # ---- buckling ----
    max_ratio = rows[2][2] / FREE
    print("  buckling: free length / mean diameter = %.1f / %.2f = %.2f; largest compression ratio (pushed in) %.1f / %.1f = %.2f"
          % (FREE, DM, FREE / DM, rows[2][2], FREE, max_ratio))
    flag = False
    print("    %-34s %5s %6s %7s %14s %s" % ("support", "alpha", "L0", "L0/Dm*a", "stable if L0<", "critical deflection / L0"))
    for label, a, l0, lam, lim, crit in buckling():
        ok = l0 < lim or crit is None or max_ratio < crit
        flag |= not ok
        print("    %-34s %5.3f %6.1f %7.2f %11.1f mm %s -> %s"
              % (label, a, l0, lam, lim, "none (stable)" if crit is None else "%.2f" % crit, "ok" if ok else "BUCKLES"))
    print("    GUIDED (v2): pin on the carrier %.1f + seat boss %.1f, bore of the spring 2.84, pin dia %.1f:" % (BOSS, SEAT, 2 * M["PP_GUIDE_R"]))
    for name, length, span, lim, ok in guided_spans():
        print("      %-10s spring %.1f long, unguided span %.1f mm, worst-case limit %.1f mm (alpha 1.0) -> %s" % (name, length, span, lim, "stable" if ok else "BUCKLES"))
    guided = buckling()[0]
    unguided = buckling()[1]
    if guided[2] < guided[4] and unguided[2] < unguided[4]:
        print("    verdict: stable with and without the %.0f mm boss; a guide rod is not needed." % BOSS)
    elif guided[2] < guided[4]:
        print("    verdict: stable only while BOTH ends sit square on their seats (the boss and the end-wall seat hold the ends); an end that can tilt exceeds the limit "
              "(%.1f mm free vs %.1f mm stable) and buckles above a compression ratio of %s." % (FREE, unguided[4], "%.2f" % unguided[5] if unguided[5] else "n/a"))
        print("    NOTE: keep the end-wall seat flat and square to the slot axis and keep the 2 mm boss in the coil at every stroke; if print tolerance lets the carrier tilt,")
        print("          a guide rod (or a sleeve of the slot wall around the spring, bore about 3.8) is needed.  Not tested on a print.")
    else:
        print("    NOTE: flagged even with square ends: add a guide rod or shorten the spring.")


if __name__ == "__main__":
    report()
