"""steno-board parametric CAD: PCB, plate, switches, caps, standoffs, screws, case.

Geometry of the PCB and the plate comes from the KiCad files (pcb/kicad/*.kicad_pcb, through
extract.py and kicad-cli); everything else is built here from the PARAMETERS block below.

Coordinates: millimetres.  X right, Y towards the BACK of the keyboard (USB-C side), Z up.
Origin: front-left corner of the PCB bounding box, Z = 0 on the PCB TOP face (switch side).
A KiCad point (x, y) maps to X = x - x_min, Y = y_max - y.

Values marked UNVERIFIED are placeholders (mostly Gateron KS-33 numbers standing in for the
Gateron Low Profile Magnetic Jade, which has no published drawing).  Change them here when
samples arrive and re-run `make cad`.
"""
import json, math, os

from build123d import (Align, Axis, Box, Cylinder, Face, Kind, Location,
                       RectangleRounded, RegularPolygon, Vector, extrude, fillet, import_step, offset)

# =====================================================================================
# PARAMETERS  (mm, degrees)
# =====================================================================================
# --- boards (thickness is read from the KiCad files and asserted against these) ---
PCB_T = 1.2                       # PCB thickness (pcb/kicad/steno.kicad_pcb stackup)
PLATE_T = 1.2                     # top plate thickness, black FR4 (pcb/kicad/plate.kicad_pcb)

# --- switch: Gateron Low Profile Magnetic Jade.  ALL UNVERIFIED (KS-33 stand-ins) ---
# Ergonaut lists the mechanical KS-33 at 12.2 mm total; the split below is a guess that adds up to it.
SW_TOP_W = 15.0                   # UNVERIFIED top housing, square, sits on the plate top
SW_TOP_R = 0.8                    # UNVERIFIED corner radius of the top housing
SW_ABOVE_PLATE = 3.0              # UNVERIFIED top housing height above the plate top face
SW_BOTTOM_W = 13.8                # UNVERIFIED bottom housing that passes the 14.0 mm plate cut-out
SW_BOTTOM_R = 0.6                 # UNVERIFIED corner radius (the plate cut-out has 0.5 mm corner reliefs)
SW_BELOW_PLATE_TOP = 3.0          # UNVERIFIED bottom housing from the plate TOP face down to its foot on the PCB
SW_PEG_D = 1.5                    # UNVERIFIED locating pegs (the PCB footprint has two 1.6 mm NPTH at +-5 mm)
SW_PEG_LEN = 2.6                  # UNVERIFIED peg length below the housing foot
SW_STEM_ARM_L = 4.0               # MX cross stem (KS-33 takes MX-stem caps), arm length
SW_STEM_ARM_W = 1.17              # MX cross stem arm width
SW_CAP_SEAT = 3.6                 # UNVERIFIED cap skirt height above the top housing at rest
SW_TRAVEL = 3.5                   # total travel, Gateron LP Jade product page (research.md)
SW_STEM_INSERT = 2.5              # UNVERIFIED stem length inside the cap socket
SW_STEM_WELL = 5.0                # UNVERIFIED square opening in the housing the stem slides into (depth = travel + 0.2)

# --- keycap: SP Keyboards F5 flat, 1u (docs/keycaps.md) ---
CAP_W = 18.29                     # 0.720 in square (SP Keyboards listing)
CAP_H = 3.8                       # "just over 0.150 in" tall (SP Keyboards listing)
CAP_CORNER_R = 1.0                # UNVERIFIED corner radius in plan view
CAP_TOP_EDGE_R = 0.6              # UNVERIFIED top edge rounding
CAP_WALL = 1.0                    # UNVERIFIED skirt wall
CAP_TOP_T = 1.0                   # UNVERIFIED top thickness
CAP_STEM_OD = 5.5                 # MX-style socket cylinder (F5 stem is flush with the skirt)
CAP_CROSS_L, CAP_CROSS_W = 4.1, 1.31   # MX socket cross
MIN_CAP_GAP = 0.99                # check: neighbouring caps at least this far apart (design gap 1.0)

