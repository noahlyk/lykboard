//! Per-key calibration: the math, the calibration procedure and the flash page format.
//!
//! A key's calibration is its rest reading and its bottom-out reading (raw 12-bit ADC codes). The Hall output may
//! rise or fall with travel depending on magnet polarity, so both directions are handled. The page also stores the
//! rest noise (peak to peak) so `calib status` can show it later.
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
//! | 16 + 6 i          | 6    | key i: rest u16, bottom u16, noise u16                   |
//! | 16 + 6 n          | 4    | CRC-32 of everything before it                           |
//!
//! A key that never registered during calibration (a dead or unsoldered sensor) is stored as `KeyCal::DISABLED`
//! (rest and bottom 0xFFFF) and never types.
//!
//! Anything wrong (erased, other version, other key table, CRC, an implausible key) rejects the whole page and the
//! firmware falls back to `Calibration::fallback`, which still types (with a guessed span) so the board is usable
//! for running the calibration tool.

use crate::crc::Crc32;
use crate::keytable::{NUM_KEYS, TABLE_HASH};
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
/// Span assumed for uncalibrated keys, in LSB either direction from rest. A guess, only for typing well enough to run
/// the calibration.
pub const FALLBACK_SPAN: u16 = 400;

pub const PAGE_MAGIC: u32 = u32::from_le_bytes(*b"STCB");
pub const PAGE_VERSION: u16 = 1;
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
    /// Rest noise, peak to peak, LSB.
    pub noise: u16,
}

impl KeyCal {
    /// The page entry of a key without a working sensor.
    pub const DISABLED: Self = Self {
        rest: u16::MAX,
        bottom: u16::MAX,
        noise: 0,
    };

    pub const fn disabled(&self) -> bool {
        self.rest == u16::MAX && self.bottom == u16::MAX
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

    pub const fn plausible(&self) -> bool {
        self.rest <= ADC_MAX && self.bottom <= ADC_MAX && self.span() >= MIN_SPAN
    }
}

/// Calibration in use for one key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyCalibration {
    Calibrated(KeyCal),
    /// No valid page: rest measured at power-up, direction unknown, span guessed.
    Fallback {
        rest: u16,
    },
    /// No working sensor found at calibration: the key never types.
    Disabled,
}

impl KeyCalibration {
    pub fn distance(&self, raw: u16) -> u16 {
        match self {
            Self::Calibrated(c) => c.distance(raw),
            Self::Fallback { rest } => {
                let moved = raw.abs_diff(*rest) as u32;
                ((moved * TRAVEL_FULL as u32) / FALLBACK_SPAN as u32).min(TRAVEL_FULL as u32) as u16
            }
            Self::Disabled => 0,
        }
    }

    pub const fn rest(&self) -> u16 {
        match self {
            Self::Calibrated(c) => c.rest,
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
            b[o + 4..o + 6].copy_from_slice(&k.noise.to_le_bytes());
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
        if u16_at(4) != PAGE_VERSION {
            return Err(PageError::BadVersion(u16_at(4)));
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
                noise: u16_at(o + 4),
            };
            if !k.plausible() && !k.disabled() {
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
    pub fn from_page(p: &CalPage) -> Self {
        let mut keys = [KeyCalibration::Fallback { rest: 0 }; NUM_KEYS];
        for (k, c) in keys.iter_mut().zip(p.keys.iter()) {
            *k = if c.disabled() {
                KeyCalibration::Disabled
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

    /// Fallback from the rest readings taken at power-up.
    pub fn fallback(rest: &[u16; NUM_KEYS], why: PageError) -> Self {
        let mut keys = [KeyCalibration::Fallback { rest: 0 }; NUM_KEYS];
        for (k, r) in keys.iter_mut().zip(rest.iter()) {
            *k = KeyCalibration::Fallback { rest: *r };
        }
        Self {
            keys,
            radio: false,
            page_error: Some(why),
        }
    }

    /// Stored page if valid, otherwise the fallback.
    pub fn load(page_bytes: &[u8], boot_rest: &[u16; NUM_KEYS]) -> Self {
        match CalPage::deserialize(page_bytes) {
            Ok(p) => Self::from_page(&p),
            Err(e) => Self::fallback(boot_rest, e),
        }
    }

    pub const fn is_calibrated(&self) -> bool {
        self.page_error.is_none()
    }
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
        for (r, &rest) in self.release.iter_mut().zip(&self.rest) {
            r.last = [rest; 2];
        }
        self.phase = Phase::Press;
        Ok(())
    }

    /// Feeds one full scan of raw readings.
    pub fn feed(&mut self, raw: &[u16; NUM_KEYS]) {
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

    fn build(&mut self, allowed_missing: usize) -> Result<CalPage, CalError> {
        if self.phase != Phase::Press {
            return Err(CalError::WrongPhase);
        }
        let missing = (0..NUM_KEYS).filter(|&k| !self.key_done(k));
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
            *k = KeyCal {
                rest,
                bottom: self.extreme[i],
                noise,
            };
        }
        self.phase = Phase::Done;
        Ok(CalPage { keys, radio: false })
    }
}
