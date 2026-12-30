//! The LED service: settings, effects state and the keyboard-side inputs, with no hardware (`app` runs it from the LED
//! task; the scan task only hands it key depths). Host-tested in `tests/ledsvc.rs`.

use crate::extras::{WasdKeys, WasdMap};
use crate::hid::key as hk;
use crate::keymap::{Action, led};
use crate::keymaps::{Keymap, LAYER_BASE};
use crate::keytable::NUM_KEYS;
use crate::keytable::key_index;
use crate::knob::codes;
use crate::ledmap::{
    CAL_KEY, CAPS_KEY, GAME_KEY, LED_COUNT, LED_POS, RAW_GESTURE_KEY, led_of, peak_by_led,
};
use crate::profile::RAW_SLOT;
use crate::protocol::Status;
use crate::protocol_led::{LedStatus, Request, TEST_STOP, apply, flag};
use steno_leds::NUM_LEDS;
use steno_leds::color::{Frame, Frame16};
use steno_leds::config::LedConfig;
use steno_leds::engine::{
    Alert, Brain, CalState, Engine, Hints, Inputs, Layer, Mask, Plan, RESCUE_BRIGHTNESS, Usb, bit,
};
use steno_leds::knob_ui::{HostLevel, KnobUi, METER_KEYS, MeterKnob};
use steno_leds::power::{self, Load, Split};

/// What the active layers do to the keys' looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Roles {
    pub layer: Layer,
    /// Keys (as LEDs) with their own action on the top layer.
    pub layer_keys: Mask,
    /// Which of those keys get a colour of their own (Caps, F12, game mode, profile keys, knob keys).
    pub hints: Hints,
    /// Keys that are plain modifiers now.
    pub mod_keys: Mask,
    /// Keys of the top layer that control the LEDs.
    pub led_keys: Mask,
}

/// The action a key has through the layers that are on (`layers` bottom first): the topmost that is not transparent.
pub fn resolve(map: &Keymap, layers: &[u8], key: usize) -> Action {
    keyengine::layers::resolve(layers.iter().copied(), |l| {
        Some(map.layers[l as usize][key]).filter(|&a| a != Action::Transparent)
    })
    .map_or(Action::Transparent, |(_, a)| a)
}

/// Layer indicator and modifier keys for the layers that are on.
pub fn roles(map: &Keymap, layers: &[u8]) -> Roles {
    let mut build = RolesBuild::new(layers);
    while !build.step(map, layers, NUM_KEYS) {}
    build.roles()
}

/// [`roles`] a few keys at a time, for the LED task.
///
/// It shares its executor with the scan, and the roles of a new layer in one go held it for 0.9 ms on the board
/// (every key resolved through the layers some twenty times over, once per mask). Here every key is resolved once
/// and gives its bit to every mask it belongs to.
///
/// `map` and `layers` must be the same at every [`Self::step`] of one build; start a new one when they change.
#[derive(Clone, Copy, Debug)]
pub struct RolesBuild {
    roles: Roles,
    /// The next key to look at; `NUM_KEYS`: all done.
    next: usize,
}

impl RolesBuild {
    pub fn new(layers: &[u8]) -> Self {
        let top = layers.last().copied().unwrap_or(LAYER_BASE);
        let layer = Layer::from_u8(top);
        let mut roles = Roles {
            layer,
            ..Roles::default()
        };
        // Fn + Space is the raw profile's gesture, read from the physical keys (`rawgesture`), so no keymap says so
        if layer == Layer::Fn
            && let Some(l) = led_of(RAW_GESTURE_KEY)
        {
            roles.layer_keys |= bit(l);
            roles.hints.profile[RAW_SLOT] |= bit(l);
        }
        Self { roles, next: 0 }
    }

