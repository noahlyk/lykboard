//! Sensitivity profiles: per-key rapid trigger parameters and SOCD pairs, in `NUM_SLOTS` slots, plus the flash page
//! that stores them.
//!
//! Travel is in thousandths of the calibrated travel, as in `settings` (the real switch travel is not measured).
//!
//! A key has one release threshold, stored as `release_point` (where a key without rapid trigger releases, and where
//! a rapid trigger key leaves its zone). "Release hysteresis" is the same quantity seen from the actuation point:
//! `actuation - release_point` (`RtConfig::release_hysteresis`). The wire and the page carry `release_point`; the
//! host tool offers both spellings.
//!
//! Page layout (little endian), `PAGE_BYTES` long, padded with 0xFF to the 16-byte flash row:
//!
//! | offset            | size  | field                                                         |
//! |-------------------|-------|---------------------------------------------------------------|
//! | 0                 | 4     | magic `"STPF"`                                                |
//! | 4                 | 2     | version (`PAGE_VERSION`)                                      |
//! | 6                 | 2     | key count                                                     |
//! | 8                 | 4     | key table hash (`keytable::TABLE_HASH`)                       |
//! | 12                | 1     | slot count                                                    |
//! | 13                | 1     | boot slot (the slot that was active when the page was saved)  |
//! | 14                | 2     | reserved, 0                                                   |
//! | 16 + s * SLOT_LEN | ...   | slot s: `NUM_KEYS` x `KEY_PARAMS_LEN`, `MAX_SOCD_PAIRS` x `SOCD_PAIR_LEN`, `EXTRAS_LEN` (WASD mode, depth binds), `STROKE_LEN` (depth-aware stroke settings and the Plover HID mode, version 3 and later) |
//! | `PAGE_CRC_OFFSET` | 4     | CRC-32 of everything before it                                |
//! | `PAGE_LEN`        | 12    | padding: 0xFF, or the gaming slot's tuning marks (`KeyParams::tune`): a bit a key (10 bytes) and the low half of its CRC-32. A firmware from before them does not read past the CRC: it loads the page as ever and its next save drops them |
//!
//! Extras byte 0 carries the WASD mode in bits 0-3 and the stick SOCD in bits 4-6 (`stick::StickSocd`; 0 = `auto` in
//! every page written before it): same layout and version, a page saved before loads unchanged.
//!
//! A version 2 page (no stroke settings, `SLOT_LEN_V2` per slot) still loads: its slots get the stroke settings off, and
//! the next save writes the current version. So does a page of version 3, 4 or 5 (version 6 added the Plover HID mode: older pages load with it off). A page older than version 5 stored
//! slot 3 as the removed `practice` profile (typing's numbers): it loads with slot 3 replaced by the `raw` defaults
//! (`Profile::default_for_slot(3)`), everything else as saved.
//!
//! Anything wrong (erased, other version, other key table or key count, CRC, a value that does not validate)
//! rejects the whole page and the firmware boots into the typing defaults.

use crate::crc::Crc32;
use crate::extras::{EXTRAS_LEN, Extras};
use crate::keytable::{NUM_KEYS, TABLE_HASH};
use crate::rt::RtConfig;
use crate::settings::{RT, TRAVEL_FULL};
use crate::socd::{MAX_SOCD_PAIRS, SocdMode, SocdPair, pairs_consistent};
use crate::strokecfg::{DepthStrokeCfg, STROKE_LEN};

pub const NUM_SLOTS: usize = 4;
/// Slot names (fixed; the host tool shows them).
pub const SLOT_NAMES: [&str; NUM_SLOTS] = ["gaming", "typing", "steno", "raw"];
/// The gaming profile's slot: the only one whose WASD mode runs.
///
/// Analog or Rocket League; Fn+G changes it from any profile (`Engine::cycle_wasd`). Every other slot's WASD keys
/// type, whatever its stored mode says.
pub const GAMING_SLOT: usize = 0;
/// The raw profile's slot.
pub const RAW_SLOT: usize = 3;
/// The typing slot: its keymap and key settings also run in the steno slot while a window takes typed text.
pub const TYPING_SLOT: usize = 1;
/// The steno slot (rapid trigger stays off there in `auto` mode).
pub const STENO_SLOT: usize = 2;
/// Slot the board boots into when nothing valid is stored.
pub const DEFAULT_BOOT_SLOT: usize = 1;

