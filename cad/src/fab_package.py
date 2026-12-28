#!/usr/bin/env python3
"""Write docs/manufacturing-package/: per part a folder with STEP + STL, NOTES.md (one page) and critical-dimensions.csv.

    ~/.cache/steno-cad-venv/bin/python cad/src/fab_package.py

Reads cad/step, cad/stl, cad/receiver (run `make cad` and `python cad/receiver/shell.py` first; `RX_LATCH=pushpush make cad` for the push-push files,
which are kept in cad/step/pushpush-*.step when present) and the numbers of cad/src/model.py + cad/receiver/shell.py.  The top-level README.md,
QUOTES.md and the test-kit folder are written by hand / cad/src/test_kit.py.  Nothing is uploaded."""
import csv
import os
import shutil
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import model as M  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
CAD = os.path.dirname(HERE)
ROOT = os.path.dirname(CAD)
PKG = os.path.join(ROOT, "docs", "manufacturing-package")

C, F = "CRITICAL", "free"
COMMON = ("Material PA12 (MJF; SLS PA12 is the same for these parts), dyed black. Finish: bead blast + dye; **vapour smoothing only after the vendor "
          "states the size change** (ask, see QUOTES.md). Do not paint or coat the mating surfaces.")

PARTS = {
    "case-left": dict(
        files=[("cad/step/case-left.step", "case-left.step"), ("cad/stl/case-left.stl", "case-left.stl")], qty=1,
        what="Left half of the keyboard tray: 2.0 wall, 2.0 floor, 22 standoff holes, lap joint at its right end.",
        orient="Floor down on the build plate (flat). MJF needs no supports; FDM / SLA are not the plan. Lap joint faces: no support needed in any orientation.",
        fits="Lap joint to case-right (0.20 per side gap, 8.0 long); PCB drops in with 0.30 gap to the inner wall; plate edge flush with the wall top.",
        rows=[("outer size X x Y x Z", "169.9 x 137.4 x %.2f" % (12.35 if M.DONGLE8 else 10.35), "+-0.4 % (vendor)", F, "calipers"),
              ("wall thickness", "2.0", "+-0.3", C, "calipers at 4 points: JLC3DP minimum for big areas"),
              ("floor thickness", "2.0", "+-0.3", C, "calipers at 4 points"),
              ("lap joint: lower floor half / outer wall half", "1.0 / 1.0", "+-0.2", C, "fit test with case-right: closes without force, gap 0.1 to 0.3"),
              ("lap joint gap per side", "0.20", "0.1 to 0.3 acceptable", C, "feeler or the fit test"),
              ("inner wall to PCB outline", "0.30", "+-0.3", F, "PCB drops in; a looser case only shows a larger gap"),
              ("floor flatness", "-", "<= 0.5 over 150 mm", C, "straight edge: rocking on a table"),
              ("standoff holes (22)", "2.4", "+-0.3", F, "an M2 screw passes"),
              ("USB-C relief and funnel", "see test kit", "+-0.3", C, "plug and port fit, see kit-wall-usb-funnel"),
              ("power button bore 5.8 and dish 14 x 10", "see test kit", "+-0.3", C, "cap slides freely, see kit-wall-button-dish")]),
    "case-right": dict(
        files=[("cad/step/case-right.step", "case-right.step"), ("cad/stl/case-right.stl", "case-right.stl")], qty=1,
        what="Right half of the tray: 2.0 wall, 2.0 floor, power button boss, cell bay (ribs 0.8 / 2.5 high, lips, clips, floor pocket)%s." % (", the dongle pocket (back wall, slot, roof, latch arm)" if M.DONGLE8 else ", floor pockets under the switch and connector"),
        orient="Floor down (flat). The pocket roof, the lips and the cell-bay lips are printed as part of the piece: powder supports them, no supports are needed (MJF / SLS). The slot opens at the back wall: powder leaves through it.",
        fits="Lap joint to case-left; dongle shell slides into the slot (0.15 per side, 0.15 above, 0.15 at the plug end); button cap sits in the bore from inside.",
        rows=[("outer size X x Y x Z", "see the STL, height %.2f" % (12.35 if M.DONGLE8 else 10.35), "+-0.4 %", F, "calipers"),
              ("wall / floor thickness", "2.0 / 2.0", "+-0.3", C, "calipers"),
              ("dongle slot: width / height / depth", "%.2f / %.2f / %.2f" % (M.RX_SLOT_W, M.RX_SLOT_H, M.RX_SLOT_DEPTH), "+-0.15 (the slot is 0.15 per side bigger than the dongle)", C,
               "dongle shell slides in plug first, seats flush, no wobble that is visible; try both halves of the kit"),
              ("slot roof thickness", "1.0 to 1.2", "+-0.3", C, "calipers from the mouth"),
              ("crush ribs (2)", "%.2f high x 1.0 long" % M.RX_RIB, "+-0.15", F, "they only have to touch the dongle"),
              ("latch arm 12.0 x 1.2, slit 0.6", "-", "+-0.2", C, "the arm moves 0.4 sideways by finger pressure and springs back"),
              ("cell bay ribs 0.8 x 2.5, lips 1.6 x 0.7", "-", "+-0.3", F, "the %s cell drops in and the lips hold it" % ("YDL 403450" if M.DONGLE8 else "303450 (3.0 mm)")),
              ("power button bore 5.8, dish 14 x 10, web 0.8", "-", "+-0.2", C, "the cap flange stops behind the web, the cap moves 2.0 freely")]),
    "button-cap-socket-nominal": dict(
        files=[("cad/step/button-cap.step", "button-cap-socket-nominal.step"), ("cad/stl/button-cap.stl", "button-cap-socket-nominal.stl")], qty=5,
        what="Power button cap, 5.4 mm round face, 6.8 x 3.4 x 6.2 overall, rear socket for the 2.0 x 2.0 plunger, flange 0.8 behind the case web. Socket clearance %.2f per side." % M.PWR_CAP_SOCKET_FIT,
        orient="Face plate down (the round face on the build plate), axis vertical: the socket and the hollow open upwards. No supports needed. Alternative: lying on its side (the flange is then flat); the face stays round either way.",
        fits="Slides in the bore (5.8, cap 5.4) from inside the case; flange 7.0 x 6.8 stops behind the web; the switch plunger enters the rear socket.",
        rows=[("face diameter", "5.4", "+-0.2", C, "calipers: slides in the 5.8 bore with 0.2 per side"),
              ("rear socket (plunger 2.0 x 2.0)", "%.2f x %.2f" % (2.0 + 2 * M.PWR_CAP_SOCKET_FIT, 2.0 + 2 * M.PWR_CAP_SOCKET_FIT), "+-0.15", C, "the plunger (2.0) enters without force; a pin gauge 2.0 and 2.2"),
              ("flange thickness", "%.1f" % M.PWR_CAP_FLANGE_T, "+-0.2", C, "calipers"),
              ("face plate thickness", "%.1f" % M.PWR_CAP_FACE_T, "+-0.2", F, "calipers"),
              ("side wall round the rear cavity", "0.75", "+-0.2", F, "visual: no cracks (below the 1.0 minimum of JLC3DP, within Protolabs 0.5)"),
              ("overall 6.8 x 3.4 x 6.2", "-", "+-0.3", F, "calipers")]),
    "button-cap-socket-plus0.1": dict(
        files=[("cad/step/button-cap-socket-plus0.1.step", "button-cap-socket-plus0.1.step"), ("cad/stl/button-cap-socket-plus0.1.stl", "button-cap-socket-plus0.1.stl")], qty=5,
        what="Same cap, socket +0.1 mm per side (%.2f clearance). For a printer that runs tight." % (M.PWR_CAP_SOCKET_FIT + 0.1),
        orient="As the nominal cap.", fits="As the nominal cap.",
        rows=[("rear socket", "%.2f square" % (2.0 + 2 * (M.PWR_CAP_SOCKET_FIT + 0.1)), "+-0.15", C, "plunger enters without force and does not rattle")]),
    "button-cap-socket-plus0.2": dict(
        files=[("cad/step/button-cap-socket-plus0.2.step", "button-cap-socket-plus0.2.step"), ("cad/stl/button-cap-socket-plus0.2.stl", "button-cap-socket-plus0.2.stl")], qty=5,
        what="Same cap, socket +0.2 mm per side (%.2f clearance). For a printer that runs tighter still." % (M.PWR_CAP_SOCKET_FIT + 0.2),
        orient="As the nominal cap.", fits="As the nominal cap.",
        rows=[("rear socket", "%.2f square" % (2.0 + 2 * (M.PWR_CAP_SOCKET_FIT + 0.2)), "+-0.15", C, "plunger enters without force and does not rattle")]),
    "dongle-shell-bottom": dict(
        files=[("cad/receiver/receiver-shell-bottom.step", "dongle-shell-bottom.step"), ("cad/receiver/receiver-shell-bottom.stl", "dongle-shell-bottom.stl")], qty=5,
        what="Bottom half of the 2.4 GHz dongle shell: the dongle PCB drops in. 13.8 x 5.0 outer (with the top half), 30.9 long, bare plug 6.8 in front.",
        orient="Open side (the cavity) up, flat side on the build plate; the plug collar is a through-opening along the length: it needs no support. Alternatively stand it on its tail (cavity facing sideways): worse for the 0.9 floor.",
        fits="PCB edges sit in 0.2 per side grooves; the top half closes with the tail tongue (0.15 per side) and two 2.0 pins in 2.3 holes; the shell slides into the case slot EITHER WAY UP (outer shape mirror-symmetric: latch dimple on both side walls at mid height, fingernail groove on both faces).",
        rows=[("outer width", "13.8", "+-0.15", C, "calipers: must enter the case slot 14.1 wide"),
              ("collar opening (plug shell 8.25 x 2.40)", "8.65 x 2.65", "+-0.15", C, "the USB-C plug passes with a little play; tight is wrong, loose up to 0.35 per side is fine"),
              ("groove for the PCB edge", "11.8 wide", "+-0.15", C, "the PCB (11.4 wide, 0.8 thick) drops in, no bind"),
              ("pin holes (2)", "2.3 dia", "+-0.15", C, "a 2.0 pin of the top half enters"),
              ("latch dimple (both side walls) r 1.0, 0.45 deep, mid height", "-", "+-0.2", C, "the case latch bump clicks into it with the dongle either way up"),
              ("fingernail groove (both faces) 1.0 x 0.6", "-", "+-0.3", F, "a nail pulls the dongle out, either way up"),
              ("wall 1.0 / floor 0.9 under the collar", "-", "+-0.2", F, "no cracks at the collar"),
              ("overall length (without plug)", "30.9", "+-0.3", F, "calipers")]),
    "dongle-shell-top": dict(
        files=[("cad/receiver/receiver-shell-top.step", "dongle-shell-top.step"), ("cad/receiver/receiver-shell-top.stl", "dongle-shell-top.stl")], qty=5,
        what="Top half of the dongle shell: roof, fingernail groove, LED and pair-button holes, the tail tongue groove, two 2.0 location pins.",
        orient="Roof on the build plate (outer face down), cavity up. The pins point up: free-standing 2.0 x 1.2 pins, no supports.",
        fits="Pins into the bottom half's 2.3 holes; tail tongue groove 7.3 x 1.3; glue or press. The LED hole and the pair-button hole are on this half only (the LED and the button are on the PCB top face): inserted flipped, they face the slot floor: flip the dongle to pair or to see the LED.",
        rows=[("pin diameter / length", "2.0 / 1.8", "+-0.15", C, "enters the bottom half's hole"),
              ("tail groove", "7.3 x 1.3 x 0.9", "+-0.15", C, "the bottom half's tongue 7.0 x 1.0 enters"),
              ("LED / pair-button holes", "1.5 / 2.0", "+-0.2", F, "pin pushes the button, LED visible"),
              ("fingernail groove", "-", "+-0.3", F, "a nail pulls the dongle out of the slot")]),
    "pushpush-carrier": dict(
        files=[("cad/step/pushpush-carrier.step", "pushpush-carrier.step"), ("cad/stl/pushpush-carrier.stl", "pushpush-carrier.stl")], qty=5, optional=True,
        what="Only for the RX_LATCH=pushpush variant (not the default): sliding carrier with the heart cam groove, 13.4 x 4.9 x 11.0.",
        orient="Groove face (+y side) UP, flat: the groove is open to the sky, no supports. This is the part that is at the limit of every bureau: see rows.",
        fits="Rides in the case slot; the steel follower wire (0.5 dia) runs in the groove; the spring (OD 3.56, wire 0.36) sits on the 2.0 boss.",
        rows=[("groove width", "%.1f" % M.PP_GROOVE["w"], "+-0.15", C, "the 0.5 wire runs through the whole loop"),
              ("groove depth shallow / deep", "%.1f / %.1f" % (M.PP_GROOVE["shallow"], M.PP_GROOVE["deep"]), "+-0.2", C, "the step between them is what makes the cam one-way"),
              ("wall between groove and carrier edge", "0.85", "+-0.2", C, "marginal: below 1.0, ask a high-resolution print"),
              ("plug window 8.65 x 2.9", "-", "+-0.15", C, "the dongle plug passes")]),
    "pushpush-slot-piece": dict(
        files=[("cad/step/pushpush-slot-piece.step", "pushpush-slot-piece.step"), ("cad/stl/pushpush-slot-piece.stl", "pushpush-slot-piece.stl")], qty=1, optional=True,
        what="A 39 mm piece of the push-push slot (spring seat, pin channel) to test the carrier before the whole case is printed.",
        orient="Floor down, flat.", fits="With the carrier, wire and spring.",
        rows=[("pin channel and spring seat", "-", "+-0.2", C, "carrier slides, the wire does not bind")]),
}


