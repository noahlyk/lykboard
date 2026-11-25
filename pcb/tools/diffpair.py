#!/usr/bin/env python3
"""Edge-coupled microstrip impedance by a 2D finite-difference field solve (numpy only).

Used to size the USB High-Speed pair (90 ohm differential) for the stackup in
generate.py.  It solves Laplace's equation on the cross-section twice (with the
dielectrics and in air) and uses Z = 1 / (c * sqrt(C * C_air)).

    python3 tools/diffpair.py                 # check + width scan for the default stackup
    python3 tools/diffpair.py --h 0.2104 --er 4.4 --w 0.2 --s 0.2

Geometry: copper traces of thickness t on a dielectric of height h (er) over a
ground plane; optional solder mask (thickness m, er_m) coated over the traces and
the bare dielectric.  It is a check, not a substitute for the fab's own impedance
calculator: confirm the final numbers with JLCPCB's tool before ordering.
"""
import argparse
import math

import numpy as np

C0 = 299_792_458.0
EPS0 = 8.8541878128e-12


def solve(w, s, h, t, er, mask=0.0, er_mask=3.8, pair=True, cell=0.005, iters=4000):
    """Return (C per trace with dielectrics, C in air) in F/m; odd mode if pair."""
    n_w = round(w / cell); n_s = round(s / cell); n_h = round(h / cell)
    n_t = max(1, round(t / cell)); n_m = round(mask / cell)
    side = round(max(6 * h, 2.0) / cell)               # metal box far away
    nx = 2 * side + (2 * n_w + n_s if pair else n_w)
    ny = n_h + n_t + round(max(8 * h, 2.5) / cell)
    y_top = n_h                                         # first row above the dielectric
    xs = [(side, side + n_w)]
    if pair:
        xs.append((side + n_w + n_s, side + 2 * n_w + n_s))

    def run(with_diel):
        eps = np.ones((ny, nx))
        if with_diel:
            eps[:n_h, :] = er
            if n_m:
                eps[n_h:n_h + n_m, :] = er_mask        # mask on bare dielectric
                for x0, x1 in xs:                      # and over/around the traces
                    eps[n_h:n_h + n_t + n_m, max(0, x0 - n_m):x1 + n_m] = er_mask
        v = np.zeros((ny, nx)); fixed = np.zeros((ny, nx), bool)
        fixed[0, :] = fixed[-1, :] = True; fixed[:, 0] = fixed[:, -1] = True  # ground/box
        for k, (x0, x1) in enumerate(xs):
            v[y_top:y_top + n_t, x0:x1] = 1.0 if k == 0 else -1.0
            fixed[y_top:y_top + n_t, x0:x1] = True
        # edge permittivities (average of the two cells sharing each edge)
        e_n = np.ones_like(eps); e_s = np.ones_like(eps); e_e = np.ones_like(eps); e_w = np.ones_like(eps)
        e_n[:-1] = (eps[:-1] + eps[1:]) / 2; e_s[1:] = (eps[1:] + eps[:-1]) / 2
        e_e[:, :-1] = (eps[:, :-1] + eps[:, 1:]) / 2; e_w[:, 1:] = (eps[:, 1:] + eps[:, :-1]) / 2
        den = e_n + e_s + e_e + e_w
        yy, xx = np.indices((ny, nx))
        free = ~fixed
        red = free & ((yy + xx) % 2 == 0); black = free & ((yy + xx) % 2 == 1)
        omega = 1.97
        for _ in range(iters):
            for m in (red, black):
                vn = np.zeros_like(v)
                vn[:-1] += e_n[:-1] * v[1:]; vn[1:] += e_s[1:] * v[:-1]
                vn[:, :-1] += e_e[:, :-1] * v[:, 1:]; vn[:, 1:] += e_w[:, 1:] * v[:, :-1]
                g = vn / den
                v[m] += omega * (g[m] - v[m])
        # charge on trace 0: sum of eps * dV across the edges of a rectangle around it
        x0, x1 = xs[0]
        ya, yb, xa, xb = y_top - 1, y_top + n_t, x0 - 1, x1      # one cell outside the copper
        q = 0.0
        q += np.sum(e_n[ya, xa + 1:xb] * (v[ya + 1, xa + 1:xb] - v[ya, xa + 1:xb]))   # below
        q += np.sum(e_n[yb - 1, xa + 1:xb] * (v[yb - 1, xa + 1:xb] - v[yb, xa + 1:xb]))  # above
        q += np.sum(e_e[ya + 1:yb, xa] * (v[ya + 1:yb, xa + 1] - v[ya + 1:yb, xa]))   # left
        q += np.sum(e_e[ya + 1:yb, xb - 1] * (v[ya + 1:yb, xb - 1] - v[ya + 1:yb, xb]))  # right
        return EPS0 * q                                  # per metre (cell size cancels in 2D)

    return run(True), run(False)


def z_single(w, h, t, er, mask=0.0, er_mask=3.8, **kw):
    c, ca = solve(w, 0, h, t, er, mask, er_mask, pair=False, **kw)
    return 1 / (C0 * math.sqrt(c * ca)), c / ca


def z_diff(w, s, h, t, er, mask=0.0, er_mask=3.8, **kw):
    c, ca = solve(w, s, h, t, er, mask, er_mask, pair=True, **kw)
    return 2 / (C0 * math.sqrt(c * ca)), c / ca


def hammerstad(w, h, er):
    """Closed-form single microstrip (t = 0), used only to check the solver."""
    u = w / h
    ee = (er + 1) / 2 + (er - 1) / 2 / math.sqrt(1 + 12 / u)
    if u >= 1:
        z = 120 * math.pi / (math.sqrt(ee) * (u + 1.393 + 0.667 * math.log(u + 1.444)))
    else:
        z = 60 / math.sqrt(ee) * math.log(8 / u + u / 4)
    return z, ee


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--h", type=float, default=0.2104, help="prepreg height mm (JLC04121H-7628 outer)")
    ap.add_argument("--er", type=float, default=4.4)
    ap.add_argument("--t", type=float, default=0.035)
    ap.add_argument("--mask", type=float, default=0.01524)
    ap.add_argument("--w", type=float); ap.add_argument("--s", type=float)
    a = ap.parse_args()
    # 10 um cells: about 1.5 % high for a single line, within 0.1 ohm for the pair (checked once);
    # 5 um is the final answer.
    if a.w and a.s:
        print("Zdiff %.1f ohm (5 um grid)" % z_diff(a.w, a.s, a.h, a.t, a.er, a.mask,
                                                 cell=0.005, iters=4000)[0])
    else:
        w = 0.4
        zs, _ = z_single(w, a.h, 0.005, a.er, cell=0.005, iters=4000)
        print("check: single w=%.2f h=%.4f t~0 no mask: solver %.1f ohm, Hammerstad %.1f ohm"
              % (w, a.h, zs, hammerstad(w, a.h, a.er)[0]))
        for s in (0.15, 0.2):
            for w in (0.15, 0.18, 0.2, 0.22, 0.25):
                z, ee = z_diff(w, s, a.h, a.t, a.er, a.mask, cell=0.01, iters=2000)
                print("w=%.2f s=%.2f  Zdiff=%.1f ohm (eeff %.2f, 10 um grid)" % (w, s, z, ee))