pub const KEY_PARAMS_LEN: usize = 13;
pub const SOCD_PAIR_LEN: usize = 6;
/// A slot in a version 2 page: no stroke settings.
pub const SLOT_LEN_V2: usize =
    NUM_KEYS * KEY_PARAMS_LEN + MAX_SOCD_PAIRS * SOCD_PAIR_LEN + EXTRAS_LEN;
pub const SLOT_LEN: usize = SLOT_LEN_V2 + STROKE_LEN;

pub const PAGE_MAGIC: u32 = u32::from_le_bytes(*b"STPF");
/// 2: every slot carries `Extras` (analog WASD, depth binds). Version 1 pages (never written on a real board) are refused.
///
/// 4: every slot also carries the depth-stroke settings (enabled, slow press, settle, reach); versions 2 and 3 are read with those off.
///
/// 5: same layout; slot 3 is `raw` (it was `practice`). Older pages load with slot 3 reset to the raw defaults.
///
/// 6: same layout; byte 1 of every slot's stroke parameters is the Plover HID mode (`plover::Mode`). Older pages load
/// with it off (their byte 1 is 0).
pub const PAGE_VERSION: u16 = 7;
/// The last version before crack assist (same layout, stroke parameter bytes 2.. always 0).
pub const PAGE_VERSION_V6: u16 = 6;
/// The last version before Plover HID (same layout as 6, byte 1 of the stroke parameters always 0).
pub const PAGE_VERSION_V5: u16 = 5;
/// The last version with a `practice` slot 3 (same layout as 5).
pub const PAGE_VERSION_V4: u16 = 4;
/// Version 3 carried the first depth-stroke settings (a dial and a grouping window, since removed): same layout, read
/// with the feature off and only the per-key reach kept.
pub const PAGE_VERSION_V3: u16 = 3;
/// The version before the depth-stroke settings.
pub const PAGE_VERSION_V2: u16 = 2;
pub const HEADER_LEN: usize = 16;
pub const PAGE_CRC_OFFSET: usize = HEADER_LEN + NUM_SLOTS * SLOT_LEN;
pub const PAGE_LEN: usize = PAGE_CRC_OFFSET + 4;
const PAGE_CRC_OFFSET_V2: usize = HEADER_LEN + NUM_SLOTS * SLOT_LEN_V2;
const PAGE_LEN_V2: usize = PAGE_CRC_OFFSET_V2 + 4;
/// `PAGE_LEN` rounded up to the 16-byte flash programming row.
pub const PAGE_BYTES: usize = PAGE_LEN.div_ceil(16) * 16;

/// Bits of the field mask in `SetKeyParams` and `KeyParams::merge`.
pub mod field {
    pub const ACTUATION: u8 = 1 << 0;
    pub const RELEASE_POINT: u8 = 1 << 1;
    pub const RAPID_TRIGGER: u8 = 1 << 2;
    pub const RT_PRESS: u8 = 1 << 3;
    pub const RT_RELEASE: u8 = 1 << 4;
    pub const TOP_DEADZONE: u8 = 1 << 5;
    pub const BOTTOM_DEADZONE: u8 = 1 << 6;
    /// Every value. `TUNE` is not one: writing a key's numbers leaves its mark alone.
    pub const ALL: u8 = 0x7F;
    /// `KeyParams::tune`.
    pub const TUNE: u8 = 1 << 7;
}

