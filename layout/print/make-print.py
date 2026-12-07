#!/usr/bin/env python3
"""Make a 1:1 (actual size) print of the layout from ../../pcb/layout.json.

Output: layout-1to1-letter.svg and .pdf, one US Letter landscape page, all units in millimetres.
Print at 100% / "Actual size" (not "fit to page"), then measure the 100 mm bar with a ruler.
Usage: python3 make-print.py [--paper letter|a4]
"""
import json, math, os, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
paper = 'a4' if '--paper' in sys.argv and sys.argv[sys.argv.index('--paper') + 1] == 'a4' else 'letter'
PAGE_W, PAGE_H = (297.0, 210.0) if paper == 'a4' else (279.4, 215.9)
d = json.load(open(os.path.join(HERE, '..', '..', 'pcb', 'layout.json')))
CAP, PITCH = d['keycap'], d['pitch']
KW, KH = d['keyArea']['width'], d['keyArea']['height']
OX, OY = (PAGE_W - KW) / 2, 26.0          # key-area origin on the page
keys = d['keys']
PURPLE = '#6d3fc0'

o = []
def a(s): o.append(s)
a(f'<svg xmlns="http://www.w3.org/2000/svg" width="{PAGE_W}mm" height="{PAGE_H}mm" viewBox="0 0 {PAGE_W} {PAGE_H}">')
a('<rect width="100%" height="100%" fill="white"/>')
a(f'<g font-family="DejaVu Sans, Arial, sans-serif" text-anchor="middle" fill="#111">')
a(f'<text x="{PAGE_W/2}" y="10" font-size="5" font-weight="bold">lykboard layout, actual size</text>')
a(f'<text x="{PAGE_W/2}" y="15.5" font-size="3.1" fill="#444">Print at 100% (Actual size, not Fit to page). Check the 100 mm bar below with a ruler. Pitch {PITCH:g} mm, keycaps drawn {CAP:g} mm, gap {PITCH-CAP:g} mm.</text>')

def key_group(k):
    x, y, rot = OX + k['x'], OY + k['y'], k['rot']
    g = [f'<g transform="translate({x:.3f} {y:.3f}) rotate({rot})">']
    g.append(f'<rect x="{-CAP/2}" y="{-CAP/2}" width="{CAP}" height="{CAP}" rx="1.2" fill="none" stroke="#111" stroke-width="0.25"/>')
    # small centre cross for aligning a finger or a pencil
    g.append('<path d="M-1 0H1M0 -1V1" stroke="#999" stroke-width="0.15"/>')
    base = k['base']
    if k['steno']:
        g.append(f'<text y="1.1" font-size="6" font-weight="bold" fill="{PURPLE}">{k["steno"]}</text>')
        g.append(f'<text y="6.3" font-size="2.6" fill="#666">{base}</text>')
    else:
        fs = 3.6 if len(base) <= 3 else 2.6
        g.append(f'<text y="{fs*0.35:.2f}" font-size="{fs}" fill="#333">{base}</text>')
    g.append('</g>')
    return ''.join(g)

for k in keys:
    a(key_group(k))

# steno areas: the number bar with the two steno rows (R2 to R4; - and H are notched out) and a box around each thumb pair
by_id = {k['id']: k for k in keys}
def edge(kid, axis, side):
    return (OX if axis == 'x' else OY) + by_id[kid][axis] + side * PITCH / 2
x0, x11, x12 = edge('R2C2', 'x', -1), edge('R2C11', 'x', 1), edge('R2C12', 'x', 1)
y0, y3, y4, y1 = edge('R2C2', 'y', -1), edge('R3C2', 'y', -1), edge('R4C2', 'y', -1), edge('R4C2', 'y', 1)
hl, hr = edge('R4C7', 'x', -1), edge('R4C7', 'x', 1)
a(f'<path d="M{x0:.3f} {y0:.3f}H{x11:.3f}V{y3:.3f}H{x12:.3f}V{y1:.3f}H{hr:.3f}V{y4:.3f}H{hl:.3f}V{y1:.3f}H{x0:.3f}Z" fill="none" stroke="{PURPLE}" stroke-width="0.6"/>')
for p, q in (('T1', 'T2'), ('T3', 'T4')):
    ka, kb = by_id[p], by_id[q]
    cx, cy = OX + (ka['x'] + kb['x']) / 2, OY + (ka['y'] + kb['y']) / 2
    a(f'<g transform="translate({cx:.3f} {cy:.3f}) rotate({ka["rot"]})"><rect x="{-PITCH}" y="{-PITCH/2}" width="{2*PITCH}" height="{PITCH}" rx="1.4" fill="none" stroke="{PURPLE}" stroke-width="0.6"/></g>')

# centre line between the hands, board outline of the key area
xm = OX + 6 * PITCH
a(f'<path d="M{xm:.3f} {OY-PITCH/2+3:.3f}V{OY+KH+2:.3f}" stroke="#bbb" stroke-width="0.2" stroke-dasharray="2 2"/>')

# scale checks: a 100 mm bar and a 50 mm square. If these measure wrong, the print is scaled.
by = PAGE_H - 30
bx = (PAGE_W - 100) / 2
a(f'<path d="M{bx} {by}H{bx+100}M{bx} {by-2}V{by+2}M{bx+100} {by-2}V{by+2}" stroke="#111" stroke-width="0.35"/>')
for i in range(0, 101, 10):
    a(f'<path d="M{bx+i} {by}V{by+(2 if i % 50 == 0 else 1.2)}" stroke="#111" stroke-width="0.25"/>')
a(f'<text x="{PAGE_W/2}" y="{by+7}" font-size="3.4">This bar must measure exactly 100 mm (ticks every 10 mm).</text>')
a(f'<text x="{PAGE_W/2}" y="{by+11.5}" font-size="2.8" fill="#444">Dashed line = split between the hands. Purple = steno areas (WSI letters). Tilted thumb keys are 20 degrees.</text>')
a('</g></svg>')

svg_path = os.path.join(HERE, f'layout-1to1-{paper}.svg')
open(svg_path, 'w').write('\n'.join(o) + '\n')
pdf_path = svg_path[:-4] + '.pdf'
# fixed creation date so the committed PDF is reproducible (cairo honours SOURCE_DATE_EPOCH)
subprocess.run(['rsvg-convert', '-f', 'pdf', '-o', pdf_path, svg_path], check=True, env={**os.environ, 'SOURCE_DATE_EPOCH': '0'})
print('wrote', svg_path, 'and', pdf_path)
