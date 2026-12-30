//! Device side of the profile commands: turns a decoded `Request` into the engine call and the `Response`.
//!
//! Lives here (not in the app) so that the whole command behaviour, answers and error codes included, is tested on
//! the host. The app only adds the flash: `handle` never touches it. `SaveProfile` is split into steps so the app can
//! keep interrupts enabled while the sector erases:
//!
//! 1. `handle` answers everything but a save with `Handled::Reply`, and a save with `Handled::Save { slot }`.
//! 2. The app reads the stored page and calls `plan_save` with what it parsed (or `None` for no valid page), which
//!    yields the page to write.
//! 3. The app writes it and calls `commit_save` (or answers `flash_error` if the write failed).
//!
//! The slot's keymap is saved with it (`plan_keymap_save`, `commit_keymap_save`): both go into one store image.
//!
//! Profile switches go through `switch::Switcher`: they happen at once (`on_scan`), keys that are down keep what
//! they latched, and an on-board profile key (`board_toggle`) overrides host requests until the next on-board
//! toggle. The raw profile is entered and left by the Fn + Space gesture (`raw_scan`, `rawgesture`). The keymap
//! commands of protocol 5 are `handle_keymap`.

use crate::engine::{Engine, KeyTarget};
use crate::keymap::{BoardEvent, Keyboard};
use crate::keymaps::{self, Keymap, KeymapSet};
use crate::keytable::NUM_KEYS;
use crate::modes::Modes;
use crate::profile::{
    self, KEY_PARAMS_LEN, KeyParams, NUM_SLOTS, ProfileSet, RAW_SLOT, page_error_code,
};
use crate::protocol::{
    KEYS_PER_PROFILE_READ, PROTOCOL_VERSION, ProfileInfo, Request, Response, Status, cmd,
    profile_error_status,
};
use crate::protocol_keymap::{self as pk, ACTIONS_PER_REPORT, SwitchState};
use crate::rawgesture::{RawGesture, Tap};
use crate::socd::MAX_SOCD_PAIRS;
use crate::stream;
use crate::switch::{Event, Refused, Source, Switcher};

pub const GAMING: usize = profile::GAMING_SLOT;
const TYPING: usize = 1;
const STENO: usize = 2;

static BOOT_KEYMAP: Keymap = Keymap::boot();

/// What `handle` decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handled {
    Reply(Response),
    /// Write slot `slot` to flash (see the module comment).
    Save {
        slot: usize,
    },
    /// Not a profile command.
    NotProfile,
}

#[derive(Clone, Debug)]
pub struct ProfileService<K = [Keymap; NUM_SLOTS]> {
    pub engine: Engine,
    boot_slot: u8,
    /// The save under way asked to boot into gaming (`Request::SaveGamingBoot`).
    save_gaming_boot: bool,
    page_error: u8,
    /// Every slot's keymap (RAM; `SaveProfile` stores the slot's).
    ///
    /// Owned by default; the firmware passes a `&'static mut` into SRAM so the 12 KB do not sit in the DTCM
    /// (`with_keymaps`).
    keymaps: K,
    keymap_page: u8,
    /// Bumped whenever the running keymap's settings may have changed (edit of the active slot, a switch), so the
    /// scan reconfigures its `Keyboard`.
    keymap_gen: u32,
    /// The game mode (keymux's): "base" is the gaming slot while it is on.
    game: bool,
    /// A lookup or add window takes typed text while steno runs (`set_text_keys`): the steno slot's keys go through
    /// the typing slot's keymap, on the typing slot's key settings, meanwhile.
    text_keys: bool,
    /// The layer a profile key asked for, until its switch has happened.
    layer: Option<u8>,
    /// What `sync_keyboard` last gave the `Keyboard`.
    synced_gen: u32,
    synced_slot: usize,
    /// The layers and keymap generation `sync_rt` last computed the auto rapid trigger mask for (`rt_n` 255: none).
    rt_layers: [u8; keyengine::layers::MAX_LAYERS],
    rt_n: u8,
    rt_gen: u32,
    /// The slot that was running when raw was entered (where leaving raw goes back to).
    before_raw: u8,
    /// The Fn + Space gesture that enters and leaves raw.
    raw_gesture: RawGesture,
    pub switch: Switcher,
    /// Per-key modes in force and the host heartbeat.
    pub modes: Modes,
    /// The depth stream's activity filter.
    pub stream_filter: stream::Filter,
    /// Dry mode (RAM only): the output gate the scan asks.
    pub dry: crate::dry::Dry,
}

