//! Effects and state: a pure function of time, key states and the keyboard's state (no hardware, no clock of its own).
//!
//! Call order per frame: [`Engine::begin`] once (fades, idle, power request), then [`Engine::render16`] for every LED
//! (in slices if the caller wants to yield between them), then [`Engine::finish16`] (the current cap, counted for the
//! dither). The result is in 1/256 counts; [`crate::dither::Dither`] sends it as 8-bit frames. [`Engine::render`] and
//! [`Engine::finish`] are the same frame rounded to 8 bits (tests and tools).
//!
//! What the keys show, lowest to highest priority:
//! 1. the mode's base (profile colour: steady, dim, breathing or dark; or an ambient effect from each LED's position,
//!    [`crate::fx`]: the pastel wave, the aurora, the wave with press ripples), the steno link state (breathing while
//!    the brain is not answering), the active layer (keys that do something on it in the layer's colour, the rest dim;
//!    the special keys of the layer, [`Hints`], each in a colour of their own)
//! 2. Caps Lock (the Caps key, amber); game mode on (the game key, steady pink, [`GAME_ON`]; a short flash on the key
//!    when game mode changes, [`game_flash`]); analog WASD on in the gaming slot (its keys on the pad, steady gold,
//!    [`WASD_ON`]; in Rocket League mode only A and D, purple, [`ROCKET_ON`]; a short flash on them when it changes,
//!    [`wasd_flash`], [`rocket_flash`]), only where it is shown ([`wasd_shown`]: while the gaming slot is active, or
//!    on the Fn layer in any slot); calibration needed (no valid page): one key ([`Inputs::cal_keys`], T3) gives
//!    [`CAL_HARD_CYCLES`] rounds of the bright amber double blink once the LEDs are up (power-up, plug-in, `calib
//!    reset`), then pulses softly to a dim amber every few seconds for as long as there is no page; the rest of the
//!    board shows the normal mode throughout ([`cal_look`]; the bright blinks draw over 3 and 4)
//! 3. key glow: proportional to the depth, instant on press, fading tail
//! 4. a held modifier key: white, full
//! 5. calibration while it runs: each key is red until done, then green
//!
//! While the brightness is being edited (a knob key held, and the meter's tail) the edited value is what shows: the
//! rescue light stands back, and LEDs that are switched off, idle or in `dark` mode light up (dark mode as `solid`).
//! Alerts, test patterns, the depth view and a running calibration still cover the board.
//!
//! An update of the board ([`Engine::flashing`], or the DFU alert) blinks T3 magenta over all of it.
//!
//! While the brightness is being adjusted, [`crate::knob_ui`] draws its meter and end blink over 1-4.
//!
//! 6. alerts (error: red 4 Hz, DFU: white/blue 8 Hz) and the host's test patterns, over everything
//!
//! In the steno slot the base (1) is [`crate::steno_look`]: only the steno keys lit, in keymux's overlay colours, the
//! stroke being built at their full level (keys that are not steno keys stay dark, without glow or modifier white).
//!
//! **Base and effects.** The brightness setting drives two levels (`config::Curve`): the **base** (the resting look:
//! the profile colour, the steno idle tints, the ambient modes) and the **effects** (everything else: glow, pressed
//! and modifier keys, the stroke, layer hints, Caps, calibration and update blinks, the meter, alerts, the rescue
//! light). The base's full level is the brightest the current cap allows for the resting look, the effects' is full,
//! and the cap scales the base before it scales an effect ([`power::split16`]).
//!
//! The rescue light ([`Inputs::rescue`], Fn tapped twice and held) powers the LEDs at no less than
//! [`RESCUE_BRIGHTNESS`] whatever the settings and the idle limit say, and replaces 1 (and the depth view) with: the
//! keys that do something on the layer in their usual colours, the LED keys ([`Inputs::led_keys`]) white, the rest
//! dark. It changes nothing that lasts, so letting go shows exactly what would have shown without it.
//!
//! The depth view ([`Inputs::depth_view`], off unless asked for) replaces 1-4 (the calibration-needed indicator
//! too): every key shows its own travel, red at rest to green at the bottom ([`depth_colour`]), or a dim blue when it
//! has no usable depth. Calibration while it runs, alerts and test patterns still draw over it. It changes nothing that
//! lasts (the settings, the glow tails), so leaving it shows exactly what would have shown without it.

use crate::NUM_LEDS;
use crate::color::{Frame, Frame16, Rgb, Rgb16};
use crate::config::{LedConfig, Mode, SLOTS};
use crate::fx::{self, Pos, Ripples};
use crate::knob_ui::KnobUi;
use crate::power;
use crate::steno_look::{Look, StenoLook};

/// One bit per LED, chain order.
pub type Mask = u128;

pub const fn bit(i: usize) -> Mask {
    1u128 << i
}

/// The layer that decides what the keys do now (the topmost one that is on).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Layer {
    #[default]
    Base = 0,
    Fn = 1,
    Mouse = 2,
    Nav = 3,
    NoHrm = 4,
    Cmd = 5,
}

impl Layer {
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Fn,
            2 => Self::Mouse,
            3 => Self::Nav,
            4 => Self::NoHrm,
            5 => Self::Cmd,
            _ => Self::Base,
        }
    }

    /// Indicator colour: Fn cyan, mouse magenta, nav yellow, no-home-row-mods white-green, command orange.
    pub const fn color(self) -> Rgb {
        match self {
            Self::Base => Rgb::BLACK,
            Self::Fn => Rgb::new(0, 200, 255),
            Self::Mouse => Rgb::new(255, 0, 200),
            Self::Nav => Rgb::new(255, 210, 0),
            Self::NoHrm => Rgb::new(120, 255, 120),
            Self::Cmd => Rgb::new(255, 90, 0),
        }
    }
}

/// Colour of the Caps Lock key (Fn+Esc) on a layer that has it: amber.
pub const HINT_CAPS: Rgb = Rgb::new(255, 170, 0);
/// Colour of the F12 key (Fn+top-right): lime.
pub const HINT_F12: Rgb = Rgb::new(190, 255, 0);
/// Colour of the game mode key (Fn+top-left): pink. While Fn is held it shows at full level with game mode on and
/// as [`HINT_GAME_OFF`] with it off.
pub const HINT_GAME: Rgb = Rgb::new(255, 0, 150);
/// The game mode key while Fn is held and game mode is off: a dim white, nothing like the pink.
pub const HINT_GAME_OFF: Rgb = Rgb::new(90, 90, 90);
/// The game mode indicator ([`Inputs::game_keys`] while [`Inputs::game_mode`]): the hint's pink, steady, on every
/// layer, profile and look, at the level of the Caps Lock indicator.
pub const GAME_ON: Rgb = HINT_GAME.scale(200);
/// Game mode went on: the game key flashes [`HINT_GAME`] twice (100 ms lit, 80 ms dark, twice) ...
pub const GAME_FLASH_ON_MS: u32 = 360;
/// ... went off: one white flash this long.
pub const GAME_FLASH_OFF_MS: u32 = 240;

/// The game key `t` ms after game mode changed to `on`: the flash's colour (black between the pulses), `None` once
/// it is over ([`GAME_FLASH_ON_MS`], [`GAME_FLASH_OFF_MS`]).
pub const fn game_flash(on: bool, t: u32) -> Option<Rgb> {
    toggle_flash(on, t, HINT_GAME)
}

