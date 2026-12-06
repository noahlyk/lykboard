//! A small keymap and an event-recording sink for the engine tests (keymux's `process_key_at`, by key index).

#![allow(dead_code)]

use keyengine::Hand;
use keyengine::engine::{Action, Engine, ExtraAction, Keymap, Sink, Timing};
use keyengine::layers::{DEFAULT_PRIORITY, MAX_LAYERS};
use keyengine::mt::MtConfig;

pub const N: usize = 64;

// HID usages.
pub const A: u8 = 0x04;
pub const B: u8 = 0x05;
pub const C: u8 = 0x06;
pub const D: u8 = 0x07;
pub const F: u8 = 0x09;
pub const J: u8 = 0x0D;
pub const S: u8 = 0x16;
pub const F1: u8 = 0x3A;
pub const LCTL: u8 = 0xE0;
pub const LSFT: u8 = 0xE1;
pub const LALT: u8 = 0xE2;
pub const RCTL: u8 = 0xE4;
pub const RSFT: u8 = 0xE5;

/// A board action for the tests: a command id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cmd(pub u16);

impl ExtraAction for Cmd {
    fn is_key_like(&self) -> bool {
        false
    }
}

pub type Act = Action<Cmd>;

/// Keys are named by the usage they type on the base layer: key index = usage (all below `N`), so `A` is both.
/// Keys below 0x10 (A..L) are left hand, the rest right hand, except where `hands` says otherwise.
pub struct Map {
    pub layers: Vec<[Act; N]>,
    pub hands: [Hand; N],
}

impl Map {
    pub fn new(layer_count: usize) -> Self {
        let mut base = [Action::NoOp; N];
        for (k, a) in base.iter_mut().enumerate() {
            *a = Action::Key(k as u8);
        }
        let mut layers = vec![base];
        for _ in 1..layer_count {
            layers.push([Action::Transparent; N]);
        }
        let mut hands = [Hand::Right; N];
        for h in hands.iter_mut().take(0x10) {
            *h = Hand::Left;
        }
        Self { layers, hands }
    }

    pub fn set(&mut self, layer: usize, key: u8, a: Act) -> &mut Self {
        self.layers[layer][key as usize] = a;
        self
    }
}

impl Keymap<Cmd> for Map {
    fn layer_count(&self) -> usize {
        self.layers.len()
    }
    fn action(&self, layer: u8, key: u8) -> Act {
        self.layers
            .get(layer as usize)
            .map_or(Action::Transparent, |l| l[key as usize])
    }
    fn hand(&self, key: u8) -> Hand {
        self.hands[key as usize]
    }
}

#[derive(Default)]
pub struct Rec {
    pub ev: Vec<(u8, bool)>,
    pub extra: Vec<(u8, Cmd, bool)>,
}

impl Sink<Cmd> for Rec {
    fn key(&mut self, usage: u8, down: bool, _ordered: bool) {
        self.ev.push((usage, down));
    }
    fn tap(&mut self, usage: u8) {
        self.ev.push((usage, true));
        self.ev.push((usage, false));
    }
    fn extra(&mut self, key: u8, x: Cmd, down: bool) {
        self.extra.push((key, x, down));
    }
}

/// An engine, its keymap and the time: like keymux's `KeymapProcessor` driven with `process_key_at`.
pub struct P {
    pub e: Engine<Cmd, N>,
    pub map: Map,
}

pub fn priorities(p: &[(usize, u8)]) -> [u8; MAX_LAYERS] {
    let mut pr = [DEFAULT_PRIORITY; MAX_LAYERS];
    for &(l, v) in p {
        pr[l] = v;
    }
    pr
}

impl P {
    pub fn new(map: Map, mt: MtConfig, t: Timing) -> Self {
        let n = map.layers.len();
        Self {
            e: Engine::new(n, priorities(&[]), mt, t),
            map,
        }
    }

    pub fn with(map: Map) -> Self {
        Self::new(map, MtConfig::DEFAULT, Timing::DEFAULT)
    }

    /// Press `key` at `at` ms; the events it produced.
    pub fn press(&mut self, key: u8, at: u32) -> Vec<(u8, bool)> {
        let mut r = Rec::default();
        self.e.press(&self.map, key, at, &mut r);
        r.ev
    }

    pub fn release(&mut self, key: u8, at: u32) -> Vec<(u8, bool)> {
        let mut r = Rec::default();
        self.e.release(&self.map, key, at, &mut r);
        r.ev
    }

    /// The idle path at `at` (keymux `check_dt_timeouts` / `check_osm_timeouts`).
    pub fn tick(&mut self, at: u32) -> Vec<(u8, bool)> {
        let mut r = Rec::default();
        self.e.tick(&self.map, at, &mut r);
        r.ev
    }

    pub fn layer(&self) -> u8 {
        self.e.layers().current()
    }
}

pub fn down(u: u8) -> Vec<(u8, bool)> {
    vec![(u, true)]
}

pub fn up(u: u8) -> Vec<(u8, bool)> {
    vec![(u, false)]
}

pub fn none() -> Vec<(u8, bool)> {
    vec![]
}

pub fn tap(u: u8) -> Vec<(u8, bool)> {
    vec![(u, true), (u, false)]
}
