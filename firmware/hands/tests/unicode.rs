//! `steno_hands::unicode`: every cell of the decision table, each OS's key sequence, held modifiers and locks,
//! interruption at every report, and OS detection on recorded enumerations.

use steno_common::hid::{NkroReport, key as k};
use steno_hands::typing::{Typer, ascii_key};
use steno_hands::unicode::{
    Choice, DETECT_SETTLED_MS, Detector, Env, LED_CAPS, LED_NUM, Method, Mode, Os, Output,
    SPELLING_MAX, ascii_spelling, decide,
};
use steno_protocol::tagteam::unicode_mode;

const MODES: [Mode; 5] = [
    Mode::Auto,
    Mode::Linux,
    Mode::Windows,
    Mode::MacOs,
    Mode::Ascii,
];
const SYSTEMS: [Os; 5] = [Os::Unknown, Os::Linux, Os::Windows, Os::MacOs, Os::Ios];

fn env(mode: Mode) -> Env {
    Env {
        mode,
        ..Env::default()
    }
}

// ---- the decision table

#[test]
fn every_cell_of_the_mode_table() {
    use Method::{Linux, MacHex, WindowsAnsi, WindowsHex};
    use Output::{Drop, Enter, Spell};
    // é: in Windows-1252, has a spelling. Ī: other BMP, has one. π: other BMP, none. 😀: above U+FFFF.
    let chars = ['é', 'Ī', 'π', '😀'];
    let spelled = [Spell("e"), Spell("I"), Drop, Drop];
    let linux = [Enter(Linux); 4];
    let mac = [Enter(MacHex); 4];
    let windows_auto = [Enter(WindowsAnsi(233)), Spell("I"), Drop, Drop];
    let windows_by_hand = [
        Enter(WindowsAnsi(233)),
        Enter(WindowsHex),
        Enter(WindowsHex),
        Drop,
    ];
    let mut cells = 0;
    for mode in MODES {
        for os in SYSTEMS {
            let want = match (mode, os) {
                (Mode::Auto, Os::Linux) | (Mode::Linux, _) => linux,
                (Mode::Auto, Os::Windows) => windows_auto,
                (Mode::Auto | Mode::Ascii, _) => spelled,
                (Mode::Windows, _) => windows_by_hand,
                (Mode::MacOs, _) => mac,
            };
            for (c, want) in chars.into_iter().zip(want) {
                let got = decide(c, &Env { os, ..env(mode) }).output;
                assert_eq!(got, want, "{mode:?} on {os:?}: {c}");
                cells += 1;
            }
        }
    }
    assert_eq!(cells, 100);
}

#[test]
fn the_rows_above_the_mode() {
    for mode in MODES {
        for os in SYSTEMS {
            for keymux in [false, true] {
                for boot in [false, true] {
                    let e = Env {
                        mode,
                        os,
                        keymux,
                        boot,
                        mods: 0,
                        leds: None,
                    };
                    // 1: US QWERTY has the key
                    for c in ['a', 'A', '~', ' ', '\n', '\t'] {
                        let want = Output::Key(ascii_key(c as u8).unwrap());
                        assert_eq!(decide(c, &e).output, want, "{e:?} {c:?}");
                    }
                    // 2: other controls
                    for c in ['\r', '\u{1}', '\u{7f}', '\u{85}'] {
                        assert_eq!(decide(c, &e).output, Output::Drop, "{e:?} {c:?}");
                    }
                    // 3 before 4: no keymux in a BIOS
                    let got = decide('é', &e).output;
                    if boot {
                        assert_eq!(got, Output::Spell("e"), "{e:?}");
                        assert_eq!(decide('π', &e).output, Output::Drop);
                    } else if keymux {
                        assert_eq!(got, Output::Keymux, "{e:?}");
                        assert_eq!(decide('😀', &e).output, Output::Keymux);
                    }
                }
            }
        }
    }
}