/// A switch's confirmation `t` ms after it went `on`: two pulses of `colour` (100 ms lit, 80 ms dark, twice), or one
/// white flash going off; `None` once it is over ([`GAME_FLASH_ON_MS`], [`GAME_FLASH_OFF_MS`]).
const fn toggle_flash(on: bool, t: u32, colour: Rgb) -> Option<Rgb> {
    if on {
        if t >= GAME_FLASH_ON_MS {
            None
        } else if t % 180 < 100 {
            Some(colour)
        } else {
            Some(Rgb::BLACK)
        }
    } else if t >= GAME_FLASH_OFF_MS {
        None
    } else {
        Some(Rgb::WHITE)
    }
}

/// Colour of analog WASD (W A S D as a gamepad stick): gold `ffc800`. Not a profile background (gaming red-orange,
/// typing blue, steno green, raw white) and not the game mode pink: against the gaming red it differs by its green,
/// against typing blue and steno green by its red, against raw white by having no blue.
pub const HINT_WASD: Rgb = Rgb::new(255, 200, 0);
/// The WASD mode key (Fn+G) while Fn is held and analog WASD is off: the game key's dim white.
pub const HINT_WASD_OFF: Rgb = HINT_GAME_OFF;
/// The analog WASD indicator ([`Inputs::wasd_keys`] while [`Inputs::wasd_mode`]): the four keys steady gold on every
/// layer, profile and look, at the level of the Caps Lock and game mode indicators.
pub const WASD_ON: Rgb = HINT_WASD.scale(200);
/// Analog WASD went on: its four keys flash [`HINT_WASD`] twice (as long as the game key's, [`GAME_FLASH_ON_MS`]) ...
pub const WASD_FLASH_ON_MS: u32 = GAME_FLASH_ON_MS;
/// ... went off: one white flash ([`GAME_FLASH_OFF_MS`]).
pub const WASD_FLASH_OFF_MS: u32 = GAME_FLASH_OFF_MS;

/// The WASD keys `t` ms after analog WASD was toggled to `on` (two gold pulses, or one white flash); `None` once over.
pub const fn wasd_flash(on: bool, t: u32) -> Option<Rgb> {
    toggle_flash(on, t, HINT_WASD)
}

/// Colour of Rocket League mode (analog A and D only, W and S typing; `extras::WasdMap::ROCKET`): purple `7800ff`.
/// Not analog WASD's gold, not the game mode pink (no blue-less red: its blue is full, its red half), and no profile
/// background: against the gaming red-orange it has the blue, against typing blue `006eff` the red and no green,
/// against steno green and raw white no green at all. It is nearest the knob keys' violet `c800ff`, which only
/// lights on the F row while Fn is held.
pub const HINT_ROCKET: Rgb = Rgb::new(120, 0, 255);
/// Rocket League mode's indicator: A and D steady purple at the level of the other indicators (W and S unlit by it).
pub const ROCKET_ON: Rgb = HINT_ROCKET.scale(200);

/// A and D `t` ms after Rocket League mode came `on` (two purple pulses) or went off (one white flash); `None` once
/// over. As long as the analog WASD flashes ([`WASD_FLASH_ON_MS`], [`WASD_FLASH_OFF_MS`]).
pub const fn rocket_flash(on: bool, t: u32) -> Option<Rgb> {
    toggle_flash(on, t, HINT_ROCKET)
}

/// The gaming profile's slot: the only one whose WASD mode runs (`steno_common::profile::GAMING_SLOT`).
pub const GAMING_SLOT: u8 = 0;

/// Where the WASD indicator (the gaming slot's mode: [`Inputs::wasd_mode`], its keys and its flash) shows: in the
/// normal view only while the gaming slot is active (its keys are the gamepad then); in any other slot only while a
/// layer with the WASD mode key (Fn+G) on it is held, as a preview of what gaming will do, so that it can be seen and
/// changed from typing or steno without colouring their keys.
pub const fn wasd_shown(inp: &Inputs) -> bool {
    inp.slot == GAMING_SLOT
        || (!matches!(inp.layer, Layer::Base) && inp.layer_keys & inp.hints.wasd != 0)
}

/// What the WASD indicator shows: nothing (digital WASD), the pad's keys gold (analog) or A and D purple (Rocket).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WasdShow {
    Off,
    Analog,
    Rocket,
}

/// The steady colour of the WASD indicator's keys: [`ROCKET_ON`] in Rocket League mode, else [`WASD_ON`].
const fn wasd_on(inp: &Inputs) -> Rgb {
    if inp.wasd_rocket { ROCKET_ON } else { WASD_ON }
}

impl WasdShow {
    const fn of(inp: &Inputs) -> Self {
        match (inp.wasd_mode, inp.wasd_rocket) {
            (false, _) => Self::Off,
            (true, false) => Self::Analog,
            (true, true) => Self::Rocket,
        }
    }
}
/// Colour of the knob keys (volume, brightness, LED brightness, scroll): violet.
pub const HINT_KNOB: Rgb = Rgb::new(200, 0, 255);

/// Keys of the active layer that deserve a colour of their own, so they are told apart from the plain layer keys
/// (which show the layer's colour). Profile keys use the colour of the profile they go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Hints {
    /// Caps Lock: [`HINT_CAPS`].
    pub caps: Mask,
    /// F12: [`HINT_F12`].
    pub f12: Mask,
    /// The game mode key: [`HINT_GAME`] (game mode on) or [`HINT_GAME_OFF`].
    pub game: Mask,
    /// The WASD mode key (Fn+G: off, analog, Rocket League): [`HINT_WASD`] (analog WASD on in the gaming slot),
    /// [`HINT_ROCKET`] in Rocket League mode, or [`HINT_WASD_OFF`], in every slot.
    pub wasd: Mask,
    /// Analog knob keys: [`HINT_KNOB`].
    pub knob: Mask,
    /// Keys that go to profile `n` (the base profile key, the steno key, the raw gesture's Space): that profile's
    /// colour from the settings.
    pub profile: [Mask; SLOTS],
}

impl Hints {
    /// The colour of the hint on LED mask `b` (one bit), if it has one.
    pub fn color(&self, cfg: &LedConfig, b: Mask) -> Option<Rgb> {
        if self.caps & b != 0 {
            Some(HINT_CAPS)
        } else if self.f12 & b != 0 {
            Some(HINT_F12)
        } else if self.game & b != 0 {
            Some(HINT_GAME)
        } else if self.wasd & b != 0 {
            Some(HINT_WASD)
        } else if self.knob & b != 0 {
            Some(HINT_KNOB)
        } else {
            self.profile
                .iter()
                .zip(cfg.colors)
                .find_map(|(m, c)| (m & b != 0).then_some(c))
        }
    }
}

