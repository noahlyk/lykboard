//! The steno keys for the LED look (`steno_leds::steno_look`), from the map the capture uses, grouped as keymux's
//! overlay colours them (`steno_look::Group`).

use crate::capture::{StenoMap, bit};
use steno_common::ledmap::mask_by_led;
use steno_leds::steno_look::StenoKeys;

/// The left hand and the vowel key `ə` (keymux draws `ə` in the left hand's colour: `extra_colors: {"ə": Left}`).
const LEFT: u32 = bit::S | bit::T | bit::K | bit::P | bit::W | bit::H | bit::R | bit::SCHWA;
const VOWELS: u32 = bit::A | bit::O | bit::E | bit::U;
const RIGHT: u32 = bit::RF
    | bit::RR
    | bit::RP
    | bit::RB
    | bit::RL
    | bit::RG
    | bit::RT
    | bit::RS
    | bit::RD
    | bit::RZ;
const STARS: u32 = bit::STAR | bit::JOIN;

/// Every key `map` gives a stroke bit, as LEDs, grouped.
pub fn steno_keys(map: &StenoMap) -> StenoKeys {
    let group = |mask: u32| mask_by_led(|k| map.bits(k) & mask != 0);
    StenoKeys {
        left: group(LEFT),
        vowel: group(VOWELS),
        right: group(RIGHT),
        star: group(STARS),
        number: group(bit::NUM),
    }
}