const fn ack(c: u8, status: Status, detail: u16) -> Response {
    Response::Ack {
        cmd: c,
        status,
        detail,
    }
}

const fn refused(c: u8, e: profile::ProfileError) -> Response {
    let (status, detail) = profile_error_status(e);
    ack(c, status, detail)
}

impl ProfileService {
    /// From the bytes of the stored page: a valid page is used, anything else gives the typing defaults.
    pub fn from_page(page: &[u8]) -> Self {
        match ProfileSet::deserialize(page) {
            Ok(set) => Self::from_set(set, page_error_code(None)),
            Err(e) => Self::from_set(ProfileSet::defaults(), page_error_code(Some(e))),
        }
    }

    pub fn from_set(set: ProfileSet, page_error: u8) -> Self {
        Self::from_sets(
            set,
            page_error,
            KeymapSet::defaults(),
            keymaps::page_error_code(Some(keymaps::PageError::Erased)),
        )
    }

    /// From the stored profile and keymap pages (each falls back to its defaults on its own).
    pub fn from_pages(profile_page: &[u8], keymap_page: &[u8]) -> Self {
        let (set, pe) = match ProfileSet::deserialize(profile_page) {
            Ok(set) => (set, page_error_code(None)),
            Err(e) => (ProfileSet::defaults(), page_error_code(Some(e))),
        };
        let (km, ke) = match KeymapSet::deserialize(keymap_page) {
            Ok(k) => (k, keymaps::page_error_code(None)),
            Err(e) => (KeymapSet::defaults(), keymaps::page_error_code(Some(e))),
        };
        Self::from_sets(set, pe, km, ke)
    }

    pub fn from_sets(set: ProfileSet, page_error: u8, keymaps: KeymapSet, keymap_page: u8) -> Self {
        Self::with_keymaps(set, page_error, keymaps.slots, keymap_page)
    }

    pub const fn flash_error() -> Response {
        ack(cmd::SAVE_PROFILE, Status::FlashError, 0)
    }
}

impl<K: AsRef<[Keymap]> + AsMut<[Keymap]>> ProfileService<K> {
    /// From the stored pages, the keymaps going into `store` (storage of the caller's choosing, e.g. SRAM).
    pub fn from_pages_in(profile_page: &[u8], keymap_page: &[u8], mut store: K) -> Self {
        let (set, pe) = match ProfileSet::deserialize(profile_page) {
            Ok(set) => (set, page_error_code(None)),
            Err(e) => (ProfileSet::defaults(), page_error_code(Some(e))),
        };
        let (km, ke) = match KeymapSet::deserialize(keymap_page) {
            Ok(k) => (k, keymaps::page_error_code(None)),
            Err(e) => (KeymapSet::defaults(), keymaps::page_error_code(Some(e))),
        };
        store.as_mut().copy_from_slice(&km.slots);
        Self::with_keymaps(set, pe, store, ke)
    }

    /// As `from_sets`, with the keymaps in storage of the caller's choosing (already filled).
    pub fn with_keymaps(set: ProfileSet, page_error: u8, keymaps: K, keymap_page: u8) -> Self {
        Self {
            game: set.boot_slot as usize == GAMING,
            text_keys: false,
            layer: None,
            synced_gen: 0,
            rt_layers: [0; keyengine::layers::MAX_LAYERS],
            rt_n: u8::MAX,
            rt_gen: 0,
            synced_slot: (set.boot_slot as usize).min(NUM_SLOTS - 1),
            boot_slot: set.boot_slot,
            save_gaming_boot: false,
            before_raw: TYPING as u8,
            raw_gesture: RawGesture::new(),
            engine: Engine::new(set),
            page_error,
            keymaps,
            keymap_page,
            keymap_gen: 0,
            switch: Switcher::new(),
            modes: Modes::new(),
            stream_filter: stream::Filter::new(),
            dry: crate::dry::Dry::new(),
        }
    }

    fn km(&self) -> &[Keymap] {
        self.keymaps.as_ref()
    }

    fn km_mut(&mut self) -> &mut [Keymap] {
        self.keymaps.as_mut()
    }

