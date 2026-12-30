//! Per-key calibration: the math, the calibration procedure and the flash page format.
//!
//! A key's calibration is its rest reading and its bottom-out reading (raw 12-bit ADC codes). The Hall output may
//! rise or fall with travel depending on magnet polarity, so both directions are handled. The page also stores the
//! rest noise (peak to peak) so `calib status` can show it later, and (version 2) the held-down noise: how much the
//! reading moves at the bottom while a finger leans on the key.
//!
//! Page layout (little endian), `PAGE_BYTES` long, padded with 0xFF to the 16-byte flash row:
//!
//! | offset            | size | field                                                    |
//! |-------------------|------|----------------------------------------------------------|
//! | 0                 | 4    | magic `"STCB"`                                           |
//! | 4                 | 2    | version (`PAGE_VERSION`)                                 |
//! | 6                 | 2    | key count                                                |
//! | 8                 | 4    | key table hash (`keytable::TABLE_HASH`)                  |
//! | 12                | 4    | flags: bit 0 = the rest noise was measured with the radio link up; rest 0 |
//! | 16 + 6 i          | 6    | key i: rest u16, bottom u16, rest noise u8, held-down noise u8 (both peak to peak LSB, saturating at 255; 0 held: not measured) |
//! | 16 + 6 n          | 4    | CRC-32 of everything before it                           |
//!
//! Version 1 pages (rest noise as a u16, no held-down noise) still load: their high noise byte is 0 for any noise under
//! 256, which reads as "held-down noise not measured". The next calibration writes version 2.
//!
//! A key that never registered during calibration (a dead or unsoldered sensor) is stored as `KeyCal::DISABLED`
//! (rest and bottom 0xFFFF) and never types.
//!
//! A key with no switch fitted (`KeyCalibration::NoSwitch`, set by the host with `CalNoSwitch`) is stored as a whole
//! entry with bit 15 of its rest set (`NO_SWITCH_FLAG`; the entry without that bit is plausible). Its rest and bottom
//! are fixed values (`no_switch_cal`: by default 1.5 V and 0.4 V) on the far side of mid-rail from a bare sensor, so
//! a sensor with no magnet over it reads past its rest (depth 0) and only a magnet brought to it can move it. Nothing
//! learns it, rest tracking leaves it alone, and only a calibration in which the key is really pressed replaces it. A
//! firmware from before it rejects a page holding one (implausible entry), and every key learns there.
//!
//! Anything wrong (erased, other version, other key table, CRC, an implausible key) rejects the whole page and the
//! firmware falls back to `Calibration::fallback`: every key whose power-up rest is credible (`learn::RestLimits`)
//! learns its range on the fly (`learn::Learner`, in `frontend`), the others never type. A page may also hold `AUTO`
//! entries (`KeyCal::AUTO`: a key wiped back to learning, or not locked in yet), which learn the same way; the firmware
//! writes keys that lock in into the page (`app/src/autocal.rs`).

use crate::crc::Crc32;
use crate::keytable::{NUM_KEYS, TABLE_HASH};
use crate::learn::RestLimits;
use crate::settings::{SCAN_HZ, TRAVEL_FULL};

pub const ADC_MAX: u16 = 4095;
/// Smallest |bottom - rest| accepted as a real key press during calibration. About 0.4 V at 3.3 V full scale.
///
/// UNVERIFIED against the real sensor and magnet (the SC4702 swing with the Jade magnet is not measured).
pub const MIN_SPAN: u16 = 200;
/// A bottom-out reading this close to 0 or 4095 is reported as clipping (the sensor saturates before bottom-out).
pub const CLIP_MARGIN: u16 = 16;
/// Rest noise (peak to peak, LSB) above which `calib status` flags a key as noisy.
pub const NOISY_REST_P2P: u16 = 48;

/// Bit 15 of a page entry's rest: the key has no switch fitted (`KeyCal::no_switch`).
///
/// Rest and bottom are 12-bit
/// readings, so the bit is free; `DISABLED` and `AUTO` (0xFFFF, 0xFFFE) are not no-switch entries.
pub const NO_SWITCH_FLAG: u16 = 0x8000;
/// The fixed calibration of a key without a switch, by default: rest 1.5 V, bottom 0.4 V.
///
/// A bare SC4702 with no magnet
/// near reads about half the supply (1.6 to 1.8 V on the first board, 2000 to 2200 counts), above this rest, so it
/// reads depth 0; a magnet brought to it (the pole that pulls the reading down) moves it through the travel.
pub const NO_SWITCH_REST_MV: u16 = 1500;
pub const NO_SWITCH_BOTTOM_MV: u16 = 400;
/// Rest noise stored for a key without a switch (LSB peak to peak): a quiet key's, so `calib status` flags nothing.
///
/// Nothing reads it to set a threshold (the wireless noise floor and the depth-stroke references skip such keys).
pub const NO_SWITCH_NOISE: u16 = 8;
/// How far past the fixed rest (away from the bottom) a key must read to be marked as having no switch: about 50 mV.
///
/// Sensor noise (some 50 LSB peak to peak at worst, the filtered reading much less) can then
/// never reach the travel. A key that reads closer would read pressed or flicker; the host may force it.
pub const NO_SWITCH_MARGIN: u16 = 64;
/// The analog supply assumed when the firmware has not measured it (`diag`'s 3V3A).
pub const VDDA_DEFAULT_MV: u16 = 3300;

