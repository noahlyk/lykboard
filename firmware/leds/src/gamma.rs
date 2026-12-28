//! Gamma 2.2 table: `GAMMA[v] = round(255 * (v / 255)^2.2)`. Generated once (python3), checked by tests.

use crate::color::{Rgb, Rgb16};

pub const GAMMA: [u8; 256] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2,
    3, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 6, 6, 6, 6, 7, 7, 7, 8, 8, 8, 9, 9, 9, 10, 10, 11, 11,
    11, 12, 12, 13, 13, 13, 14, 14, 15, 15, 16, 16, 17, 17, 18, 18, 19, 19, 20, 20, 21, 22, 22, 23,
    23, 24, 25, 25, 26, 26, 27, 28, 28, 29, 30, 30, 31, 32, 33, 33, 34, 35, 35, 36, 37, 38, 39, 39,
    40, 41, 42, 43, 43, 44, 45, 46, 47, 48, 49, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61,
    62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 73, 74, 75, 76, 77, 78, 79, 81, 82, 83, 84, 85, 87, 88,
    89, 90, 91, 93, 94, 95, 97, 98, 99, 100, 102, 103, 105, 106, 107, 109, 110, 111, 113, 114, 116,
    117, 119, 120, 121, 123, 124, 126, 127, 129, 130, 132, 133, 135, 137, 138, 140, 141, 143, 145,
    146, 148, 149, 151, 153, 154, 156, 158, 159, 161, 163, 165, 166, 168, 170, 172, 173, 175, 177,
    179, 181, 182, 184, 186, 188, 190, 192, 194, 196, 197, 199, 201, 203, 205, 207, 209, 211, 213,
    215, 217, 219, 221, 223, 225, 227, 229, 231, 234, 236, 238, 240, 242, 244, 246, 248, 251, 253,
    255,
];

/// Gamma-corrected value; a non-zero input never maps to 0 (the dimmest step stays visible).
pub const fn correct(v: u8) -> u8 {
    let g = GAMMA[v as usize];
    if v != 0 && g == 0 { 1 } else { g }
}

/// Linear light of an 8-bit value, `(v / 255)^2.2` in 1/2^24 (index 256 repeats 255, for the interpolation in
/// [`linear_of_level`]). Generated once (python3), checked by tests.
pub const LINEAR: [u32; 257] = [
    0, 85, 391, 955, 1798, 2938, 4388, 6160, 8263, 10707, 13500, 16649, 20162, 24044, 28302, 32941,
    37966, 43383, 49196, 55410, 62029, 69058, 76500, 84359, 92640, 101344, 110477, 120042, 130041,
    140478, 151356, 162677, 174446, 186665, 199336, 212462, 226046, 240091, 254598, 269571, 285012,
    300923, 317307, 334166, 351502, 369317, 387613, 406394, 425659, 445413, 465656, 486391, 507620,
    529345, 551566, 574288, 597510, 621235, 645466, 670202, 695447, 721202, 747469, 774249, 801544,
    829356, 857686, 886535, 915906, 945800, 976219, 1007163, 1038635, 1070636, 1103167, 1136230,
    1169826, 1203957, 1238624, 1273829, 1309572, 1345856, 1382681, 1420049, 1457961, 1496419,
    1535423, 1574976, 1615078, 1655730, 1696934, 1738692, 1781003, 1823870, 1867294, 1911276,
    1955817, 2000918, 2046581, 2092806, 2139595, 2186948, 2234868, 2283355, 2332410, 2382034,
    2432229, 2482995, 2534333, 2586246, 2638733, 2691795, 2745435, 2799652, 2854448, 2909824,
    2965781, 3022320, 3079441, 3137147, 3195437, 3254313, 3313776, 3373826, 3434466, 3495695,
    3557515, 3619926, 3682930, 3746527, 3810719, 3875505, 3940889, 4006869, 4073447, 4140624,
    4208401, 4276778, 4345758, 4415339, 4485524, 4556313, 4627707, 4699707, 4772314, 4845528,
    4919351, 4993783, 5068825, 5144478, 5220742, 5297620, 5375110, 5453215, 5531935, 5611271,
    5691223, 5771793, 5852981, 5934787, 6017214, 6100261, 6183930, 6268220, 6353133, 6438670,
    6524831, 6611618, 6699030, 6787069, 6875735, 6965029, 7054952, 7145505, 7236688, 7328502,
    7420948, 7514026, 7607737, 7702083, 7797062, 7892678, 7988929, 8085817, 8183342, 8281506,
    8380308, 8479750, 8579832, 8680555, 8781919, 8883925, 8986575, 9089868, 9193805, 9298388,
    9403615, 9509489, 9616010, 9723179, 9830995, 9939461, 10048576, 10158341, 10268757, 10379824,
    10491543, 10603916, 10716941, 10830620, 10944954, 11059943, 11175588, 11291890, 11408848,
    11526464, 11644739, 11763672, 11883265, 12003518, 12124432, 12246007, 12368244, 12491144,
    12614706, 12738933, 12863823, 12989379, 13115600, 13242487, 13370041, 13498262, 13627151,
    13756708, 13886934, 14017830, 14149396, 14281633, 14414541, 14548120, 14682372, 14817297,
    14952896, 15089168, 15226115, 15363738, 15502036, 15641010, 15780661, 15920990, 16061996,
    16203681, 16346045, 16489088, 16632812, 16777216, 16777216,
];