def main():
    shutil.rmtree(PKG + "/_tmp", ignore_errors=True)
    for name, p in PARTS.items():
        if not M.DONGLE8 and name.startswith(("dongle-shell", "pushpush")):      # the default 6 mm case has no dongle slot
            continue
        if not M.DONGLE8:                                        # drop the pocket's rows and fit text from the case
            p = dict(p, rows=[r for r in p["rows"] if not r[0].startswith(("dongle slot", "slot roof", "crush ribs", "latch arm"))],
                     fits=p["fits"].replace("; dongle shell slides into the slot (0.15 per side, 0.15 above, 0.15 at the plug end)", ""))
        d = os.path.join(PKG, name)
        have = [(os.path.join(ROOT, a), b) for a, b in p["files"] if os.path.isfile(os.path.join(ROOT, a))]
        if len(have) < len(p["files"]):
            print("skip (files missing)", name)
            continue
        os.makedirs(d, exist_ok=True)
        for src, dst in have:
            shutil.copyfile(src, os.path.join(d, dst))
        with open(os.path.join(d, "critical-dimensions.csv"), "w", newline="") as f:
            w = csv.writer(f)
            w.writerow(["feature", "nominal_mm", "tolerance_wanted_mm", "class", "how_to_measure_on_arrival"])
            w.writerows(p["rows"])
        with open(os.path.join(d, "NOTES.md"), "w") as f:
            f.write("# %s\n\n- **Quantity:** %d%s\n- **Material / finish:** %s\n- **What it is:** %s\n- **Print orientation:** %s\n- **Fits to:** %s\n- **Files:** %s\n\n"
                    "## Critical vs free dimensions\n\n| feature | nominal (mm) | tolerance wanted | class | how to check |\n|---|---|---|---|---|\n"
                    % (name, p["qty"], " (variant only)" if p.get("optional") else "", COMMON, p["what"], p["orient"], p["fits"], ", ".join(b for _, b in have)))
            for r in p["rows"]:
                f.write("| " + " | ".join(str(x) for x in r) + " |\n")
            f.write("\nCRITICAL = a fit depends on it (check on arrival, `critical-dimensions.csv`); free = looks only. All sizes are as designed; a service's "
                    "+-0.3 mm (+-0.4 % above 100 mm) is expected and the clearances in this part were chosen for it (docs/manufacturing.md 3d). "
                    "Stl files are in mm.\n")
        print("wrote", name)


if __name__ == "__main__":
    main()
