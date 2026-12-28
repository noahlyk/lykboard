//! Brown-out guard: the STM32F723's programmable voltage detector (PVD), without option bytes.
//!
//! The brown-out reset (BOR) is an option byte and stays the owner's decision; out of the factory it is off, so the
//! chip runs on down to the power-down reset at about 1.7 V. Between 2.7 V and 1.7 V the app is out of spec: 216 MHz
//! with 7 flash wait states needs 2.7 V, and so does a 32-bit flash program or erase (DS11853 Rev 10, Table 17 and
//! Table 53). A dip there (a cell cut by fast power-button spam, `docs/USAGE.md` "Power button") could misread
//! instructions or tear a flash write.
//!
//! The PVD needs no option byte: the app turns it on at boot (`lykboard_board::pvd`). When VDD falls below the level,
//! its interrupt (highest priority) locks the flash controller, switches the core to the 16 MHz HSI (valid down to
//! 1.7 V with the wait states already set), turns the LED supply off and waits; the voltage back above the level for
//! `STEADY_MS` without a break means a clean reset. If it keeps falling the power-down reset takes over.
//!
//! This module holds the level choice (from the datasheet table) and the rules; the register writes are the board's.

/// One PVD level of DS11853 Rev 10 Table 22 (PWR_CR1.PLS), thresholds in millivolts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    /// PWR_CR1.PLS[2:0].
    pub pls: u8,
    /// VDD falling through this trips the detector: minimum and maximum over the part spread.
    pub falling_min_mv: u16,
    pub falling_max_mv: u16,
    /// VDD rising through this clears it.
    pub rising_min_mv: u16,
    pub rising_max_mv: u16,
}

const fn level(pls: u8, rising: (u16, u16), falling: (u16, u16)) -> Level {
    Level {
        pls,
        falling_min_mv: falling.0,
        falling_max_mv: falling.1,
        rising_min_mv: rising.0,
        rising_max_mv: rising.1,
    }
}

/// DS11853 Rev 10 Table 22, "Programmable voltage detector level selection" (min and max; typical omitted).
pub const LEVELS: [Level; 8] = [
    level(0, (2090, 2190), (1980, 2080)),
    level(1, (2230, 2370), (2130, 2250)),
    level(2, (2390, 2510), (2290, 2390)),
    level(3, (2540, 2650), (2440, 2560)),
    level(4, (2700, 2820), (2590, 2710)),
    level(5, (2860, 2990), (2750, 2920)),
    level(6, (2960, 3100), (2850, 2990)),
    level(7, (3070, 3210), (2950, 3090)),
];

/// Below this the app is out of spec: 32-bit flash program / erase (Table 53, Vprog) and 216 MHz with 7 wait states
/// (Table 17, VDD 2.7 to 3.6 V).
pub const FLASH_MIN_MV: u16 = 2700;
/// Room between the detector tripping and `FLASH_MIN_MV`, for the interrupt to lock the flash and drop the clock.
///
/// With about 50 uF on 3V3 and 100 mA the rail falls about 2 mV/us once the LDO has dropped out (calculated, not
/// measured), so 100 mV is about 50 us: far more than the interrupt's few hundred cycles.
pub const TRIP_MARGIN_MV: u16 = 100;
/// The lowest 3V3 in normal running: U301 (AP2114H-3.3) is 3.3 V +-1.5 % (Diodes datasheet).
pub const RAIL_MIN_MV: u16 = 3250;
/// Room between the detector's clearing level and `RAIL_MIN_MV`, so ripple and load steps never trip it.
pub const RAIL_MARGIN_MV: u16 = 100;

/// The lowest level that trips safely above `floor_mv` and never at a good rail; `None` when no level fits.
///
/// Worst-case trip point at least `margin_mv` above `floor_mv`, worst-case clearing point at least `rail_margin_mv`
/// below `rail_mv`: tripping as late as safely possible, never in normal running.
pub const fn choose(
    floor_mv: u16,
    margin_mv: u16,
    rail_mv: u16,
    rail_margin_mv: u16,
) -> Option<Level> {
    let mut i = 0;
    while i < LEVELS.len() {
        let l = LEVELS[i];
        if l.falling_min_mv >= floor_mv + margin_mv && l.rising_max_mv + rail_margin_mv <= rail_mv {
            return Some(l);
        }
        i += 1;
    }
    None
}

/// The level the app uses: PLS = 6, trips at 2.85 to 2.99 V falling, clears at 2.96 to 3.10 V rising.
pub const LEVEL: Level = match choose(FLASH_MIN_MV, TRIP_MARGIN_MV, RAIL_MIN_MV, RAIL_MARGIN_MV) {
    Some(l) => l,
    None => panic!("no PVD level fits between the flash minimum and the 3V3 rail"),
};

// Worst case it trips at least the margin above 2.7 V and clears at least the margin below the lowest good 3V3.
const _: () = assert!(LEVEL.falling_min_mv >= FLASH_MIN_MV + TRIP_MARGIN_MV);
const _: () = assert!(LEVEL.rising_max_mv + RAIL_MARGIN_MV <= RAIL_MIN_MV);

/// PWR_CR1 bits.
pub const CR1_PVDE: u32 = 1 << 4;
pub const CR1_PLS_SHIFT: u32 = 5;
pub const CR1_PLS_MASK: u32 = 0b111 << CR1_PLS_SHIFT;

/// PWR_CR1 with the detector on at `level`, every other bit kept.
pub const fn cr1_with(cr1: u32, level: Level) -> u32 {
    (cr1 & !CR1_PLS_MASK) | ((level.pls as u32) << CR1_PLS_SHIFT) | CR1_PVDE
}

/// The EXTI line of the PVD output (rising edge = VDD falling below the level).
pub const EXTI_LINE: usize = 16;

/// Wait after turning the detector on before its output is trusted. The datasheet gives no settling time for the
/// F72x PVD; this is generous.
pub const SETTLE_US: u32 = 100;

/// Whether to arm the interrupt, from PWR_CSR1.PVDO read `SETTLE_US` after the detector came on.
///
/// Already low at boot: not armed for this boot. The chip has just come through its own power-on reset, and a
/// detector that reads low at a good supply (a wrong level, a fault) would otherwise hold the board in the safe state
/// for ever; the next boot checks again.
pub const fn arm(pvdo_after_settle: bool) -> bool {
    !pvdo_after_settle
}

/// Voltage back above the level without a break for this long: reset.
pub const STEADY_MS: u32 = 50;

/// After a trip: when the supply is good again for long enough to start over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recovery {
    good_us: u32,
}

impl Recovery {
    pub const fn new() -> Self {
        Self { good_us: 0 }
    }

    /// One look at PWR_CSR1.PVDO (`low` = VDD below the level) after `dt_us` since the last one. True: reset now.
    /// Any low reading starts the count again.
    pub const fn step(&mut self, low: bool, dt_us: u32) -> bool {
        if low {
            self.good_us = 0;
            return false;
        }
        self.good_us = self.good_us.saturating_add(dt_us);
        self.good_us >= STEADY_MS * 1000
    }
}