/// Full scale of [`LINEAR`].
pub const LINEAR_ONE: u32 = 1 << 24;

/// Linear light of a brightness level in 1/256 steps (`level` 0 ..= 255 * 256), interpolated between the table's
/// points, so a brightness that glides in fine steps changes the light smoothly.
pub const fn linear_of_level(level: u16) -> u32 {
    let i = (level >> 8) as usize;
    let frac = (level & 0xFF) as u32;
    let a = LINEAR[i];
    let b = LINEAR[i + 1];
    a + (b - a) * frac / 256
}

/// One channel at linear brightness `k` (1/2^24), in 1/256 counts, rounded. `LINEAR * k` is at most 2^48; its top 32
/// bits are kept (the dropped part is under 2^-32 of a count) before the scale to 255 * 256.
const fn lit16(v: u8, k: u64) -> u16 {
    let p = (LINEAR[v as usize] as u64 * k) >> 16;
    ((p * (255 * 256) + (1 << 31)) >> 32) as u16
}

/// The final channel values (gamma applied) of colour `c` at brightness `level` (1/256 steps, 0 ..= 255 * 256), in
/// 1/256 of a count ([`Rgb16`]): the dither ([`crate::dither`]) shows the fraction, so a brightness that glides in
/// fine steps changes the light in steps of a quarter count instead of a whole one.
///
/// The gamma is a power law, so the colour is gamma-corrected first and then scaled as a whole, in linear light at
/// 2^24 precision: every channel keeps its share at every brightness, and the colour does not change hue as it dims
/// (the old path scaled the 8-bit value, then rounded each channel through the gamma table on its own, and lifted any
/// channel that rounded to 0 to 1: dim colours drifted, a red-orange went orange).
///
/// **The floor:** a lit colour never goes dark while `level` is not 0. Below one count on its strongest channel the
/// colour is held at the dimmest step: the strongest channel at exactly one count (steady, never dithered to dark)
/// and the others at their share of it (rounded down). So the light never drops as `level` rises (the floor is the
/// colour at one count), and rounded to 8 bits the floor is what it always was: the strongest channel at 1 and any
/// channel with at least half its share at 1.
pub const fn scale_lit16(c: Rgb, level: u16) -> Rgb16 {
    if level == 0 || c.is_black() {
        return Rgb16::BLACK;
    }
    // the lowest levels round to 0 in the table: still lit (the floor below)
    let k = linear_of_level(level) as u64;
    let k = if k == 0 { 1 } else { k };
    let out = Rgb16::new(lit16(c.r, k), lit16(c.g, k), lit16(c.b, k));
    if out.max() >= 256 {
        return out;
    }
    let (lr, lg, lb) = (
        LINEAR[c.r as usize] as u64,
        LINEAR[c.g as usize] as u64,
        LINEAR[c.b as usize] as u64,
    );
    let max = if lr > lg { lr } else { lg };
    let max = if lb > max { lb } else { max };
    Rgb16::new(
        (lr * 256 / max) as u16,
        (lg * 256 / max) as u16,
        (lb * 256 / max) as u16,
    )
}

/// [`scale_lit16`] rounded to 8 bits: one frame of it without the dither (within one count of the exact value; at the
/// floor the strongest channel, and any within half of it, shows 1).
pub const fn scale_lit(c: Rgb, level: u16) -> Rgb {
    scale_lit16(c, level).rounded()
}