const FLAG_RAPID_TRIGGER: u8 = 1 << 0;
/// Rapid trigger follows the key's binding (`rtauto`). Always stored together with `FLAG_RAPID_TRIGGER` by this
/// firmware; a stored page or request with only this bit is read the same.
const FLAG_RT_AUTO: u8 = 1 << 1;
/// `KeyParams::tune`, on the wire only: on the page it would make a firmware from before it refuse every profile. The
/// page has the marks behind its CRC (`marks_bytes`).
const FLAG_TUNE: u8 = 1 << 2;

/// Rapid trigger mode of one key, as the host sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RtMode {
    Off,
    On,
    /// On for keys whose binding is a plain tap key, off for hold / toggle keys (`rtauto::classify`); always off
    /// in the steno slot.
    Auto,
}

impl RtMode {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Auto => "auto",
        }
    }
}

/// Why a profile, a parameter set or a page was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileError {
    /// Slot index at or beyond `NUM_SLOTS`.
    BadSlot,
    /// Key index at or beyond `NUM_KEYS`, or an empty/out-of-range key selection.
    BadKey(usize),
    /// A key's parameters do not validate (carries the `RtConfig::validate` reason).
    BadParams(usize, &'static str),
    /// SOCD pair index at or beyond `MAX_SOCD_PAIRS`.
    BadPair,
    /// A SOCD pair is invalid, or a key is in two active pairs.
    BadSocd,
    /// WASD keys or a depth bind do not validate (carries the reason).
    BadExtras(&'static str),
}

/// Rapid trigger parameters of one key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyParams {
    pub actuation: u16,
    pub release_point: u16,
    /// Rapid trigger is allowed on this key. With `rt_auto` it is always true (the mode is auto, see `mode`).
    pub rapid_trigger: bool,
    /// Auto mode: the engine enables rapid trigger per key from the key's binding (`rtauto`).
    pub rt_auto: bool,
    /// Gaming slot only: the key runs on thresholds worked out from its own noise (`gametune`) where those are lower.
    /// The numbers here stay as they are.
    pub tune: bool,
    pub rt_press: u16,
    pub rt_release: u16,
    pub top_deadzone: u16,
    pub bottom_deadzone: u16,
}

impl KeyParams {
    pub const fn mode(&self) -> RtMode {
        if self.rt_auto {
            RtMode::Auto
        } else if self.rapid_trigger {
            RtMode::On
        } else {
            RtMode::Off
        }
    }

    #[must_use]
    pub const fn with_mode(mut self, m: RtMode) -> Self {
        self.rapid_trigger = !matches!(m, RtMode::Off);
        self.rt_auto = matches!(m, RtMode::Auto);
        self
    }

    /// Today's static settings (`settings::RT`).
    pub const fn from_rt(rt: &RtConfig) -> Self {
        Self {
            actuation: rt.actuation,
            release_point: rt.actuation - rt.release_hysteresis,
            rapid_trigger: rt.rapid_trigger,
            rt_auto: false,
            tune: false,
            rt_press: rt.rt_press_sensitivity,
            rt_release: rt.rt_release_sensitivity,
            top_deadzone: rt.top_deadzone,
            bottom_deadzone: rt.bottom_deadzone,
        }
    }

    /// `actuation - release_point` (0 if the release point is not below the actuation point, which does not
    /// validate).
    pub const fn release_hysteresis(&self) -> u16 {
        self.actuation.saturating_sub(self.release_point)
    }

    /// The configuration the rapid trigger state machine runs on. Call `validate` first.
    pub const fn to_rt(&self) -> RtConfig {
        RtConfig {
            actuation: self.actuation,
            release_hysteresis: self.release_hysteresis(),
            rapid_trigger: self.rapid_trigger,
            rt_press_sensitivity: self.rt_press,
            rt_release_sensitivity: self.rt_release,
            continuous: false,
            top_deadzone: self.top_deadzone,
            bottom_deadzone: self.bottom_deadzone,
        }
    }