#[test]
fn windows_1252_and_the_spellings() {
    for (c, code) in [('€', 0x80), ('—', 0x97), ('Ÿ', 0x9f), ('ÿ', 0xff)] {
        assert_eq!(
            decide(c, &env(Mode::Windows)).output,
            Output::Enter(Method::WindowsAnsi(code))
        );
    }
    let longest = (0u32..0x3000)
        .filter_map(char::from_u32)
        .filter_map(ascii_spelling)
        .map(str::len)
        .max();
    assert_eq!(longest, Some(SPELLING_MAX));
}

#[test]
fn locks_and_modifiers_in_the_plan() {
    for leds in [
        None,
        Some(0),
        Some(LED_CAPS),
        Some(LED_NUM),
        Some(LED_CAPS | LED_NUM),
    ] {
        for (mode, c) in [
            (Mode::Linux, 'é'),
            (Mode::Windows, 'é'),
            (Mode::Windows, 'π'),
            (Mode::MacOs, 'é'),
            (Mode::Ascii, 'é'),
        ] {
            let plan = decide(
                c,
                &Env {
                    leds,
                    mods: 0x22,
                    ..env(mode)
                },
            );
            assert_eq!(plan.lift, 0x22);
            let caps = leds.is_some_and(|l| l & LED_CAPS != 0);
            let num_off = leds.is_some_and(|l| l & LED_NUM == 0);
            assert_eq!(
                plan.caps_off,
                mode == Mode::Linux && caps,
                "{mode:?} {leds:?}"
            );
            assert_eq!(
                plan.num_on,
                mode == Mode::Windows && num_off,
                "{mode:?} {leds:?}"
            );
        }
    }
}

// ---- the sequences

fn drain(t: &mut Typer) -> Vec<NkroReport> {
    let mut reports = Vec::new();
    for _ in 0..100_000 {
        match t.next_report() {
            Some((r, _)) => reports.push(r),
            None => break,
        }
    }
    assert!(t.idle());
    reports
}

/// Every key (not modifier) newly down, with the modifier byte then.
fn presses(reports: &[NkroReport]) -> Vec<(u8, u8)> {
    let mut out = Vec::new();
    let mut last = NkroReport::default();
    for r in reports {
        for u in r
            .usages()
            .filter(|&u| !k::is_modifier(u) && !last.contains(u))
        {
            out.push((r.0[0], u));
        }
        last = *r;
    }
    out
}

const CTRL_SHIFT: u8 = 0x03;
const ALT: u8 = 0x04;
const KP_PLUS: u8 = 0x57;

const fn kp(d: u8) -> u8 {
    if d == 0 { 0x62 } else { 0x58 + d }
}

const fn key(c: u8) -> u8 {
    ascii_key(c).unwrap() & 0x7f
}

fn typed(e: Env, text: &str) -> Vec<NkroReport> {
    let mut t = Typer::new();
    t.env = e;
    t.text(text).unwrap();
    let reports = drain(&mut t);
    assert_eq!(
        reports.last(),
        Some(&NkroReport::default()),
        "all up at the end"
    );
    reports
}

fn hex(mods: u8, digits: &str) -> Vec<(u8, u8)> {
    digits.bytes().map(|c| (mods, key(c))).collect()
}

#[test]
fn linux_bmp_and_supplementary() {
    for (c, digits) in [
        ("é", "e9"),
        ("π", "3c0"),
        ("😀", "1f600"),
        ("\u{10fffd}", "10fffd"),
    ] {
        let mut want = vec![(CTRL_SHIFT, k::U)];
        want.extend(hex(0, digits));
        want.push((0, k::SPACE));
        assert_eq!(presses(&typed(env(Mode::Linux), c)), want, "{c}");
    }
}