# --- standoffs and screws (16 positions = the M2 holes in PCB and plate) ---
# STANDOFF_HEIGHT = distance from the PCB TOP face to the plate UNDERSIDE.  It MUST equal
# SW_BELOW_PLATE_TOP - PLATE_T of the real switch (the switch foot rests on the PCB while its top
# housing sits on the plate).  Measure the Jade and set both; check.py fails if they disagree.
STANDOFF_HEIGHT = SW_BELOW_PLATE_TOP - PLATE_T     # 1.8 with the placeholders
STANDOFF_AF = 3.5                 # M2 hex standoff, across flats
STANDOFF_BORE = 1.6               # M2 thread minor diameter (the screw overlap here is the intended thread fit)
SCREW_D = 2.0                     # M2
SCREW_HEAD_D = 3.5                # ISO 7380 M2 low button head: dk 3.5
SCREW_HEAD_K = 1.1                # ISO 7380 M2: k 1.1
SCREW_TIP_GAP = 0.2               # gap left between the two screw tips inside the standoff
TOP_SCREW_L = None                # None = computed: plate + half the standoff thread
BOTTOM_SCREW_L = None             # None = computed: counterbore -> floor -> gap -> PCB -> half the thread
M2_STANDARD_L = [2, 2.5, 3, 4, 5, 6, 8, 10, 12, 16]

# --- bottom-side part heights (max body height below the PCB), by footprint name ---
# Datasheet maxima where known; the courtyard polygon is used as the plan-view envelope.
PART_HEIGHT = {
    "USB_C_Receptacle_GCT_USB4085": 3.31,   # UNVERIFIED (8.94 x 3.26 mm USB-C shell + seat); GCT drawing not read
    "SOT-223-3_TabPin2": 1.8, "SOIC-16_3.9x9.9mm_P1.27mm": 1.75, "LQFP-100_14x14mm_P0.5mm_HandSolder": 1.6,
    "SOT-23-6": 1.45, "SOT-23": 1.2, "C_0805_2012Metric": 1.45, "R_0805_2012Metric": 0.7,
    "L_0805_2012Metric": 1.25, "C_0603_1608Metric": 0.95, "R_0603_1608Metric": 0.6,
    "Fuse_1206_3216Metric_Pad1.42x1.75mm_HandSolder": 1.1, "D_SOD-123F": 1.1,
    "Crystal_SMD_3225-4Pin_3.2x2.5mm_ExtPads": 0.9,
    "TestPoint_Pad_D1.0mm": 0.1, "TestPoint_OnTrace": 0.1, "PadPair_P2.54mm": 0.1,
}
DNP_NOTE = "J2 (1x5 1.27 mm SWD header) is DNP: pads only; a fitted header would need about 4 mm under the PCB"

# --- case: black printed tray, a filleted rectangle round the board ---
CASE_MARGIN = 0.5                 # clearance from the PCB (and plate) outline to the inner wall
CASE_WALL = 3.0                   # wall thickness
CASE_CORNER_R = 6.0               # plan-view outer corner fillet
CASE_BOTTOM_EDGE_R = 1.5          # outer bottom edge rounding
CASE_TOP_EDGE_R = 0.8             # outer top edge rounding
CASE_FLOOR_T = 2.0                # floor thickness
BOTTOM_CLEARANCE = 1.0            # air between the tallest bottom-side part and the floor
FLOOR_GAP = None                  # PCB bottom -> floor top; None = tallest bottom part + BOTTOM_CLEARANCE, rounded up to 0.1
BOSS_OD = 6.0                     # screw boss diameter (lower part)
BOSS_PART_GAP = 0.3               # plan-view gap from a boss neck to any bottom part courtyard / switch peg
BOSS_NECK_MIN_WALL = 0.4          # check: neck wall left round the hole
BOSS_HOLE = 2.4                   # M2 clearance hole through boss and floor (printed)
CBORE_D = 4.2                     # counterbore for the bottom screw head (from below)
CBORE_DEPTH = SCREW_HEAD_K + 0.2  # head sits 0.2 mm inside the floor
USB_CUTOUT_W = 12.5               # back-wall opening for the cable plug overmould (USB-C overmoulds are ~12.4 x 6.5)
USB_CUTOUT_H = 7.0
USB_CUTOUT_R = 3.0
SPLIT_X_OFFSET = -16.0            # split plane = board centre + this.  0 cuts the USB-C opening and the bosses at
                                  # x 126.4 (H4/H13) in half; -16 puts the joint at CAD X 112.4, clear of both