    pub const fn validate(&self) -> Result<(), &'static str> {
        if self.release_point >= self.actuation {
            return Err("release point must lie below the actuation point");
        }
        self.to_rt().validate()
    }

    /// Takes the fields selected by `mask` (see `field`) from `from`.
    #[must_use]
    pub const fn merge(&self, mask: u8, from: &Self) -> Self {
        let mut k = *self;
        if mask & field::ACTUATION != 0 {
            k.actuation = from.actuation;
        }
        if mask & field::RELEASE_POINT != 0 {
            k.release_point = from.release_point;
        }
        if mask & field::RAPID_TRIGGER != 0 {
            k.rapid_trigger = from.rapid_trigger;
            k.rt_auto = from.rt_auto;
        }
        if mask & field::RT_PRESS != 0 {
            k.rt_press = from.rt_press;
        }
        if mask & field::RT_RELEASE != 0 {
            k.rt_release = from.rt_release;
        }
        if mask & field::TOP_DEADZONE != 0 {
            k.top_deadzone = from.top_deadzone;
        }
        if mask & field::BOTTOM_DEADZONE != 0 {
            k.bottom_deadzone = from.bottom_deadzone;
        }
        if mask & field::TUNE != 0 {
            k.tune = from.tune;
        }
        k
    }

    pub fn encode(&self) -> [u8; KEY_PARAMS_LEN] {
        let mut b = [0u8; KEY_PARAMS_LEN];
        b[0..2].copy_from_slice(&self.actuation.to_le_bytes());
        b[2..4].copy_from_slice(&self.release_point.to_le_bytes());
        b[4..6].copy_from_slice(&self.rt_press.to_le_bytes());
        b[6..8].copy_from_slice(&self.rt_release.to_le_bytes());
        b[8..10].copy_from_slice(&self.top_deadzone.to_le_bytes());
        b[10..12].copy_from_slice(&self.bottom_deadzone.to_le_bytes());
        b[12] = (u8::from(self.rapid_trigger || self.rt_auto) * FLAG_RAPID_TRIGGER)
            | (u8::from(self.rt_auto) * FLAG_RT_AUTO)
            | (u8::from(self.tune) * FLAG_TUNE);
        b
    }

    /// Structural decode only (length, reserved flag bits); values are checked by `validate`.
    pub fn decode(b: &[u8]) -> Option<Self> {
        let b = b.get(..KEY_PARAMS_LEN)?;
        let u16_at = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
        let flags = b[12];
        if flags & !(FLAG_RAPID_TRIGGER | FLAG_RT_AUTO | FLAG_TUNE) != 0 {
            return None;
        }
        Some(Self {
            actuation: u16_at(0),
            release_point: u16_at(2),
            rt_press: u16_at(4),
            rt_release: u16_at(6),
            top_deadzone: u16_at(8),
            bottom_deadzone: u16_at(10),
            rapid_trigger: flags & (FLAG_RAPID_TRIGGER | FLAG_RT_AUTO) != 0,
            rt_auto: flags & FLAG_RT_AUTO != 0,
            tune: flags & FLAG_TUNE != 0,
        })
    }

    /// Shallow actuation with rapid trigger: 12 % actuation, 4 % release hysteresis, 4 % / 4 % sensitivity, 3 % dead
    /// zones. A starting point to tune, like everything in `settings`.
    pub const fn gaming() -> Self {
        Self {
            actuation: 120,
            release_point: 80,
            rapid_trigger: true,
            rt_auto: true,
            tune: false,
            rt_press: 40,
            rt_release: 40,
            top_deadzone: 30,
            bottom_deadzone: 30,
        }
    }

    /// Today's static defaults (`settings::RT`).
    pub const fn typing() -> Self {
        Self::from_rt(&RT).with_mode(RtMode::Auto)
    }

    /// Rapid trigger off, actuation at 90 % of travel, fixed release at 85 %, a little above bottom-out: a key
    /// releases at that one point, not wherever a finger starts to lift, so the keys of a chord do not flutter.
    pub const fn steno() -> Self {
        Self {
            actuation: 900,
            release_point: 850,
            rapid_trigger: false,
            rt_auto: false,
            tune: false,
            rt_press: 60,
            rt_release: 60,
            top_deadzone: 40,
            bottom_deadzone: 40,
        }
    }
}