/// ADC counts (12-bit, full scale = the analog supply `vdda_mv`) of a voltage, rounded, clamped to `ADC_MAX`.
/// `vdda_mv` 0 means not measured: `VDDA_DEFAULT_MV`.
pub const fn mv_to_counts(mv: u16, vdda_mv: u16) -> u16 {
    let vdda = if vdda_mv == 0 {
        VDDA_DEFAULT_MV
    } else {
        vdda_mv
    } as u32;
    let c = (mv as u32 * ADC_MAX as u32 + vdda / 2) / vdda;
    if c > ADC_MAX as u32 {
        ADC_MAX
    } else {
        c as u16
    }
}

/// Millivolts of a reading (the inverse of `mv_to_counts`, rounded).
pub const fn counts_to_mv(counts: u16, vdda_mv: u16) -> u16 {
    let vdda = if vdda_mv == 0 {
        VDDA_DEFAULT_MV
    } else {
        vdda_mv
    } as u32;
    ((counts as u32 * vdda + ADC_MAX as u32 / 2) / ADC_MAX as u32) as u16
}

/// A rest (mV, a multiple of 50) that a key reading `reading_mv` now sits at least 100 mV above.
///
/// For a falling fixed calibration with `bottom_mv` (the default's polarity): what to offer when the default rest is
/// too close to a bare sensor's level. `None` when it would come within 300 mV of the bottom.
pub const fn no_switch_rest_below(reading_mv: u16, bottom_mv: u16) -> Option<u16> {
    if reading_mv < 100 {
        return None;
    }
    let r = (reading_mv - 100) / 50 * 50;
    if r < bottom_mv + 300 { None } else { Some(r) }
}

/// The fixed calibration of a key without a switch: rest and bottom in millivolts, converted with the analog supply.
///
/// `vdda_mv` 0: not measured. `None` when the two do not make a plausible entry (equal, too close: under
/// `MIN_SPAN` apart, or beyond the supply).
pub const fn no_switch_cal(rest_mv: u16, bottom_mv: u16, vdda_mv: u16) -> Option<KeyCal> {
    let vdda = if vdda_mv == 0 {
        VDDA_DEFAULT_MV
    } else {
        vdda_mv
    };
    if rest_mv > vdda || bottom_mv > vdda {
        return None;
    }
    let c = KeyCal {
        rest: mv_to_counts(rest_mv, vdda_mv),
        bottom: mv_to_counts(bottom_mv, vdda_mv),
        noise: NO_SWITCH_NOISE,
        noise_bottom: 0,
    };
    if c.plausible() { Some(c) } else { None }
}

pub const PAGE_MAGIC: u32 = u32::from_le_bytes(*b"STCB");
pub const PAGE_VERSION: u16 = 2;
/// The version before the held-down noise.
pub const PAGE_VERSION_V1: u16 = 1;
/// Held-down noise (peak to peak) above this share of the travel (thousandths) is flagged: the bottom wobbles too much
/// for a depth rule to trust. GUESS.
pub const HELD_NOISY_PM: u32 = 100;
/// The held-down noise is read while the reading stays within this share of the travel (thousandths) of the deepest
/// it has been. GUESS.
pub const HELD_BAND_PM: u32 = 150;
/// Held-down noise is the largest peak-to-peak over a window of this many scans (100 ms); a lean needs two windows to
/// count (the first is the key arriving), and the owner is asked for about a second.
pub const HELD_WINDOW: u32 = SCAN_HZ / 10;
pub const HEADER_LEN: usize = 16;
pub const ENTRY_LEN: usize = 6;
pub const PAGE_CRC_OFFSET: usize = HEADER_LEN + ENTRY_LEN * NUM_KEYS;
pub const PAGE_LEN: usize = PAGE_CRC_OFFSET + 4;
/// `PAGE_LEN` rounded up to the 16-byte flash programming row.
pub const PAGE_BYTES: usize = PAGE_LEN.div_ceil(16) * 16;

/// Calibration of one key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct KeyCal {
    pub rest: u16,
    pub bottom: u16,
    /// Rest noise, peak to peak, LSB (all fingers off).
    pub noise: u16,
    /// Held-down noise, peak to peak, LSB: the reading's movement at the bottom while a finger leans on the key.
    /// 0: not measured (a version 1 page, or the key was never leant on).
    pub noise_bottom: u16,
}

impl KeyCal {
    /// The page entry of a key without a working sensor.
    pub const DISABLED: Self = Self {
        rest: u16::MAX,
        bottom: u16::MAX,
        noise: 0,
        noise_bottom: 0,
    };

    pub const fn disabled(&self) -> bool {
        self.rest == u16::MAX && self.bottom == u16::MAX
    }

    /// The page entry of a key that learns its range on the fly (wiped, or not locked in yet): rest and bottom
    /// 0xFFFE. A firmware from before it rejects a page holding one (implausible entry) and every key learns there.
    pub const AUTO: Self = Self {
        rest: u16::MAX - 1,
        bottom: u16::MAX - 1,
        noise: 0,
        noise_bottom: 0,
    };

    pub const fn auto(&self) -> bool {
        self.rest == u16::MAX - 1 && self.bottom == u16::MAX - 1
    }

    /// A page entry of a key with no switch fitted (`NO_SWITCH_FLAG` in the rest; not `DISABLED` or `AUTO`).
    pub const fn no_switch(&self) -> bool {
        self.rest & NO_SWITCH_FLAG != 0 && !self.disabled() && !self.auto()
    }

