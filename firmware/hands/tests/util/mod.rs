//! The board as the scan task runs it: rapid-trigger engine, steno filter, the active slot's keymap, the switcher.

#![allow(
    dead_code,
    clippy::cast_possible_truncation,
    clippy::missing_const_for_fn,
    clippy::needless_range_loop
)]

use steno_common::keymap::{BoardEvent, Keyboard, Reports};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::protocol::{Request, Response, Status};
use steno_common::service::{Handled, ProfileService};
use steno_hands::link::HandsLink;
use steno_hands::scankeys::{Depths, KeymapLayers, ScanKeys};
use steno_protocol::link::{FRAME_LEN, Header, Message};

pub const GAMING: usize = 0;
pub const TYPING: usize = 1;
pub const STENO: usize = 2;
pub const RAW: usize = 3;

pub const F1: &str = "R1C2";
pub const F8: &str = "R1C9";
pub const F10: &str = "R1C11";
/// The top-left key: the base profile, in every profile.
pub const TOP_LEFT: &str = "R1C1";
/// The top-right key: steno (F12 with Fn).
pub const TOP_RIGHT: &str = "R1C13";
pub const SPACE: &str = "T1";
pub const ESC: &str = "R4C1";
pub const FN: &str = "R6C11";
pub const THUMBS: [&str; 4] = ["T1", "T2", "T3", "T4"];

pub fn idx(id: &str) -> usize {
    key_index(id).unwrap()
}

pub fn link(brain: bool) -> HandsLink {
    let mut link = HandsLink::new(b"test", 0);
    if brain {
        let mut frame = [0u8; FRAME_LEN];
        link.next_frame(0, &mut frame);
        Message::HelloReply {
            caps: 0,
            slot: 0,
            blob_id: 0,
            dict_version: 0,
            fw: b"brain",
        }
        .encode(
            Header {
                seq: 1,
                ack: 1,
                flags: 0,
            },
            &mut frame,
        )
        .unwrap();
        link.on_frame(0, &frame);
        assert!(link.alive(1));
    }
    link
}

pub struct Board {
    pub svc: ProfileService,
    pub kb: Keyboard,
    pub keys: ScanKeys,
    pub link: HandsLink,
    brain: bool,
    /// The keys' reference frames for the depth-stroke engine (used when the steno slot enables it).
    pub refs: steno_common::refs::Refs,
    pub held: [bool; NUM_KEYS],
    /// A depth for a held key (thousandths) in place of the bottom; see `set_depth`.
    pub partial: [Option<u16>; NUM_KEYS],
    pub ms: u32,
    /// What the Fn + Space gesture did at the last scan.
    pub tap: steno_common::rawgesture::Tap,
    /// The host asked for the boot protocol (a BIOS).
    pub boot_protocol: bool,
    /// Every distinct keyboard report since `clear`, usages in ascending order.
    pub reports: Vec<Vec<u8>>,
    pub consumers: Vec<u16>,
    /// Command ids that went down.
    pub cmds: Vec<u16>,
    /// LED key codes that went down (`keymap::led`).
    pub leds: Vec<u8>,
    /// Every keyboard usage seen in any report since `clear`.
    pub seen: Vec<u8>,
    /// Every Plover HID report that went out (the wire bytes).
    pub plover: Vec<[u8; 9]>,
}

impl Board {
    pub fn new(brain: bool) -> Self {
        Self::with(ProfileService::from_pages(&[0xFF; 64], &[0xFF; 64]), brain)
    }

    pub fn with(svc: ProfileService, brain: bool) -> Self {
        let mut kb = Keyboard::new();
        kb.switch_to(svc.active_keymap());
        let mut b = Self {
            svc,
            kb,
            keys: ScanKeys::new(),
            link: link(brain),
            brain,
            refs: steno_common::refs::DEFAULT_REFS,
            held: [false; NUM_KEYS],
            partial: [None; NUM_KEYS],
            ms: 1,
            tap: steno_common::rawgesture::Tap::None,
            boot_protocol: false,
            reports: Vec::new(),
            consumers: Vec::new(),
            cmds: Vec::new(),
            leds: Vec::new(),
            seen: Vec::new(),
            plover: Vec::new(),
        };
        b.scan();
        b
    }

    pub fn slot(&self) -> usize {
        self.svc.engine.active_slot()
    }