/// The steno brain's link (steno profile only).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Brain {
    #[default]
    NotFitted,
    Down,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CalState {
    #[default]
    Ok,
    /// No valid calibration page (the defaults guess the span).
    Needed,
    /// Calibration is running; the keys already done.
    Running(Mask),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Usb {
    /// Not enumerated or not configured yet: the 500 mA budget is not ours, LEDs stay off.
    #[default]
    Unconfigured,
    Configured,
    Suspended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alert {
    Error,
    Dfu,
    /// The wireless keyboard's host: `slot` (1-based) short blinks, then a pause, in the colour of `state`.
    Host {
        slot: u8,
        state: HostState,
    },
}

/// What the keyboard is doing about its Bluetooth host (`Alert::Host`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostState {
    /// Blue: looking for the slot's host.
    Searching,
    /// Green: connected.
    Connected,
    /// Magenta: open for a new host.
    Pairing,
}

/// One round of the host blinks: up to four blinks of 300 ms (120 ms lit), then a pause.
pub const HOST_BLINK_PERIOD_MS: u32 = 1800;

pub struct Inputs<'a> {
    pub now_ms: u32,
    /// LEDs on the chain (at most [`NUM_LEDS`]); the chain walk test wraps here.
    pub count: usize,
    /// Deepest travel of each LED's key since the last frame, 0-1000 (thousandths of the calibrated travel).
    pub depth: &'a [u16; NUM_LEDS],
    pub pressed: Mask,
    /// Profile slot 0-3.
    pub slot: u8,
    pub layer: Layer,
    /// Keys with their own action on `layer` (empty on the base layer).
    pub layer_keys: Mask,
    /// Which of the `layer_keys` have a colour of their own.
    pub hints: Hints,
    /// Keys that act as a modifier now.
    pub mod_keys: Mask,
    /// LEDs of the Caps Lock indicator while the host has Caps Lock on (else 0).
    pub caps: Mask,
    /// Game mode is on (keymux's, wherever it came from: the game mode key, a game window in front, the host's flag
    /// in steno or raw; `ProfileService::game_mode`).
    pub game_mode: bool,
    /// LEDs of the game mode indicator (the game key, R1C1; `steno_common::ledmap::GAME_KEY`): steady [`GAME_ON`]
    /// while [`Self::game_mode`], and the flash when it changes.
    pub game_keys: Mask,
    /// Analog WASD is on in the gaming slot (`extras::WasdMode::Analog`: the four keys are a gamepad stick while
    /// gaming is active; the only WASD mode that runs). Shown where [`wasd_shown`] says.
    pub wasd_mode: bool,
    /// LEDs of the four WASD keys of the gaming slot (`Extras::wasd`, the default W A S D): steady [`WASD_ON`] while
    /// [`Self::wasd_mode`], and the flash when it is toggled, where [`wasd_shown`]. Only the keys on the gamepad: in
    /// Rocket League mode A and D (`steno_common::ledsvc::wasd_pad_mask`).
    pub wasd_keys: Mask,
    /// Rocket League mode (`Extras::is_rocket`, with [`Self::wasd_mode`]): [`Self::wasd_keys`] steady [`ROCKET_ON`]
    /// instead of gold, the Fn+G hint [`HINT_ROCKET`], its own flash.
    pub wasd_rocket: bool,
    /// LEDs that show [`CalState::Needed`] (the T3 key; `steno_common::ledmap::CAL_KEY`). Read only then.
    pub cal_keys: Mask,
    pub brain: Brain,
    pub cal: CalState,
    pub usb: Usb,
    /// Show every key's travel instead of the profile and layer colours ([`depth_colour`]).
    pub depth_view: bool,
    /// The rescue light is held.
    pub rescue: bool,
    /// Keys (as LEDs) that control the LEDs on `layer`. Read only by the rescue light.
    pub led_keys: Mask,
    /// Keys whose `depth` is a calibrated travel (no calibration page, or a disabled sensor: not set). Read only by
    /// the depth view.
    pub has_depth: Mask,
    /// Where each LED sits on the board (chain order; `steno_common::ledmap::LED_POS`). Read by the ambient modes.
    pub pos: &'a [Pos; NUM_LEDS],
}

/// Level (of 255) of the wave mode's colours before the brightness: about as bright as `solid`.
pub const WAVE_LEVEL: u8 = 160;
/// Level of the aurora at its brightest (its swell goes down to about two thirds of this).
pub const AURORA_LEVEL: u8 = 180;
/// Level of the wave under the ripple mode's rings ...
pub const RIPPLE_BASE: u8 = 110;
/// ... and of a ring at its strongest.
pub const RIPPLE_RING: u8 = 220;

/// Depth view: a key at rest.
pub const DEPTH_REST: Rgb = Rgb::new(255, 0, 0);
/// Depth view: a key at the bottom.
pub const DEPTH_FULL: Rgb = Rgb::new(0, 255, 0);
/// Depth view: a key without a usable depth (uncalibrated or disabled): dim blue, a colour the travel never shows.
pub const DEPTH_NO_DATA: Rgb = Rgb::new(0, 0, 110);

/// Depth view colour of one key, before brightness: `None` (no usable depth) is [`DEPTH_NO_DATA`]; a depth in
/// thousandths of the travel blends [`DEPTH_REST`] into [`DEPTH_FULL`], clamped at 1000. Never black: red plus green
/// is always 255.
pub const fn depth_colour(depth: Option<u16>) -> Rgb {
    match depth {
        None => DEPTH_NO_DATA,
        Some(d) => {
            let d = if d > 1000 { 1000 } else { d as u32 };
            DEPTH_REST.mix(DEPTH_FULL, (d * 255 / 1000) as u8)
        }
    }
}

/// Fade in / out time at the idle limit and when the LEDs are switched.
pub const FADE_MS: u32 = 600;
/// Fading tail of a key glow: full scale to nothing.
pub const TAIL_MS: u32 = 350;
/// Depth below this (thousandths) does not glow (rest noise).
pub const GLOW_FLOOR: u16 = 25;
/// Wait after LED_EN goes high before the first frame (load switch soft start, the level shifter's and the chips'
/// supply). The one-key image waits the same before its first frame.
pub const POWER_UP_MS: u32 = 20;
/// Test pattern length.
pub const TEST_MS: u32 = 15_000;
pub const TEST_PATTERNS: u8 = 2;
/// The rescue light's brightness floor (of 255, before gamma): dim, but readable in a dark room. Brightness settings
/// at or above it are used as they are.
pub const RESCUE_BRIGHTNESS: u8 = 96;
/// Rescue light: the LED keys, the brightest thing on the board.
pub const RESCUE_LED_KEY: Rgb = Rgb::WHITE;
/// Alert/test brightness floor (also calibration while it runs).
const OVERLAY_MIN_BRIGHTNESS: u8 = 160;

/// The update indicator's colour (the missing-texture magenta) ...
pub const FLASH_COLOUR: Rgb = Rgb::new(255, 0, 255);
/// ... and one magenta-black round of it: 4 Hz.
pub const FLASH_PERIOD_MS: u32 = 250;

const AMBER: Rgb = Rgb::new(255, 120, 0);
/// Calibration needed: level (of 255, before the brightness and gamma) of the amber the indicator key pulses to.
pub const CAL_LEVEL: u8 = 70;
/// ... one soft pulse every this long ...
pub const CAL_PERIOD_MS: u32 = 4000;
/// ... lasting this long (up and down again); the key shows its normal colour the rest of the time.
pub const CAL_PULSE_MS: u32 = 1600;
/// Calibration needed, first: this many rounds of the hard blink (two short amber blinks at the alert brightness) ...
pub const CAL_HARD_CYCLES: u32 = 5;
/// ... one round this long.
pub const CAL_HARD_PERIOD_MS: u32 = 2000;

/// What the hardware has to do after [`Engine::begin`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// LED_EN level.
    pub power: bool,
    /// Render and send a frame (false while powering up and while off).
    pub send: bool,
}