    /// The page entry that stores this calibration as a key with no switch fitted.
    #[must_use]
    pub const fn as_no_switch(self) -> Self {
        Self {
            rest: self.rest | NO_SWITCH_FLAG,
            ..self
        }
    }

    /// The calibration of a no-switch page entry (the flag cleared); any other entry as it is.
    #[must_use]
    pub const fn without_flag(self) -> Self {
        if self.no_switch() {
            Self {
                rest: self.rest & !NO_SWITCH_FLAG,
                ..self
            }
        } else {
            self
        }
    }

    /// A key at `reading` reads depth 0 with `margin` to spare: the reading is at least `margin` past the rest on the
    /// side away from the bottom (the side a key cannot be pressed toward).
    pub const fn quiet_at(&self, reading: u16, margin: u16) -> bool {
        if self.bottom >= self.rest {
            reading as u32 + margin as u32 <= self.rest as u32
        } else {
            reading as u32 >= self.rest as u32 + margin as u32
        }
    }

    pub const fn span(&self) -> u16 {
        self.rest.abs_diff(self.bottom)
    }

    /// Travel 0..=`TRAVEL_FULL` for a reading. Readings beyond rest or bottom clamp.
    pub fn distance(&self, raw: u16) -> u16 {
        let span = self.span() as u32;
        if span == 0 {
            return 0;
        }
        let moved = if self.bottom >= self.rest {
            raw.saturating_sub(self.rest)
        } else {
            self.rest.saturating_sub(raw)
        };
        ((moved as u32 * TRAVEL_FULL as u32) / span).min(TRAVEL_FULL as u32) as u16
    }

    /// Distance between the bottom-out reading and the ADC rail it moves toward.
    pub const fn clip_margin(&self) -> u16 {
        if self.bottom >= self.rest {
            ADC_MAX - self.bottom
        } else {
            self.bottom
        }
    }

    pub const fn clipping(&self) -> bool {
        self.clip_margin() <= CLIP_MARGIN
    }

    pub const fn noisy(&self) -> bool {
        self.noise > NOISY_REST_P2P
    }

    /// The held-down noise is a large share of the travel.
    pub const fn held_noisy(&self) -> bool {
        let span = self.span() as u32;
        span != 0 && (self.noise_bottom as u32) * 1000 > span * HELD_NOISY_PM
    }

    pub const fn plausible(&self) -> bool {
        self.rest <= ADC_MAX && self.bottom <= ADC_MAX && self.span() >= MIN_SPAN
    }
}

/// Calibration in use for one key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCalibration {
    Calibrated(KeyCal),
    /// No valid page: rest measured at power-up (credible, `learn::RestLimits::FIRMWARE`); direction and bottom are
    /// learned on the fly by the front end (`learn::Learner`), on the default span until the first press.
    Fallback {
        rest: u16,
    },
    /// No working sensor found at calibration, or (no valid page) a power-up rest no working sensor gives: the key
    /// never types.
    Disabled,
    /// No switch fitted (`CalNoSwitch`): a fixed rest and bottom (`no_switch_cal`) that a bare sensor sits beyond, so
    /// its depth is 0. Nothing learns it and rest tracking leaves it alone; a magnet held to the sensor still moves it.
    NoSwitch(KeyCal),
}

impl KeyCalibration {
    /// Travel for a reading. 0 for a fallback key: its travel is only known once learned (`frontend`).
    pub fn distance(&self, raw: u16) -> u16 {
        match self {
            Self::Calibrated(c) | Self::NoSwitch(c) => c.distance(raw),
            Self::Fallback { .. } | Self::Disabled => 0,
        }
    }

    pub const fn no_switch(&self) -> bool {
        matches!(self, Self::NoSwitch(_))
    }

    pub const fn rest(&self) -> u16 {
        match self {
            Self::Calibrated(c) | Self::NoSwitch(c) => c.rest,
            Self::Fallback { rest } => *rest,
            Self::Disabled => 0,
        }
    }
}

/// A complete calibration page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalPage {
    pub keys: [KeyCal; NUM_KEYS],
    /// The rest noise was measured with the radio link up (calibration run with the bench flag, or wireless). Pages
    /// from before the flag, and every wired calibration, read `false`. Wireless mode raises its thresholds from the
    /// noise either way; this says whether the noise is the one it will meet.
    pub radio: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageError {
    TooShort,
    /// All 0xFF: never written or erased by `calib reset`.
    Erased,
    BadMagic,
    BadVersion(u16),
    KeyCount(u16),
    /// Written for another mux mapping (board revision).
    TableMismatch,
    BadCrc,
    /// Key index with an implausible entry.
    BadEntry(usize),
}

impl CalPage {
    /// The page that stores a calibration in use: calibrated keys (locked in, or calibrated by hand) as they are,
    /// keys without a switch as no-switch entries, keys still learning as `AUTO`, and a disabled key as disabled only
    /// if the stored page says so (a manual calibration found no sensor); one disabled for this power-up only (its
    /// rest was not credible) learns next time.
    pub fn of_calibration(cal: &Calibration, stored: Option<&Self>) -> Self {
        let keys = core::array::from_fn(|i| match cal.keys[i] {
            KeyCalibration::Calibrated(c) => c,
            KeyCalibration::NoSwitch(c) => c.as_no_switch(),
            KeyCalibration::Fallback { .. } => KeyCal::AUTO,
            KeyCalibration::Disabled => {
                if stored.is_some_and(|p| p.keys[i].disabled()) {
                    KeyCal::DISABLED
                } else {
                    KeyCal::AUTO
                }
            }
        });
        Self {
            keys,
            radio: cal.radio,
        }
    }