#[test]
fn mac_holds_option_over_the_utf16_units() {
    for (c, digits) in [("é", "00e9"), ("π", "03c0"), ("😀", "d83dde00")] {
        let reports = typed(env(Mode::MacOs), c);
        assert_eq!(presses(&reports), hex(ALT, digits), "{c}");
        // Option goes down on its own, stays through every digit, and comes up once
        assert_eq!(reports[0].0[0], ALT);
        assert_eq!(
            reports[0].usages().filter(|&u| !k::is_modifier(u)).count(),
            0
        );
        let ups = reports
            .windows(2)
            .filter(|w| w[0].0[0] == ALT && w[1].0[0] == 0)
            .count();
        assert_eq!(ups, 1);
    }
}

#[test]
fn windows_alt_codes_hex_and_what_it_cannot() {
    let want: Vec<_> = [0, 2, 3, 3].map(|d| (ALT, kp(d))).to_vec();
    assert_eq!(presses(&typed(env(Mode::Windows), "é")), want);
    let want = [(ALT, KP_PLUS), (ALT, kp(1)), (ALT, kp(2)), (ALT, k::A)];
    assert_eq!(presses(&typed(env(Mode::Windows), "\u{12a}")), want);
    // Above U+FFFF there is no reliable way: its spelling, here none
    let mut t = Typer::new();
    t.env = env(Mode::Windows);
    t.text("😀").unwrap();
    assert_eq!(drain(&mut t), []);
}

#[test]
fn the_host_gets_a_moment_after_the_start() {
    let reports = typed(env(Mode::MacOs), "é");
    let alone = reports
        .iter()
        .take_while(|r| r.usages().all(k::is_modifier))
        .count();
    assert!(alone > usize::from(steno_hands::unicode::SETTLE));
}

#[test]
fn held_modifiers_go_up_first_and_stay_out() {
    for mode in MODES {
        // Right Shift and Left GUI held by hand
        let held = 0x28;
        let reports = typed(
            Env {
                mods: held,
                os: Os::Linux,
                ..env(mode)
            },
            "aé",
        );
        assert_eq!(
            reports[0],
            NkroReport::default(),
            "{mode:?}: released first"
        );
        assert!(reports.iter().all(|r| r.0[0] & held == 0), "{mode:?}");
    }
    // Once the typer is done it says nothing, so the keys' own report (modifiers and all) is back
    let mut t = Typer::new();
    t.env = Env {
        mods: 0x01,
        ..env(Mode::Ascii)
    };
    t.text("a").unwrap();
    drain(&mut t);
    assert_eq!(t.next_report(), None);
}

/// A host that keeps the lock state and the Linux hex entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Host {
    caps: bool,
    num: bool,
    hex: bool,
    down: NkroReport,
}

impl Host {
    fn new(leds: u8) -> Self {
        Self {
            caps: leds & LED_CAPS != 0,
            num: leds & LED_NUM != 0,
            hex: false,
            down: NkroReport::default(),
        }
    }

    fn take(&mut self, r: &NkroReport) {
        for u in r.usages().filter(|&u| !self.down.contains(u)) {
            match u {
                k::CAPS_LOCK => self.caps = !self.caps,
                k::NUM_LOCK => self.num = !self.num,
                k::U if r.0[0] == CTRL_SHIFT => {
                    assert!(!self.caps, "GTK sees `u`, not `U`, with Caps Lock on");
                    self.hex = true;
                }
                k::SPACE | k::ESC => self.hex = false,
                0x59..=0x62 => assert!(self.num, "keypad digits need Num Lock"),
                _ => {}
            }
        }
        self.down = *r;
    }
}

#[test]
fn locks_are_switched_for_a_sequence_and_back() {
    for (mode, leds, lock) in [
        (Mode::Linux, LED_CAPS | LED_NUM, k::CAPS_LOCK),
        (Mode::Windows, 0, k::NUM_LOCK),
    ] {
        let mut host = Host::new(leds);
        // The LEDs the typer sees stay as the run began, however late the host reports the toggles
        let reports = typed(
            Env {
                leds: Some(leds),
                ..env(mode)
            },
            "éé😀é",
        );
        for r in &reports {
            host.take(r);
        }
        assert_eq!(host, Host::new(leds), "{mode:?}");
        let toggles = presses(&reports).iter().filter(|p| p.1 == lock).count();
        let sequences = if mode == Mode::Windows { 3 } else { 4 };
        assert_eq!(toggles, 2 * sequences, "{mode:?}");
    }
}

