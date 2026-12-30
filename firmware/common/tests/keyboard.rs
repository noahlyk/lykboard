//! The keyboard on run-time keymaps: mod-tap, one-shot, tap-dance, layers and board events through the HID report,
//! scan by scan (125 us, so 8 scans per millisecond).

// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self,
    clippy::large_types_passed_by_value,
    clippy::missing_const_for_fn
)]

use steno_common::hid::{NkroReport, key};
use steno_common::keymap::{Action, BoardEvent, Keyboard, Sub};
use steno_common::keymaps::Keymap;
use steno_common::keytable::key_index;

const fn k(id: &str) -> usize {
    key_index(id).unwrap()
}

/// A keyboard on `map`, a clock in scans, and what each scan reports.
struct Board {
    kb: Keyboard,
    map: Keymap,
    scan: u32,
}

impl Board {
    fn new(map: Keymap) -> Self {
        let mut kb = Keyboard::new();
        kb.configure(&map);
        Self { kb, map, scan: 0 }
    }

    const fn ms(&self) -> u32 {
        self.scan / 8
    }

    /// One scan: time passes, then these keys go down and up.
    fn step(&mut self, down: &[usize], up: &[usize]) -> NkroReport {
        self.scan += 1;
        let now = self.ms();
        self.kb.tick(&self.map, now);
        for &u in up {
            self.kb.release_in(&self.map, u);
        }
        for &d in down {
            self.kb.press_in(&self.map, d);
        }
        self.kb.reports().keyboard
    }

    /// `n` scans with nothing happening; the reports.
    fn idle(&mut self, n: u32) -> Vec<NkroReport> {
        (0..n).map(|_| self.step(&[], &[])).collect()
    }

    fn wait_ms(&mut self, ms: u32) -> Vec<NkroReport> {
        self.idle(ms * 8)
    }
}

fn usages(r: &NkroReport) -> Vec<u8> {
    r.usages().collect()
}

fn home_row_mods() -> Keymap {
    let mut m = Keymap::plain();
    m.layers[0][k("R4C5")] = Action::ModTap(key::F, key::LSHIFT);
    m.layers[0][k("R4C4")] = Action::ModTap(key::D, key::LCTRL);
    m
}

#[test]
fn a_mod_tap_tapped_types_its_key_for_the_tap_length_then_releases() {
    let mut b = Board::new(home_row_mods());
    let f = k("R4C5");
    assert!(
        usages(&b.step(&[f], &[])).is_empty(),
        "undecided: nothing yet"
    );
    b.wait_ms(40);
    let r = b.step(&[], &[f]);
    assert_eq!(usages(&r), [key::F]);
    let after = b.idle(8);
    assert_eq!(usages(&after[6]), [key::F], "down for 8 scans (1 ms)");
    assert_eq!(usages(&after[7]), [] as [u8; 0]);
    assert!(!b.kb.busy());
}

#[test]
fn permissive_hold_puts_shift_under_the_next_key_in_the_same_report() {
    let mut b = Board::new(home_row_mods());
    let (f, j) = (k("R4C5"), k("R4C8"));
    b.step(&[f], &[]);
    b.wait_ms(100);
    let r = b.step(&[j], &[]);
    assert_eq!(usages(&r), [key::LSHIFT, key::J]);
    b.step(&[], &[j]);
    let r = b.step(&[], &[f]);
    assert_eq!(usages(&r), [] as [u8; 0]);
}

#[test]
fn a_same_hand_roll_types_both_letters_in_order() {
    let mut b = Board::new(home_row_mods());
    let (f, s) = (k("R4C5"), k("R4C3"));
    b.step(&[f], &[]);
    b.wait_ms(30);
    // S (left hand) within the roll window: F is a tap, and S must not reach the host before F.
    let r = b.step(&[s], &[]);
    assert_eq!(usages(&r), [key::F], "F first, alone");
    let r = b.step(&[], &[]);
    assert_eq!(usages(&r), [key::F, key::S], "then S, with F still down");
    let r = b.step(&[], &[f]);
    assert_eq!(usages(&r), [key::S]);
    let r = b.step(&[], &[s]);
    assert_eq!(usages(&r), [] as [u8; 0]);
}