impl KeyParams {
    /// The raw profile: a little less sensitive than typing (actuation 50 %, release 45 %) but still rapid trigger,
    /// 10 % / 10 %, the same dead zones as typing.
    pub const fn raw() -> Self {
        Self {
            actuation: 500,
            release_point: 450,
            rapid_trigger: true,
            rt_auto: true,
            tune: false,
            rt_press: 100,
            rt_release: 100,
            top_deadzone: 40,
            bottom_deadzone: 40,
        }
    }
}

/// One slot: parameters for every key, plus the SOCD pairs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Profile {
    pub keys: [KeyParams; NUM_KEYS],
    pub socd: [SocdPair; MAX_SOCD_PAIRS],
    /// Analog WASD and depth binds.
    pub extras: Extras,
    /// Depth-aware stroke detection (the steno slot uses it).
    pub stroke: DepthStrokeCfg,
}

impl Profile {
    /// Every key the same, SOCD off.
    pub const fn uniform(k: KeyParams) -> Self {
        Self {
            keys: [k; NUM_KEYS],
            socd: [SocdPair {
                key_a: 0,
                key_b: 0,
                mode: SocdMode::Off,
                hysteresis: 0,
            }; MAX_SOCD_PAIRS],
            extras: Extras::new(),
            stroke: DepthStrokeCfg::OFF,
        }
    }

    /// The named default of a slot: gaming, typing, steno, raw. Slots beyond `NUM_SLOTS` get typing.
    pub const fn default_for_slot(slot: usize) -> Self {
        Self::uniform(match slot {
            0 => KeyParams::gaming(),
            2 => KeyParams::steno(),
            3 => KeyParams::raw(),
            _ => KeyParams::typing(),
        })
    }

    /// Applies `params` (the fields in `mask`) to the listed keys. All or nothing: nothing changes if a key index is
    /// out of range or any resulting key does not validate. Returns the number of keys changed.
    pub fn set_keys(
        &mut self,
        keys: &[usize],
        mask: u8,
        params: &KeyParams,
    ) -> Result<usize, ProfileError> {
        if keys.is_empty() {
            return Err(ProfileError::BadKey(0));
        }
        for &k in keys {
            if k >= NUM_KEYS {
                return Err(ProfileError::BadKey(k));
            }
            self.keys[k]
                .merge(mask, params)
                .validate()
                .map_err(|e| ProfileError::BadParams(k, e))?;
        }
        for &k in keys {
            self.keys[k] = self.keys[k].merge(mask, params);
        }
        Ok(keys.len())
    }

    /// Group helper: every key.
    pub fn set_all_keys(&mut self, mask: u8, params: &KeyParams) -> Result<usize, ProfileError> {
        let all: [usize; NUM_KEYS] = core::array::from_fn(|i| i);
        self.set_keys(&all, mask, params)
    }

    /// Sets pair `index`. Refused if the pair is invalid or would put a key in two active pairs.
    pub fn set_pair(&mut self, index: usize, pair: SocdPair) -> Result<(), ProfileError> {
        if index >= MAX_SOCD_PAIRS {
            return Err(ProfileError::BadPair);
        }
        let mut trial = self.socd;
        trial[index] = pair;
        if !pairs_consistent(&trial) {
            return Err(ProfileError::BadSocd);
        }
        self.socd = trial;
        Ok(())
    }