    pub fn keymap(&self, slot: usize) -> Option<&Keymap> {
        self.km().get(slot)
    }

    /// The keymap of the slot that runs (or will at the next scan).
    pub fn active_keymap(&self) -> &Keymap {
        &self.km()[self.engine.active_slot().min(NUM_SLOTS - 1)]
    }

    pub const fn keymap_gen(&self) -> u32 {
        self.keymap_gen
    }

    pub const fn keymap_page(&self) -> u8 {
        self.keymap_page
    }

    /// Nothing of a switch or an edit is still on its way through the scan: none asked for or unreported, the
    /// `Keyboard` and the auto rapid trigger mask have the running keymap. With that, `sync_keyboard`, `on_scan`
    /// and `take_profile_event` do nothing, and `sync_rt` only compares layers. (What the engine still has to
    /// apply it applies in its next `process`, which says so: `Engine::moved`.)
    pub const fn settled(&self) -> bool {
        let synced = self.synced_gen == self.keymap_gen
            && self.rt_gen == self.keymap_gen
            && self.rt_n != u8::MAX;
        let asked = self.layer.is_some() || !self.switch.idle();
        synced && !asked
    }

    /// Once per scan: applies a profile switch that was asked for (keys that are down are not waited for).
    pub const fn on_scan(&mut self) {
        self.apply_switch();
    }

    const fn apply_switch(&mut self) {
        if let Some(slot) = self.switch.poll() {
            let _ = self.engine.activate(slot as usize);
            self.keymap_gen = self.keymap_gen.wrapping_add(1);
        }
    }

    /// The slot being gone to: the one a switch was asked for and the scan has not applied yet, else the active one.
    pub fn target_slot(&self) -> usize {
        self.switch
            .pending()
            .map_or_else(|| self.engine.active_slot(), usize::from)
    }

    /// The keymap the keys go through. Under the boot protocol (a BIOS, where no keymux would run either) the
    /// board is a plain keyboard.
    pub fn keymap_for(&self, boot_protocol: bool) -> &Keymap {
        if boot_protocol {
            &BOOT_KEYMAP
        } else {
            &self.km()[self.running_slot()]
        }
    }

    /// The slot whose keymap runs: the active one, or typing's for the steno slot while a window takes typed text
    /// ([`Self::set_text_keys`]).
    fn running_slot(&self) -> usize {
        let active = self.engine.active_slot().min(NUM_SLOTS - 1);
        if self.text_keys && active == STENO {
            TYPING
        } else {
            active
        }
    }

    /// A lookup or add window takes typed text (`steno_hands::scankeys`, `Mode::Text`): the steno profile's keys
    /// type as in the typing profile until it is over: its keymap (letters, Shift, Enter, its layers and home-row
    /// mods) and its key settings (actuation, release point, rapid trigger, dead zones: `Engine::set_text_keys`;
    /// steno's deep actuation with rapid trigger off drops the light, fast presses of ordinary typing). The profile
    /// does not change: its LEDs, stroke settings and the host's view stay steno's. The caller switches it only with
    /// every key up (the steno mode switch); the `Keyboard` starts on the base layer.
    pub const fn set_text_keys(&mut self, on: bool) {
        if on != self.text_keys {
            self.text_keys = on;
            self.keymap_gen = self.keymap_gen.wrapping_add(1);
            self.engine.set_text_keys(on);
        }
    }

    /// Once per scan, before the keys: a switch or an edit reaches `kb`. Typing and gaming are one keyboard with
    /// the game mode off or on, so a switch between them keeps the layers; any other switch starts on the base.
    pub fn sync_keyboard(&mut self, kb: &mut Keyboard) {
        if self.keymap_gen != self.synced_gen {
            self.synced_gen = self.keymap_gen;
            let (from, to) = (self.synced_slot, self.running_slot());
            self.synced_slot = to;
            if from == to || (from <= TYPING && to <= TYPING) {
                kb.configure(&self.km()[to]);
            } else {
                kb.switch_to(&self.km()[to]);
            }
        }
        if self.switch.pending().is_none()
            && let Some(layer) = self.layer.take()
        {
            kb.go_to_layer(layer);
        }
    }

