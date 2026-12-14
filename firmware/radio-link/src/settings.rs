//! What a radio chip keeps in flash: one record with a CRC. Anything damaged or from another version reads as
//! defaults. The dongle uses only the pair key.

use steno_common::crc::Crc32;

use crate::air::PairKey;
use crate::uart::{Mode, TxPower};

const MAGIC: [u8; 4] = *b"LYKR";
const VERSION: u8 = 1;
/// The stored bytes (a multiple of the nRF flash word).
pub const LEN: usize = 96;

/// The one BLE host the keyboard is bonded to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bond {
    pub ltk: [u8; 16],
    pub address: [u8; 6],
    pub address_random: bool,
    pub irk: Option<[u8; 16]>,
    /// Paired with the passkey typed on the keyboard (protected against a man in the middle).
    pub authenticated: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub mode: Mode,
    pub battery_leds: bool,
    pub key: Option<PairKey>,
    pub bond: Option<Bond>,
    /// Byte 78; records written before this field existed read 0 = 0 dBm.
    pub tx_power: TxPower,
}

impl Settings {
    pub fn serialize(&self) -> [u8; LEN] {
        let mut b = [0u8; LEN];
        b[..4].copy_from_slice(&MAGIC);
        b[4] = VERSION;
        b[5] = self.mode as u8;
        b[6] = u8::from(self.battery_leds);
        if let Some(k) = self.key {
            b[7] |= 1;
            b[8..40].copy_from_slice(&k);
        }
        if let Some(bond) = self.bond {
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
        let mut c = Crc32::new();
        c.update(&b[..LEN - 4]);
        b[LEN - 4..].copy_from_slice(&c.finish().to_le_bytes());
        b
    }

    pub fn deserialize(b: &[u8; LEN]) -> Self {
        let mut c = Crc32::new();
        c.update(&b[..LEN - 4]);
        if b[..4] != MAGIC || b[4] != VERSION || b[LEN - 4..] != c.finish().to_le_bytes() {
            return Self::default();
        }
        fn take<const N: usize>(b: &[u8]) -> [u8; N] {
            let mut a = [0; N];
            a.copy_from_slice(&b[..N]);
            a
        }
        Self {
            tx_power: TxPower::from_u8(b[78]).unwrap_or_default(),
            mode: Mode::from_u8(b[5]).unwrap_or_default(),
            battery_leds: b[6] != 0,
            key: (b[7] & 1 != 0).then(|| take(&b[8..])),
            bond: (b[7] & 2 != 0).then(|| Bond {
                ltk: take(&b[40..]),
                address: take(&b[56..]),
                address_random: b[7] & 4 != 0,
                irk: (b[7] & 8 != 0).then(|| take(&b[62..])),
                authenticated: b[7] & 16 != 0,
            }),
        }
    }
}