    pub fn validate(&self) -> Result<(), ProfileError> {
        for (i, k) in self.keys.iter().enumerate() {
            k.validate().map_err(|e| ProfileError::BadParams(i, e))?;
        }
        self.extras.validate().map_err(ProfileError::BadExtras)?;
        self.stroke.validate().map_err(ProfileError::BadExtras)?;
        if pairs_consistent(&self.socd) {
            Ok(())
        } else {
            Err(ProfileError::BadSocd)
        }
    }
}

/// Bytes of the padding that hold the marks; the check is behind them.
const MARKS_LEN: usize = NUM_KEYS.div_ceil(8);
const SPARE: usize = PAGE_BYTES - PAGE_LEN;

/// The gaming slot's `KeyParams::tune` marks as the page's padding holds them: a bit a key (bit k of the bitmap, the
/// bits past the last key 0) and the low 16 bits of its CRC-32. No mark: all 0xFF, the padding of a page without them.
fn marks_bytes(keys: &[KeyParams; NUM_KEYS]) -> [u8; SPARE] {
    let mut b = [0xFF; SPARE];
    if keys.iter().all(|k| !k.tune) {
        return b;
    }
    b[..MARKS_LEN].fill(0);
    for (i, k) in keys.iter().enumerate() {
        b[i / 8] |= u8::from(k.tune) << (i % 8);
    }
    let check = marks_check(&b);
    b[MARKS_LEN..MARKS_LEN + 2].copy_from_slice(&check);
    b
}

fn marks_check(b: &[u8]) -> [u8; 2] {
    let mut crc = Crc32::new();
    crc.update(&b[..MARKS_LEN]);
    let c = crc.finish().to_le_bytes();
    [c[0], c[1]]
}

/// Sets the marks from the padding; anything but a bitmap with its check is no marks.
fn read_marks(b: &[u8], keys: &mut [KeyParams; NUM_KEYS]) {
    if b[MARKS_LEN..MARKS_LEN + 2] != marks_check(b) || b[NUM_KEYS / 8] >> (NUM_KEYS % 8) != 0 {
        return;
    }
    for (i, k) in keys.iter_mut().enumerate() {
        k.tune = b[i / 8] >> (i % 8) & 1 != 0;
    }
}

const _: () = assert!(SPARE >= MARKS_LEN + 2 && !NUM_KEYS.is_multiple_of(8));

/// All slots and the one to boot into: the contents of the flash page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileSet {
    pub slots: [Profile; NUM_SLOTS],
    pub boot_slot: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageError {
    TooShort,
    /// All 0xFF: never saved.
    Erased,
    BadMagic,
    BadVersion(u16),
    KeyCount(u16),
    SlotCount(u8),
    /// Written for another mux mapping (board revision).
    TableMismatch,
    BadCrc,
    /// A stored value that does not validate (slot index).
    BadContent(usize),
}

impl Default for ProfileSet {
    fn default() -> Self {
        Self::defaults()
    }
}

impl ProfileSet {
    pub const fn defaults() -> Self {
        Self {
            slots: [
                Profile::default_for_slot(0),
                Profile::default_for_slot(1),
                Profile::default_for_slot(2),
                Profile::default_for_slot(3),
            ],
            boot_slot: DEFAULT_BOOT_SLOT as u8,
        }
    }