    /// Once per scan, after the keys: gives the engine the keys whose binding wants rapid trigger (`rtauto`). The
    /// mask is recomputed only when the layers that are on or the keymap changed (a handful of byte compares per
    /// scan otherwise); the engine applies it to each key when that key is up, so a layer change never alters a key
    /// that is down.
    pub fn sync_rt(&mut self, kb: &Keyboard, boot_protocol: bool) {
        let layers = kb.layers();
        let n = layers.len().min(self.rt_layers.len());
        if self.rt_n as usize == n
            && self.rt_gen == self.keymap_gen
            && self.rt_layers[..n] == layers[..n]
        {
            return;
        }
        self.rt_n = n as u8;
        self.rt_gen = self.keymap_gen;
        self.rt_layers[..n].copy_from_slice(&layers[..n]);
        let mask = crate::rtauto::allow_mask(self.keymap_for(boot_protocol), &layers[..n]);
        self.engine.set_rt_allow(&mask);
    }

    /// A `Profile` or `GameMode` key.
    pub fn board_event(&mut self, e: BoardEvent) {
        match e {
            BoardEvent::Profile(slot, layer) => {
                self.board_toggle(slot);
                self.layer = Some(layer);
            }
            BoardEvent::GameMode => self.toggle_game(),
            // LED keys are handled by the LED task (`app`), not by the profile service
            BoardEvent::Cmd { .. } | BoardEvent::Led(_) => {}
        }
    }

    /// An on-board profile key for `slot` (see `switch`).
    pub fn board_toggle(&mut self, slot: u8) {
        if (slot as usize) < NUM_SLOTS {
            let slot = match slot as usize {
                TYPING if self.game => GAMING as u8,
                s => {
                    self.game |= s == GAMING;
                    slot
                }
            };
            self.switch
                .board_toggle(slot, self.engine.active_slot() as u8);
            self.apply_switch();
        }
    }

    /// The game mode key. In steno and raw only the mode changes, as in keymux, where those layers stay on top.
    pub fn toggle_game(&mut self) {
        self.game = !self.game;
        let active = self.target_slot();
        if active <= TYPING {
            let slot = if self.game { GAMING } else { TYPING };
            self.switch.board_switch(slot as u8);
            self.apply_switch();
        }
    }

    /// The host's game mode flag (`GameMode`): like the key, but it takes and ends no override. In typing or gaming
    /// the board moves between the two; steno and raw stay.
    fn set_game(&mut self, on: bool) {
        self.game = on;
        let active = self.target_slot();
        let slot = if on { GAMING } else { TYPING };
        if active <= TYPING && active != slot {
            self.switch.follow_game(slot as u8);
            self.apply_switch();
        }
    }

    /// Once per scan, with the physical keys that are down (before the steno filter and the radio chords): the
    /// Fn + Space gesture. Three taps in a row outside raw enter it (an on-board switch that takes the override);
    /// one tap in raw leaves it for the profile it came from (typing, or gaming with the game mode on) and hands
    /// control back to the host. Returns what the gesture did, so the radio chord can leave the tap alone.
    pub fn raw_scan(&mut self, down: &[bool; NUM_KEYS]) -> Tap {
        let tap = self.raw_gesture.scan(down, self.target_slot() == RAW_SLOT);
        match tap {
            Tap::Enter => self.enter_raw(),
            Tap::Leave => self.leave_raw(),
            Tap::None => {}
        }
        tap
    }

    /// Taps of the gesture counted so far.
    pub const fn raw_taps(&self) -> u8 {
        self.raw_gesture.count()
    }

    /// To the raw profile, on the board's own say-so: the override is on, so window changes on the host do not
    /// pull the board out. Remembers where it came from.
    pub fn enter_raw(&mut self) {
        let from = self.target_slot();
        if from == RAW_SLOT {
            return;
        }
        self.before_raw = from as u8;
        self.switch.board_switch(RAW_SLOT as u8);
        self.layer = Some(0);
        self.apply_switch();
    }

    /// Out of raw, back to the slot it was entered from (typing becomes gaming with the game mode on); the host
    /// may switch again.
    pub const fn leave_raw(&mut self) {
        let back = match self.before_raw as usize {
            TYPING | GAMING => {
                if self.game {
                    GAMING
                } else {
                    TYPING
                }
            }
            STENO => STENO,
            _ => TYPING,
        };
        self.switch.board_leave(back as u8);
        self.layer = Some(0);
        self.apply_switch();
        self.raw_gesture.reset();
    }