#[test]
fn an_interruption_anywhere_leaves_nothing_stuck() {
    let cases = [
        (Mode::Linux, LED_CAPS | LED_NUM),
        (Mode::Windows, 0),
        (Mode::MacOs, 0),
        (Mode::Ascii, LED_NUM),
    ];
    for (mode, leds) in cases {
        let e = Env {
            leds: Some(leds),
            mods: 0x01,
            ..env(mode)
        };
        let text = "Aé\u{12a}😀 —";
        let total = {
            let mut t = Typer::new();
            t.env = e;
            t.text(text).unwrap();
            drain(&mut t).len()
        };
        for at in 0..total {
            for again in [None, Some(0), Some(1), Some(2), Some(4)] {
                let mut t = Typer::new();
                t.env = e;
                t.text(text).unwrap();
                assert!(t.combo("control(shift(z))").unwrap());
                let mut host = Host::new(leds);
                for _ in 0..at {
                    if let Some((r, _)) = t.next_report() {
                        host.take(&r);
                    }
                }
                t.interrupt();
                // Interrupted again while it cleans up
                if let Some(n) = again {
                    for _ in 0..n {
                        if let Some((r, _)) = t.next_report() {
                            host.take(&r);
                        }
                    }
                    t.interrupt();
                }
                assert_eq!(t.queued(), 0);
                for r in &drain(&mut t) {
                    host.take(r);
                }
                assert_eq!(
                    host,
                    Host::new(leds),
                    "{mode:?}: interrupted after {at} reports, again {again:?}"
                );
                assert_eq!(t.media(), 0);
            }
        }
    }
}

#[test]
fn a_bus_reset_forgets_everything() {
    let mut t = Typer::new();
    t.env = env(Mode::MacOs);
    t.text("éé").unwrap();
    for _ in 0..5 {
        t.next_report();
    }
    t.reset();
    assert!(t.idle());
    assert_eq!(t.next_report(), None);
}

#[test]
fn a_full_queue_never_cuts_a_sequence() {
    let mut t = Typer::new();
    t.env = env(Mode::MacOs);
    assert!(t.text(&"é".repeat(steno_hands::typing::QUEUE + 1)).is_err());
    let mut last = NkroReport::default();
    while let Some((r, _)) = t.next_report() {
        last = r;
    }
    assert_eq!(last, NkroReport::default(), "Option is not left down");
}

#[test]
fn the_decision_is_made_when_the_character_is_typed() {
    // keymux went away after the text was queued: the character is not lost
    let mut t = Typer::new();
    t.env = Env {
        keymux: true,
        ..env(Mode::Ascii)
    };
    t.text("é").unwrap();
    t.env.keymux = false;
    assert_eq!(presses(&drain(&mut t)), [(0, k::E)]);
    // And its backspaces count what was typed then
    let mut t = Typer::new();
    t.env = env(Mode::Ascii);
    t.text("…").unwrap();
    t.backspaces(1).unwrap();
    t.env = env(Mode::Linux);
    let p = presses(&drain(&mut t));
    assert_eq!(p.iter().filter(|p| p.1 == k::BACKSPACE).count(), 1);
}

// ---- the choice

#[test]
fn auto_is_the_default_and_a_choice_persists() {
    let mut c = Choice::new();
    assert_eq!(c.mode(), Mode::Auto);
    assert_eq!(c.take_save(), None);
    // An unset flash byte, and one from a newer firmware
    for stored in [0, 200] {
        c.restore(stored);
        assert_eq!(c.mode(), Mode::Auto);
    }
    assert!(c.command("board:unicode:macos"));
    assert_eq!(c.mode(), Mode::MacOs);
    assert_eq!(c.take_save(), Some(unicode_mode::MAC));
    assert_eq!(c.take_save(), None);
    assert!(c.command("board:unicode:nonsense"));
    assert!(!c.command("suspend"));
    assert!(!c.set(unicode_mode::COUNT));
    assert_eq!(c.mode(), Mode::MacOs);
    for (code, name) in unicode_mode::NAMES.iter().enumerate() {
        assert!(c.command(&format!("board:unicode:{name}")));
        assert_eq!(c.mode().code(), u8::try_from(code).unwrap());
        let mut boot = Choice::new();
        boot.restore(c.mode().code());
        assert_eq!(boot.mode(), c.mode());
    }
}

