//! Full speed (a full-speed hub or port between the board and the host).
//!
//! The device is built for high speed, where the depth stream's endpoint takes a whole 178-byte report in one
//! packet. At full speed an interrupt endpoint may not exceed 64 bytes, and embassy-usb has one set of descriptors.
//! So the USB driver, when the bus enumerated at full speed, rewrites `wMaxPacketSize` of the oversize IN endpoints
//! in the configuration descriptor as it leaves ([`FsClamp`]) and sends their reports in 64-byte packets.

/// Largest interrupt packet at full speed.
pub const FS_MAX_PACKET: u16 = 64;

const ENDPOINT: u8 = 5;

/// Rewrites a configuration descriptor passing by in pieces.
#[derive(Clone, Copy, Debug)]
pub struct FsClamp {
    /// Bit n: IN endpoint n is larger than [`FS_MAX_PACKET`].
    big_in: u16,
    /// Position in the current descriptor, its length and type.
    at: u8,
    len: u8,
    kind: u8,
    clamp: bool,
}

impl FsClamp {
    pub const fn new(big_in: u16) -> Self {
        Self {
            big_in,
            at: 0,
            len: 0,
            kind: 0,
            clamp: false,
        }
    }

    /// The next piece of the descriptor, rewritten in place.
    pub fn feed(&mut self, piece: &mut [u8]) {
        for b in piece {
            match self.at {
                0 => {
                    self.len = *b;
                    self.kind = 0;
                    self.clamp = false;
                }
                1 => self.kind = *b,
                2 if self.kind == ENDPOINT => {
                    self.clamp = *b & 0x80 != 0 && self.big_in & (1 << (*b & 0x0F)) != 0;
                }
                4 if self.clamp => *b = FS_MAX_PACKET as u8,
                5 if self.clamp => *b = 0,
                _ => {}
            }
            self.at = self.at.saturating_add(1);
            if self.at >= self.len {
                self.at = 0;
            }
        }
    }
}