    /// The next `keys` keys. True when every key has been looked at.
    pub fn step(&mut self, map: &Keymap, layers: &[u8], keys: usize) -> bool {
        let end = self.next.saturating_add(keys).min(NUM_KEYS);
        let r = &mut self.roles;
        for k in self.next..end {
            let Some(l) = led_of(k) else {
                continue;
            };
            let a = resolve(map, layers, k);
            let is_mod = match a {
                Action::Key(u) => keyengine::is_modifier(u),
                Action::OneShot(_) => true,
                _ => false,
            };
            if is_mod {
                r.mod_keys |= bit(l);
            }
            // a key with its own action on the top layer
            if r.layer == Layer::Base
                || a == map.layers[LAYER_BASE as usize][k]
                || a == Action::Transparent
                || a == Action::NoOp
            {
                continue;
            }
            r.layer_keys |= bit(l);
            match a {
                Action::Key(hk::CAPS_LOCK) => r.hints.caps |= bit(l),
                Action::Key(hk::F12) => r.hints.f12 |= bit(l),
                Action::GameMode => r.hints.game |= bit(l),
                Action::ToggleWasd => r.hints.wasd |= bit(l),
                Action::Knob(c) => {
                    r.hints.knob |= bit(l);
                    if matches!(c, codes::LED_UP | codes::LED_DOWN) {
                        r.led_keys |= bit(l);
                    }
                }
                Action::Led(_) => r.led_keys |= bit(l),
                Action::Profile(s, _) => {
                    if let Some(m) = r.hints.profile.get_mut(s as usize) {
                        *m |= bit(l);
                    }
                }
                _ => {}
            }
        }
        self.next = end;
        end == NUM_KEYS
    }

    /// The roles, once [`Self::step`] has said that every key is in.
    pub const fn roles(&self) -> Roles {
        self.roles
    }
}

/// The LEDs of a slot's four WASD keys (`Extras::wasd`, key indices): what the analog WASD indicator lights.
pub const fn wasd_mask(keys: &WasdKeys) -> Mask {
    let mut m = 0;
    let mut n = 0;
    while n < keys.len() {
        let k = keys[n] as usize;
        if k < NUM_KEYS
            && let Some(l) = led_of(k)
        {
            m |= bit(l);
        }
        n += 1;
    }
    m
}

/// The LEDs of the WASD keys that `map` puts on the gamepad (not `none`): what the analog WASD indicator lights. All
/// four with `stick` and `racing`, A and D in Rocket League mode (`WasdMap::ROCKET`: W and S type).
pub const fn wasd_pad_mask(keys: &WasdKeys, map: WasdMap) -> Mask {
    let mut m = 0;
    let mut n = 0;
    while n < keys.len() {
        let k = keys[n] as usize;
        if map.on_pad(n)
            && k < NUM_KEYS
            && let Some(l) = led_of(k)
        {
            m |= bit(l);
        }
        n += 1;
    }
    m
}

/// What the scan side tells the LED task, as often as it likes (cheap to set).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct KeyboardState {
    pub slot: u8,
    pub roles: Roles,
    pub pressed: Mask,
    pub caps: bool,
    /// Game mode is on (`ProfileService::game_mode`): the key, the host's game window or its flag.
    pub game: bool,
    /// Analog WASD is on in the gaming slot (`Engine::gaming_wasd`, the only WASD mode that runs; Fn+G's cycle,
    /// `wasd toggle`, `wasd set gaming`, keymux's). Shown in the normal view only while the gaming slot is active, on
    /// the Fn layer in every slot (`steno_leds::engine`).
    pub wasd: bool,
    /// The gaming slot's WASD keys that are on the gamepad, as LEDs ([`wasd_pad_mask`]: all four, or A and D in
    /// Rocket League mode).
    pub wasd_keys: Mask,
    /// The gaming slot is in Rocket League mode (`Extras::is_rocket`): its keys and Fn+G in the Rocket colour.
    pub wasd_rocket: bool,
    pub brain: Brain,
    pub cal: CalState,
    pub usb: Usb,
    /// Keys (as LEDs) with a calibrated travel: the depth view shows the others as "no data".
    pub has_depth: Mask,
    /// The rescue light is held (`fnlight`).
    pub rescue: bool,
    /// The board's brain is being updated or recovered (`TagTeam::flashing`).
    pub flashing: bool,
}

/// The brightness meter's LEDs: row R5, left to right by where they sit on the board.
pub const METER_ROW: [u8; METER_KEYS] = {
    const IDS: [&str; METER_KEYS] = [
        "R5C1", "R5C2", "R5C3", "R5C4", "R5C5", "R5C6", "R5C7", "R5C8", "R5C9", "R5C10", "R5C11",
        "R5C12", "R5C13",
    ];
    let mut row = [0u8; METER_KEYS];
    let mut n = 0;
    while n < METER_KEYS {
        let Some(k) = key_index(IDS[n]) else {
            panic!("no such R5 key")
        };
        let Some(l) = led_of(k) else {
            panic!("an R5 key has no LED")
        };
        // insert by x
        let mut at = n;
        while at > 0 && LED_POS[row[at - 1] as usize].x > LED_POS[l].x {
            row[at] = row[at - 1];
            at -= 1;
        }
        row[at] = l as u8;
        n += 1;
    }
    row
};

