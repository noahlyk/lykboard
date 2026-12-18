//! The update image: the firmware bytes, padded to 4, followed by a 64-byte signature.
//!
//! The signature is plain Ed25519 over the 64-byte SHA-512 of the padded firmware (what embassy-boot verifies).
//! Inside the firmware, within its first `SCAN_LEN` bytes (placed by the linker right after the vector table), sits a
//! 16-byte `ImageMeta`: the signed version counter and what kind of firmware it is. The signature covers it, so
//! neither can be changed without the key.
//!
//! The version is a counter, not the git version: an image older than the running one is refused (`Reject::Rollback`),
//! so a validly signed older (buggy) image cannot be replayed. Equal is allowed (re-flash).

/// Signature length (Ed25519).
pub const SIG_LEN: usize = 64;
pub const META_LEN: usize = 16;
/// The meta is within this many bytes of the image start.
pub const SCAN_LEN: usize = 2048;
pub const MAGIC: [u8; 8] = *b"LYKMETA1";

/// The Ed25519 public key images must verify against (`radio-fw/keys/update.pub`, 32 raw bytes).
///
/// Used by the bootloader and the keyboard radio app. The committed one is a TEST key (its seed is `radio-fw/keys/TEST-ONLY.seed`):
/// generate a real one with `lykboard-calib radio keygen`, replace the file, rebuild, flash the bootloader once.
pub const UPDATE_PUBKEY: [u8; 32] = *include_bytes!("../../radio-fw/keys/update.pub");

/// This repository state's release counter; bump it for every image that is signed and shipped.
///
/// Both firmwares
/// carry it (their images are built from the same tree), the bootloader refuses anything lower than the running app.
pub const RELEASE: u32 = 1;

/// Which firmware an image is for. A keyboard image must never be written to the dongle and the other way round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Keyboard = 1,
    Dongle = 2,
}

impl Kind {
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            1 => Self::Keyboard,
            2 => Self::Dongle,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageMeta {
    pub version: u32,
    pub kind: Kind,
}

impl ImageMeta {
    pub const fn encode(&self) -> [u8; META_LEN] {
        let v = self.version.to_le_bytes();
        let m = MAGIC;
        [
            m[0],
            m[1],
            m[2],
            m[3],
            m[4],
            m[5],
            m[6],
            m[7],
            v[0],
            v[1],
            v[2],
            v[3],
            self.kind as u8,
            0,
            0,
            0,
        ]
    }

    /// The meta in the first `SCAN_LEN` bytes of `image`; `None` when there is none or it is malformed (an unknown
    /// kind, nonzero reserved bytes). The first magic wins; a second one is not looked for.
    pub fn find(image: &[u8]) -> Option<Self> {
        let head = &image[..image.len().min(SCAN_LEN + META_LEN)];
        let at = head
            .windows(MAGIC.len())
            .step_by(4)
            .position(|w| w == MAGIC)?
            * 4;
        let m = head.get(at..at + META_LEN)?;
        if m[13..16] != [0, 0, 0] {
            return None;
        }
        Some(Self {
            version: u32::from_le_bytes([m[8], m[9], m[10], m[11]]),
            kind: Kind::from_u8(m[12])?,
        })
    }

    /// Whether `self` (the new image) may replace the running `current` on a device of kind `kind`.
    pub fn accept(&self, current: Option<Self>, kind: Kind) -> Result<(), Reject> {
        if self.kind != kind {
            return Err(Reject::WrongKind);
        }
        match current {
            Some(c) if c.kind == kind && self.version < c.version => Err(Reject::Rollback),
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    /// No meta in the image: not one of ours.
    NoMeta,
    WrongKind,
    /// Older than the running image.
    Rollback,
}

/// Image bytes padded to a multiple of 4 with `0xFF` (an erased word), the form that is signed and sent.
pub const fn pad_len(len: usize) -> usize {
    len.next_multiple_of(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(meta: Option<ImageMeta>, at: usize) -> Vec<u8> {
        let mut v = vec![0xAA; 4096];
        if let Some(m) = meta {
            v[at..at + META_LEN].copy_from_slice(&m.encode());
        }
        v
    }

    #[test]
    fn meta_round_trips_and_is_found_after_the_vector_table() {
        let m = ImageMeta {
            version: 7,
            kind: Kind::Dongle,
        };
        assert_eq!(ImageMeta::find(&image(Some(m), 0x100)), Some(m));
        assert_eq!(ImageMeta::find(&image(Some(m), 0)), Some(m));
        assert_eq!(ImageMeta::find(&image(Some(m), SCAN_LEN)), Some(m));
    }

    #[test]
    fn no_meta_or_too_late_or_malformed_is_none() {
        let m = ImageMeta {
            version: 7,
            kind: Kind::Keyboard,
        };
        assert_eq!(ImageMeta::find(&image(None, 0)), None);
        assert_eq!(ImageMeta::find(&image(Some(m), SCAN_LEN + 64)), None);
        let mut bad = image(Some(m), 64);
        bad[64 + 12] = 9; // unknown kind
        assert_eq!(ImageMeta::find(&bad), None);
        let mut bad = image(Some(m), 64);
        bad[64 + 14] = 1; // reserved
        assert_eq!(ImageMeta::find(&bad), None);
        assert_eq!(ImageMeta::find(&[]), None);
        assert_eq!(ImageMeta::find(&MAGIC), None, "truncated meta");
    }

    #[test]
    fn rollback_and_kind() {
        let k = |v| ImageMeta {
            version: v,
            kind: Kind::Keyboard,
        };
        assert_eq!(k(5).accept(Some(k(4)), Kind::Keyboard), Ok(()));
        assert_eq!(
            k(5).accept(Some(k(5)), Kind::Keyboard),
            Ok(()),
            "equal is a re-flash"
        );
        assert_eq!(
            k(3).accept(Some(k(4)), Kind::Keyboard),
            Err(Reject::Rollback)
        );
        assert_eq!(
            k(3).accept(None, Kind::Keyboard),
            Ok(()),
            "nothing to compare to"
        );
        assert_eq!(k(9).accept(None, Kind::Dongle), Err(Reject::WrongKind));
        // the running image of another kind (corrupt or foreign) does not block
        let d = ImageMeta {
            version: 99,
            kind: Kind::Dongle,
        };
        assert_eq!(k(1).accept(Some(d), Kind::Keyboard), Ok(()));
    }

    #[test]
    fn the_committed_public_key_is_a_valid_point() {
        assert!(ed25519_dalek::VerifyingKey::from_bytes(&UPDATE_PUBKEY).is_ok());
    }

    #[test]
    fn padding() {
        assert_eq!(pad_len(0), 0);
        assert_eq!(pad_len(1), 4);
        assert_eq!(pad_len(8), 8);
    }
}