    pub const fn game_mode(&self) -> bool {
        self.game
    }

    /// The host moved to `slot`: gaming and typing say whether a game is in front.
    const fn host_game(&mut self, slot: u8) {
        if slot as usize <= TYPING {
            self.game = slot as usize == GAMING;
        }
    }

    /// The last profile switch, once (for the event the board pushes to the host).
    pub const fn take_profile_event(&mut self) -> Option<Event> {
        self.switch.take_event()
    }

    /// Recovery combo: every slot and keymap back to its default (RAM; the app saves it), boot slot as with an
    /// empty page, override off.
    pub fn recover(&mut self) {
        for n in 0..NUM_SLOTS {
            let _ = self.engine.load_defaults(n);
        }
        self.km_mut().copy_from_slice(&KeymapSet::defaults().slots);
        let _ = self.engine.set_host_wasd(None);
        self.game = false;
        self.layer = None;
        self.boot_slot = profile::DEFAULT_BOOT_SLOT as u8;
        self.switch = Switcher::new();
        self.before_raw = TYPING as u8;
        self.raw_gesture.reset();
        self.switch
            .force(profile::DEFAULT_BOOT_SLOT as u8, Source::Recovery);
        self.apply_switch();
        self.keymap_gen = self.keymap_gen.wrapping_add(1);
    }

    fn keymap_touched(&mut self, slot: usize) {
        if slot == self.engine.active_slot() {
            self.keymap_gen = self.keymap_gen.wrapping_add(1);
        }
    }

    /// Once per scan: the host's WASD (`HostWasd`) ends when its heartbeat has stopped (keymux gone, the PC asleep).
    pub fn host_tick(&mut self, now: keyengine::Ms) {
        if self.engine.host_wasd().is_some() && !self.modes.host_alive(now) {
            let _ = self.engine.set_host_wasd(None);
        }
    }

    /// The switch state, as the heartbeat answers it.
    pub fn switch_state(&self, now: keyengine::Ms) -> SwitchState {
        SwitchState {
            active: self.engine.active_slot() as u8,
            override_on: self.switch.override_on(),
            raw_on: self.modes.any_raw(),
            pending: self.switch.pending(),
            keymap_page: self.keymap_page,
            dry_on: self.dry.is_on(now),
        }
    }