#[derive(Clone, Copy, Debug)]
struct Ctx {
    /// The brightness is being edited ([`KnobUi::editing`]): no rescue light, and dark mode shows the profile.
    editing: bool,
    now: u32,
    decay: u16,
    /// Brightness including the fade, in 1/256 steps (0 ..= 255 * 256; `gamma::scale_lit`).
    /// The base's level, the effects', and the overlays' (1/256 brightness steps, fade applied).
    k_base: u16,
    k_fx: u16,
    k_overlay: u16,
    /// The effects' level before the fade (the update indicator).
    fx: u32,
    /// Calibration needed: time since the indicator started (`Engine::cal_since`).
    cal_t: Option<u32>,
    /// The game key's flash this frame ([`game_flash`]).
    game_flash: Option<Rgb>,
    /// The WASD keys' flash this frame ([`wasd_flash`], [`rocket_flash`]), and the keys it is on.
    wasd_flash: Option<Rgb>,
    wasd_flash_keys: Mask,
}

impl Ctx {
    /// The confirmation flash LED `i` shows this frame, if any: the game key's, else the WASD keys' (where the WASD
    /// indicator is shown, [`wasd_shown`]: a Fn+G press in typing flashes on the Fn layer, never on the typing keys).
    fn flash_on(&self, inp: &Inputs, i: usize) -> Option<Rgb> {
        let b = bit(i);
        self.game_flash
            .filter(|_| inp.game_keys & b != 0)
            .or_else(|| {
                self.wasd_flash
                    .filter(|_| self.wasd_flash_keys & b != 0 && wasd_shown(inp))
            })
    }
}

#[derive(Clone, Debug)]
pub struct Engine {
    glow: [u16; NUM_LEDS],
    /// Fade level 0-1000.
    level: u32,
    last_ms: u32,
    last_activity: u32,
    powered_since: Option<u32>,
    alert: Option<(Alert, u32)>,
    test: Option<(u8, u32)>,
    /// Calibration needed: when the indicator started (the first frame fully faded in with [`CalState::Needed`]).
    /// Cleared by any other state and by an unconfigured USB (unplugged, LEDs off the cable), so a plug-in or a
    /// `calib reset` starts the hard blinks again; an idle fade or a suspend keeps it.
    cal_since: Option<u32>,
    started: bool,
    /// Game mode as of the last frame (`None` before the first): a change starts the game key's flash.
    game_prev: Option<bool>,
    /// The game key's flash: to which state, since when.
    game_since: Option<(bool, u32)>,
    /// The gaming slot's analog WASD as of the last frame and the slot that was active (`None` before the first): a
    /// change with the same slot active starts the WASD keys' flash (one that comes with a profile switch, as keymux's
    /// WASD with its game window, shows steady, without a flash).
    /// What it showed, and on which keys.
    wasd_prev: Option<(u8, WasdShow, Mask)>,
    /// The WASD keys' flash: on (to which colour) or off, since when, on which keys (the new state's, or going off the
    /// old state's).
    wasd_since: Option<(WasdShow, u32, Mask)>,
    /// Keys down in the last frame (a new one starts a ripple).
    prev_pressed: Mask,
    ripples: Ripples,
    /// The steno slot's look: its keys and the stroke in progress.
    pub steno: StenoLook,
    /// The brightness meter and the end-of-range blink ([`crate::knob_ui`]).
    pub knob_ui: KnobUi,
    ctx: Ctx,
    /// The board is being updated (the brain over the link); [`Alert::Dfu`] counts too. [`Engine::flash_key`] then
    /// alternates [`FLASH_COLOUR`] and black, over everything, at no less than the alerts' brightness. The USB state,
    /// the master switch and the current cap rule as for any alert.
    pub flashing: bool,
    /// The LED that shows it (chain index; [`knob_ui::NO_KEY`](crate::knob_ui::NO_KEY): none).
    pub flash_key: u8,
    /// Since when the update shows.
    flash_since: Option<u32>,
    /// The brightness the frames show, in 1/256 steps: it glides to the setting ([`GLIDE_MS`]).
    shown: u32,
    shown_set: bool,
    /// Cap applied to the last frame's base (256 = none), for status.
    pub last_limit: u32,
    pub last_ma: u32,
    /// The worst-case burst of the last frame as it goes out (`power::Counts::burst_nc`), nanocoulombs.
    pub last_burst_nc: u32,
    /// The level (1/256 brightness steps) at which the resting look reaches the current cap, from the last plain
    /// frame: the base curve's full.
    pub base_top: u16,
    /// What of each LED of the last frame is the resting look (the rest is effects): what the cap scales first.
    pub base: Frame16,
    /// The drive current the meter's keys may take, from the last frame (`knob_ui`): what the cap leaves over the
    /// rest of the look, at least what the look drew on that row. Microamps.
    meter_room: Option<u32>,
    /// The look of this frame before the knob's meter and the update indicator (all of it, and the meter's row), and
    /// its resting colours (no press, layer or hint).
    look: power::LookLoad,
    look_row: power::LookLoad,
    look_base: power::LookLoad,
    /// This frame is the look itself (no alert, test, depth view, rescue light, calibration): its base top counts.
    look_plain: bool,
    row_mask: Mask,
    /// The burst, not the average, set the last frame's scaling.
    pub last_burst_limited: bool,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

/// The brightness the frames show follows the setting with this time constant: the knob's small steps (one every
/// few tens of milliseconds while it is held deep) become one smooth ramp, and a jump of the setting (a key step, a
/// host's `Set`) is a short fade instead of a cut.
pub const GLIDE_MS: u32 = 80;

/// One frame (`dt` ms) of the glide from `shown` towards `target` (both in 1/256 brightness steps): a share
/// `dt / GLIDE_MS` of the way, at least one 1/256 step, never past the target.
const fn glide(shown: u32, target: u32, dt: u32) -> u32 {
    let diff = shown.abs_diff(target);
    if diff == 0 || dt == 0 {
        return shown;
    }
    let mut step = diff * dt / GLIDE_MS;
    if step == 0 {
        step = 1;
    }
    if step > diff {
        step = diff;
    }
    if target > shown {
        shown + step
    } else {
        shown - step
    }
}

/// Breathing level 0-255 (a squared triangle, period 4 s).
const fn breath(now: u32) -> u8 {
    let t = now % 4000;
    let tri = if t < 2000 { t } else { 4000 - t };
    let x = tri * 255 / 2000;
    (x * x / 255) as u8
}

impl Engine {
    pub const fn new() -> Self {
        Self {
            glow: [0; NUM_LEDS],
            level: 0,
            last_ms: 0,
            last_activity: 0,
            powered_since: None,
            alert: None,
            test: None,
            cal_since: None,
            started: false,
            game_prev: None,
            game_since: None,
            wasd_prev: None,
            wasd_since: None,
            prev_pressed: 0,
            ripples: Ripples::new(),
            steno: StenoLook::new(),
            knob_ui: KnobUi::new(),
            flashing: false,
            flash_key: crate::knob_ui::NO_KEY,
            flash_since: None,
            ctx: Ctx {
                editing: false,
                now: 0,
                decay: 1,
                k_base: 0,
                k_fx: 0,
                k_overlay: 0,
                fx: 0,
                cal_t: None,
                game_flash: None,
                wasd_flash: None,
                wasd_flash_keys: 0,
            },
            shown: 0,
            shown_set: false,
            last_limit: 256,
            last_ma: 0,
            last_burst_nc: 0,
            last_burst_limited: false,
            base_top: Rgb16::MAX,
            base: Frame16::BLACK,
            meter_room: None,
            look: power::LookLoad {
                leds: 0,
                units: 0,
                lit: 0,
                linear: 0,
            },
            look_row: power::LookLoad {
                leds: 0,
                units: 0,
                lit: 0,
                linear: 0,
            },
            look_base: power::LookLoad {
                leds: 0,
                units: 0,
                lit: 0,
                linear: 0,
            },
            look_plain: false,
            row_mask: 0,
        }
    }