/// The engine with the board's meter row and end key (T3) filled in.
const fn board_engine() -> Engine {
    let mut engine = Engine::new();
    let mut ui = KnobUi::new();
    ui.row = METER_ROW;
    if let Some(l) = led_of(CAL_KEY) {
        ui.end_key = l as u8;
        engine.flash_key = l as u8;
    }
    engine.knob_ui = ui;
    engine
}

/// What a request needs done besides answering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The status report (answer to Get and Set).
    Status(LedStatus),
    /// A plain acknowledgement: status and detail.
    Ack(Status, u16),
    /// Write `cfg` to the store, then acknowledge (`Ack(Ok, 0)` or `FlashError`).
    Save(LedConfig),
}

const fn inputs<'a>(
    now_ms: u32,
    peak: &'a [u16; NUM_LEDS],
    kb: &KeyboardState,
    depth_view: bool,
) -> Inputs<'a> {
    Inputs {
        now_ms,
        count: LED_COUNT,
        depth: peak,
        pressed: kb.pressed,
        slot: kb.slot,
        layer: kb.roles.layer,
        layer_keys: kb.roles.layer_keys,
        hints: kb.roles.hints,
        mod_keys: kb.roles.mod_keys,
        caps: match (kb.caps, led_of(CAPS_KEY)) {
            (true, Some(l)) => bit(l),
            _ => 0,
        },
        game_mode: kb.game,
        game_keys: match led_of(GAME_KEY) {
            Some(l) => bit(l),
            None => 0,
        },
        wasd_mode: kb.wasd,
        wasd_keys: kb.wasd_keys,
        wasd_rocket: kb.wasd_rocket,
        cal_keys: match led_of(CAL_KEY) {
            Some(l) => bit(l),
            None => 0,
        },
        brain: kb.brain,
        cal: kb.cal,
        usb: kb.usb,
        depth_view,
        rescue: kb.rescue,
        led_keys: kb.roles.led_keys,
        has_depth: kb.has_depth,
        pos: &LED_POS,
    }
}

#[derive(Clone, Debug)]
pub struct LedService {
    pub cfg: LedConfig,
    /// What is in the store (so the status can say "unsaved").
    pub saved: LedConfig,
    pub engine: Engine,
    pub kb: KeyboardState,
    /// The depth view is on (`led::DEPTH_VIEW`, `Request::DepthView`). Not a setting: never saved, off at power-up,
    /// and the settings are not touched by it, so turning it off gives back exactly the profile and layer colours.
    pub depth_view: bool,
    /// Deepest travel of each LED's key since the last frame.
    peak: [u16; NUM_LEDS],
    plan: Plan,
    now: u32,
    /// The frame's counts, added up by [`Self::load_slice`] for its burst (`power::Counts`).
    counts: power::Counts,
}

impl LedService {
    /// The service with `cfg`, clamped to the brightness and current limits.
    pub const fn new(cfg: LedConfig) -> Self {
        let cfg = cfg.clamped();
        Self {
            cfg,
            saved: cfg,
            engine: board_engine(),
            kb: KeyboardState {
                slot: 1,
                roles: Roles {
                    layer: Layer::Base,
                    layer_keys: 0,
                    hints: Hints {
                        caps: 0,
                        f12: 0,
                        game: 0,
                        wasd: 0,
                        knob: 0,
                        profile: [0; steno_leds::config::SLOTS],
                    },
                    mod_keys: 0,
                    led_keys: 0,
                },
                pressed: 0,
                caps: false,
                game: false,
                wasd: false,
                wasd_keys: 0,
                wasd_rocket: false,
                brain: Brain::NotFitted,
                cal: CalState::Ok,
                usb: Usb::Unconfigured,
                has_depth: 0,
                rescue: false,
                flashing: false,
            },
            depth_view: false,
            peak: [0; NUM_LEDS],
            plan: Plan {
                power: false,
                send: false,
            },
            now: 0,
            counts: power::Counts::new(),
        }
    }

    /// From the stored page, or the defaults.
    pub fn from_page(page: &[u8]) -> Self {
        Self::new(LedConfig::from_page(page).unwrap_or(LedConfig::DEFAULT))
    }

    /// A key's travel (thousandths, per key), kept as a peak until the next frame: a tap shorter than a frame still
    /// shows. Call every few milliseconds.
    pub fn sample(&mut self, depth: &[u16; NUM_KEYS]) {
        peak_by_led(depth, &mut self.peak);
        // the steno stroke, from `kb` as of this read
        let kb = &self.kb;
        self.engine
            .steno
            .sample(&self.cfg, kb.slot, kb.roles.layer, kb.cal, kb.pressed);
    }

