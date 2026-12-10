"""Geometry of one LED site (shared by generate.py, the LED delta tools and the checks).

The LED is an OPSCO SK6812MINI-E (3.2 x 2.8 x 1.78 mm body, four flat leads), reverse mounted as the part is made to be: soldered to
the UNDERSIDE of the PCB with its lens looking up through a routed cut-out, lead faces on the pads around it, the lens (0.84 mm tall)
inside the cut-out, 0.36 mm below the top face of the 1.2 mm board, the body's lower 0.94 mm under the board.  Pads and 3D model are
KiCad's own (LIB_FP).  The switch's RGB window (Gateron KS-33CF10B030NW-D272 drawing, "RGB孔") is 5.03 x 3.00 mm, centred
0.33 mm off the switch axis and 5.35 mm from the centre on the side opposite the Hall sensor, so the cut-out sits under it.

Footprint frame (what footprint "LED_SK6812MINI-E_ThroughBoard" is drawn in: the datasheet BOTTOM VIEW, i.e. looking at the pad
side from below, x right, y down, before the part is flipped onto B.Cu): pad 1 GND (-2.75, +0.75), 2 DIN (-2.75, -0.75),
3 VDD (+2.75, -0.75), 4 DOUT (+2.75, +0.75), each 1.3 x 0.82 mm.
"""
import math

LED_NAME = "SK6812MINI-E"
LED_FP_NAME = "LED_SK6812MINI-E_ThroughBoard"
LED_LCSC = "C5149201"
LENS_ABOVE_LEADS, BODY_BELOW_LEADS = 0.84, 0.94   # SK6812MINI-E-012 datasheet p.4: 1.78 mm in all
LED_DY = 4.95                    # mm from the switch centre to the LED centre, on the side opposite the sensor (key-local -y of the sensor frame)
# pads are KiCad's official footprint for this exact part (LIB_FP below): 1.35 x 0.82 at +-2.725, +-0.75.  The cut-out is NOT its
# 3.4 x 3.0 window with relieved corners: those dozens of short arcs, 76 times over, made every DRC run take minutes.  Ours is a
# 3.6 x 3.2 rectangle with a round corner relief ("ear", R 0.5 = a 1.0 mm router bit) at each corner that bulges 0.2 mm north / south,
# away from the side pads.  Sized for JLCPCB's REGULAR routing tolerance: cut 0.2 mm under size on both axes it still takes the body at
# its largest (3.3 x 2.9: datasheet 3.2 x 2.8, +-0.1), corners included.  check_leds.py asserts it, from the board outline.
LIB_FP = ("LED_SMD", "LED_SK6812MINI-E_3.2x2.8mm_P1.5mm_ReverseMount")
CUT_W, CUT_H, CUT_R = 3.6, 3.2, 0.5
EAR_Y = 1.3                      # centre of the corner reliefs, |x| = CUT_W / 2 - CUT_R; they reach |y| = EAR_Y + CUT_R = 1.8
ROUTE_TOL = 0.2                  # fab routing tolerance, mm: the window may come out this much narrower and shorter
BODY_W, BODY_H, BODY_TOL = 3.2, 2.8, 0.1
EDGE_PAD = 0.25                  # this footprint's own pads to its window edge (everything else keeps the house 0.3)
PAD_W, PAD_H = 1.35, 0.82
PAD_X, PAD_Y = 2.725, 0.75       # pad centres; the pad's inner edge is 2.05 from the axis = 0.25 from the cut-out edge
PADS = {"1": (-PAD_X, PAD_Y, "GND"), "2": (-PAD_X, -PAD_Y, "DIN"), "3": (PAD_X, -PAD_Y, "VDD"), "4": (PAD_X, PAD_Y, "DOUT")}
COURT_W, COURT_H = 6.8, 3.7      # footprint courtyard: cut-out + pads (the pads end at 3.40)
# decoupling cap (0603, one per LED) beside the VDD pad, on the pad's own row, and the GND via beyond it
CAP_CX = 4.95                    # cap centre, local x (pad 1 inner edge 3.725 = 0.325 from the VDD pad, courtyard 3.425 clear of the LED's 3.40)
CAP_P1, CAP_P2 = 4.175, 5.725    # cap pad centres, local x (0603 pads 0.9 x 0.95 at +-0.775)
CAP_GND_VIA_X = 6.65             # GND via centre, local x, on the cap's row (pad 2 outer edge 6.175, ring 0.3, gap 0.175)
LED_GND_VIA = (-4.0, PAD_Y)         # GND via of the LED's own GND pad: outward on its row (pad outer edge -3.40, via ring 0.3, gap 0.30)
VIA_D, VIA_DRILL = 0.6, 0.3


class Frame:
    """affine map of the LED footprint frame onto the board (key-area mm), from the placed pads' positions"""

    def __init__(self, pad_xy):
        p2, p3, p1 = pad_xy("2"), pad_xy("3"), pad_xy("1")
        self.o = p2
        self.ex = ((p3[0] - p2[0]) / (2 * PAD_X), (p3[1] - p2[1]) / (2 * PAD_X))
        self.ey = ((p1[0] - p2[0]) / (2 * PAD_Y), (p1[1] - p2[1]) / (2 * PAD_Y))

    def at(self, lx, ly):
        return (self.o[0] + self.ex[0] * (lx + PAD_X) + self.ey[0] * (ly + PAD_Y),
                self.o[1] + self.ex[1] * (lx + PAD_X) + self.ey[1] * (ly + PAD_Y))

    @property
    def angle(self):
        """direction of the footprint's +x axis in the board, degrees"""
        return math.degrees(math.atan2(self.ex[1], self.ex[0]))