// ---- OS detection

/// String request lengths recorded from real hosts, from QMK's `quantum/os_detection/tests/os_detection.cpp`
/// (GPL-2.0-or-later). Consoles and headsets are `Unknown` here.
#[rustfmt::skip]
const RECORDED: &[(Os, &[u16])] = &[
    (Os::Linux, &[0xFF, 0xFF, 0xFF]),
    (Os::Linux, &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]),
    (Os::MacOs, &[2, 0x24, 2, 0x28, 0xFF]),
    (Os::MacOs, &[2, 0x42, 2, 0x1C, 2, 0x1A, 0xFF]),
    (Os::MacOs, &[2, 0x42, 2, 0x1C, 2, 0x1A, 0xFF, 2, 0x42, 2, 0x1C, 2, 0x1A, 0xFF]),
    (Os::MacOs, &[2, 0x32, 2, 0x24, 0x101, 0xFF]),
    (Os::MacOs, &[2, 0x4E, 2, 0x1C, 2, 0x1A, 0xFF, 0xFF]),
    (Os::MacOs, &[2, 0x0E, 2, 0x1E, 2, 0x42, 0xFF]),
    (Os::MacOs, &[2, 0x10, 2, 0xE, 0xFF]),
    (Os::MacOs, &[2, 0x64, 2, 0x28, 0xFF, 0xFF]),
    (Os::MacOs, &[2, 0xE, 2, 0xE, 0xFF]),
    (Os::Ios, &[2, 0x24, 2, 0x28]),
    (Os::Ios, &[2, 0x10, 2, 0xE]),
    (Os::Windows, &[0xFF, 0xFF, 4, 0x24, 4, 0x24, 4, 0xFF, 0x24, 0xFF, 4, 0xFF, 0x24, 4, 0x24, 0x20A, 0x20A]),
    (Os::Windows, &[0xFF, 0xFF, 4, 0x24, 4, 0x24, 4, 0x24, 4, 0x24, 4, 0x24]),
    (Os::Windows, &[0x12, 0xFF, 0xFF, 4, 0x10, 0xFF, 0xFF, 0xFF, 4, 0x10, 0x20A, 0x20A]),
    (Os::Windows, &[0xFF, 0xFF, 4, 0x10, 0xFF, 4, 0xFF, 0x10, 0xFF, 0x20A]),
    (Os::Windows, &[0xFF, 0xFF, 4, 0xE, 0xFF]),
    (Os::Windows, &[0xFF, 0xFF, 4, 0xE, 4]),
    // PS5, Nintendo Switch
    (Os::Unknown, &[2, 4, 2, 0x28, 2, 0x24]),
    (Os::Unknown, &[2, 4, 2, 0xE, 2]),
    (Os::Unknown, &[0x82, 0xFF, 0x40, 0x40, 0xFF, 0x40, 0x40]),
    // Too little to tell
    (Os::Unknown, &[0x12, 0xFF]),
];

fn enumerate(d: &mut Detector, lengths: &[u16], at_ms: u32) {
    for (i, &n) in lengths.iter().enumerate() {
        let [lo, hi] = n.to_le_bytes();
        d.setup(
            [0x80, 6, 1, 3, 9, 4, lo, hi],
            at_ms + u32::try_from(i).unwrap(),
        );
    }
}

#[test]
fn recorded_enumerations() {
    for &(os, lengths) in RECORDED {
        let mut d = Detector::new();
        enumerate(&mut d, lengths, 100);
        assert_eq!(d.os(), os, "{lengths:x?}");
    }
}