#[test]
fn a_one_shot_shift_applies_to_the_next_key_only() {
    let mut m = Keymap::plain();
    let caps = k("R1C1");
    m.layers[0][caps] = Action::OneShot(key::LSHIFT);
    let mut b = Board::new(m);
    let (a, s) = (k("R4C2"), k("R4C3"));
    assert_eq!(usages(&b.step(&[caps], &[])), [key::LSHIFT]);
    b.wait_ms(20);
    assert_eq!(usages(&b.step(&[], &[caps])), [key::LSHIFT], "armed");
    b.wait_ms(50);
    assert_eq!(usages(&b.step(&[a], &[])), [key::LSHIFT, key::A]);
    assert!(usages(&b.step(&[], &[a])).is_empty(), "comes up with A");
    assert_eq!(usages(&b.step(&[s], &[])), [key::S]);
}

#[test]
fn a_one_shot_left_alone_times_out() {
    let mut m = Keymap::plain();
    let caps = k("R1C1");
    m.layers[0][caps] = Action::OneShot(key::LSHIFT);
    m.mt.oneshot_timeout_ms = 200;
    let mut b = Board::new(m);
    b.step(&[caps], &[]);
    b.step(&[], &[caps]);
    let r = b.wait_ms(250);
    assert_eq!(usages(r.last().unwrap()), [] as [u8; 0]);
}

#[test]
fn a_tap_dance_decides_by_time_and_by_the_second_tap() {
    let mut m = Keymap::plain();
    let q = k("R3C2");
    m.layers[0][q] = Action::TapDance(Sub::Key(key::Q), Sub::Key(key::ESC));
    let mut b = Board::new(m);
    // single tap: typed when the 250 ms window has passed
    b.step(&[q], &[]);
    b.wait_ms(30);
    b.step(&[], &[q]);
    let r = b.wait_ms(300);
    assert!(r.iter().any(|x| usages(x) == [key::Q]));
    assert_eq!(usages(r.last().unwrap()), [] as [u8; 0]);
    // double tap: Esc held while the key is
    b.step(&[q], &[]);
    b.wait_ms(30);
    b.step(&[], &[q]);
    b.wait_ms(50);
    assert_eq!(usages(&b.step(&[q], &[])), [key::ESC]);
    b.wait_ms(100);
    assert_eq!(usages(&b.step(&[], &[q])), [] as [u8; 0]);
}

#[test]
fn toggled_and_momentary_layers_with_latching() {
    let mut m = Keymap::plain();
    let (tg, mo, a) = (k("R1C13"), k("R1C12"), k("R4C2"));
    m.layers[0][tg] = Action::Tg(3);
    m.layers[0][mo] = Action::Mo(4);
    m.layers[3][a] = Action::Key(key::Z);
    m.layers[4][a] = Action::KeyMods(key::C, 0x01);
    let mut b = Board::new(m);
    b.step(&[tg], &[]);
    b.step(&[], &[tg]);
    assert_eq!(b.kb.layers(), [0, 3]);
    assert_eq!(usages(&b.step(&[a], &[])), [key::Z]);
    b.step(&[], &[a]);
    // MO 4 on top of TG 3 (same priority, newer on top): Ctrl+C
    b.step(&[mo], &[]);
    assert_eq!(usages(&b.step(&[a], &[])), [key::LCTRL, key::C]);
    b.step(&[], &[mo]);
    assert_eq!(
        usages(&b.step(&[], &[])),
        [key::LCTRL, key::C],
        "latched at key-down"
    );
    assert_eq!(usages(&b.step(&[], &[a])), [] as [u8; 0]);
    b.step(&[tg], &[]);
    b.step(&[], &[tg]);
    assert_eq!(b.kb.layers(), [0]);
}

#[test]
fn command_and_profile_keys_send_events_and_nothing_else() {
    let mut m = Keymap::plain();
    let (c, p) = (k("R1C12"), k("R1C13"));
    m.layers[0][c] = Action::Cmd(42);
    m.layers[0][p] = Action::Profile(0, 0);
    let mut b = Board::new(m);
    assert_eq!(usages(&b.step(&[c], &[])), [] as [u8; 0]);
    assert_eq!(
        b.kb.take_event(),
        Some(BoardEvent::Cmd { id: 42, down: true })
    );
    b.step(&[], &[c]);
    assert_eq!(
        b.kb.take_event(),
        Some(BoardEvent::Cmd {
            id: 42,
            down: false
        })
    );
    b.step(&[p], &[]);
    assert_eq!(b.kb.take_event(), Some(BoardEvent::Profile(0, 0)));
    assert_eq!(b.kb.take_event(), None);
    b.step(&[], &[p]);
    assert_eq!(b.kb.take_event(), None, "profile keys act at key-down only");
}