    /// `steps` steps of the LED brightness knob (`knob:ledup` / `leddown`; `LedConfig::KNOB_STEP` each). Editing never
    /// switches the LEDs on or off, rescue light or not: while it runs they show the edited value anyway.
    pub const fn nudge(&mut self, steps: i32) {
        self.cfg.nudge_brightness(steps);
        self.engine.knob_ui.touch();
    }

    /// The PC's knobs held since the last tick, as bits of `knob_ui::MeterKnob::host_index` (`knob::KnobOut::meter`):
    /// each shows its meter if keymux told its level.
    pub const fn host_knobs(&mut self, held: u8) {
        let mut i = 0;
        while i < steno_leds::knob_ui::HOST_KNOBS {
            if held & (1 << i) != 0
                && let Some(k) = MeterKnob::host(i)
            {
                self.engine.knob_ui.host_hold(k);
            }
            i += 1;
        }
    }

    /// keymux's reading of the PC's levels (tag-team `HOST_LEVELS`), by `knob_ui::MeterKnob::host_index`, at `now`
    /// (`None`: that level not read on the PC).
    pub const fn host_levels(
        &mut self,
        levels: [Option<HostLevel>; steno_leds::knob_ui::HOST_KNOBS],
        now: u32,
    ) {
        let mut i = 0;
        while i < levels.len() {
            if let (Some(l), Some(k)) = (levels[i], MeterKnob::host(i)) {
                self.engine.knob_ui.host_level(k, l, now);
            }
            i += 1;
        }
    }

    /// The LED brightness knob keys held now (`knob::KnobOut::led_held`): they keep the meter up and, at an end of
    /// the range, blink T3.
    pub const fn knob_held(&mut self, held: [u16; 2]) {
        self.engine.knob_ui.hold(held);
    }

    /// The brightness is being edited as of the last frame (`KnobUi::editing`): off the cable it may light then, like
    /// the rescue light (`wireless::indicating`).
    pub fn editing(&self) -> bool {
        self.engine.knob_ui.editing(self.now)
    }

    /// An LED key went down (`keymap::led`).
    ///
    /// With the rescue light held the user may not have seen the LEDs for a while, so the on / off key switching on
    /// means visibly on: at least at the rescue light's level.
    pub const fn on_key(&mut self, code: u8) {
        if self.kb.rescue {
            match code {
                led::TOGGLE if !self.cfg.enabled => {
                    self.cfg.enabled = true;
                    if self.cfg.brightness < RESCUE_BRIGHTNESS {
                        self.cfg.brightness = RESCUE_BRIGHTNESS;
                    }
                    return;
                }
                _ => {}
            }
        }
        match code {
            led::TOGGLE => self.cfg.enabled = !self.cfg.enabled,
            led::BRIGHTNESS_UP | led::BRIGHTNESS_DOWN => {
                self.cfg.step_brightness(code == led::BRIGHTNESS_UP);
                self.engine.knob_ui.touch();
            }
            led::NEXT_MODE => self.cfg.mode = self.cfg.mode.next(),
            led::DEPTH_VIEW => self.depth_view = !self.depth_view,
            _ => {}
        }
    }

    pub const fn raise(&mut self, alert: Alert, ms: u32) {
        self.engine.raise(alert, self.now, ms);
    }

    /// Start of a frame: fades, idle, the power decision.
    pub fn begin(&mut self, now_ms: u32) -> Plan {
        self.now = now_ms;
        self.counts.clear();
        let cfg = self.cfg;
        let inp = inputs(self.now, &self.peak, &self.kb, self.depth_view);
        self.engine.flashing = self.kb.flashing;
        self.plan = self.engine.begin(&cfg, &inp);
        self.plan
    }

    /// LEDs `first..last` of the frame begun with [`Self::begin`].
    pub fn render(&mut self, first: usize, last: usize, out: &mut Frame) {
        let cfg = self.cfg;
        let inp = inputs(self.now, &self.peak, &self.kb, self.depth_view);
        // LEDs past the end of the chain stay black (and out of the current estimate)
        self.engine
            .render(&cfg, &inp, first, last.min(LED_COUNT), out);
    }

    /// LEDs `first..last` of the frame begun with [`Self::begin`], in 1/256 counts (what the firmware renders; the
    /// dither sends it).
    pub fn render16(&mut self, first: usize, last: usize, out: &mut Frame16) {
        let cfg = self.cfg;
        let inp = inputs(self.now, &self.peak, &self.kb, self.depth_view);
        self.engine
            .render16(&cfg, &inp, first, last.min(LED_COUNT), out);
    }