    /// Shows `alert` for `ms` milliseconds from `now` (over everything).
    pub const fn raise(&mut self, alert: Alert, now: u32, ms: u32) {
        self.alert = Some((alert, now.wrapping_add(ms)));
    }

    /// Starts a test pattern (0: the chain walk, 1: red, green, blue, white). `None` for a pattern that does not
    /// exist. It runs [`TEST_MS`], whatever the settings say about idle and brightness.
    pub const fn start_test(&mut self, pattern: u8, now: u32) -> Option<()> {
        if pattern >= TEST_PATTERNS {
            return None;
        }
        self.test = Some((pattern, now));
        Some(())
    }

    pub const fn stop_test(&mut self) {
        self.test = None;
    }

    pub const fn testing(&self) -> bool {
        self.test.is_some()
    }

    /// The press rings of the ripple mode.
    pub const fn ripples(&self) -> &Ripples {
        &self.ripples
    }

    fn alert_now(&self) -> Option<Alert> {
        self.alert.map(|(a, _)| a)
    }

    /// Time step, fades, idle and the power decision.
    pub fn begin(&mut self, cfg: &LedConfig, inp: &Inputs) -> Plan {
        let now = inp.now_ms;
        let dt = if self.started {
            now.wrapping_sub(self.last_ms).min(100)
        } else {
            self.last_activity = now;
            0
        };
        self.started = true;
        self.last_ms = now;
        if let Some((_, until)) = self.alert
            && (now.wrapping_sub(until) as i32) >= 0
        {
            self.alert = None;
        }
        if let Some((_, since)) = self.test
            && now.wrapping_sub(since) >= TEST_MS
        {
            self.test = None;
        }
        // While the brightness is being edited the board shows the edited value, whatever would hide it
        let editing = self.knob_ui.editing(now);
        let rescue = inp.rescue && !editing;
        let active = inp.pressed != 0 || inp.depth.iter().any(|&d| d >= GLOW_FLOOR * 2);
        if active {
            self.last_activity = now;
        }
        let idle = cfg.idle_minutes != 0
            && now.wrapping_sub(self.last_activity) >= u32::from(cfg.idle_minutes) * 60_000;
        if self.flashing || matches!(self.alert_now(), Some(Alert::Dfu)) {
            self.flash_since.get_or_insert(now);
        } else {
            self.flash_since = None;
        }
        let special = self.alert.is_some()
            || self.test.is_some()
            || inp.depth_view
            || self.flash_since.is_some();
        // An alert, a test or the depth view shows whatever the brightness and the idle limit say (the master switch
        // and the USB state can always hide it).
        let lit = editing || (cfg.enabled && ((cfg.brightness > 0 && !idle) || special));
        let usb_ok = inp.usb == Usb::Configured;
        let target = if lit && usb_ok { 1000 } else { 0 };
        if inp.usb == Usb::Suspended || inp.usb == Usb::Unconfigured {
            self.level = 0;
        } else {
            let step = (dt * 1000 / FADE_MS).max(u32::from(dt > 0));
            self.level = if target > self.level {
                (self.level + step).min(target)
            } else {
                self.level.saturating_sub(step).max(target)
            };
        }
        // the rescue light does not move `level`: letting go gives back the fade as it would have been
        // an edit shows at once, without the fade in; afterwards the usual fade takes the board back
        if editing && usb_ok {
            self.level = 1000;
        }
        let power = usb_ok && (rescue || target > 0 || self.level > 0);
        if power {
            self.powered_since.get_or_insert(now);
        } else {
            self.powered_since = None;
            self.glow = [0; NUM_LEDS];
            self.ripples.clear();
        }
        // every key that went down since the last frame starts a ring (ripple mode only)
        let new = inp.pressed & !self.prev_pressed;
        self.prev_pressed = inp.pressed;
        if power && cfg.mode == Mode::Ripple && new != 0 {
            for (i, &p) in inp.pos.iter().enumerate().take(inp.count) {
                if new & bit(i) != 0 {
                    self.ripples.start(p, now);
                }
            }
        }
        self.steno
            .sample(cfg, inp.slot, inp.layer, inp.cal, inp.pressed);
        let up = self
            .powered_since
            .is_some_and(|s| now.wrapping_sub(s) >= POWER_UP_MS);
        // game mode changed (the key, a game window, the host's flag): the game key confirms it
        if self.game_prev.is_some_and(|p| p != inp.game_mode) {
            self.game_since = Some((inp.game_mode, now));
        }
        self.game_prev = Some(inp.game_mode);
        let game_flash = self
            .game_since
            .and_then(|(on, since)| game_flash(on, now.wrapping_sub(since)));
        if game_flash.is_none() {
            self.game_since = None;
        }
        // the gaming slot's WASD mode changed (Fn+G's step from any slot, `wasd toggle` or `set`, the host's WASD): its
        // keys confirm it where they show it (`wasd_shown`: in gaming, or on the Fn layer of another slot; gold on,
        // Rocket on, off: from Rocket to plain analog the gold pulses, from analog to Rocket the purple)
        let show = WasdShow::of(inp);
        match self.wasd_prev {
            Some((slot, was, keys)) if slot == inp.slot && was != show => {
                self.wasd_since = Some(if show == WasdShow::Off {
                    (show, now, keys)
                } else {
                    (show, now, inp.wasd_keys)
                });
            }
            Some((slot, ..)) if slot != inp.slot => self.wasd_since = None,
            _ => {}
        }
        self.wasd_prev = Some((inp.slot, show, inp.wasd_keys));
        let wasd_flash = self.wasd_since.and_then(|(to, since, _)| {
            let t = now.wrapping_sub(since);
            match to {
                WasdShow::Off => wasd_flash(false, t),
                WasdShow::Analog => wasd_flash(true, t),
                WasdShow::Rocket => rocket_flash(true, t),
            }
        });
        let wasd_flash_keys = self.wasd_since.map_or(0, |(.., keys)| keys);
        if wasd_flash.is_none() {
            self.wasd_since = None;
        }
        if inp.cal != CalState::Needed || inp.usb == Usb::Unconfigured {
            self.cal_since = None;
        } else if self.level >= 1000 && up {
            self.cal_since.get_or_insert(now);
        }
        // the settings are clamped where they come in; this keeps the top even if one path forgot (the steno look and
        // the ambient modes draw with `k` too)
        let brightness = cfg.brightness.min(LedConfig::MAX_BRIGHTNESS);
        // the brightness the frames show glides to the setting, so the knob's steps read as one smooth ramp
        let target = u32::from(brightness) << 8;
        self.shown = if self.shown_set {
            glide(self.shown, target, dt)
        } else {
            target
        };
        self.shown_set = true;
        // The rescue light is drawn over the setting's glide and the fade without moving either: at least its floor,
        // at once. A switched-off board counts as dark.
        let (shown, level) = if rescue {
            let set = if cfg.enabled { self.shown } else { 0 };
            (set, 1000)
        } else {
            (self.shown, self.level)
        };
        let effect = cfg.effect_curve.apply(
            shown,
            u32::from(LedConfig::EFFECT_FLOOR) << 8,
            u32::from(Rgb16::MAX),
        );
        let base = cfg
            .base_curve
            .apply(
                shown,
                u32::from(LedConfig::BASE_FLOOR) << 8,
                u32::from(self.base_top),
            )
            .min(effect);
        let effect = if rescue {
            effect.max(u32::from(RESCUE_BRIGHTNESS) << 8)
        } else {
            effect
        };
        self.knob_ui
            .begin(cfg, now, self.shown, effect, level, self.meter_room);
        self.look = power::LookLoad::default();
        self.look_row = power::LookLoad::default();
        self.look_base = power::LookLoad::default();
        self.row_mask = self.knob_ui.row_mask();
        self.look_plain = !special && !rescue;
        let k = |b: u32| (b * level / 1000) as u16;
        self.ctx = Ctx {
            editing,
            now,
            decay: (dt * 1000 / TAIL_MS).max(u32::from(dt > 0)) as u16,
            k_base: k(base),
            k_fx: k(effect),
            k_overlay: k(effect.max(u32::from(OVERLAY_MIN_BRIGHTNESS) << 8)),
            fx: effect,
            cal_t: self.cal_since.map(|s| now.wrapping_sub(s)),
            game_flash,
            wasd_flash,
            wasd_flash_keys,
        };
        Plan {
            power,
            send: power && up,
        }
    }

