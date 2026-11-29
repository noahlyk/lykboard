#!/usr/bin/env python3
"""LDO (U301, SOT-223) junction temperature rise: steady-state 2-layer finite-difference model of the real copper.

Usage: python3 tools/ldo_thermal.py [--pcb kicad/steno.kicad_pcb] [--h 10] [--theta-jt 15] [--power 0.65] [--cell 0.2]

Model (an ESTIMATE, not a measurement): a 100 x 52 mm window around the tab, rasterised per net on F.Cu and B.Cu
(zone fills as saved, tracks, pads); 35 um copper (k 390) conducts only between cells of the same net; FR4 core
(1.13 mm, k 0.30 through, 0.8 in-plane); 0.3 mm vias with 25 um plating; both surfaces lose heat with h (W/m2K,
convection + radiation; ~10-14 open air, ~6 in a closed case); window edges adiabatic (pessimistic).  The junction
couples to the tab pad with theta_JT: the AP2114 datasheet (Rev 2.2) gives only theta_JC 50.9 C/W (case side not
stated) and theta_JA 128 C/W "no heatsink"; 15 C/W is a typical SOT-223 junction-to-tab/board value of comparable
LDOs, 50.9 is the pessimistic reading.  Check: a bare tab pad on plain FR4 gives ~370 C/W here vs the datasheet 128,
so the model is pessimistic for small copper (its board has traces / leads that this window lacks).
"""
import argparse
import os

import numpy as np
import pcbnew
from PIL import Image, ImageDraw

HERE = os.path.dirname(os.path.abspath(__file__))
ap = argparse.ArgumentParser()
ap.add_argument("--pcb", default=os.path.join(HERE, "..", "kicad", "steno.kicad_pcb"))
ap.add_argument("--h", type=float, default=10.0, help="surface heat transfer coefficient, W/m2K per side")
ap.add_argument("--theta-jt", type=float, default=15.0, help="junction to tab pad, C/W")
ap.add_argument("--power", type=float, default=0.65, help="LDO dissipation, W")
ap.add_argument("--cell", type=float, default=0.2, help="grid cell, mm (0.1 is ~2 C lower and ~15x slower)")
a = ap.parse_args()

# ---- rasterise copper per net at 0.1 mm, solve on every S-th cell
RES, S = 0.1, max(1, round(a.cell / 0.1))
b = pcbnew.LoadBoard(a.pcb)
tab = max((p for p in b.FindFootprintByReference("U301").Pads() if p.GetNumber() == "2"),
          key=lambda p: p.GetSize().x * p.GetSize().y)
cx, cy = pcbnew.ToMM(tab.GetPosition().x), pcbnew.ToMM(tab.GetPosition().y)
X0, Y0, W, H = cx - 50, cy - 12, 100, 52
nx, ny = int(W / RES), int(H / RES)
nets = {}


def draw(img, ps, k):
    d = ImageDraw.Draw(img)
    for i in range(ps.OutlineCount()):
        for j in range(ps.HoleCount(i) + 1):
            c = ps.Outline(i) if j == 0 else ps.Hole(i, j - 1)
            pts = [((pcbnew.ToMM(c.CPoint(q).x) - X0) / RES, (pcbnew.ToMM(c.CPoint(q).y) - Y0) / RES)
                   for q in range(c.PointCount())]
            if len(pts) > 2:
                d.polygon(pts, fill=(k if j == 0 else 0))


layers = {}
for L in (pcbnew.F_Cu, pcbnew.B_Cu):
    img = Image.new("I", (nx, ny), 0)
    for z in b.Zones():
        if z.IsOnLayer(L) and not z.GetIsRuleArea() and z.GetFilledPolysList(L):
            draw(img, z.GetFilledPolysList(L), nets.setdefault(z.GetNetname(), len(nets) + 1))
    for it in list(b.GetTracks()) + [p for f in b.GetFootprints() for p in f.Pads()]:
        if it.IsOnLayer(L):
            ps = pcbnew.SHAPE_POLY_SET()
            it.TransformShapeToPolygon(ps, L, 0, pcbnew.FromMM(0.005), pcbnew.ERROR_INSIDE)
            draw(img, ps, nets.setdefault(it.GetNetname(), len(nets) + 1))
    layers[L] = np.array(img, dtype=np.int32)