    /// Protocol 5 keymap commands. `kb` is read for live state (layers on, tap statistics); `now` in ms.
    pub fn handle_keymap(
        &mut self,
        req: &pk::Request,
        kb: &Keyboard,
        now: keyengine::Ms,
    ) -> pk::Response {
        use pk::{Request as R, Response as A, cmd as c};
        let ack = |cmd: u8, status: Status, detail: u16| A::Ack {
            cmd,
            status,
            detail,
        };
        match *req {
            R::StreamFilter {
                deadband,
                heartbeat_ms,
            } => {
                self.stream_filter.set(deadband, heartbeat_ms);
                ack(c::STREAM_FILTER, Status::Ok, deadband)
            }
            R::HostHeartbeat => {
                self.modes.heartbeat(now);
                A::Switch(self.switch_state(now))
            }
            R::Dry { mode } => {
                let detail = self.dry.request(mode, now);
                ack(c::DRY, Status::Ok, detail)
            }
            R::GameMode { mode } => {
                if mode < 2 {
                    self.set_game(mode == 1);
                }
                ack(c::GAME_MODE, Status::Ok, u16::from(self.game))
            }
            R::HostWasd(op) => {
                let done = match op {
                    pk::HostWasdOp::Set(w) => {
                        // The host is there: a set before its first heartbeat holds
                        self.modes.heartbeat(now);
                        self.engine.set_host_wasd(Some(w))
                    }
                    pk::HostWasdOp::Clear => self.engine.set_host_wasd(None),
                    pk::HostWasdOp::Ask => Ok(()),
                };
                match done {
                    Ok(()) => A::HostWasd(self.engine.host_wasd()),
                    Err(e) => {
                        let (status, detail) = profile_error_status(e);
                        ack(c::HOST_WASD, status, detail)
                    }
                }
            }
            R::GetKeymap { slot, layer, first } => {
                let k = &self.km()[slot as usize];
                let f = first as usize;
                let count = (NUM_KEYS - f).min(ACTIONS_PER_REPORT);
                let mut actions = [crate::keymap::Action::Transparent; ACTIONS_PER_REPORT];
                actions[..count].copy_from_slice(&k.layers[layer as usize][f..f + count]);
                A::Keymap {
                    slot,
                    layer,
                    first,
                    count: count as u8,
                    actions,
                }
            }
            R::SetKeymap {
                slot,
                layer,
                first,
                count,
                actions,
            } => {
                let n = count as usize;
                for (i, a) in actions[..n].iter().enumerate() {
                    if a.validate().is_err() || a.encode().is_none() {
                        return ack(c::SET_KEYMAP, Status::BadAction, i as u16);
                    }
                }
                let f = first as usize;
                self.km_mut()[slot as usize].layers[layer as usize][f..f + n]
                    .copy_from_slice(&actions[..n]);
                self.keymap_touched(slot as usize);
                ack(c::SET_KEYMAP, Status::Ok, count as u16)
            }
            R::GetLayers { slot } => {
                let on = if slot as usize == self.engine.active_slot() {
                    kb.layers().iter().fold(0u8, |m, &l| m | 1 << l)
                } else {
                    0
                };
                A::Layers {
                    slot,
                    priority: self.km()[slot as usize].priority,
                    on,
                }
            }
            R::SetLayer {
                slot,
                layer,
                priority,
            } => {
                self.km_mut()[slot as usize].priority[layer as usize] = priority;
                self.keymap_touched(slot as usize);
                ack(c::SET_LAYER, Status::Ok, 0)
            }
            R::GetModTap { slot } => A::ModTap {
                slot,
                settings: self.km()[slot as usize].mt,
            },
            R::SetModTap { slot, settings } => {
                self.km_mut()[slot as usize].mt = settings;
                self.keymap_touched(slot as usize);
                ack(c::SET_MOD_TAP, Status::Ok, 0)
            }
            R::GetKeyModes { slot } => A::KeyModes {
                slot,
                modes: self.km()[slot as usize].modes,
            },
            R::SetKeyModes { slot, mode, target } => {
                let mut idx = [0usize; NUM_KEYS];
                let n = target.indices(&mut idx);
                for &k in &idx[..n] {
                    self.km_mut()[slot as usize].modes[k] = mode;
                }
                ack(c::SET_KEY_MODES, Status::Ok, n as u16)
            }
            R::GetTapStats { first } => pk::tap_stats(kb, first),
            R::KeymapDefaults { slot } => {
                self.km_mut()[slot as usize] = Keymap::default_for_slot(slot as usize);
                self.keymap_touched(slot as usize);
                ack(c::KEYMAP_DEFAULTS, Status::Ok, 0)
            }
        }
    }

    /// The keymap page to write when saving `slot`: `base` (stored now, `None` = defaults) with the slot's RAM
    /// keymap.
    pub fn plan_keymap_save(
        &self,
        slot: usize,
        base: Option<KeymapSet>,
    ) -> Result<KeymapSet, Response> {
        let k = self
            .km()
            .get(slot)
            .ok_or_else(|| ack(cmd::SAVE_PROFILE, Status::BadSlot, 0))?;
        KeymapSet::saved(base.unwrap_or_default(), slot, k)
            .map_err(|_| ack(cmd::SAVE_PROFILE, Status::BadArgument, 0))
    }

    /// Records a keymap page that was written and read back correctly.
    pub const fn commit_keymap_save(&mut self) {
        self.keymap_page = 0;
    }

    pub const fn boot_slot(&self) -> u8 {
        self.boot_slot
    }

    pub const fn page_error(&self) -> u8 {
        self.page_error
    }

