//! What a radio chip keeps in flash: one record with a sequence number and a CRC, in two pages.
//!
//! Anything damaged or from another version reads as defaults, but only when neither page holds a good record: a save writes the page that does
//! *not* hold the newest good record and leaves that one alone until the new one is complete (`save`), so a power cut
//! at any moment, however many in a row, leaves the newest complete record readable (`load`). The dongle uses only the
//! pair key.
//!
//! **Versions.** Version 1 (96 bytes) held one BLE bond. Version 2 (`LEN` = 224 bytes) holds `SLOTS` bonds and the
//! active slot (`hosts`). A version 1 record still loads: its bond becomes slot 0 and the active slot is 0; the next
//! save writes version 2. The other way round (an older firmware reading a version 2 record) finds no good record and
//! starts from defaults, so a downgrade loses the settings; the bonds on the hosts then no longer match anything.

use steno_common::crc::Crc32;

use crate::air::PairKey;
use crate::uart::{Mode, TxPower};

const MAGIC: [u8; 4] = *b"LYKR";
const VERSION: u8 = 2;
/// The record this firmware replaced: one bond, 96 bytes.
const VERSION_1: u8 = 1;
const LEN_V1: usize = 96;
const SEQ_AT_V1: usize = 80;
/// How many BLE hosts the keyboard keeps bonds for (`hosts`).
pub const SLOTS: usize = 3;
/// The stored bytes (a multiple of the nRF flash word).
pub const LEN: usize = 224;
const SEQ_AT: usize = LEN - 8;
const SLOTS_AT: usize = 44;
const SLOT_LEN: usize = 40;
const _: () = assert!(SLOTS_AT + SLOTS * SLOT_LEN <= SEQ_AT && LEN.is_multiple_of(4) && SLOTS >= 1);

/// One BLE host the keyboard is bonded to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bond {
    pub ltk: [u8; 16],
    pub address: [u8; 6],
    pub address_random: bool,
    pub irk: Option<[u8; 16]>,
    /// Paired with the passkey typed on the keyboard (protected against a man in the middle).
    pub authenticated: bool,
}

impl Bond {
    /// The same host: the identity address (kind and bytes).
    pub fn same_host(&self, other: &Self) -> bool {
        self.address == other.address && self.address_random == other.address_random
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub mode: Mode,
    pub battery_leds: bool,
    pub key: Option<PairKey>,
    /// The bonded BLE hosts, one per slot (`hosts`).
    pub bonds: [Option<Bond>; SLOTS],
    /// The slot Bluetooth mode connects to (0-based).
    pub active: u8,
    /// Byte 40; records written before this field existed read 0 = 0 dBm.
    pub tx_power: TxPower,
}

fn put_bond(out: &mut [u8], bond: &Bond) {
    out[0] = 1
        | (u8::from(bond.address_random) << 1)
        | (u8::from(bond.irk.is_some()) << 2)
        | (u8::from(bond.authenticated) << 3);
    out[1..17].copy_from_slice(&bond.ltk);
    out[17..23].copy_from_slice(&bond.address);
    if let Some(irk) = bond.irk {
        out[23..39].copy_from_slice(&irk);
    }
}

fn take<const N: usize>(b: &[u8]) -> [u8; N] {
    let mut a = [0; N];
    a.copy_from_slice(&b[..N]);
    a
}

fn get_bond(b: &[u8]) -> Option<Bond> {
    (b[0] & 1 != 0).then(|| Bond {
        ltk: take(&b[1..]),
        address: take(&b[17..]),
        address_random: b[0] & 2 != 0,
        irk: (b[0] & 4 != 0).then(|| take(&b[23..])),
        authenticated: b[0] & 8 != 0,
    })
}

impl Settings {
    /// The bond of the active slot.
    pub fn bond(&self) -> Option<Bond> {
        self.bonds[usize::from(self.active).min(SLOTS - 1)]
    }

    pub fn serialize(&self) -> [u8; LEN] {
        self.serialize_seq(0)
    }

    /// The record with sequence number `seq` (the last 8 bytes but the CRC).
    #[must_use]
    pub fn serialize_seq(&self, seq: u32) -> [u8; LEN] {
        let mut b = [0u8; LEN];
        b[..4].copy_from_slice(&MAGIC);
        b[4] = VERSION;
        b[5] = self.mode as u8;
        b[6] = u8::from(self.battery_leds);
        if let Some(k) = self.key {
            b[7] |= 1;
            b[8..40].copy_from_slice(&k);
        }
        b[40] = self.tx_power as u8;
        b[41] = self.active;
        b[42] = SLOTS as u8;
        for (i, bond) in self.bonds.iter().enumerate() {
            if let Some(bond) = bond {
                put_bond(&mut b[SLOTS_AT + i * SLOT_LEN..], bond);
            }
        }
        b[SEQ_AT..SEQ_AT + 4].copy_from_slice(&seq.to_le_bytes());
        let mut c = Crc32::new();
        c.update(&b[..LEN - 4]);
        b[LEN - 4..].copy_from_slice(&c.finish().to_le_bytes());
        b
    }

    pub fn deserialize(b: &[u8; LEN]) -> Self {
        Self::deserialize_seq(b).map_or_else(Self::default, |(s, _)| s)
    }

    /// The record and its sequence number, or `None` when the bytes are not a good record (version 1 or 2).
    pub fn deserialize_seq(b: &[u8; LEN]) -> Option<(Self, u32)> {
        if b[..4] != MAGIC {
            return None;
        }
        match b[4] {
            VERSION => Self::v2(b),
            VERSION_1 => Self::v1(&b[..LEN_V1]),
            _ => None,
        }
    }