    /// Colours of LEDs `first..last` into `out`, rounded to 8 bits ([`Self::render16`] without the fraction).
    pub fn render(
        &mut self,
        cfg: &LedConfig,
        inp: &Inputs,
        first: usize,
        last: usize,
        out: &mut Frame,
    ) {
        let mut hi = Frame16::BLACK;
        self.render16(cfg, inp, first, last, &mut hi);
        for i in first..last.min(NUM_LEDS) {
            out.0[i] = hi.0[i].rounded();
        }
    }

    /// Colours of LEDs `first..last` into `out`: final values (gamma and brightness applied) in 1/256 counts, before
    /// the cap.
    pub fn render16(
        &mut self,
        cfg: &LedConfig,
        inp: &Inputs,
        first: usize,
        last: usize,
        out: &mut Frame16,
    ) {
        let ctx = self.ctx;
        let mut cfg = *cfg;
        let mut inp = Inputs { ..*inp };
        if ctx.editing {
            inp.rescue = false;
            if cfg.mode == Mode::Dark {
                cfg.mode = Mode::Solid;
            }
        }
        let (cfg, inp) = (&cfg, &inp);
        let steno = self.steno.frame(cfg, inp.slot, ctx.now);
        for i in first..last.min(NUM_LEDS) {
            let d = inp.depth[i].min(1000);
            let d = if d < GLOW_FLOOR { 0 } else { d };
            let prev = self.glow[i];
            let g = if d >= prev {
                d
            } else {
                prev.saturating_sub(ctx.decay)
            };
            self.glow[i] = g;
            let drawn = if let Some((p, since)) = self.test {
                Drawn::overlay(test_colour(p, i, inp.count, ctx.now.wrapping_sub(since)))
            } else if let Some(a) = self.alert_now() {
                Drawn::overlay(alert_colour(a, ctx.now))
            } else if inp.depth_view && !inp.rescue && !matches!(inp.cal, CalState::Running(_)) {
                let game = inp.game_keys & bit(i) != 0;
                let wasd = inp.wasd_keys & bit(i) != 0;
                match ctx.flash_on(inp, i) {
                    Some(c) => Drawn::overlay(c),
                    // the game mode and WASD indicators, while their keys are at rest: pressed, a key shows its
                    // travel like the rest (the WASD keys then show the stick's travel)
                    _ if game && inp.game_mode && d == 0 => Drawn::overlay(GAME_ON),
                    _ if wasd && inp.wasd_mode && d == 0 && wasd_shown(inp) => {
                        Drawn::overlay(wasd_on(inp))
                    }
                    // the travel itself (the peak since the last frame, rest noise cut), not the glow's fading tail
                    _ => Drawn::overlay(depth_colour((inp.has_depth & bit(i) != 0).then_some(d))),
                }
            } else {
                let s = steno.as_ref();
                let flash = ctx.flash_on(inp, i);
                led_colour(cfg, inp, &self.ripples, s, i, g, ctx.now, ctx.cal_t, flash)
            };
            let level = if drawn.overlay {
                ctx.k_overlay
            } else {
                // from the base's level to the effects', by how much of an effect the key shows
                let (b, f) = (u32::from(ctx.k_base), u32::from(ctx.k_fx));
                (b + f.saturating_sub(b) * u32::from(drawn.weight) / 255) as u16
            };
            // gamma and the brightness in one step, the colour as a whole (`gamma::scale_lit`)
            out.0[i] = crate::gamma::scale_lit16(drawn.colour, level);
            let under = crate::gamma::scale_lit16(drawn.base, ctx.k_base);
            self.base.0[i] = Rgb16::new(
                under.r.min(out.0[i].r),
                under.g.min(out.0[i].g),
                under.b.min(out.0[i].b),
            );
            // the look itself, before the knob's meter: what the meter's room goes by; its resting colours: the base's top
            self.look.add(out.0[i]);
            if self.row_mask & bit(i) != 0 {
                self.look_row.add(out.0[i]);
            }
            self.look_base.add(Rgb16::from_rgb(drawn.resting));
            self.look_base.add_colour(drawn.resting);
            let overlay = drawn.overlay;
            if overlay {
                self.look_plain = false;
            }
            // the knob's meter and end blink: over the normal look, under alerts, tests, the depth view and a
            // running calibration
            if !overlay && !matches!(inp.cal, CalState::Running(_)) {
                let under = out.0[i];
                out.0[i] = self.knob_ui.apply(i, under);
                if out.0[i] != under {
                    self.base.0[i] = Rgb16::BLACK;
                }
            }
            if let Some(since) = self.flash_since
                && i == self.flash_key as usize
            {
                out.0[i] = flash_colour(ctx.fx, ctx.now.wrapping_sub(since));
                self.base.0[i] = Rgb16::BLACK;
            }
        }
    }

    /// The current cap on the finished frame in 1/256 counts, so that every dithered frame of it stays under the cap
    /// (`power::split16`: the base gives way first) and its burst under `power::BURST_NC`. Returns the estimated current
    /// of the brightest dithered frame in mA. (The firmware does the same in slices: `power::range_load`,
    /// [`Self::cap16`], `power::scale_split`, [`Self::burst16`], [`Self::done`].)
    pub fn finish16(&mut self, cfg: &LedConfig, out: &mut Frame16) -> u32 {
        let load = power::range_load(out, 0, NUM_LEDS);
        let base = power::range_load(&self.base, 0, NUM_LEDS);
        let k = self.cap16(cfg, load, base);
        power::scale_split(out, &self.base, 0, NUM_LEDS, k);
        let mut counts = power::Counts::new();
        counts.add16(out, 0, NUM_LEDS);
        let k = self.burst16(&counts);
        let after = power::scale16_range(out, 0, NUM_LEDS, k);
        self.done(after.peak_ua())
    }

    /// The factors that keep every dithered frame of a frame with `load`, `base` of it the resting look, under the cap.
    pub fn cap16(&mut self, cfg: &LedConfig, load: power::Load, base: power::Load) -> power::Split {
        let k = power::split16(load, base, u32::from(cfg.cap_ma));
        self.last_limit = k.base.min(k.effect) >> 8;
        self.knob_room(cfg);
        k
    }