    pub fn serialize(&self) -> [u8; PAGE_BYTES] {
        let mut b = [0xFFu8; PAGE_BYTES];
        b[0..4].copy_from_slice(&PAGE_MAGIC.to_le_bytes());
        b[4..6].copy_from_slice(&PAGE_VERSION.to_le_bytes());
        b[6..8].copy_from_slice(&(NUM_KEYS as u16).to_le_bytes());
        b[8..12].copy_from_slice(&TABLE_HASH.to_le_bytes());
        b[12..16].copy_from_slice(&u32::from(self.radio).to_le_bytes());
        for (i, k) in self.keys.iter().enumerate() {
            let o = HEADER_LEN + i * ENTRY_LEN;
            b[o..o + 2].copy_from_slice(&k.rest.to_le_bytes());
            b[o + 2..o + 4].copy_from_slice(&k.bottom.to_le_bytes());
            b[o + 4] = k.noise.min(255) as u8;
            b[o + 5] = k.noise_bottom.min(255) as u8;
        }
        let mut crc = Crc32::new();
        crc.update(&b[..PAGE_CRC_OFFSET]);
        b[PAGE_CRC_OFFSET..PAGE_LEN].copy_from_slice(&crc.finish().to_le_bytes());
        b
    }

    pub fn deserialize(b: &[u8]) -> Result<Self, PageError> {
        if b.len() < PAGE_LEN {
            return Err(PageError::TooShort);
        }
        if b[..PAGE_LEN].iter().all(|&x| x == 0xFF) {
            return Err(PageError::Erased);
        }
        let u16_at = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
        let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        if u32_at(0) != PAGE_MAGIC {
            return Err(PageError::BadMagic);
        }
        let version = u16_at(4);
        if version != PAGE_VERSION && version != PAGE_VERSION_V1 {
            return Err(PageError::BadVersion(version));
        }
        if u16_at(6) as usize != NUM_KEYS {
            return Err(PageError::KeyCount(u16_at(6)));
        }
        let mut crc = Crc32::new();
        crc.update(&b[..PAGE_CRC_OFFSET]);
        if crc.finish() != u32_at(PAGE_CRC_OFFSET) {
            return Err(PageError::BadCrc);
        }
        if u32_at(8) != TABLE_HASH {
            return Err(PageError::TableMismatch);
        }
        let mut keys = [KeyCal::default(); NUM_KEYS];
        for (i, k) in keys.iter_mut().enumerate() {
            let o = HEADER_LEN + i * ENTRY_LEN;
            *k = KeyCal {
                rest: u16_at(o),
                bottom: u16_at(o + 2),
                // version 1: a u16 noise, whose high byte is the held-down noise's place and reads 0 below 256
                noise: if version == PAGE_VERSION_V1 {
                    u16_at(o + 4)
                } else {
                    u16::from(b[o + 4])
                },
                noise_bottom: if version == PAGE_VERSION_V1 {
                    0
                } else {
                    u16::from(b[o + 5])
                },
            };
            if !k.plausible() && !k.disabled() && !k.auto() && !k.without_flag().plausible() {
                return Err(PageError::BadEntry(i));
            }
        }
        Ok(Self {
            keys,
            radio: u32_at(12) & 1 != 0,
        })
    }
}

/// Calibration in use by the firmware.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Calibration {
    pub keys: [KeyCalibration; NUM_KEYS],
    /// `CalPage::radio` of the page in use.
    pub radio: bool,
    /// Why the stored page was not used, if it was not.
    pub page_error: Option<PageError>,
}

impl Calibration {
    /// A page without `AUTO` entries (the manual calibration writes none). An `AUTO` entry here learns from mid-scale;
    /// `from_page_with` gives it the power-up rest instead.
    pub fn from_page(p: &CalPage) -> Self {
        Self::from_page_with(p, &[crate::learn::MID_SCALE; NUM_KEYS], &[0; NUM_KEYS])
    }

    /// A page whose `AUTO` entries learn from the power-up rest (or are disabled for this power-up when it is not
    /// credible, as with no page at all).
    pub fn from_page_with(p: &CalPage, rest: &[u16; NUM_KEYS], noise: &[u16; NUM_KEYS]) -> Self {
        let mut keys = [KeyCalibration::Fallback { rest: 0 }; NUM_KEYS];
        for (i, (k, c)) in keys.iter_mut().zip(p.keys.iter()).enumerate() {
            *k = if c.disabled() {
                KeyCalibration::Disabled
            } else if c.no_switch() {
                KeyCalibration::NoSwitch(c.without_flag())
            } else if c.auto() {
                if RestLimits::FIRMWARE.credible(rest[i], noise[i]) {
                    KeyCalibration::Fallback { rest: rest[i] }
                } else {
                    KeyCalibration::Disabled
                }
            } else {
                KeyCalibration::Calibrated(*c)
            };
        }
        Self {
            keys,
            radio: p.radio,
            page_error: None,
        }
    }