SPLIT_LAP = 8.0                   # lap joint length: floor lower half and wall outer half of the left part reach under/over the right
SPLIT_FIT_GAP = 0.15              # print clearance in the lap joint
FOOT_D = 10.0                     # UNVERIFIED rubber bumpers (3M Bumpon-like), diameter
FOOT_H = 2.0                      # UNVERIFIED height
FOOT_INSET = 14.0                 # foot centre from the outer case edges
# =====================================================================================

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
OUT = os.path.join(HERE, "out")

COLORS = {"pcb": (0.08, 0.10, 0.09), "plate": (0.12, 0.12, 0.13), "case": (0.22, 0.22, 0.23),
          "switch": (0.30, 0.62, 0.45), "stem": (0.30, 0.62, 0.45), "cap": (0.16, 0.16, 0.17),
          "standoff": (0.78, 0.68, 0.36), "screw": (0.70, 0.70, 0.72), "part": (0.55, 0.50, 0.42),
          "usb": (0.80, 0.80, 0.82), "foot": (0.35, 0.30, 0.30)}


def std_len(L, down=True):
    c = [s for s in M2_STANDARD_L if (s <= L + 1e-9 if down else s >= L - 1e-9)]
    return (max(c) if down else min(c)) if c else None


class Model:
    """Builds every part.  `parts` is a list of dicts:
    name, group, shape (base solid), locs (list of Location or None = placed), color."""

    def __init__(self, data_path=os.path.join(OUT, "board.json"), kicad_steps=None):
        self.data = json.load(open(data_path))
        self.kicad_steps = kicad_steps or {"pcb": os.path.join(OUT, "kicad-pcb.step"),
                                           "plate": os.path.join(OUT, "kicad-plate.step")}
        b = self.data["board"]
        xs = [p[0] for p in b["outline"]]
        ys = [p[1] for p in b["outline"]]
        self.kx0, self.ky1 = min(xs), max(ys)
        self.BW, self.BH = max(xs) - min(xs), max(ys) - min(ys)
        assert abs(b["thickness"] - PCB_T) < 1e-6 and abs(self.data["plate"]["thickness"] - PLATE_T) < 1e-6
        self.notes = []
        self.parts = []
        self._levels()

    # ---------- coordinates ----------
    def xy(self, x, y):
        return (x - self.kx0, self.ky1 - y)

    def _levels(self):
        SH = STANDOFF_HEIGHT
        L = {}
        L["pcb_bot"], L["pcb_top"] = -PCB_T, 0.0
        L["plate_bot"], L["plate_top"] = SH, SH + PLATE_T
        L["sw_foot"] = L["plate_top"] - SW_BELOW_PLATE_TOP
        L["sw_top"] = L["plate_top"] + SW_ABOVE_PLATE
        L["cap_bot"] = L["sw_top"] + SW_CAP_SEAT
        L["cap_top"] = L["cap_bot"] + CAP_H
        self.tallest = self._tallest_bottom()
        gap = FLOOR_GAP if FLOOR_GAP is not None else math.ceil((self.tallest[1] + BOTTOM_CLEARANCE) * 10 - 1e-6) / 10
        self.floor_gap = gap
        L["floor_top"] = L["pcb_bot"] - gap
        L["floor_bot"] = L["floor_top"] - CASE_FLOOR_T
        L["wall_top"] = L["plate_bot"]
        L["foot_bot"] = L["floor_bot"] - FOOT_H
        L["cbore_top"] = L["floor_bot"] + CBORE_DEPTH
        self.L = L
        thread = SH - SCREW_TIP_GAP
        self.top_screw_l = TOP_SCREW_L if TOP_SCREW_L is not None else PLATE_T + thread / 2
        self.bot_screw_l = BOTTOM_SCREW_L if BOTTOM_SCREW_L is not None else \
            (L["pcb_top"] - L["cbore_top"]) + thread / 2

    def _tallest_bottom(self):
        best = ("switch pegs", SW_PEG_LEN - (STANDOFF_HEIGHT + PLATE_T - SW_BELOW_PLATE_TOP) - PCB_T)
        self.unknown_heights = set()
        for p in self.data["board"]["parts"]:
            if p["side"] != "B" or p["dnp"]:
                continue
            h = PART_HEIGHT.get(p["fp"])
            if h is None:
                self.unknown_heights.add(p["fp"])
                h = 2.0
            if h > best[1]:
                best = (p["ref"] + " " + p["fp"], h)
        return best

    def add(self, name, group, shape, color, locs=None, **kw):
        self.parts.append(dict(name=name, group=group, shape=shape, locs=locs, color=COLORS[color], **kw))

    # ---------- boards ----------
    def board_solid(self, key, z0, thick):
        """KiCad's own STEP body (exact outline, arcs and holes), re-extruded to the full thickness
        (kicad-cli exports only the dielectric: 1.13 / 1.10 mm)."""
        s = import_step(self.kicad_steps[key])
        sol = s.solids()[0]
        bot = sol.faces().sort_by(Axis.Z)[0]
        assert abs(bot.normal_at().Z) > 0.999
        f = bot.moved(Location((-self.kx0, self.ky1, -bot.center().Z)))
        return extrude(f, amount=thick, dir=(0, 0, 1)).moved(Location((0, 0, z0)))

    def outline_face(self, pts):
        return Face(_poly_wire([self.xy(*p) for p in pts]))

    # ---------- parts ----------
    def switch_shape(self, peg_local):
        L = self.L
        top = Box(SW_TOP_W, SW_TOP_W, SW_ABOVE_PLATE, align=(Align.CENTER, Align.CENTER, Align.MIN))
        top = fillet(top.edges().filter_by(Axis.Z), SW_TOP_R).moved(Location((0, 0, L["plate_top"])))
        bot = Box(SW_BOTTOM_W, SW_BOTTOM_W, SW_BELOW_PLATE_TOP, align=(Align.CENTER, Align.CENTER, Align.MIN))
        bot = fillet(bot.edges().filter_by(Axis.Z), SW_BOTTOM_R).moved(Location((0, 0, L["sw_foot"])))
        stem_h = SW_CAP_SEAT + SW_STEM_INSERT
        stem = (Box(SW_STEM_ARM_L, SW_STEM_ARM_W, stem_h, align=(Align.CENTER, Align.CENTER, Align.MIN)) +
                Box(SW_STEM_ARM_W, SW_STEM_ARM_L, stem_h, align=(Align.CENTER, Align.CENTER, Align.MIN)))
        stem = stem.moved(Location((0, 0, L["sw_top"])))
        self.stem = stem
        well = Box(SW_STEM_WELL, SW_STEM_WELL, SW_TRAVEL + 0.2, align=(Align.CENTER, Align.CENTER, Align.MAX)).moved(
            Location((0, 0, L["sw_top"])))
        s = top + bot - well
        for (px, py) in peg_local:
            s += Cylinder(SW_PEG_D / 2, SW_PEG_LEN, align=(Align.CENTER, Align.CENTER, Align.MAX)).moved(
                Location((px, py, L["sw_foot"])))
        return s

    def cap_shape(self):
        L = self.L
        body = Box(CAP_W, CAP_W, CAP_H, align=(Align.CENTER, Align.CENTER, Align.MIN))
        body = fillet(body.edges().filter_by(Axis.Z), CAP_CORNER_R)
        body = fillet(body.edges().group_by(Axis.Z)[-1], CAP_TOP_EDGE_R)
        ih = CAP_H - CAP_TOP_T
        inner = Box(CAP_W - 2 * CAP_WALL, CAP_W - 2 * CAP_WALL, ih, align=(Align.CENTER, Align.CENTER, Align.MIN))
        inner = fillet(inner.edges().filter_by(Axis.Z), max(CAP_CORNER_R - CAP_WALL, 0.3))
        body -= inner
        body += Cylinder(CAP_STEM_OD / 2, ih, align=(Align.CENTER, Align.CENTER, Align.MIN))
        body -= Box(CAP_CROSS_L, CAP_CROSS_W, ih, align=(Align.CENTER, Align.CENTER, Align.MIN))
        body -= Box(CAP_CROSS_W, CAP_CROSS_L, ih, align=(Align.CENTER, Align.CENTER, Align.MIN))
        return body.moved(Location((0, 0, L["cap_bot"])))

    def screw_shape(self, length, head_up):
        """ISO 7380 low button head; head_up=True: head on top, shank pointing down from z=0."""
        head = Cylinder(SCREW_HEAD_D / 2, SCREW_HEAD_K, align=(Align.CENTER, Align.CENTER, Align.MIN))
        head = fillet(head.edges().group_by(Axis.Z)[-1], SCREW_HEAD_K * 0.6)
        head -= extrude(RegularPolygon(1.3 / math.sqrt(3), 6), amount=0.7).moved(Location((0, 0, SCREW_HEAD_K - 0.7)))
        shank = Cylinder(SCREW_D / 2, length, align=(Align.CENTER, Align.CENTER, Align.MAX))
        s = head + shank
        if not head_up:
            s = s.rotate(Axis.X, 180)
        return s

    def standoff_shape(self, rot):
        h = extrude(RegularPolygon(STANDOFF_AF / math.sqrt(3), 6), amount=STANDOFF_HEIGHT)
        h -= Cylinder(STANDOFF_BORE / 2, STANDOFF_HEIGHT, align=(Align.CENTER, Align.CENTER, Align.MIN))
        return h.rotate(Axis.Z, rot)

    # ---------- build ----------
    def build(self):
        d, L = self.data, self.L
        b = d["board"]
        # boards
        self.pcb = self.board_solid("pcb", L["pcb_bot"], PCB_T)
        self.plate = self.board_solid("plate", L["plate_bot"], PLATE_T)
        self.add("pcb", "pcb", self.pcb, "pcb")
        self.add("plate", "plate", self.plate, "plate")
        self.board_face = self.outline_face(b["outline"])

        # switches and caps (positions and rotations from the PCB footprints)
        self.keys = []
        sw_locs = []
        peg_local = None
        for s in b["switches"]:
            X, Y = self.xy(s["x"], s["y"])
            a = s["rot"]                              # KiCad CCW (screen) == CAD CCW seen from +Z
            if peg_local is None:
                ca, sa = math.cos(math.radians(a)), math.sin(math.radians(a))
                peg_local = []
                for h in s["holes"]:
                    hx, hy = self.xy(h["x"], h["y"])
                    dx, dy = hx - X, hy - Y
                    peg_local.append((dx * ca + dy * sa, -dx * sa + dy * ca))
            self.keys.append(dict(ref=s["ref"], X=X, Y=Y, rot=a))
            sw_locs.append(Location((X, Y, 0), (0, 0, a)))
        self.peg_local = peg_local
        self.add("switch", "switch", self.switch_shape(peg_local), "switch", sw_locs, refs=[k["ref"] for k in self.keys])
        self.add("stem", "stem", self.stem, "stem", sw_locs, refs=[k["ref"] for k in self.keys])
        self.add("cap", "cap", self.cap_shape(), "cap", sw_locs, refs=[k["ref"] for k in self.keys])

        # bottom-side parts (courtyard envelope x datasheet height), USB-C body from its fab outline
        protos = {}
        for p in b["parts"]:
            if p["side"] != "B" or p["dnp"]:
                continue
            h = PART_HEIGHT.get(p["fp"], 2.0)
            if p["ref"] == "J1":
                x0, y0, x1, y1 = p["fab_bbox"]
                x0, y0, x1, y1 = x0 + 0.05, y0 + 0.05, x1 - 0.05, y1 - 0.05    # fab line width
                X0, Y1 = self.xy(x0, y0)
                X1, Y0 = self.xy(x1, y1)
                self.usb = dict(X=(X0 + X1) / 2, W=X1 - X0, Y_mouth=Y1, Y_in=Y0, H=h,
                                Zc=L["pcb_bot"] - h / 2)
                shape = Box(X1 - X0, Y1 - Y0, h, align=(Align.MIN, Align.MIN, Align.MAX)).moved(
                    Location((X0, Y0, L["pcb_bot"])))
                self.add("J1", "usb", shape, "usb", ref="J1", height=h)
                continue
            # one prototype per (footprint, rotation), placed by translation: keeps the STEP small
            X, Y = self.xy(p["x"], p["y"])
            key = "%s@%g" % (p["fp"], round(p["rot"], 3))
            if key not in protos:
                assert len(p["courtyard"]) <= 1, p["ref"]
                if p["courtyard"]:
                    shape = Face(_poly_wire([(q[0] - X, q[1] - Y) for q in (self.xy(*q) for q in p["courtyard"][0])]))
                else:                                   # test pads without a courtyard: 1.2 mm square
                    shape = Face(_poly_wire([(-0.6, -0.6), (0.6, -0.6), (0.6, 0.6), (-0.6, 0.6)]))
                protos[key] = dict(name="part " + key, group="part", shape=extrude(shape, amount=h, dir=(0, 0, -1)),
                                   locs=[], refs=[], color=COLORS["part"], height=h, fp=p["fp"])
                self.parts.append(protos[key])
            protos[key]["locs"].append(Location((X, Y, L["pcb_bot"])))
            protos[key]["refs"].append(p["ref"])

        # standoffs + screws at the 16 holes
        self.holes = [dict(ref=h["ref"], X=self.xy(h["x"], h["y"])[0], Y=self.xy(h["x"], h["y"])[1], drill=h["drill"])
                      for h in b["standoffs"]]
        so_locs, ts_locs, bs_locs = [], [], []
        so_shapes = {}
        for h in self.holes:
            rot = self._standoff_rot(h)
            h["standoff_rot"] = rot
            so_shapes.setdefault(rot, self.standoff_shape(rot))
            so_locs.append((rot, Location((h["X"], h["Y"], L["pcb_top"]))))
            ts_locs.append(Location((h["X"], h["Y"], L["plate_top"])))
            bs_locs.append(Location((h["X"], h["Y"], L["cbore_top"])))
        for rot, shp in so_shapes.items():
            self.add("standoff_%d" % rot, "standoff", shp, "standoff", [l for r, l in so_locs if r == rot],
                     refs=[h["ref"] for h in self.holes if h["standoff_rot"] == rot])
        self.add("screw_top", "screw_top", self.screw_shape(self.top_screw_l, True), "screw", ts_locs,
                 refs=[h["ref"] for h in self.holes])
        self.add("screw_bottom", "screw_bottom", self.screw_shape(self.bot_screw_l, False), "screw", bs_locs,
                 refs=[h["ref"] for h in self.holes])

        # case
        self.case = self.build_case()
        self.add("case", "case", self.case, "case")
        self.case_left, self.case_right = self.split_case(self.case)
        # feet
        cx0, cy0, cx1, cy1 = self.case_box
        fx = [cx0 + FOOT_INSET, (cx0 + cx1) / 2, cx1 - FOOT_INSET]
        self.feet = [(x, y) for x in fx for y in (cy0 + FOOT_INSET, cy1 - FOOT_INSET)]
        foot = Cylinder(FOOT_D / 2, FOOT_H, align=(Align.CENTER, Align.CENTER, Align.MAX))
        self.add("foot", "foot", foot, "foot", [Location((x, y, L["floor_bot"])) for x, y in self.feet])
        return self

    def _standoff_rot(self, h):
        """0 or 30 degrees, whichever leaves more room to the nearest switch bottom housings (plan view)."""
        best = None
        for rot in (0, 30):
            r = STANDOFF_AF / math.sqrt(3)
            pts = [(h["X"] + r * math.cos(math.radians(rot + 60 * i)), h["Y"] + r * math.sin(math.radians(rot + 60 * i)))
                   for i in range(6)]
            m = min(_square_dist(p, k, SW_BOTTOM_W / 2) for p in pts for k in self.keys
                    if math.hypot(k["X"] - h["X"], k["Y"] - h["Y"]) < 20)
            if best is None or m > best[1]:
                best = (rot, m)
        h["standoff_clear_2d"] = best[1]
        return best[0]

    def boss_necks(self):
        """per hole: neck radius limited by the nearest bottom part courtyard / switch peg, and the neck height."""
        out = []
        parts = [(ref, shp.faces().sort_by(Axis.Z)[-1], p["height"])
                 for name, grp, shp, col, ref, p in self.instances(("part", "usb"))]
        for h in self.holes:
            c = Vector(h["X"], h["Y"], self.L["pcb_bot"] - 0.01)
            dmin, hmax, near = 1e9, 0.0, None
            for name, top, height in parts:
                bb = top.bounding_box()
                if bb.min.X - BOSS_OD > h["X"] or bb.max.X + BOSS_OD < h["X"] or \
                   bb.min.Y - BOSS_OD > h["Y"] or bb.max.Y + BOSS_OD < h["Y"]:
                    continue
                dist = top.distance_to(c)
                if dist < dmin:
                    dmin, near = dist, name
                if dist < BOSS_OD / 2 + BOSS_PART_GAP:
                    hmax = max(hmax, height)
            for k in self.keys:
                ca, sa = math.cos(math.radians(k["rot"])), math.sin(math.radians(k["rot"]))
                for px, py in self.peg_local:
                    gx, gy = k["X"] + px * ca - py * sa, k["Y"] + px * sa + py * ca
                    dist = math.hypot(gx - h["X"], gy - h["Y"]) - SW_PEG_D / 2
                    if dist < dmin:
                        dmin, near = dist, "peg " + k["ref"]
                    if dist < BOSS_OD / 2 + BOSS_PART_GAP:
                        hmax = max(hmax, SW_PEG_LEN - PCB_T)
            r = min(BOSS_OD / 2, dmin - BOSS_PART_GAP)
            out.append(dict(ref=h["ref"], r=r, neck_h=(hmax + 0.5) if r < BOSS_OD / 2 else 0.0, nearest=near,
                            nearest_dist=dmin))
        return out

    def build_case(self):
        L = self.L
        cx0, cy0 = -CASE_MARGIN - CASE_WALL, -CASE_MARGIN - CASE_WALL
        cx1, cy1 = self.BW + CASE_MARGIN + CASE_WALL, self.BH + CASE_MARGIN + CASE_WALL
        self.case_box = (cx0, cy0, cx1, cy1)
        H = L["wall_top"] - L["floor_bot"]
        outer = extrude(RectangleRounded(cx1 - cx0, cy1 - cy0, CASE_CORNER_R), amount=H).moved(
            Location(((cx0 + cx1) / 2, (cy0 + cy1) / 2, L["floor_bot"])))
        outer = fillet(outer.edges().group_by(Axis.Z)[0], CASE_BOTTOM_EDGE_R)
        outer = fillet(outer.edges().group_by(Axis.Z)[-1], CASE_TOP_EDGE_R)
        cav_face = offset(self.board_face, CASE_MARGIN, kind=Kind.INTERSECTION)   # ARC corners gave a non-manifold top face
        self.cavity_face = cav_face
        cavity = extrude(cav_face, amount=L["wall_top"] - L["floor_top"] + 1, dir=(0, 0, 1)).moved(Location((0, 0, L["floor_top"])))
        case = outer - cavity
        # bosses
        self.necks = self.boss_necks()
        for h, n in zip(self.holes, self.necks):
            z_neck = L["pcb_bot"] - n["neck_h"]
            boss = Cylinder(BOSS_OD / 2, z_neck - L["floor_top"] + 0.01, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
                Location((h["X"], h["Y"], L["floor_top"] - 0.01)))
            if n["neck_h"] > 0:
                boss += Cylinder(n["r"], n["neck_h"], align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
                    Location((h["X"], h["Y"], z_neck)))
            case += boss
        for h in self.holes:
            case -= Cylinder(BOSS_HOLE / 2, L["pcb_bot"] - L["floor_bot"] + 2, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
                Location((h["X"], h["Y"], L["floor_bot"] - 1)))
            case -= Cylinder(CBORE_D / 2, CBORE_DEPTH + 1, align=(Align.CENTER, Align.CENTER, Align.MIN)).moved(
                Location((h["X"], h["Y"], L["floor_bot"] - 1)))
        # USB-C opening in the back wall, centred on the connector body
        u = self.usb
        depth = cy1 - (self.BH + CASE_MARGIN) + 2
        cut = Box(USB_CUTOUT_W, depth, USB_CUTOUT_H)
        cut = fillet(cut.edges().filter_by(Axis.Y), USB_CUTOUT_R)
        self.usb_cut = dict(X=u["X"], Z=u["Zc"], W=USB_CUTOUT_W, H=USB_CUTOUT_H)
        case -= cut.moved(Location((u["X"], self.BH + CASE_MARGIN - 1 + depth / 2, u["Zc"])))
        return case

    def split_regions(self, gap):
        L = self.L
        cx0, cy0, cx1, cy1 = self.case_box
        s = self.BW / 2 + SPLIT_X_OFFSET
        self.split_x = s
        zl, zh = L["floor_bot"] - 5, L["wall_top"] + 5
        yl, yh = cy0 - 5, cy1 + 5

        def box(x0, x1, y0, y1, z0, z1):
            return Box(x1 - x0, y1 - y0, z1 - z0, align=(Align.MIN, Align.MIN, Align.MIN)).moved(Location((x0, y0, z0)))
        g = gap
        reg = box(cx0 - 5, s + g, yl, yh, zl, zh)
        reg += box(s, s + SPLIT_LAP + g, yl, yh, zl, L["floor_bot"] + CASE_FLOOR_T / 2 + g)
        reg += box(s, s + SPLIT_LAP + g, yl, cy0 + CASE_WALL / 2 + g, zl, zh)
        reg += box(s, s + SPLIT_LAP + g, cy1 - CASE_WALL / 2 - g, yh, zl, zh)
        return reg

    def split_case(self, case):
        left = case & self.split_regions(0.0)
        right = case - self.split_regions(SPLIT_FIT_GAP)
        return left, right

    # ---------- helpers for exporters / checks ----------
    def instances(self, groups=None):
        """yield (instance name, group, located solid, color, ref, prototype dict)"""
        for p in self.parts:
            if groups and p["group"] not in groups:
                continue
            if p["locs"] is None:
                yield p["name"], p["group"], p["shape"], p["color"], p.get("ref", p["name"]), p
            else:
                refs = p.get("refs") or [str(i) for i in range(len(p["locs"]))]
                base = p["group"] if p["group"] in ("part", "standoff") else p["name"]
                for loc, r in zip(p["locs"], refs):
                    yield "%s %s" % (base, r), p["group"], p["shape"].moved(loc), p["color"], r, p

    def summary(self):
        L = self.L
        cx0, cy0, cx1, cy1 = self.case_box
        return dict(levels=L, floor_gap=self.floor_gap, tallest_bottom=self.tallest,
                    case_size=(cx1 - cx0, cy1 - cy0, L["wall_top"] - L["floor_bot"]),
                    board=(self.BW, self.BH), top_screw_l=self.top_screw_l, bot_screw_l=self.bot_screw_l,
                    split_x=self.split_x, usb=self.usb, usb_cut=self.usb_cut, necks=self.necks,
                    overall_height=L["cap_top"] - L["foot_bot"], height_no_feet=L["cap_top"] - L["floor_bot"])


def _poly_wire(pts):
    from build123d import Wire, Edge
    pts = [Vector(x, y, 0) for x, y in pts]
    if (pts[0] - pts[-1]).length < 1e-9:
        pts = pts[:-1]
    return Wire([Edge.make_line(pts[i], pts[(i + 1) % len(pts)]) for i in range(len(pts))])


def _square_dist(p, k, half):
    """plan-view distance from point p to the (rotated) square of half-width `half` round key k"""
    a = math.radians(k["rot"])
    dx, dy = p[0] - k["X"], p[1] - k["Y"]
    lx, ly = dx * math.cos(a) + dy * math.sin(a), -dx * math.sin(a) + dy * math.cos(a)
    ox, oy = abs(lx) - half, abs(ly) - half
    if ox <= 0 and oy <= 0:
        return max(ox, oy)
    return math.hypot(max(ox, 0), max(oy, 0))
