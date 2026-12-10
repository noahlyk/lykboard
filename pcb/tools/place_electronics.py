#!/usr/bin/env python3
"""Place the electronics under the keys (key-area mm) and write tools/placement.json for generate.py.

    python3 tools/place_electronics.py [--iters 4000] [--seed 1]

 * MCU cluster: the rigid cluster of tools/mcu_cluster_rects.json (MCU, crystal, decoupling) turned 180 degrees, at
   the free spot in the empty centre of row 6 with the most clearance.
 * 10 muxes: horizontal SOIC-16 + 100 nF in the free bands between key rows; sites found by simulated annealing on
   (sense-pad -> mux distance of a capacity-8 assignment) + 0.5 x (mux -> MCU distance, for the COM line).
 * keys -> muxes by an exact assignment (Hungarian, 8 channels per mux, 4 spare channels tied to GND).
 * mux index -> MCU ADC pin by an exact assignment on distance; the mux that holds the bootloader key R1C1 gets PA6
   (index 0: the bootloader reads MUX0_OUT).
Deterministic for a given seed; the result is committed (placement.json), generate.py only reads it.
"""
import argparse, json, math, os, random, sys
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import underkeys as u  # noqa: E402

ap = argparse.ArgumentParser()
ap.add_argument("--iters", type=int, default=4000)
ap.add_argument("--seed", type=int, default=1)
args = ap.parse_args()
rng = random.Random(args.seed)

KEYS = u.KEYS
N_MUX, CH = 10, 8
SENSE_LOCAL = (-5.7, 4.3)                      # key-local position of the SENSE node (Rflt / Cflt bottom pads)
MUX_RECT = (-5.4, -3.9, 9.0, 3.9)              # SOIC-16 (rot 90: 10.5 x 7.5) + 100 nF east of it, relative to the mux centre
MUX_MARGIN = 0.8
MCU_ROT_K = 2                                  # cluster turned 180 degrees: USB pins east, ADC / selects north

# ---------------------------------------------------------------- MCU cluster
rects = json.load(open(os.path.join(HERE, "mcu_cluster_rects.json")))


def rot(r, k):
    x0, y0, x1, y1 = r
    for _ in range(k):
        x0, y0, x1, y1 = -y1, x0, -y0, x1
    return x0, y0, x1, y1


rr = {n: rot(v, MCU_ROT_K) for n, v in rects.items()}
bm, inner = u.board_mask(erode=1.5)
best = None
for m in (0.6, 0.8, 1.0, 1.2, 1.5, 1.8, 2.2):
    F = u.Free(u.build(margin=m) | ~inner)
    hits = [(x / 2, y / 2) for y in range(180, 240) for x in range(180, 280)
            if all(F.fits(x / 2 + a, y / 2 + b, x / 2 + c, y / 2 + d) for a, b, c, d in rr.values())]
    if not hits:
        break
    best = (m, hits)
assert best, "MCU cluster does not fit"
m_clear, hits = best
# as far SOUTH as the free space allows (a wider band above the MCU for the ADC / select escapes), still with at least
# 1.0 mm clearance to everything; among those the one nearest the board centre line in x
OK_CLR = 1.0
cand = []
for m in (0.6, 0.8, 1.0):
    F2 = u.Free(u.build(margin=m) | ~inner)
    cand += [(x / 2, y / 2) for y in range(180, 240) for x in range(180, 280)
             if 106.0 <= x / 2 <= 115.0       # the USB pair's F.Cu channel (x 137.7) must stay east of the MCU's USB-side vias
             and all(F2.fits(x / 2 + a, y / 2 + b, x / 2 + c, y / 2 + d) for a, b, c, d in rr.values())] if m == OK_CLR else []
if cand:
    ymax = max(c[1] for c in cand)
    MCU = min((c for c in cand if c[1] >= ymax - 0.01), key=lambda h: abs(h[0] - 125.4 + 5.0))
    m_clear = OK_CLR
else:
    cx = sum(h[0] for h in hits) / len(hits)
    cy = sum(h[1] for h in hits) / len(hits)
    MCU = min(hits, key=lambda h: math.hypot(h[0] - cx, h[1] - cy))
print("MCU cluster at", MCU, "clearance", m_clear, "mm,", len(hits), "positions at that clearance")

# ---------------------------------------------------------------- mux sites
occ = u.build(margin=MUX_MARGIN)
for a, b, c, d in rr.values():                 # the MCU cluster is an obstacle for the muxes
    u._fill(occ, [(MCU[0] + a, MCU[1] + b), (MCU[0] + c, MCU[1] + b), (MCU[0] + c, MCU[1] + d), (MCU[0] + a, MCU[1] + d)],
            1.0)
Fm = u.Free(occ | ~inner)
cands = []
for y in range(-2, 125):
    for x in range(-2, 252):
        if Fm.fits(x + MUX_RECT[0], y + MUX_RECT[1], x + MUX_RECT[2], y + MUX_RECT[3]):
            cands.append((float(x), float(y)))
cand_set = set(cands)
print(len(cands), "mux candidate sites")
sense = np.array([u._loc(dict(k, rot=u.sensor_rot(k)), *SENSE_LOCAL) for k in KEYS])
mcu_com = np.array([MCU[0] - 10.0, MCU[1]])        # the COM lines enter the west side (pins 15-18, 22-25)


def key_cost(site):
    """cost of every key -> a mux at `site` (Manhattan from the SENSE node, +4 mm detour round the cluster when
    the key's row lies below the mux: its SENSE node is on the far side)"""
    d = np.abs(sense[:, 0] - site[0]) + np.abs(sense[:, 1] - site[1])
    return d + np.where(sense[:, 1] > site[1] + 2.0, 4.0, 0.0)