    pub fn serialize(&self) -> [u8; PAGE_BYTES] {
        let mut b = [0xFFu8; PAGE_BYTES];
        b[0..4].copy_from_slice(&PAGE_MAGIC.to_le_bytes());
        b[4..6].copy_from_slice(&PAGE_VERSION.to_le_bytes());
        b[6..8].copy_from_slice(&(NUM_KEYS as u16).to_le_bytes());
        b[8..12].copy_from_slice(&TABLE_HASH.to_le_bytes());
        b[12] = NUM_SLOTS as u8;
        b[13] = self.boot_slot;
        b[14..16].copy_from_slice(&0u16.to_le_bytes());
        for (s, slot) in self.slots.iter().enumerate() {
            let mut o = HEADER_LEN + s * SLOT_LEN;
            for k in &slot.keys {
                b[o..o + KEY_PARAMS_LEN].copy_from_slice(&k.encode());
                b[o + KEY_PARAMS_LEN - 1] &= !FLAG_TUNE;
                o += KEY_PARAMS_LEN;
            }
            for p in &slot.socd {
                b[o] = p.key_a;
                b[o + 1] = p.key_b;
                b[o + 2] = p.mode as u8;
                b[o + 3] = 0;
                b[o + 4..o + 6].copy_from_slice(&p.hysteresis.to_le_bytes());
                o += SOCD_PAIR_LEN;
            }
            b[o..o + EXTRAS_LEN].copy_from_slice(&slot.extras.encode());
            o += EXTRAS_LEN;
            b[o..o + STROKE_LEN].copy_from_slice(&slot.stroke.encode());
        }
        let mut crc = Crc32::new();
        crc.update(&b[..PAGE_CRC_OFFSET]);
        b[PAGE_CRC_OFFSET..PAGE_LEN].copy_from_slice(&crc.finish().to_le_bytes());
        b[PAGE_LEN..].copy_from_slice(&marks_bytes(&self.slots[GAMING_SLOT].keys));
        b
    }

    pub fn deserialize(b: &[u8]) -> Result<Self, PageError> {
        // Version 2 (before the stroke settings) is read with them off; anything else must be the current version.
        let version = b.get(4..6).map_or(0, |v| u16::from_le_bytes([v[0], v[1]]));
        let (slot_len, crc_at, page_len) = match Some(version) {
            Some(PAGE_VERSION_V2) => (SLOT_LEN_V2, PAGE_CRC_OFFSET_V2, PAGE_LEN_V2),
            _ => (SLOT_LEN, PAGE_CRC_OFFSET, PAGE_LEN),
        };
        if b.len() < page_len {
            return Err(PageError::TooShort);
        }
        if b[..page_len].iter().all(|&x| x == 0xFF) {
            return Err(PageError::Erased);
        }
        let u16_at = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
        let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        if u32_at(0) != PAGE_MAGIC {
            return Err(PageError::BadMagic);
        }
        if ![
            PAGE_VERSION,
            PAGE_VERSION_V6,
            PAGE_VERSION_V5,
            PAGE_VERSION_V4,
            PAGE_VERSION_V3,
            PAGE_VERSION_V2,
        ]
        .contains(&u16_at(4))
        {
            return Err(PageError::BadVersion(u16_at(4)));
        }
        if u16_at(6) as usize != NUM_KEYS {
            return Err(PageError::KeyCount(u16_at(6)));
        }
        if b[12] as usize != NUM_SLOTS {
            return Err(PageError::SlotCount(b[12]));
        }
        let mut crc = Crc32::new();
        crc.update(&b[..crc_at]);
        if crc.finish() != u32_at(crc_at) {
            return Err(PageError::BadCrc);
        }
        if u32_at(8) != TABLE_HASH {
            return Err(PageError::TableMismatch);
        }
        let boot_slot = b[13];
        if boot_slot as usize >= NUM_SLOTS || u16_at(14) != 0 {
            return Err(PageError::BadContent(boot_slot as usize));
        }
        let mut set = Self::defaults();
        set.boot_slot = boot_slot;
        for (s, slot) in set.slots.iter_mut().enumerate() {
            let mut o = HEADER_LEN + s * slot_len;
            for k in &mut slot.keys {
                *k = KeyParams::decode(&b[o..])
                    .filter(|k| !k.tune)
                    .ok_or(PageError::BadContent(s))?;
                o += KEY_PARAMS_LEN;
            }
            for p in &mut slot.socd {
                *p = SocdPair {
                    key_a: b[o],
                    key_b: b[o + 1],
                    mode: SocdMode::from_u8(b[o + 2]).ok_or(PageError::BadContent(s))?,
                    hysteresis: u16_at(o + 4),
                };
                if b[o + 3] != 0 {
                    return Err(PageError::BadContent(s));
                }
                o += SOCD_PAIR_LEN;
            }
            slot.extras = Extras::decode(&b[o..]).ok_or(PageError::BadContent(s))?;
            o += EXTRAS_LEN;
            if version == PAGE_VERSION {
                slot.stroke = DepthStrokeCfg::decode(&b[o..]).ok_or(PageError::BadContent(s))?;
            } else if version == PAGE_VERSION_V6 {
                slot.stroke = DepthStrokeCfg::decode_v6(&b[o..]).ok_or(PageError::BadContent(s))?;
            } else if version == PAGE_VERSION_V5 || version == PAGE_VERSION_V4 {
                slot.stroke = DepthStrokeCfg::decode_v5(&b[o..]).ok_or(PageError::BadContent(s))?;
            } else if version == PAGE_VERSION_V3 {
                slot.stroke = DepthStrokeCfg::decode_v3(&b[o..]).ok_or(PageError::BadContent(s))?;
            }
            slot.validate().map_err(|_| PageError::BadContent(s))?;
        }
        if version < PAGE_VERSION_V5 {
            // slot 3 was `practice` (typing's numbers): it is `raw` now
            set.slots[RAW_SLOT] = Profile::default_for_slot(RAW_SLOT);
        }
        if version == PAGE_VERSION
            && let Some(spare) = b.get(PAGE_LEN..PAGE_BYTES)
        {
            read_marks(spare, &mut set.slots[GAMING_SLOT].keys);
        }
        Ok(set)
    }