    /// The factor that keeps the burst of the frame scaled by [`Self::cap16`]'s (its `counts`) under
    /// `power::BURST_NC` ([`power::FULL`] = none). The status' limit takes it in; [`Self::last_burst_nc`] and
    /// [`Self::last_burst_limited`] say what the burst was and whether it scaled.
    pub fn burst16(&mut self, counts: &power::Counts) -> u32 {
        let e = counts.burst_nc();
        let k = power::burst_factor_nc(e);
        // the burst of the frame as it goes out: it shrinks with the factor (`power::burst_factor`)
        self.last_burst_nc = if k >= power::FULL {
            e
        } else {
            self.last_limit = ((u64::from(self.last_limit) * u64::from(k)) >> 16) as u32;
            ((u64::from(e) * u64::from(k)).div_ceil(u64::from(power::FULL)) as u32
                + power::BURST_SLACK_NC)
                .min(e)
        };
        self.last_burst_limited = k < power::FULL;
        k
    }

    /// The meter's room and the base's top, from this frame's look (`render16`'s).
    fn knob_room(&mut self, cfg: &LedConfig) {
        let cap_ua = u32::from(cfg.cap_ma).min(power::MAX_TOTAL_MA) * 1000;
        if self.look.leds == 0 {
            return;
        }
        // the meter replaces the look on its row: it may take what the cap leaves over the rest, and half the drive
        // current at least (the base gives way to it)
        let rest = self.look.upper_ua() - self.look_row.upper_ua();
        let row_quiescent = self.look_row.leds * power::QUIESCENT_UA;
        let room = cap_ua.saturating_sub(rest + row_quiescent);
        let half = cap_ua.saturating_sub(self.look.leds * power::QUIESCENT_UA) / 2;
        self.meter_room = Some(room.max(half));
        if self.look_plain {
            self.base_top =
                power::top_level(self.look_base, u32::from(cfg.cap_ma)).unwrap_or(Rgb16::MAX);
        }
    }

    /// The current cap on an 8-bit frame ([`Self::render`]'s). Returns the estimated current in mA after the cap.
    pub fn finish(&mut self, cfg: &LedConfig, out: &mut Frame) -> u32 {
        let total = self.gamma_range(out, 0, NUM_LEDS);
        let k = self.cap(cfg, total);
        let ua = self.scale_range(out, 0, NUM_LEDS, k);
        self.done(ua)
    }

    /// The estimated current of LEDs `first..last` (microamps). The gamma is already in the rendered values
    /// (`render`); the name stays for the firmware's slices.
    pub fn gamma_range(&mut self, out: &mut Frame, first: usize, last: usize) -> u32 {
        power::range_ua(out, first, last)
    }

    /// The factor that keeps a frame of `total_ua` under the cap ([`power::FULL`] = none). The status keeps it in
    /// 256ths.
    pub fn cap(&mut self, cfg: &LedConfig, total_ua: u32) -> u32 {
        let k = power::factor(total_ua, u32::from(cfg.cap_ma));
        self.last_limit = k >> 8;
        k
    }

    /// Applies the cap factor to LEDs `first..last`; returns their new estimate (microamps).
    pub fn scale_range(&mut self, out: &mut Frame, first: usize, last: usize, k: u32) -> u32 {
        power::scale_range(out, first, last, k)
    }

    /// The frame is done with this total (microamps); returns mA.
    pub const fn done(&mut self, total_ua: u32) -> u32 {
        self.last_ma = total_ua.div_ceil(1000);
        self.last_ma
    }
}

/// The update indicator `t` ms after it started: [`FLASH_COLOUR`] for the first half of every [`FLASH_PERIOD_MS`],
/// black for the second, at the alert brightness at least and without the idle fade.
const fn flash_colour(effect: u32, t: u32) -> Rgb16 {
    if t % FLASH_PERIOD_MS >= FLASH_PERIOD_MS / 2 {
        return Rgb16::BLACK;
    }
    let min = (OVERLAY_MIN_BRIGHTNESS as u32) << 8;
    let level = if effect > min { effect } else { min };
    crate::gamma::scale_lit16(FLASH_COLOUR, level as u16)
}

const fn test_colour(pattern: u8, i: usize, count: usize, t: u32) -> Rgb {
    match pattern {
        // the chain walk: one white LED moves along the chain, the rest dim blue (order check)
        0 => {
            if (t / 120) as usize % count == i {
                Rgb::WHITE
            } else {
                Rgb::new(0, 0, 40)
            }
        }
        _ => match (t / 1000) % 4 {
            0 => Rgb::new(255, 0, 0),
            1 => Rgb::new(0, 255, 0),
            2 => Rgb::new(0, 0, 255),
            _ => Rgb::WHITE,
        },
    }
}

const fn alert_colour(a: Alert, now: u32) -> Rgb {
    match a {
        Alert::Error => {
            if (now / 125).is_multiple_of(2) {
                Rgb::new(255, 0, 0)
            } else {
                Rgb::BLACK
            }
        }
        Alert::Dfu => {
            if (now / 60).is_multiple_of(2) {
                Rgb::WHITE
            } else {
                Rgb::new(0, 0, 255)
            }
        }
        Alert::Host { slot, state } => {
            let t = now % HOST_BLINK_PERIOD_MS;
            let blinks = if slot == 0 {
                1
            } else if slot > 4 {
                4
            } else {
                slot as u32
            };
            if t >= blinks * 300 || t % 300 >= 120 {
                return Rgb::BLACK;
            }
            match state {
                HostState::Searching => Rgb::new(0, 80, 255),
                HostState::Connected => Rgb::new(0, 255, 0),
                HostState::Pairing => Rgb::new(255, 0, 255),
            }
        }
    }
}

/// What the calibration-needed key shows `t` ms after the indicator started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalLook {
    /// The first [`CAL_HARD_CYCLES`] rounds: mixed this far (0-255) into full amber, at the alert brightness when > 0.
    Hard(u8),
    /// Then: mixed this far into the dim amber ([`CAL_LEVEL`]), at the normal brightness.
    Soft(u8),
}

/// The calibration-needed indicator's look `t` ms after it started: two short blinks (150 ms, 150 ms apart) every
/// [`CAL_HARD_PERIOD_MS`] for [`CAL_HARD_CYCLES`] rounds, then the soft pulse ([`cal_pulse`]).
pub const fn cal_look(t: u32) -> CalLook {
    let hard = CAL_HARD_CYCLES * CAL_HARD_PERIOD_MS;
    if t < hard {
        let p = t % CAL_HARD_PERIOD_MS;
        CalLook::Hard(if p < 150 || (p >= 300 && p < 450) {
            200
        } else {
            0
        })
    } else {
        CalLook::Soft(cal_pulse(t - hard))
    }
}

/// Soft calibration-needed pulse 0-255: a squared triangle [`CAL_PULSE_MS`] long every [`CAL_PERIOD_MS`], 0 between.
pub const fn cal_pulse(t: u32) -> u8 {
    let t = t % CAL_PERIOD_MS;
    if t >= CAL_PULSE_MS {
        return 0;
    }
    let half = CAL_PULSE_MS / 2;
    let tri = if t < half { t } else { CAL_PULSE_MS - t };
    let x = tri * 255 / half;
    (x * x / 255) as u8
}

/// One LED before brightness.
struct Drawn {
    /// What shows.
    colour: Rgb,
    /// What of it is the resting look (black: the key is all effect).
    base: Rgb,
    /// How much of an effect it is (0: the base's level, 255: the effects').
    weight: u8,
    /// Drawn at the overlay brightness floor.
    overlay: bool,
    /// The mode's colour here with nothing pressed, held or blinking: what the base's top goes by.
    resting: Rgb,
}

