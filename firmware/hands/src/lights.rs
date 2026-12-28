//! The steno keys for the LED look (`steno_leds::steno_look`), from the map the capture uses.

use crate::capture::{StenoMap, bit};
use steno_common::ledmap::mask_by_led;
use steno_leds::steno_look::StenoKeys;

const VOWELS: u32 = bit::A | bit::O | bit::E | bit::U | bit::SCHWA;
const STARS: u32 = bit::STAR | bit::JOIN;

/// Every key `map` gives a stroke bit, as LEDs, grouped.
pub fn steno_keys(map: &StenoMap) -> StenoKeys {
    let group = |mask: u32| mask_by_led(|k| map.bits(k) & mask != 0);
    StenoKeys {
        consonant: group(!(VOWELS | STARS | bit::NUM)),
        vowel: group(VOWELS),
        star: group(STARS),
        number: group(bit::NUM),
    }
}