    pub fn handle(&mut self, req: &Request) -> Handled {
        Handled::Reply(match *req {
            Request::ProfileInfo => Response::ProfileInfo(ProfileInfo {
                protocol: PROTOCOL_VERSION,
                slots: NUM_SLOTS as u8,
                active: self.engine.active_slot() as u8,
                boot: self.boot_slot,
                num_keys: NUM_KEYS as u8,
                max_pairs: MAX_SOCD_PAIRS as u8,
                page_error: self.page_error,
                key_params_len: KEY_PARAMS_LEN as u8,
            }),
            Request::ActivateProfile { slot, focus } => {
                if slot as usize >= NUM_SLOTS {
                    return Handled::Reply(refused(
                        cmd::ACTIVATE_PROFILE,
                        profile::ProfileError::BadSlot,
                    ));
                }
                // A window change ends the on-board override, except the raw profile's: raw is for when nothing may
                // change under the fingers, so only Fn + Space (or the top-left key) takes the board out of it.
                let in_raw = self.target_slot() == RAW_SLOT && self.switch.override_on();
                let asked = if focus && !in_raw {
                    self.switch.focus_request(slot);
                    Ok(())
                } else {
                    self.switch.host_request(slot)
                };
                match asked {
                    // Applied at the next scan: held keys keep what they latched.
                    Ok(()) => {
                        self.host_game(slot);
                        self.apply_switch();
                        ack(cmd::ACTIVATE_PROFILE, Status::Ok, 0)
                    }
                    Err(Refused::Overridden) => ack(
                        cmd::ACTIVATE_PROFILE,
                        Status::Overridden,
                        self.engine.active_slot() as u16,
                    ),
                }
            }
            Request::GetProfile { slot, first } => {
                let Some(p) = self.engine.slot(slot as usize) else {
                    return Handled::Reply(ack(cmd::GET_PROFILE, Status::BadSlot, 0));
                };
                let first = first as usize;
                if first >= NUM_KEYS {
                    return Handled::Reply(ack(cmd::GET_PROFILE, Status::BadKey, first as u16));
                }
                let count = (NUM_KEYS - first).min(KEYS_PER_PROFILE_READ);
                let mut keys = [KeyParams::typing(); KEYS_PER_PROFILE_READ];
                keys[..count].copy_from_slice(&p.keys[first..first + count]);
                Response::ProfileKeys {
                    slot,
                    first: first as u8,
                    count: count as u8,
                    keys,
                }
            }
            Request::GetSocd { slot, pair } => {
                match self
                    .engine
                    .slot(slot as usize)
                    .and_then(|p| p.socd.get(pair as usize))
                {
                    Some(&cfg) => Response::Socd { slot, pair, cfg },
                    None if (slot as usize) < NUM_SLOTS => ack(cmd::GET_SOCD, Status::BadPair, 0),
                    None => ack(cmd::GET_SOCD, Status::BadSlot, 0),
                }
            }
            Request::SetKeyParams {
                slot,
                mask,
                target,
                params,
            } => {
                let mut idx = [0usize; NUM_KEYS];
                let n = target.indices(&mut idx);
                match self.engine.set_key_params(
                    slot as usize,
                    mask,
                    KeyTarget::List(&idx[..n]),
                    &params,
                ) {
                    Ok(changed) => ack(cmd::SET_KEY_PARAMS, Status::Ok, changed as u16),
                    Err(e) => refused(cmd::SET_KEY_PARAMS, e),
                }
            }
            Request::SetSocd { slot, pair, cfg } => {
                match self.engine.set_socd(slot as usize, pair as usize, cfg) {
                    Ok(()) => ack(cmd::SET_SOCD, Status::Ok, 0),
                    Err(e) => refused(cmd::SET_SOCD, e),
                }
            }
            Request::GetExtras { slot } => self.engine.slot(slot as usize).map_or_else(
                || ack(cmd::GET_EXTRAS, Status::BadSlot, 0),
                |p| Response::Extras {
                    slot,
                    mode: p.extras.mode,
                    wasd: p.extras.wasd,
                    tap_hold: p.extras.tap_hold,
                    map: p.extras.map,
                    stick: Some(p.extras.stick),
                },
            ),
            Request::SetExtras {
                slot,
                mode,
                wasd,
                tap_hold,
                map,
                stick,
            } => match self
                .engine
                .set_extras(slot as usize, mode, wasd, map, tap_hold)
                .and_then(|()| match stick {
                    Some(s) => self.engine.set_stick_socd(slot as usize, s),
                    None => Ok(()),
                }) {
                Ok(()) => ack(cmd::SET_EXTRAS, Status::Ok, 0),
                Err(e) => refused(cmd::SET_EXTRAS, e),
            },
            Request::GetBind { slot, index } => {
                match self
                    .engine
                    .slot(slot as usize)
                    .and_then(|p| p.extras.binds.get(index as usize))
                {
                    Some(&bind) => Response::Bind { slot, index, bind },
                    None => ack(cmd::GET_BIND, Status::BadSlot, 0),
                }
            }
            Request::SetBind { slot, index, bind } => {
                match self.engine.set_bind(slot as usize, index as usize, bind) {
                    Ok(()) => ack(cmd::SET_BIND, Status::Ok, 0),
                    Err(e) => refused(cmd::SET_BIND, e),
                }
            }
            Request::GetStroke { slot } => self.engine.slot(slot as usize).map_or_else(
                || ack(cmd::GET_STROKE, Status::BadSlot, 0),
                |p| Response::Stroke {
                    slot,
                    cfg: p.stroke,
                },
            ),
            Request::SetStroke { slot, cfg, reset } => {
                match self.engine.set_stroke(slot as usize, cfg, reset) {
                    Ok(()) => ack(cmd::SET_STROKE, Status::Ok, 0),
                    Err(e) => refused(cmd::SET_STROKE, e),
                }
            }
            Request::GetReach { slot, first } => self.engine.slot(slot as usize).map_or_else(
                || ack(cmd::GET_REACH, Status::BadSlot, 0),
                |p| {
                    let mut values = [0u8; crate::protocol::REACH_CHUNK];
                    let n = (NUM_KEYS.saturating_sub(first as usize)).min(values.len());
                    values[..n]
                        .copy_from_slice(&p.stroke.reach[first as usize..first as usize + n]);
                    Response::Reach {
                        slot,
                        first,
                        count: n as u8,
                        values,
                    }
                },
            ),
            Request::SetReach {
                slot,
                first,
                count,
                values,
            } => match self.engine.set_reach(
                slot as usize,
                first as usize,
                &values[..count as usize],
            ) {
                Ok(()) => ack(cmd::SET_REACH, Status::Ok, 0),
                Err(e) => refused(cmd::SET_REACH, e),
            },
            Request::ToggleWasd => {
                // the gaming slot's, from any slot; the detail: the new `WasdState` (0 digital, 1 analog, 2 Rocket League)
                let to = self.engine.cycle_wasd();
                ack(cmd::TOGGLE_WASD, Status::Ok, u16::from(to as u8))
            }
            Request::LoadDefaults { slot } => match self.engine.load_defaults(slot as usize) {
                Ok(()) => ack(cmd::LOAD_DEFAULTS, Status::Ok, 0),
                Err(e) => refused(cmd::LOAD_DEFAULTS, e),
            },
            Request::SaveGamingBoot => {
                self.save_gaming_boot = true;
                return Handled::Save { slot: GAMING };
            }
            Request::SaveProfile { slot } => {
                self.save_gaming_boot = false;
                return if (slot as usize) < NUM_SLOTS {
                    Handled::Save {
                        slot: slot as usize,
                    }
                } else {
                    Handled::Reply(ack(cmd::SAVE_PROFILE, Status::BadSlot, 0))
                };
            }
            _ => return Handled::NotProfile,
        })
    }

    /// The page to write for saving `slot`: `base` (the page stored now, `None` if there is no valid one, which
    /// stands for the defaults) with `slot` replaced by its RAM contents, booting into the slot active now. The game
    /// mode is transient: gaming being active boots as typing, unless the save asked for it (`SaveGamingBoot`).
    pub fn plan_save(&self, slot: usize, base: Option<ProfileSet>) -> Result<ProfileSet, Response> {
        let live = self
            .engine
            .slot(slot)
            .ok_or_else(|| ack(cmd::SAVE_PROFILE, Status::BadSlot, 0))?;
        let boot = match self.engine.active_slot() {
            _ if self.save_gaming_boot && slot == GAMING => GAMING,
            GAMING => TYPING,
            active => active,
        };
        ProfileSet::saved(base.unwrap_or_default(), slot, live, boot)
            .map_err(|e| refused(cmd::SAVE_PROFILE, e))
    }

    /// Records a page that was written and read back correctly.
    pub const fn commit_save(&mut self, written: &ProfileSet) -> Response {
        self.boot_slot = written.boot_slot;
        self.page_error = page_error_code(None);
        ack(cmd::SAVE_PROFILE, Status::Ok, 0)
    }
}