    /// Fallback from the rest readings taken at power-up (mean and peak-to-peak noise, raw): a key whose rest is
    /// credible (`RestLimits::FIRMWARE`) learns its range, the others are disabled.
    pub fn fallback(rest: &[u16; NUM_KEYS], noise: &[u16; NUM_KEYS], why: PageError) -> Self {
        let mut keys = [KeyCalibration::Disabled; NUM_KEYS];
        for ((k, &r), &n) in keys.iter_mut().zip(rest).zip(noise) {
            if RestLimits::FIRMWARE.credible(r, n) {
                *k = KeyCalibration::Fallback { rest: r };
            }
        }
        Self {
            keys,
            radio: false,
            page_error: Some(why),
        }
    }

    /// Stored page if valid, otherwise the fallback from the power-up rest levels and noise.
    pub fn load(
        page_bytes: &[u8],
        boot_rest: &[u16; NUM_KEYS],
        boot_noise: &[u16; NUM_KEYS],
    ) -> Self {
        match CalPage::deserialize(page_bytes) {
            Ok(p) => Self::from_page_with(&p, boot_rest, boot_noise),
            Err(e) => Self::fallback(boot_rest, boot_noise, e),
        }
    }

    pub const fn is_calibrated(&self) -> bool {
        self.page_error.is_none()
    }

    /// Bit k: key k has no switch fitted.
    pub fn no_switch_mask(&self) -> u128 {
        self.keys
            .iter()
            .enumerate()
            .filter(|(_, k)| k.no_switch())
            .fold(0, |m, (i, _)| m | 1 << i)
    }

    /// Marks `keys` as having no switch, with the fixed calibration `cal` (`no_switch_cal`). All or nothing: unless
    /// `force`, a key whose reading now (`reading(key)`, the filtered one) is not `quiet_at` the fixed rest with
    /// `NO_SWITCH_MARGIN` to spare refuses the whole request (`Err(key)`, the first such key; nothing changes): it
    /// would read pressed, or flicker on its noise. Returns the keys whose calibration changed (bit k).
    pub fn set_no_switch(
        &mut self,
        keys: &[usize],
        cal: KeyCal,
        reading: impl Fn(usize) -> u16,
        force: bool,
    ) -> Result<u128, usize> {
        if !force
            && let Some(&k) = keys
                .iter()
                .find(|&&k| !cal.quiet_at(reading(k), NO_SWITCH_MARGIN))
        {
            return Err(k);
        }
        let mut changed = 0;
        for &k in keys {
            let new = KeyCalibration::NoSwitch(cal);
            if self.keys[k] != new {
                self.keys[k] = new;
                changed |= 1u128 << k;
            }
        }
        Ok(changed)
    }

    /// The keys of `keys` that have no switch go back to learning (`Fallback`), from their reading now (a switch
    /// was fitted: that is its rest); the others are left as they are. Returns the keys changed (bit k).
    pub fn clear_no_switch(&mut self, keys: &[usize], reading: impl Fn(usize) -> u16) -> u128 {
        let mut changed = 0;
        for &k in keys {
            if self.keys[k].no_switch() {
                self.keys[k] = KeyCalibration::Fallback { rest: reading(k) };
                changed |= 1u128 << k;
            }
        }
        changed
    }
}

/// What a calibration run ended early measured of one key (`Calibrator::finish_done`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measured {
    /// The rest level and rest noise only: the key was not pressed far enough in this run.
    Rest { rest: u16, noise: u16 },
    /// A whole entry: the key's press finished (`Calibrator::key_leant`).
    Key(KeyCal),
}

impl Measured {
    /// The calibration one key gets from what was measured, merged with the one it has; `None`: it keeps it.
    ///
    /// - A key whose press finished takes the whole new entry. Its held-down noise is the old one when this run's reads
    ///   0 and the old key was calibrated (0 means "not measured" on the page).
    /// - A calibrated key with only its rest measured takes the new rest and rest noise and keeps its span (an offset
    ///   drift moves rest and bottom together, as rest tracking in `frontend` assumes) and its held-down noise. It
    ///   keeps the old entry when the new rest is noisy (`NOISY_REST_P2P`), moved more than `REST_MOVE_DIV` of the
    ///   span from the stored one (a hand or a magnet near the board during the hands-off step), or the moved bottom
    ///   would leave the ADC range so far that the span is implausible.
    /// - A key still learning (`Fallback`, stored as `AUTO`) or disabled keeps what it has when only its rest was
    ///   measured: the page has no place for a rest without a bottom, and the learner measures its own.
    /// - A key without a switch (`NoSwitch`) keeps its fixed calibration unless its press finished (it was really
    ///   pressed, so a switch is fitted now).
    pub fn merge(self, old: KeyCalibration) -> Option<KeyCalibration> {
        match (self, old) {
            (Self::Key(mut c), old) => {
                if let KeyCalibration::Calibrated(o) = old
                    && c.noise_bottom == 0
                {
                    c.noise_bottom = o.noise_bottom;
                }
                Some(KeyCalibration::Calibrated(c))
            }
            (Self::Rest { rest, noise }, KeyCalibration::Calibrated(o)) => {
                if noise > NOISY_REST_P2P || rest.abs_diff(o.rest) > o.span() / REST_MOVE_DIV {
                    return None;
                }
                let span = i32::from(o.span());
                let bottom = if o.bottom >= o.rest {
                    i32::from(rest) + span
                } else {
                    i32::from(rest) - span
                };
                let c = KeyCal {
                    rest,
                    bottom: bottom.clamp(0, i32::from(ADC_MAX)) as u16,
                    noise,
                    noise_bottom: o.noise_bottom,
                };
                c.plausible().then_some(KeyCalibration::Calibrated(c))
            }
            (
                Self::Rest { .. },
                KeyCalibration::Fallback { .. }
                | KeyCalibration::Disabled
                | KeyCalibration::NoSwitch(_),
            ) => None,
        }
    }
}