def overlap(a, b):
    return not (a[0] + MUX_RECT[2] + 0.6 < b[0] + MUX_RECT[0] or b[0] + MUX_RECT[2] + 0.6 < a[0] + MUX_RECT[0]
                or a[1] + MUX_RECT[3] + 0.6 < b[1] + MUX_RECT[1] or b[1] + MUX_RECT[3] + 0.6 < a[1] + MUX_RECT[1])


def greedy_cost(sites):
    C = np.stack([key_cost(s) for s in sites], 1)            # keys x sites
    order = np.dstack(np.unravel_index(np.argsort(C, axis=None), C.shape))[0]
    cap = [CH] * len(sites)
    done = [False] * len(KEYS)
    tot, n = 0.0, 0
    for i, j in order:
        if not done[i] and cap[j]:
            done[i] = True; cap[j] -= 1; tot += C[i, j]; n += 1
            if n == len(KEYS):
                break
    return tot + 0.5 * sum(abs(s[0] - mcu_com[0]) + abs(s[1] - mcu_com[1]) for s in sites)


sites = rng.sample(cands, N_MUX)
while any(overlap(sites[i], sites[j]) for i in range(N_MUX) for j in range(i)):
    sites = rng.sample(cands, N_MUX)
cur = greedy_cost(sites)
bestc, bests = cur, list(sites)
T = 6.0
for it in range(args.iters):
    i = rng.randrange(N_MUX)
    if rng.random() < 0.5:                         # local move
        s0 = sites[i]
        new = (s0[0] + rng.choice((-4, -2, -1, 1, 2, 4)), s0[1] + rng.choice((-2, -1, 0, 1, 2)))
        if new not in cand_set:
            continue
    else:
        new = rng.choice(cands)
    if any(overlap(new, sites[j]) for j in range(N_MUX) if j != i):
        continue
    old = sites[i]
    sites[i] = new
    c = greedy_cost(sites)
    if c < cur or rng.random() < math.exp((cur - c) / T):
        cur = c
        if c < bestc:
            bestc, bests = c, list(sites)
    else:
        sites[i] = old
    T = max(0.05, T * 0.9992)
sites = bests
print("annealed cost %.0f" % bestc)


# ---------------------------------------------------------------- exact assignments (Hungarian, underkeys.py)
hungarian = u.hungarian

C = np.stack([key_cost(s) for s in sites], 1)
asg = hungarian(np.repeat(C, CH, axis=1))
key_mux = [a // CH for a in asg]
tot = sum(C[i, key_mux[i]] for i in range(len(KEYS)))
print("exact assignment: total %.0f mm, mean %.1f, max %.1f" % (tot, tot / len(KEYS),
      max(C[i, key_mux[i]] for i in range(len(KEYS)))))

# ---------------------------------------------------------------- mux index -> ADC pin
# The cluster is turned 180 degrees: the ADC pins 30-35 end up on the north side, PA0-PA3 (22-25) on the west side.
# Pin positions come from the KiCad footprint: placed flipped on the bottom side (x mirrored) at rotation 180 + 180.
import pcbnew  # noqa: E402
fp = pcbnew.FootprintLoad("/usr/share/kicad/footprints/Package_QFP.pretty", "LQFP-100_14x14mm_P0.5mm")
pin_xy = {p.GetNumber(): (pcbnew.ToMM(p.GetPosition().x), pcbnew.ToMM(p.GetPosition().y)) for p in fp.Pads()}


def pin_pos(n):
    x, y = pin_xy[str(n)]
    return (MCU[0] - x, MCU[1] + y)


MUX_PINS_ADC = ["22", "23", "24", "25", "30", "31", "32", "33", "34", "35"]      # generate.py MUX_INPUT_PINS
boot_mux = key_mux[[k["id"] for k in KEYS].index("R1C1")]
cost = np.array([[abs(sites[m][0] - pin_pos(p)[0]) + abs(sites[m][1] - pin_pos(p)[1]) for p in MUX_PINS_ADC]
                 for m in range(N_MUX)], float)
cost[boot_mux, 1:] += 1e6                          # R1C1's mux must take PA6 (index 0)
idx = hungarian(cost)                              # mux m -> pin index idx[m]
order = sorted(range(N_MUX), key=lambda m: idx[m])
assert order[0] == boot_mux
remap = {m: idx[m] for m in range(N_MUX)}

out = {
    "mcu": {"x": MCU[0], "y": MCU[1], "k": MCU_ROT_K, "clearance": m_clear},
    "mux": [{"x": sites[m][0], "y": sites[m][1]} for m in order],                 # list index = mux number = ADC pin index
    "key_mux": {KEYS[i]["id"]: remap[key_mux[i]] for i in range(len(KEYS))},
}
_old = os.path.join(HERE, "placement.json")
if os.path.exists(_old) and "brain" in json.load(open(_old)):       # rev B brain patch: hand-set, kept as it is
    out["brain"] = json.load(open(_old))["brain"]
if os.path.exists(_old) and "leds" in json.load(open(_old)):         # LED supply / shifter parts: hand-set free spots, kept as they are
    out["leds"] = json.load(open(_old))["leds"]
json.dump(out, open(os.path.join(HERE, "placement.json"), "w"), indent=1)
print("mux sites (index order):", [(s["x"], s["y"]) for s in out["mux"]])
print("keys per mux:", [sum(1 for v in out["key_mux"].values() if v == m) for m in range(N_MUX)])
