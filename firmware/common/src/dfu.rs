//! What the bootloader tells `dfu-util` about itself, and when it restarts after a download.
//!
//! The device must be `MANIFESTATION_TOLERANT`: otherwise embassy-usb answers the GETSTATUS that follows the last
//! block by resetting the chip before the answer is sent, and `dfu-util` exits 74 after a download that worked.
//! Tolerant, it answers dfuIDLE; the bootloader then restarts on its own timer (`tests/dfu.rs`).

/// `bmAttributes`: `WILL_DETACH` (bit 3), `MANIFESTATION_TOLERANT` (bit 2), `CAN_DOWNLOAD` (bit 0).
pub const ATTRIBUTES: u8 = 0b1101;
/// After the image is written and checked: time for `dfu-util` to ask for the status (it does so at once) before
/// the board leaves the bus.
pub const RESET_AFTER_MS: u64 = 100;

/// The bootloader's light: LED1 blinks magenta, this long lit and this long dark (4 Hz, as the app's update blink).
pub const BLINK_HALF_MS: u32 = 125;
/// The LED supply needs this long before the first frame.
pub const LED_SETTLE_MS: u32 = 20;

/// What the bootloader does to its light next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    /// Supply off (or leave it off); nothing to do until the host changes its mind.
    Off,
    /// Supply on, then wait [`LED_SETTLE_MS`].
    PowerUp,
    /// Send LED1 lit or dark, then wait [`BLINK_HALF_MS`].
    Pixel(bool),
}

/// The blink's schedule. The LEDs draw current only while the host has the device configured and awake: before that
/// USB allows 100 mA, and in suspend far less.
#[derive(Clone, Copy, Debug, Default)]
pub struct Blink {
    powered: bool,
    lit: bool,
}

impl Blink {
    pub const fn new() -> Self {
        Self {
            powered: false,
            lit: false,
        }
    }

    pub const fn step(&mut self, host: bool) -> Light {
        if !host {
            *self = Self::new();
            Light::Off
        } else if self.powered {
            self.lit = !self.lit;
            Light::Pixel(self.lit)
        } else {
            self.powered = true;
            Light::PowerUp
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_until_the_host_configures() {
        let mut b = Blink::new();
        assert_eq!(b.step(false), Light::Off);
        assert_eq!(b.step(false), Light::Off);
        assert_eq!(b.step(true), Light::PowerUp);
    }

    #[test]
    fn blinks_lit_first_while_configured() {
        let mut b = Blink::new();
        b.step(true);
        assert_eq!(b.step(true), Light::Pixel(true));
        assert_eq!(b.step(true), Light::Pixel(false));
        assert_eq!(b.step(true), Light::Pixel(true));
    }

    #[test]
    fn suspend_switches_off_and_resume_powers_up_again() {
        let mut b = Blink::new();
        b.step(true);
        b.step(true);
        assert_eq!(b.step(false), Light::Off);
        assert_eq!(b.step(true), Light::PowerUp);
        assert_eq!(b.step(true), Light::Pixel(true));
    }
}