/// A partial save keeps a key's stored rest when the new one moved more than the span divided by this (12.5 %, the
/// rest tracking's own limit, `frontend`).
pub const REST_MOVE_DIV: u16 = 8;

/// What `keep_measured` changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kept {
    /// Keys whose rest level is the new one (those with a new bottom included).
    pub rest: u8,
    /// Keys whose bottom is the new one.
    pub bottom: u8,
    /// Bit k: key k's calibration changed.
    pub changed: u128,
}

impl Kept {
    /// The `CalSaveDone` answer's detail: rest count in the high byte, bottom count in the low byte.
    pub const fn detail(&self) -> u16 {
        ((self.rest as u16) << 8) | self.bottom as u16
    }

    /// `(rest, bottom)` from a `CalSaveDone` answer's detail.
    pub const fn counts(detail: u16) -> (u8, u8) {
        ((detail >> 8) as u8, detail as u8)
    }

    pub const fn changed(&self, key: usize) -> bool {
        self.changed & (1 << key) != 0
    }
}

const _: () = assert!(NUM_KEYS <= 128 && NUM_KEYS <= u8::MAX as usize);

/// Merges what a calibration run ended early measured into the calibration in use (`Measured::merge` per key);
/// every key not measured keeps what it has.
pub fn keep_measured(cal: &mut Calibration, measured: &[Measured; NUM_KEYS]) -> Kept {
    let mut kept = Kept {
        rest: 0,
        bottom: 0,
        changed: 0,
    };
    for (i, (k, m)) in cal.keys.iter_mut().zip(measured).enumerate() {
        if let Some(c) = m.merge(*k) {
            *k = c;
            kept.changed |= 1 << i;
            kept.rest += 1;
            if matches!(m, Measured::Key(_)) {
                kept.bottom += 1;
            }
        }
    }
    kept
}

/// Release speed: a spring return is timed from this much travel (thousandths) down to `RELEASE_TO`.
const RELEASE_FROM: u16 = 800;
const RELEASE_TO: u16 = 200;
/// Scans a spring return may take between the two (1 to 12 ms). Slower is a finger easing off and is not counted;
/// faster is no key.
const RELEASE_SCANS: core::ops::RangeInclusive<u8> = 8..=96;

/// The middle of three readings: a single spike does not get through.
fn median(a: u16, b: u16, c: u16) -> u16 {
    a.max(b).min(a.min(b).max(c))
}

/// What the press phase learns about one key's spring return.
#[derive(Clone, Copy, Debug)]
struct Release {
    /// The two readings before this one.
    last: [u16; 2],
    /// Scans since the key left the top of its travel; `u8::MAX`: not timing.
    scans: u8,
    /// The three shortest returns, in scans, shortest first (`u8::MAX`: none).
    best: [u8; 3],
}

impl Release {
    const NONE: Self = Self {
        last: [0; 2],
        scans: u8::MAX,
        best: [u8::MAX; 3],
    };

    fn feed(&mut self, raw: u16, rest: u16, extreme: u16) {
        let m = median(self.last[0], self.last[1], raw);
        self.last = [self.last[1], raw];
        let span = u32::from(extreme.abs_diff(rest));
        if span < u32::from(MIN_SPAN) {
            return;
        }
        let moved = if extreme >= rest {
            m.saturating_sub(rest)
        } else {
            rest.saturating_sub(m)
        };
        let travel = (u32::from(moved) * u32::from(TRAVEL_FULL) / span) as u16;
        if travel >= RELEASE_FROM {
            self.scans = 0;
        } else if self.scans != u8::MAX {
            self.scans += 1;
            if travel <= RELEASE_TO {
                if RELEASE_SCANS.contains(&self.scans) {
                    self.insert(self.scans);
                }
                self.scans = u8::MAX;
            } else if self.scans > *RELEASE_SCANS.end() {
                self.scans = u8::MAX;
            }
        }
    }

    fn insert(&mut self, scans: u8) {
        let mut x = scans;
        for b in &mut self.best {
            if x < *b {
                core::mem::swap(b, &mut x);
            }
        }
    }

    /// Units of travel per ms, from the second fastest return (one odd one does not count); 0: none seen.
    fn speed(self) -> u8 {
        let scans = if self.best[1] == u8::MAX {
            self.best[0]
        } else {
            self.best[1]
        };
        if scans == u8::MAX {
            return 0;
        }
        let units = u32::from(RELEASE_FROM - RELEASE_TO) * (SCAN_HZ / 1000);
        (units / u32::from(scans)).min(255) as u8
    }
}

/// Phase of the calibration procedure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Phase {
    Idle = 0,
    /// Averaging rest readings; keys must be untouched.
    Rest = 1,
    RestDone = 2,
    /// Waiting for every key to be pressed to the bottom once.
    Press = 3,
    /// Page built (and handed to the app to store).
    Done = 4,
}