F, B = layers[pcbnew.F_Cu][::S, ::S], layers[pcbnew.B_Cu][::S, ::S]
n3 = nets["+3V3"]
RES *= S
ny, nx = F.shape

# ---- conductances (W/K)
c = RES * 1e-3
KCU, TCU, KFR, TFR, KFR_IP = 390.0, 35e-6, 0.30, 1.13e-3, 0.8
gcu, gfr, gz, gconv = KCU * TCU, KFR_IP * TFR / 2, KFR * c * c / TFR, a.h * c * c


def lat(Lr):
    gx = np.where((Lr[:, 1:] == Lr[:, :-1]) & (Lr[:, 1:] > 0), gcu, 0) + gfr
    gy = np.where((Lr[1:, :] == Lr[:-1, :]) & (Lr[1:, :] > 0), gcu, 0) + gfr
    return gx, gy


gxF, gyF = lat(F)
gxB, gyB = lat(B)
gvia = np.zeros(F.shape)
for t in b.GetTracks():
    if t.Type() == pcbnew.PCB_VIA_T:
        i, j = int((pcbnew.ToMM(t.GetPosition().y) - Y0) / RES), int((pcbnew.ToMM(t.GetPosition().x) - X0) / RES)
        if 0 <= i < ny and 0 <= j < nx:
            gvia[i, j] += KCU * np.pi * pcbnew.ToMM(t.GetDrill()) * 1e-3 * 25e-6 / (TFR + 2 * TCU)
jj, ii = np.meshgrid(np.arange(nx), np.arange(ny))
tabm = (np.abs(jj * RES - (cx - X0)) < 1.9) & (np.abs(ii * RES - (cy - Y0)) < 1.0) & (B == n3)
gj = np.where(tabm, (1 / a.theta_jt) / tabm.sum(), 0.0)
G = gj.sum()                         # junction node eliminated: Tj = (P + sum gj Tb) / G


def apply(T):
    out = np.zeros_like(T)
    for k, (Tl, gx, gy) in enumerate(((T[0], gxF, gyF), (T[1], gxB, gyB))):
        o = out[k]
        fx = gx * (Tl[:, 1:] - Tl[:, :-1]); o[:, 1:] += fx; o[:, :-1] -= fx
        fy = gy * (Tl[1:, :] - Tl[:-1, :]); o[1:, :] += fy; o[:-1, :] -= fy
        o += gconv * Tl
    v = (gz + gvia) * (T[0] - T[1]); out[0] += v; out[1] -= v
    out[1] += gj * T[1] - gj * (gj * T[1]).sum() / G
    return out


rhs = np.zeros((2, ny, nx)); rhs[1] = gj * a.power / G
diag = np.zeros_like(rhs)
for k, (gx, gy) in enumerate(((gxF, gyF), (gxB, gyB))):
    diag[k][:, 1:] += gx; diag[k][:, :-1] += gx; diag[k][1:, :] += gy; diag[k][:-1, :] += gy
    diag[k] += gconv + gz + gvia
diag[1] += gj - gj * gj / G
x = np.zeros_like(rhs); r = rhs.copy(); z = r / diag; p = z.copy(); rz = (r * z).sum()
for it in range(30000):                               # Jacobi-preconditioned conjugate gradients
    Ap = apply(p); al = rz / (p * Ap).sum(); x += al * p; r -= al * Ap
    if np.sqrt((r * r).sum()) < 1e-10 * np.sqrt((rhs * rhs).sum()):
        break
    z = r / diag; rzn = (r * z).sum(); p = z + rzn / rz * p; rz = rzn
Tj = (a.power + (gj * x[1]).sum()) / G
Ttab = (x[1] * tabm).sum() / tabm.sum()
print("U301 at %.2f W, h %g W/m2K, theta_JT %g C/W, cell %g mm: Tj - Ta = %.1f C (theta_JA %.0f C/W; tab %.1f C); "
      "+3V3 copper in the window F %.2f / B %.2f cm2, %d CG iterations"
      % (a.power, a.h, a.theta_jt, RES, Tj, Tj / a.power, Ttab, (F == n3).sum() * RES * RES / 100,
         (B == n3).sum() * RES * RES / 100, it))