    /// The page to write for "save slot `slot`": `base` (what is stored now, or the defaults if nothing valid is)
    /// with slot `slot` replaced by `profile`, booting into `boot_slot`.
    pub fn saved(
        mut base: Self,
        slot: usize,
        profile: &Profile,
        boot_slot: usize,
    ) -> Result<Self, ProfileError> {
        if slot >= NUM_SLOTS || boot_slot >= NUM_SLOTS {
            return Err(ProfileError::BadSlot);
        }
        profile.validate()?;
        base.slots[slot] = *profile;
        base.boot_slot = boot_slot as u8;
        Ok(base)
    }
}

/// Wire code for why the stored page is not in use (0 = loaded from flash).
pub const fn page_error_code(e: Option<PageError>) -> u8 {
    match e {
        None => 0,
        Some(PageError::TooShort) => 1,
        Some(PageError::Erased) => 2,
        Some(PageError::BadMagic) => 3,
        Some(PageError::BadVersion(_)) => 4,
        Some(PageError::KeyCount(_)) => 5,
        Some(PageError::SlotCount(_)) => 6,
        Some(PageError::TableMismatch) => 7,
        Some(PageError::BadCrc) => 8,
        Some(PageError::BadContent(_)) => 9,
    }
}

pub const fn page_error_text(code: u8) -> &'static str {
    match code {
        0 => "profiles loaded from flash",
        1 => "profile page too short (defaults in use)",
        2 => "no profiles saved (defaults in use)",
        3 => "profile page has a bad magic number (defaults in use)",
        4 => "profile page from another firmware version (defaults in use)",
        5 => "profile page for another key count (defaults in use)",
        6 => "profile page for another slot count (defaults in use)",
        7 => "profile page for another mux mapping (defaults in use)",
        8 => "profile page CRC mismatch (defaults in use)",
        9 => "profile page has an invalid value (defaults in use)",
        _ => "unknown",
    }
}

const _: () = {
    assert!(DEFAULT_BOOT_SLOT < NUM_SLOTS);
    assert!(
        TRAVEL_FULL == 1000,
        "the default profiles assume 1000 units"
    );
    assert!(KeyParams::gaming().validate().is_ok());
    assert!(KeyParams::typing().validate().is_ok());
    assert!(KeyParams::steno().validate().is_ok());
    assert!(KeyParams::raw().validate().is_ok());
    assert!(NUM_KEYS <= 255, "key indices are one byte on the wire");
};