impl Phase {
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Idle,
            1 => Self::Rest,
            2 => Self::RestDone,
            3 => Self::Press,
            4 => Self::Done,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalError {
    WrongPhase,
    /// Keys never pressed far enough; `first` is the lowest such key index.
    KeysMissing {
        count: usize,
        first: usize,
    },
}

/// The calibration procedure: rest phase (average + noise), then press phase (track the reading farthest from rest).
#[derive(Clone, Debug)]
pub struct Calibrator {
    phase: Phase,
    target: u32,
    count: u32,
    sum: [u32; NUM_KEYS],
    min: [u16; NUM_KEYS],
    max: [u16; NUM_KEYS],
    rest: [u16; NUM_KEYS],
    extreme: [u16; NUM_KEYS],
    release: [Release; NUM_KEYS],
    held: [Held; NUM_KEYS],
}

/// What the press phase learns about one key's held-down noise: the readings that stay near the deepest the key has been,
/// in windows of `HELD_WINDOW` scans. The first window of a lean is the key arriving (a sweep through the band, not
/// noise) and is not counted; the window cut short by the finger leaving is not either.
#[derive(Clone, Copy, Debug)]
struct Held {
    lo: u16,
    hi: u16,
    scans: u32,
    /// Windows completed in this lean.
    windows: u32,
    /// Largest peak-to-peak of a counted window.
    best: u16,
    /// A window was counted: the key was pressed to the bottom and leant on (the whole press, not only a tap).
    leant: bool,
}

impl Held {
    const NONE: Self = Self {
        lo: u16::MAX,
        hi: 0,
        scans: 0,
        windows: 0,
        best: 0,
        leant: false,
    };

    const fn clear_window(&mut self) {
        self.lo = u16::MAX;
        self.hi = 0;
        self.scans = 0;
    }

    fn feed(&mut self, raw: u16, rest: u16, extreme: u16) {
        let span = u32::from(extreme.abs_diff(rest));
        if span < u32::from(MIN_SPAN) {
            return;
        }
        let deeper = if extreme >= rest {
            raw >= rest
        } else {
            raw <= rest
        };
        let moved = u32::from(raw.abs_diff(rest));
        if deeper && moved + span * HELD_BAND_PM / 1000 >= span {
            self.lo = self.lo.min(raw);
            self.hi = self.hi.max(raw);
            self.scans += 1;
            if self.scans >= HELD_WINDOW {
                if self.windows >= 1 {
                    self.best = self.best.max(self.hi - self.lo);
                    self.leant = true;
                }
                self.windows += 1;
                self.clear_window();
            }
        } else {
            self.clear_window();
            self.windows = 0;
        }
    }
}

impl Default for Calibrator {
    fn default() -> Self {
        Self::new()
    }
}

impl Calibrator {
    pub const fn new() -> Self {
        Self {
            phase: Phase::Idle,
            target: 0,
            count: 0,
            sum: [0; NUM_KEYS],
            min: [u16::MAX; NUM_KEYS],
            max: [0; NUM_KEYS],
            rest: [0; NUM_KEYS],
            extreme: [0; NUM_KEYS],
            release: [Release::NONE; NUM_KEYS],
            held: [Held::NONE; NUM_KEYS],
        }
    }

    pub const fn phase(&self) -> Phase {
        self.phase
    }

    pub const fn rest_samples(&self) -> u32 {
        self.count
    }

    pub const fn rest_target(&self) -> u32 {
        self.target
    }

    pub const fn abort(&mut self) {
        *self = Self::new();
    }

    pub fn start_rest(&mut self, samples: u32) {
        *self = Self::new();
        self.phase = Phase::Rest;
        self.target = samples.max(1);
    }

    pub fn start_press(&mut self) -> Result<(), CalError> {
        if self.phase != Phase::RestDone {
            return Err(CalError::WrongPhase);
        }
        self.extreme = self.rest;
        self.release = [Release::NONE; NUM_KEYS];
        self.held = [Held::NONE; NUM_KEYS];
        for (r, &rest) in self.release.iter_mut().zip(&self.rest) {
            r.last = [rest; 2];
        }
        self.phase = Phase::Press;
        Ok(())
    }

    /// Feeds one full scan of raw readings.
    pub fn feed(&mut self, raw: &[u16; NUM_KEYS]) {
        // every scan asks, from the ITCM; the work is for the two phases that measure
        if matches!(self.phase, Phase::Rest | Phase::Press) {
            self.measure(raw);
        }
    }

    #[inline(never)]
    fn measure(&mut self, raw: &[u16; NUM_KEYS]) {
        match self.phase {
            Phase::Rest => {
                for (i, &r) in raw.iter().enumerate() {
                    self.sum[i] += r as u32;
                    self.min[i] = self.min[i].min(r);
                    self.max[i] = self.max[i].max(r);
                }
                self.count += 1;
                if self.count >= self.target {
                    for i in 0..NUM_KEYS {
                        self.rest[i] = ((self.sum[i] + self.count / 2) / self.count) as u16;
                    }
                    self.phase = Phase::RestDone;
                }
            }
            Phase::Press => {
                for (i, &r) in raw.iter().enumerate() {
                    if r.abs_diff(self.rest[i]) > self.extreme[i].abs_diff(self.rest[i]) {
                        self.extreme[i] = r;
                    }
                    self.release[i].feed(r, self.rest[i], self.extreme[i]);
                    self.held[i].feed(r, self.rest[i], self.extreme[i]);
                }
            }
            _ => {}
        }
    }

