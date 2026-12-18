# Quote text per service (paste; attach the STL files of the folders; the STEP only if asked)

Common to all: "Please tell me the dimensional change (mm) caused by dyeing and by vapour smoothing, and the powder-escape and minimum-wall rules you apply. Clearances in the file are 0.15 to 0.20 mm per side on purpose. Tell me before printing if any feature is below your minimum; do not thicken anything silently."

## JLC3DP (jlc3dp.com/3d-printing-quote)
Upload STL, mm. Technology MJF, material PA12 (or SLS PA12 if MJF is not offered for black), colour black (dyed; if only grey, ask for dyeing), post-process "smooth" only after they state the change.
> Case halves 259 x 137 mm in two pieces, 1 each; button caps (3 files x 5); dongle shell halves 5 + 5. All PA12, black, same finish. Your guideline asks 2.0 mm walls for large areas: the case walls and floor are 2.0. The dongle shell walls are 1.0 mm on a 13.8 x 31 mm part (your table says 1.2 at 10 x 10 and 1.5 at 50 x 50): please confirm these print; the shell has no enclosed cavity. Cap: 5.4 mm round, 0.55 flange, 0.75 side wall. Question: minimum order, lead time, price per part.

## Xometry (xometry.com instant quote)
Process Multi Jet Fusion, material Nylon 12 (PA12), colour black dyed, finish "Nylon 12 dyed and vapor smoothed" if offered (otherwise dyed + vapour smoothing as a note). Tolerance standard.
> Note: same material and finish on all parts. Parts that are fit-critical are listed in `<part>/critical-dimensions.csv`; tell me the tolerance you hold on a 2.3 mm hole, a 2.0 mm pin and a 14.1 x 5.2 mm slot, and whether dyeing / smoothing changes them.

## Protolabs (Network / MJF)
PA 12 black (dyed after bead blast), vapour smoothing off for the first test unless they give the change.
> First-article kit and then the case; DFM analysis please (you advertise a 0.5 mm minimum feature: the cap flange and the cam groove are at that level).

## Craftcloud
Upload STLs, filter: MJF / SLS PA12, black. Compare offers on finish (dyed? smoothed?), tolerance statement and shipping to the owner's country. Ask each partner the common question above.

## What to ask in every case
1. Dimensional change from dye and from smoothing. 2. Minimum order. 3. Escape holes: none of the parts has a closed cavity (checked by `cad/src/dfm.py`), so none are needed; say so. 4. Can they keep matched halves together. 5. Their own DFM report before printing.