impl Drawn {
    const fn overlay(colour: Rgb) -> Self {
        Self {
            colour,
            base: Rgb::BLACK,
            weight: 255,
            overlay: true,
            resting: Rgb::BLACK,
        }
    }
}

#[allow(clippy::too_many_arguments)]
/// One LED's colour before brightness.
fn led_colour(
    cfg: &LedConfig,
    inp: &Inputs,
    ripples: &Ripples,
    steno: Option<&Look>,
    i: usize,
    glow: u16,
    now: u32,
    cal_t: Option<u32>,
    flash: Option<Rgb>,
) -> Drawn {
    let col = cfg.colors[usize::from(inp.slot).min(SLOTS - 1)];
    let b = bit(i);
    let mut base = match cfg.mode {
        Mode::Solid => col.scale(160),
        Mode::Reactive => col.scale(64),
        Mode::Breathe => col.scale(40 + (u32::from(breath(now)) * 130 / 255) as u8),
        Mode::Dark => Rgb::BLACK,
        Mode::Wave | Mode::Aurora | Mode::Ripple => ambient(cfg.mode, ripples, inp.pos[i], now),
    };
    // steno without its brain: the colour breathes until the link is up
    if inp.slot == 2 && inp.brain == Brain::Down {
        base = col.scale(40 + (u32::from(breath(now)) * 180 / 255) as u8);
    }
    // the resting colour, steady (a breath at its top), for the base's top
    let mut resting = match cfg.mode {
        Mode::Breathe => col.scale(170),
        Mode::Ripple => fx::pastel(fx::wave_hue(inp.pos[i], now), RIPPLE_BASE),
        _ => base,
    };
    if inp.slot == 2 && inp.brain == Brain::Down {
        resting = col.scale(220);
    }
    // the steno look replaces the base; on its base layer also the glow and the modifier white
    let stroking = steno.filter(|_| inp.layer == Layer::Base);
    if let Some(s) = steno {
        let breathing = (inp.brain == Brain::Down).then(|| breath(now));
        base = s.rest(b, breathing);
        resting = s.rest(b, None);
    }
    let glow = if stroking.is_some() { 0 } else { glow };
    let mut hot = col.mix(Rgb::WHITE, 128);
    // the whole key is an effect (a hint, a layer's key, the rescue light, Caps)
    let mut lifted = inp.rescue;
    if inp.rescue && inp.led_keys & b != 0 {
        base = RESCUE_LED_KEY;
        hot = RESCUE_LED_KEY;
        lifted = true;
    } else if inp.layer != Layer::Base {
        let lc = inp.layer.color();
        lifted |= inp.layer_keys & b != 0;
        base = if inp.layer_keys & b != 0 && inp.hints.game & b != 0 {
            // the game mode key says which way it would switch: bright pink on, dim white off
            if inp.game_mode {
                HINT_GAME
            } else {
                HINT_GAME_OFF
            }
        } else if inp.layer_keys & b != 0 && inp.hints.wasd & b != 0 {
            // the WASD toggle says the same: bright gold while analog WASD is on (purple in Rocket League mode), dim
            // white while it is off
            if inp.wasd_rocket && inp.wasd_mode {
                HINT_ROCKET
            } else if inp.wasd_mode {
                HINT_WASD
            } else {
                HINT_WASD_OFF
            }
        } else if inp.layer_keys & b != 0 {
            // a special key is a little brighter than the plain layer keys
            inp.hints
                .color(cfg, b)
                .map_or_else(|| lc.scale(110), |hint| hint.scale(150))
        } else if inp.rescue {
            Rgb::BLACK
        } else {
            base.scale(50)
        };
        hot = lc.mix(Rgb::WHITE, 128);
    }
    if inp.caps & b != 0 {
        base = AMBER.scale(200);
        lifted = true;
    }
    // analog WASD on in gaming: its keys on the pad gold (A and D purple in Rocket League mode) on every layer and look
    // while gaming is the slot, and on the Fn layer of every slot (`wasd_shown`; unless one is the toggle itself,
    // hinted above)
    let wasd_hinted = inp.layer != Layer::Base && inp.layer_keys & inp.hints.wasd & b != 0;
    if inp.wasd_mode && inp.wasd_keys & b != 0 && !wasd_hinted && wasd_shown(inp) {
        base = wasd_on(inp);
        lifted = true;
    }
    // game mode on: the game key pink on every layer and look (the Fn hint above already says so, brighter)
    let game_hinted = inp.layer != Layer::Base && inp.layer_keys & inp.hints.game & b != 0;
    if inp.game_mode && inp.game_keys & b != 0 && !game_hinted {
        base = GAME_ON;
        lifted = true;
    }
    // a running calibration covers the flash like everything else
    let flash = flash.filter(|_| !matches!(inp.cal, CalState::Running(_)));
    lifted |= flash.is_some();
    let look = match cal_t {
        Some(t) if inp.cal == CalState::Needed && inp.cal_keys & b != 0 => Some(cal_look(t)),
        _ => None,
    };
    // what stays when the cap takes the base down
    let under = if lifted { Rgb::BLACK } else { base };
    let mut weight = if lifted { 255 } else { 0 };
    if let Some(CalLook::Soft(w)) = look {
        base = base.mix(AMBER.scale(CAL_LEVEL), w);
        weight = weight.max(w);
    }
    let mut overlay = false;
    match inp.cal {
        CalState::Running(done) => {
            base = if done & b != 0 {
                Rgb::new(0, 255, 0).scale(160)
            } else {
                Rgb::new(255, 0, 0).scale(60)
            };
            overlay = true;
        }
        CalState::Ok | CalState::Needed => {}
    }
    let glow = ((u32::from(glow) * 255) / 1000) as u8;
    weight = weight.max(glow);
    let mut c = base.add(hot.scale(glow));
    if let Some(s) = stroking {
        if s.chord & b != 0 {
            c = c.mix(s.lit(b), s.weight);
            weight = weight.max(s.weight);
        }
    } else if inp.mod_keys & b != 0 && inp.pressed & b != 0 {
        c = Rgb::WHITE;
        weight = 255;
    }
    // the game key's or the WASD keys' flash: over the glow (a key was just pressed to toggle it) and the hint
    if let Some(f) = flash {
        c = f;
        weight = 255;
    }
    if let Some(CalLook::Hard(w)) = look
        && w > 0
    {
        c = c.mix(AMBER, w);
        overlay = true;
    }
    Drawn {
        colour: c,
        base: if overlay { Rgb::BLACK } else { under },
        weight,
        overlay,
        resting,
    }
}

/// The base colour of an ambient mode at `p`, before the brightness (`Wave`, `Aurora`, `Ripple`; black otherwise).
pub fn ambient(mode: Mode, ripples: &Ripples, p: Pos, now: u32) -> Rgb {
    match mode {
        Mode::Wave => fx::wave(p, now).scale(WAVE_LEVEL),
        Mode::Aurora => fx::aurora(p, now).scale(AURORA_LEVEL),
        Mode::Ripple => {
            let hue = fx::wave_hue(p, now);
            let base = fx::pastel(hue, RIPPLE_BASE);
            // the ring is the opposite side of the wheel, so it reads against the wave under it
            let ring = fx::pastel(hue.wrapping_add((fx::TURN / 2) as u16), RIPPLE_RING);
            base.mix(ring, ripples.level(p, now))
        }
        Mode::Solid | Mode::Reactive | Mode::Breathe | Mode::Dark => Rgb::BLACK,
    }
}