    /// Rest level and noise of a key (valid from `RestDone` on).
    pub const fn rest_of(&self, key: usize) -> (u16, u16) {
        (self.rest[key], self.max[key].saturating_sub(self.min[key]))
    }

    pub const fn key_done(&self, key: usize) -> bool {
        matches!(self.phase, Phase::Press | Phase::Done)
            && self.extreme[key].abs_diff(self.rest[key]) >= MIN_SPAN
    }

    /// The key's press is finished: pressed far enough (`key_done`) and leant on at the bottom for a counted
    /// held-down window (`HELD_WINDOW` after the one it arrived in), so its bottom and held-down noise are measured.
    pub const fn key_leant(&self, key: usize) -> bool {
        self.key_done(key) && self.held[key].leant
    }

    pub fn keys_done(&self) -> usize {
        (0..NUM_KEYS).filter(|&k| self.key_done(k)).count()
    }

    /// The speed `key`'s spring returned it at, in units of travel per ms, from the presses let go fast so far (and
    /// kept after the page is built, until the next calibration or abort); 0: none, the default applies.
    pub fn release_speed(&self, key: usize) -> u8 {
        self.release[key].speed()
    }

    /// Every key's `release_speed`.
    pub fn release_speeds(&self) -> [u8; NUM_KEYS] {
        core::array::from_fn(|k| self.release_speed(k))
    }

    /// Builds the page once every key has been pressed.
    pub fn finish(&mut self) -> Result<CalPage, CalError> {
        self.build(0)
    }

    /// Builds the page from the keys that registered, the others disabled. Refused (`KeysMissing`) while more than
    /// half are missing: that is not a few dead sensors.
    pub fn finish_partial(&mut self) -> Result<CalPage, CalError> {
        self.build(NUM_KEYS / 2)
    }

    /// `finish` (or `finish_partial`) around the keys without a switch in `cal` (the calibration in use): such a key
    /// that this run did not register is not missing and keeps its no-switch entry; one that was pressed far enough
    /// has a switch now and gets its measured entry like any other key.
    pub fn finish_keeping(
        &mut self,
        cal: &Calibration,
        partial: bool,
    ) -> Result<CalPage, CalError> {
        let skip = cal.no_switch_mask() & !self.done_mask();
        let allowed = if partial { NUM_KEYS / 2 } else { 0 };
        let mut page = self.build_skipping(allowed, skip)?;
        for (i, k) in page.keys.iter_mut().enumerate() {
            if skip & (1 << i) != 0
                && let KeyCalibration::NoSwitch(c) = cal.keys[i]
            {
                *k = c.as_no_switch();
            }
        }
        Ok(page)
    }

    /// Bit k: key k was pressed far enough in this run (`key_done`).
    pub fn done_mask(&self) -> u128 {
        (0..NUM_KEYS)
            .filter(|&k| self.key_done(k))
            .fold(0, |m, k| m | 1 << k)
    }

    /// Ends the run early (a partial save: Cancel or Ctrl-C after the rest phase, `calibrate save`, or keys that never
    /// register) with what it finished: every key's rest level and rest noise once the hands-off rest phase has
    /// finished, and the whole entry of the keys whose press finished (`key_leant`: pressed far enough and leant on at
    /// the bottom). A key only tapped, or still on its way down, gets its rest only. Refused (`WrongPhase`) before the
    /// rest phase has finished: nothing is measured then. `keep_measured` merges the result into the calibration in use.
    pub fn finish_done(&mut self) -> Result<[Measured; NUM_KEYS], CalError> {
        if !matches!(self.phase, Phase::RestDone | Phase::Press) {
            return Err(CalError::WrongPhase);
        }
        let keys = core::array::from_fn(|i| {
            let (rest, noise) = self.rest_of(i);
            if self.key_leant(i) {
                Measured::Key(KeyCal {
                    rest,
                    bottom: self.extreme[i],
                    noise,
                    noise_bottom: self.held[i].best,
                })
            } else {
                Measured::Rest { rest, noise }
            }
        });
        self.phase = Phase::Done;
        Ok(keys)
    }

    fn build(&mut self, allowed_missing: usize) -> Result<CalPage, CalError> {
        self.build_skipping(allowed_missing, 0)
    }

    /// `build`; the keys in `skip` (bit k) do not count as missing (their entry is disabled here, for the caller to
    /// replace).
    fn build_skipping(&mut self, allowed_missing: usize, skip: u128) -> Result<CalPage, CalError> {
        if self.phase != Phase::Press {
            return Err(CalError::WrongPhase);
        }
        let missing = (0..NUM_KEYS).filter(|&k| !self.key_done(k) && skip & (1 << k) == 0);
        if let Some(first) = missing.clone().next() {
            let count = missing.count();
            if count > allowed_missing {
                return Err(CalError::KeysMissing { count, first });
            }
        }
        let mut keys = [KeyCal::default(); NUM_KEYS];
        for (i, k) in keys.iter_mut().enumerate() {
            if !self.key_done(i) {
                *k = KeyCal::DISABLED;
                continue;
            }
            let (rest, noise) = self.rest_of(i);
            let h = self.held[i];
            *k = KeyCal {
                rest,
                bottom: self.extreme[i],
                noise,
                noise_bottom: h.best,
            };
        }
        self.phase = Phase::Done;
        Ok(CalPage { keys, radio: false })
    }
}