#[test]
fn only_string_descriptor_requests_count() {
    let mut d = Detector::new();
    for packet in [
        [0x80, 6, 0, 1, 0, 0, 0xFF, 0],    // device descriptor
        [0x80, 6, 0, 2, 0, 0, 0xFF, 0],    // configuration
        [0x81, 6, 0, 0x22, 0, 0, 0xFF, 0], // HID report descriptor
        [0x00, 9, 1, 0, 0, 0, 0, 0],       // SET_CONFIGURATION
    ] {
        for _ in 0..5 {
            d.setup(packet, 1);
        }
    }
    assert_eq!(d.os(), Os::Unknown);
}

#[test]
fn bus_resets_and_late_requests() {
    let mut d = Detector::new();
    // A reset in the middle of an enumeration loses nothing
    enumerate(&mut d, &[0xFF, 0xFF], 100);
    d.bus_reset(110);
    enumerate(&mut d, &[4], 120);
    assert_eq!(d.os(), Os::Windows);
    // Programs reading strings later change nothing
    let late = 120 + DETECT_SETTLED_MS;
    enumerate(&mut d, &[2, 2, 2, 2, 2, 2, 0xFF], late);
    assert_eq!(d.os(), Os::Windows);
    // Waking from sleep: a reset and one string keeps the verdict
    d.bus_reset(late + 10_000);
    enumerate(&mut d, &[0xFF], late + 10_001);
    assert_eq!(d.os(), Os::Windows);
    // Another computer on a KVM: counted from nothing
    d.bus_reset(late + 20_000);
    enumerate(&mut d, &[0xFF, 0xFF, 0xFF], late + 20_001);
    assert_eq!(d.os(), Os::Linux);
}

#[test]
fn keymux_gets_each_character_in_order_with_nothing_else_in_between() {
    let mut t = Typer::new();
    t.env = Env {
        keymux: true,
        ..Env::default()
    };
    t.text("aé😀b").unwrap();
    let mut seen = Vec::new();
    let mut silent = 0u16;
    while let Some((r, c)) = t.next_report() {
        if let Some(c) = c {
            seen.push(c);
            silent = 0;
        } else if r == NkroReport::default() {
            silent += 1;
        } else if r.contains(k::B) {
            assert!(silent >= steno_hands::unicode::KEYMUX_PAUSE);
            seen.push('b');
        }
    }
    assert_eq!(seen, ['é', '😀', 'b']);
}

#[test]
fn one_backspace_takes_a_hex_entered_character_back() {
    for mode in [Mode::Linux, Mode::Windows, Mode::MacOs] {
        let mut t = Typer::new();
        t.env = env(mode);
        t.text("é").unwrap();
        drain(&mut t);
        t.backspaces(1).unwrap();
        assert_eq!(presses(&drain(&mut t)), [(0, k::BACKSPACE)], "{mode:?}");
    }
}

#[test]
fn a_slow_host_gets_every_report_of_a_sequence() {
    for mode in [Mode::Linux, Mode::Windows, Mode::MacOs] {
        let e = Env {
            leds: Some(LED_CAPS),
            ..env(mode)
        };
        let want = presses(&typed(e, "éé\u{12a}a"));
        // The scan loop with a latest-value signal and a host that reads it every `every` scans
        for every in [2, 9, 40, 200] {
            let mut t = Typer::new();
            t.env = e;
            t.text("éé\u{12a}a").unwrap();
            let (mut slot, mut last, mut seen) = (None, NkroReport::default(), Vec::new());
            for scan in 0..400_000usize {
                let r = t
                    .poll(slot.is_none())
                    .map_or_else(NkroReport::default, |(r, _)| r);
                if r != last {
                    slot = Some(r);
                    last = r;
                }
                if scan % every == 0 {
                    seen.extend(slot.take());
                }
            }
            assert_eq!(presses(&seen), want, "{mode:?}, every {every}");
        }
    }
}