    /// End of an 8-bit frame ([`Self::render`]'s): the cap, and the peaks are consumed. Returns the estimated mA.
    pub fn finish(&mut self, out: &mut Frame) -> u32 {
        let cfg = self.cfg;
        let ma = self.engine.finish(&cfg, out);
        self.peak = [0; NUM_LEDS];
        ma
    }

    /// End of a frame in 1/256 counts ([`Self::render16`]'s): the cap that holds for every dithered frame of it, and
    /// the peaks are consumed. Returns the estimated mA of the brightest dithered frame.
    pub fn finish16(&mut self, out: &mut Frame16) -> u32 {
        let cfg = self.cfg;
        let ma = self.engine.finish16(&cfg, out);
        self.peak = [0; NUM_LEDS];
        ma
    }

    /// [`Self::finish16`] in slices (the firmware yields between them): the load of a slice, all of it and the resting
    /// look's part.
    pub fn load_slice(&mut self, out: &Frame16, first: usize, last: usize) -> (Load, Load) {
        (
            power::range_load(out, first, last),
            power::range_load(&self.engine.base, first, last),
        )
    }

    /// The cap factors for the whole frame's loads (the slices' added up).
    pub fn cap16(&mut self, load: Load, base: Load) -> Split {
        let cfg = self.cfg;
        self.engine.cap16(&cfg, load, base)
    }

    /// Applies the cap to a slice and counts it for the burst ([`Self::burst16`]); returns its load after.
    pub fn scale16_slice(
        &mut self,
        out: &mut Frame16,
        first: usize,
        last: usize,
        k: Split,
    ) -> Load {
        power::scale_split(out, &self.engine.base, first, last, k);
        self.counts.add16(out, first, last);
        power::range_load(out, first, last)
    }

    /// The burst's factor for the frame scaled in slices since [`Self::begin`] ([`power::FULL`] = none).
    pub fn burst16(&mut self) -> u32 {
        self.engine.burst16(&self.counts)
    }

    /// Applies the burst's factor to a slice; returns its load after.
    pub fn burst_slice(&mut self, out: &mut Frame16, first: usize, last: usize, k: u32) -> Load {
        power::scale16_range(out, first, last, k)
    }

    /// The frame is complete (total microamps after the cap): the peaks are consumed.
    pub const fn done(&mut self, total_ua: u32) -> u32 {
        self.peak = [0; NUM_LEDS];
        self.engine.done(total_ua)
    }

    /// No frame this time (LEDs off): the peaks are dropped so a key held while off does not glow on waking.
    pub const fn skip(&mut self) {
        self.peak = [0; NUM_LEDS];
    }

    pub fn status(&self) -> LedStatus {
        let mut flags = 0;
        if self.plan.power {
            flags |= flag::POWERED;
        }
        if self.plan.send {
            flags |= flag::SENDING;
        }
        if self.engine.testing() {
            flags |= flag::TESTING;
        }
        if self.kb.usb == Usb::Configured {
            flags |= flag::USB_CONFIGURED;
        }
        if self.cfg != self.saved {
            flags |= flag::UNSAVED;
        }
        if self.depth_view {
            flags |= flag::DEPTH_VIEW;
        }
        LedStatus {
            cfg: self.cfg,
            flags,
            ma: self.engine.last_ma as u16,
            limit: self.engine.last_limit as u16,
            slot: self.kb.slot,
        }
    }

    /// The store has these settings now.
    pub const fn saved(&mut self, cfg: LedConfig) {
        self.saved = cfg;
    }

    /// One vendor request (`protocol_led`); `now` for the test pattern's clock.
    pub fn handle(&mut self, req: Request, now: u32) -> Reply {
        match req {
            Request::Get => Reply::Status(self.status()),
            Request::Set { mask, cfg, colors } => {
                apply(&mut self.cfg, mask, &cfg, colors);
                Reply::Status(self.status())
            }
            Request::Save => Reply::Save(self.cfg),
            Request::Test(p) => {
                if p == TEST_STOP {
                    self.engine.stop_test();
                    Reply::Ack(Status::Ok, 0)
                } else if self.engine.start_test(p, now).is_some() {
                    Reply::Ack(Status::Ok, 0)
                } else {
                    Reply::Ack(Status::BadArgument, 1)
                }
            }
            Request::Defaults => {
                self.cfg = LedConfig::DEFAULT;
                Reply::Status(self.status())
            }
            Request::DepthView(on) => {
                self.depth_view = on;
                Reply::Status(self.status())
            }
        }
    }
}