#[test]
fn defaults_still_type_as_before_scan_by_scan() {
    let mut b = Board::new(Keymap::plain());
    let (fnk, h) = (k("R6C11"), k("R4C7"));
    b.step(&[fnk], &[]);
    assert_eq!(usages(&b.step(&[h], &[])), [key::LEFT]);
    assert_eq!(usages(&b.step(&[], &[fnk])), [key::LEFT]);
    assert_eq!(usages(&b.step(&[], &[h])), [] as [u8; 0]);
    assert!(b.kb.all_up());
}

#[test]
fn release_all_drops_everything_in_flight() {
    let mut b = Board::new(home_row_mods());
    let f = k("R4C5");
    b.step(&[f], &[]);
    b.step(&[], &[f]);
    b.kb.release_all();
    assert_eq!(usages(&b.kb.reports().keyboard), [] as [u8; 0]);
    assert!(b.kb.all_up() && !b.kb.busy());
}

/// `Keyboard::calm`: nothing happens there until a key goes down or up. On the typing keymap (home-row mods, layer
/// taps, one-shots, tap dances, layers), keys pressed and released at every pace: whenever the keyboard says it is
/// calm, a tick changes nothing but its clock, now or an hour later, the report stays, and nothing waits to be taken.
#[test]
fn a_calm_keyboard_does_nothing_on_a_tick() {
    use steno_common::keytable::NUM_KEYS;
    let map = Keymap::default_for_slot(1);
    let mut kb = Keyboard::new();
    kb.configure(&map);
    let mut seed = 0x0BAD_CAFE_DEAD_BEEFu64;
    let mut next = |n: u32| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((seed >> 33) as u32) % n
    };
    // the state without the clock `tick` sets
    let state = |kb: &Keyboard| {
        let s = format!("{kb:?}");
        let (at, end) = (
            s.rfind(", now: ").unwrap(),
            s.rfind(", scan_div: ").unwrap(),
        );
        format!("{}{}", &s[..at], &s[end..])
    };
    let mut down = [false; NUM_KEYS];
    let (mut calm, mut not) = (0, 0);
    for scan in 0..60_000u32 {
        let now = scan / 8;
        kb.tick(&map, now);
        if next(60) == 0 {
            let k = next(NUM_KEYS as u32) as usize;
            down[k] = !down[k];
            if down[k] {
                kb.press_in(&map, k);
            } else {
                kb.release_in(&map, k);
            }
        }
        // now and then every key comes up for a while
        if next(4000) == 0 {
            for (k, d) in down.iter_mut().enumerate() {
                if core::mem::take(d) {
                    kb.release_in(&map, k);
                }
            }
        }
        while kb.take_event().is_some() {}
        let _ = kb.take_toggle();
        let _ = kb.take_knobs(&[0; NUM_KEYS]);
        if !kb.calm() {
            not += 1;
            continue;
        }
        calm += 1;
        assert!(!kb.busy() && kb.next_deadline().is_none() && !kb.pending());
        assert!(!kb.mouse_active() && !kb.knob_active());
        let before = state(&kb);
        let reports = kb.reports();
        for later in [now, now + 1, now + 200, now + 3_600_000] {
            let mut k = kb.clone();
            k.tick(&map, later);
            let after = state(&k);
            if after != before {
                let at = after
                    .bytes()
                    .zip(before.bytes())
                    .position(|(x, y)| x != y)
                    .unwrap_or(0);
                let cut = |s: &str| s[at.saturating_sub(200)..(at + 200).min(s.len())].to_owned();
                panic!(
                    "scan {scan}, a tick at {later} changed a calm keyboard:\n  before ...{}...\n  after  ...{}...",
                    cut(&before),
                    cut(&after)
                );
            }
            assert_eq!(k.reports(), reports);
            assert!(k.take_event().is_none() && !k.take_toggle());
        }
    }
    assert!(calm > 5_000 && not > 5_000, "{calm} calm, {not} not");
}