    #[allow(clippy::too_many_lines)]
    pub fn scan(&mut self) {
        self.ms += 1;
        // the made-up brain keeps saying it is there, and never takes a stroke
        if self.brain && self.ms.is_multiple_of(100) {
            let mut frame = [0u8; FRAME_LEN];
            Message::Heartbeat { uptime_ms: self.ms }
                .encode(
                    Header {
                        seq: (self.ms / 100) as u16 + 1,
                        ack: 1,
                        flags: 0,
                    },
                    &mut frame,
                )
                .unwrap();
            self.link.on_frame(self.ms, &frame);
        }
        let slot = self.svc.target_slot();
        let mut depths = self.held.map(|d| if d { 1000 } else { 0 });
        for (d, p) in depths.iter_mut().zip(&self.partial) {
            if let (true, Some(p)) = (*d > 0, p) {
                *d = *p;
            }
        }
        let scanned = *self.svc.engine.process(&depths);
        self.tap = if self.boot_protocol {
            steno_common::rawgesture::Tap::None
        } else {
            self.svc.raw_scan(&scanned)
        };
        let mut scanned = scanned;
        if !self.keys.in_stroke(idx(SPACE)) {
            steno_common::rawgesture::without_fn_space(&mut scanned);
        }
        let steno = slot == STENO && !self.boot_protocol;
        // the steno slot's Plover HID mode, as the scan task reads it
        let mode = self
            .svc
            .engine
            .slot(STENO)
            .map_or(steno_common::plover::Mode::Off, |p| p.stroke.plover);
        self.keys.set_quiet(self.svc.dry.quiet(self.ms));
        self.svc.set_text_keys(self.keys.text_mode());
        self.svc.sync_keyboard(&mut self.kb);
        let boot = self.boot_protocol;
        self.kb.tick(self.svc.keymap_for(boot), self.ms);
        let mut layers = KeymapLayers {
            kb: &mut self.kb,
            map: self.svc.keymap_for(boot),
            ms: self.ms,
        };
        let cfg = self.svc.engine.slot(STENO).map(|p| p.stroke);
        let actuation: [u16; NUM_KEYS] = core::array::from_fn(|i| self.svc.engine.actuation(i));
        let depths = cfg.as_ref().map(|cfg| Depths {
            depth: self.svc.engine.scaled(),
            cfg,
            refs: &self.refs,
            now_us: self.ms * 1000,
            actuation: &actuation,
        });
        let s = self.keys.scan_layers(
            &mut self.link,
            steno,
            false,
            scanned,
            depths,
            mode,
            &mut layers,
            self.ms,
        );
        self.plover.extend(self.keys.take_plover());
        for (i, &d) in s.keys.iter().enumerate() {
            if d != self.kb.is_pressed(i) {
                if d {
                    self.kb.press_in(self.svc.keymap_for(boot), i);
                } else {
                    self.kb.release_in(self.svc.keymap_for(boot), i);
                }
            }
        }
        // auto rapid trigger follows the layers now on, as the scan task does it
        self.svc.sync_rt(&self.kb, boot);
        // Fn + G: the gaming profile's next WASD mode, from any profile, as the scan task does it
        if self.kb.take_toggle() {
            self.svc.engine.cycle_wasd();
        }
        while let Some(e) = self.kb.take_event() {
            if let BoardEvent::Cmd { id, down } = e
                && self.svc.dry.command(id, down, self.ms)
                && down
            {
                self.cmds.push(id);
            }
            if let BoardEvent::Led(c) = e {
                self.leds.push(c);
            }
            self.svc.board_event(e);
        }
        self.svc.on_scan();
        // the output gate, as the scan task has it
        let quiet = self
            .svc
            .dry
            .suppress(self.ms, s.any_down || self.kb.pending());
        let r = if quiet {
            Reports::default()
        } else {
            self.kb.reports()
        };
        let usages: Vec<u8> = r.keyboard.usages().collect();
        if self
            .reports
            .last()
            .map_or(!usages.is_empty(), |l| *l != usages)
        {
            self.reports.push(usages);
        }
        let c = r.consumer.usage();
        if c != 0 && self.consumers.last() != Some(&c) {
            self.consumers.push(c);
        }
        self.seen.extend(r.keyboard.usages());
    }

    pub fn set(&mut self, id: &str, down: bool) {
        self.held[idx(id)] = down;
        if !down {
            self.partial[idx(id)] = None;
        }
        self.scan();
    }

    /// Key `id` is held at depth `d` (thousandths of the travel, 0 to 1000) from now on, until it is let go.
    pub fn set_depth(&mut self, id: &str, d: u16) {
        self.held[idx(id)] = true;
        self.partial[idx(id)] = Some(d);
        self.scan();
    }

    /// Press in order, release in reverse, then two idle scans (the switch, and the new steno mode).
    pub fn chord(&mut self, ids: &[&str]) {
        for id in ids {
            self.set(id, true);
        }
        for id in ids.iter().rev() {
            self.set(id, false);
        }
        self.scan();
        self.scan();
    }

    pub fn tap(&mut self, id: &str) {
        self.chord(&[id]);
    }

    pub fn fn_esc(&mut self) {
        self.chord(&[FN, ESC]);
    }

    /// Time passes with the keys as they are (one scan per millisecond).
    pub fn wait(&mut self, ms: u32) {
        for _ in 0..ms {
            self.scan();
        }
    }

    /// Lets the taps still on their way out reach the host, then forgets what was seen.
    pub fn clear(&mut self) {
        self.wait(40);
        self.seen.clear();
        self.reports.clear();
        self.consumers.clear();
        self.cmds.clear();
        self.leds.clear();
    }

    /// A host switch caused by a window or focus change.
    pub fn focus(&mut self, slot: usize) -> Status {
        let r = self.svc.handle(&Request::ActivateProfile {
            slot: slot as u8,
            focus: true,
        });
        self.scan();
        self.scan();
        match r {
            Handled::Reply(Response::Ack { status, .. }) => status,
            h => panic!("{h:?}"),
        }
    }

    pub fn host(&mut self, slot: usize) -> Status {
        let r = self.svc.handle(&Request::ActivateProfile {
            slot: slot as u8,
            focus: false,
        });
        self.scan();
        self.scan();
        match r {
            Handled::Reply(Response::Ack { status, .. }) => status,
            h => panic!("{h:?}"),
        }
    }

    /// A board in `slot`, put there by the host (no override).
    pub fn in_slot(slot: usize, brain: bool) -> Self {
        let mut b = Self::new(brain);
        assert_eq!(b.host(slot), Status::Ok);
        assert_eq!(b.slot(), slot);
        b.seen.clear();
        b
    }
}

/// Key id of a key index.
pub fn id(k: usize) -> &'static str {
    steno_common::keytable::KEY_IDS[k]
}