    fn v2(b: &[u8; LEN]) -> Option<(Self, u32)> {
        let mut c = Crc32::new();
        c.update(&b[..LEN - 4]);
        if b[LEN - 4..] != c.finish().to_le_bytes() {
            return None;
        }
        let seq = u32::from_le_bytes(take(&b[SEQ_AT..]));
        // a record with fewer or more slots than this build has: the ones that exist, the rest empty
        let stored = usize::from(b[42]).min((SEQ_AT - SLOTS_AT) / SLOT_LEN);
        let mut bonds = [None; SLOTS];
        for (i, slot) in bonds.iter_mut().enumerate().take(stored) {
            *slot = get_bond(&b[SLOTS_AT + i * SLOT_LEN..]);
        }
        let active = if usize::from(b[41]) < SLOTS { b[41] } else { 0 };
        Some((
            Self {
                tx_power: TxPower::from_u8(b[40]).unwrap_or_default(),
                mode: Mode::from_u8(b[5]).unwrap_or_default(),
                battery_leds: b[6] != 0,
                key: (b[7] & 1 != 0).then(|| take(&b[8..])),
                bonds,
                active,
            },
            seq,
        ))
    }

    /// The first record format: one bond (slot 0), the key, the mode, the power.
    fn v1(b: &[u8]) -> Option<(Self, u32)> {
        let mut c = Crc32::new();
        c.update(&b[..LEN_V1 - 4]);
        if b[LEN_V1 - 4..] != c.finish().to_le_bytes() {
            return None;
        }
        let seq = u32::from_le_bytes(take(&b[SEQ_AT_V1..]));
        let mut bonds = [None; SLOTS];
        bonds[0] = (b[7] & 2 != 0).then(|| Bond {
            ltk: take(&b[40..]),
            address: take(&b[56..]),
            address_random: b[7] & 4 != 0,
            irk: (b[7] & 8 != 0).then(|| take(&b[62..])),
            authenticated: b[7] & 16 != 0,
        });
        Some((
            Self {
                tx_power: TxPower::from_u8(b[78]).unwrap_or_default(),
                mode: Mode::from_u8(b[5]).unwrap_or_default(),
                battery_leds: b[6] != 0,
                key: (b[7] & 1 != 0).then(|| take(&b[8..])),
                bonds,
                active: 0,
            },
            seq,
        ))
    }

    /// Version 1 bytes, as the firmware before multi-host wrote them (for the migration tests).
    #[doc(hidden)]
    #[must_use]
    pub fn serialize_v1(&self, seq: u32) -> [u8; LEN_V1] {
        let mut b = [0u8; LEN_V1];
        b[..4].copy_from_slice(&MAGIC);
        b[4] = VERSION_1;
        b[5] = self.mode as u8;
        b[6] = u8::from(self.battery_leds);
        if let Some(k) = self.key {
            b[7] |= 1;
            b[8..40].copy_from_slice(&k);
        }
        if let Some(bond) = self.bonds[0] {
            b[7] |= 2
                | (u8::from(bond.address_random) << 2)
                | (u8::from(bond.irk.is_some()) << 3)
                | (u8::from(bond.authenticated) << 4);
            b[40..56].copy_from_slice(&bond.ltk);
            b[56..62].copy_from_slice(&bond.address);
            if let Some(irk) = bond.irk {
                b[62..78].copy_from_slice(&irk);
            }
        }
        b[78] = self.tx_power as u8;
        b[SEQ_AT_V1..SEQ_AT_V1 + 4].copy_from_slice(&seq.to_le_bytes());
        let mut c = Crc32::new();
        c.update(&b[..LEN_V1 - 4]);
        b[LEN_V1 - 4..].copy_from_slice(&c.finish().to_le_bytes());
        b
    }
}

/// Where the newest good record is: the page and its sequence number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slot {
    pub page: u8,
    pub seq: u32,
}

impl Slot {
    /// Where the next save goes: the other page, one record newer.
    #[must_use]
    pub const fn next(self) -> Self {
        Self {
            page: 1 - self.page,
            seq: self.seq.wrapping_add(1),
        }
    }
}

/// The newest good record of the two pages and where it is.
///
/// `read(page, out)` fills `out` with the page's first `LEN` bytes. When neither page holds a good record: the defaults,
/// and a slot that makes the first `save` write page 0.
pub fn load(mut read: impl FnMut(usize, &mut [u8; LEN])) -> (Settings, Slot) {
    let mut best: Option<(Settings, Slot)> = None;
    for page in 0..2u8 {
        let mut b = [0u8; LEN];
        read(usize::from(page), &mut b);
        if let Some((s, seq)) = Settings::deserialize_seq(&b) {
            // newer by sequence number, wrapping (a gap of less than 2^31 saves)
            let newer = best.is_none_or(|(_, at)| (seq.wrapping_sub(at.seq) as i32) > 0);
            if newer {
                best = Some((s, Slot { page, seq }));
            }
        }
    }
    best.unwrap_or_else(|| (Settings::default(), Slot { page: 1, seq: 0 }))
}

/// Writes `s` as the next record: into the page that does not hold the newest good one (erase, then write).
///
/// The newest good record is not touched, so until this returns `Ok` it is still what `load` finds; `at` is updated on
/// success. With the power cut inside it, `at` is stale and the next call writes the same page again.
pub fn save<E>(
    mut erase: impl FnMut(usize) -> Result<(), E>,
    mut write: impl FnMut(usize, &[u8; LEN]) -> Result<(), E>,
    s: &Settings,
    at: &mut Slot,
) -> Result<(), E> {
    let to = at.next();
    erase(usize::from(to.page))?;
    write(usize::from(to.page), &s.serialize_seq(to.seq))?;
    *at = to;
    Ok(())
}
