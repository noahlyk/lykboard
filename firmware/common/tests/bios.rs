//! A BIOS or UEFI setup screen typing on the board, end to end on the host: the host's requests as EDK2's
//! `UsbKbDxe` sends them (SET_PROTOCOL(boot), the LED report, no report descriptor read), the keyboard interface's
//! decision (`steno_common::usbkbd`), the keymap the scan uses under the boot protocol whatever the profile
//! (`ProfileService::keymap_for(true)`: a plain keyboard, so steno, gaming and home-row mods are off there) scanned at 8 kHz, the keyboard task's one report in flight
//! with the newest waiting behind it (`app/src/main.rs` `hid_task`, `REPORTS`), and a host that polls once per
//! full-speed frame (bInterval 1 = 1 ms) and reads only the 8-byte boot report, the way `UsbKbDxe` decodes it
//! (new usages in the key array are key presses, Shift from the modifier byte, ErrorRollOver ignored).
//!
//! What is not modelled: the bus itself (`tests/winusb.rs` runs the enumeration through the stack at full speed).

#![allow(clippy::cast_possible_truncation, clippy::doc_markdown)]

use core::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};

use embassy_usb::class::hid::{HidProtocolMode, ReportId, RequestHandler};
use steno_common::hid::{BOOT_REPORT_LEN, NKRO_REPORT_LEN, NkroReport, key};
use steno_common::keymap::{Action, BASE, Keyboard};
use steno_common::keymaps::{Keymap, KeymapSet};
use steno_common::keytable::NUM_KEYS;
use steno_common::profile::{DEFAULT_BOOT_SLOT, NUM_SLOTS, STENO_SLOT};
use steno_common::service::ProfileService;
use steno_common::usb_ids::IF_KEYBOARD;
use steno_common::usbkbd;
use steno_hands::typing::ascii_key;

const SHIFT: u8 = 0x80;

fn leak<T>(t: T) -> &'static T {
    Box::leak(Box::new(t))
}

/// A keyboard interface as the app has it: its boot flag (the scan's BIOS mode) and its LED byte.
fn interface() -> (&'static usbkbd::Keyboard, &'static AtomicBool) {
    let boot = leak(AtomicBool::new(false));
    let leds = leak(AtomicU8::new(0xFF));
    (leak(usbkbd::Keyboard::new(IF_KEYBOARD, boot, leds)), boot)
}

const fn setup(request_type: u8, request: u8, value: u16, index: u16, length: u16) -> [u8; 8] {
    let [v0, v1] = value.to_le_bytes();
    let [i0, i1] = index.to_le_bytes();
    let [l0, l1] = length.to_le_bytes();
    [request_type, request, v0, v1, i0, i1, l0, l1]
}

/// EDK2's enumeration and keyboard start as SETUP packets (`UsbEnumerateNewDev`, then `InitUSBKeyboard`): device
/// descriptor, address, configuration, SET_CONFIGURATION, SET_PROTOCOL(boot) and the LEDs. The request handler sees
/// SET_PROTOCOL and SET_REPORT as the stack hands them over.
fn edk2_starts(kb: &'static usbkbd::Keyboard) {
    for s in [
        setup(0x80, 6, 0x0100, 0, 8),
        setup(0x00, 5, 2, 0, 0),
        setup(0x80, 6, 0x0100, 0, 18),
        setup(0x80, 6, 0x0200, 0, 9),
        setup(0x80, 6, 0x0200, 0, 209),
        setup(0x00, 9, 1, 0, 0),
        setup(0x21, 0x0B, 0, u16::from(IF_KEYBOARD), 0),
        setup(0x21, 0x09, 0x0200, u16::from(IF_KEYBOARD), 1),
    ] {
        kb.setup(s);
    }
    let mut r = kb.requests();
    assert_eq!(
        r.set_protocol(HidProtocolMode::Boot),
        embassy_usb::control::OutResponse::Accepted
    );
    let _ = r.set_report(ReportId::Out(0), &[0]);
}

/// The physical key whose plain base-layer action is `usage` (the legends on the caps).
fn key_for(usage: u8) -> usize {
    (0..NUM_KEYS)
        .find(|&i| BASE[i] == Action::Key(usage))
        .unwrap_or_else(|| panic!("no key types usage {usage:#x}"))
}

/// A finger on the board: (scan, key, down), scans at 8 kHz. Shift, then the key 10 ms later, held 50 ms, Shift up
/// 10 ms after it, the next character 40 ms later: a quick typist at about 100 words a minute.
fn finger(text: &str) -> Vec<(u32, usize, bool)> {
    const MS: u32 = 8;
    let mut events = Vec::new();
    let mut t = 10 * MS;
    for c in text.bytes() {
        let u = ascii_key(c).unwrap_or_else(|| panic!("no key for {c:?}"));
        let k = key_for(u & !SHIFT);
        if u & SHIFT != 0 {
            let s = key_for(key::LSHIFT);
            events.push((t, s, true));
            events.push((t + 10 * MS, k, true));
            events.push((t + 60 * MS, k, false));
            events.push((t + 70 * MS, s, false));
            t += 110 * MS;
        } else {
            events.push((t, k, true));
            events.push((t + 50 * MS, k, false));
            t += 90 * MS;
        }
    }
    events.push((t + 500 * MS, usize::MAX, false));
    events
}

/// What the BIOS reads, as text: `UsbKbDxe`'s decoding of the boot reports it received.
fn bios_reads(reports: &[[u8; BOOT_REPORT_LEN]]) -> String {
    let mut text = String::new();
    let mut before = [0u8; 6];
    for r in reports {
        if r[2..] == [key::ERROR_ROLLOVER; 6] {
            continue;
        }
        let shift = r[0] & 0x22 != 0;
        for &u in &r[2..] {
            if u != 0 && !before.contains(&u) {
                let c = (0u8..128)
                    .find(|&c| ascii_key(c) == Some(u | if shift { SHIFT } else { 0 }))
                    .unwrap_or_else(|| panic!("the BIOS got usage {u:#x}, shift {shift}"));
                text.push(c as char);
            }
        }
        before.copy_from_slice(&r[2..]);
    }
    text
}

/// Types `text` on `map` through the keyboard interface `kb` to a host polling every `poll` scans at phase
/// `phase`; returns the reports the host received (each with its length).
fn type_to_host(
    kb: &usbkbd::Keyboard,
    map: &Keymap,
    text: &str,
    poll: u32,
    phase: u32,
) -> Vec<Vec<u8>> {
    let mut board = Keyboard::new();
    board.switch_to(map);
    let events = finger(text);
    let end = events.last().unwrap().0;
    let mut next = events.iter().peekable();
    let (mut given, mut waiting, mut in_flight) = (NkroReport::default(), None, None);
    let mut got = Vec::new();
    for scan in 0..=end {
        board.tick(map, scan / 8);
        while let Some(&&(t, k, down)) = next.peek() {
            if t != scan {
                break;
            }
            next.next();
            if k == usize::MAX {
                continue;
            }
            if down {
                board.press_in(map, k);
            } else {
                board.release_in(map, k);
            }
        }
        let r = board.reports().keyboard;
        if r != given {
            // REPORTS is a signal: a newer report replaces one the task has not taken yet
            waiting = Some(r);
            given = r;
        }
        for host_turn in [false, true] {
            if host_turn
                && scan % poll == phase
                && let Some(bytes) = in_flight.take()
            {
                got.push(bytes);
            }
            if in_flight.is_none()
                && let Some(r) = waiting.take()
            {
                kb.set_current(&r);
                let mut out = [0; NKRO_REPORT_LEN];
                let n = kb.encode(&r, &mut out);
                in_flight = Some(out[..n].to_vec());
            }
        }
    }
    got
}

fn boot_reports(got: &[Vec<u8>]) -> Vec<[u8; BOOT_REPORT_LEN]> {
    got.iter()
        .map(|r| {
            r.as_slice()
                .try_into()
                .unwrap_or_else(|_| panic!("a {}-byte report to a boot-protocol host", r.len()))
        })
        .collect()
}

/// What an OS reads of NKRO reports, as text: new usages in the bitmap are key presses, Shift from the modifiers.
fn os_reads(reports: &[Vec<u8>]) -> String {
    let mut text = String::new();
    let mut before = NkroReport::default();
    for r in reports {
        let now = NkroReport(r.as_slice().try_into().expect("a 29-byte NKRO report"));
        let shift = now.0[0] & 0x22 != 0;
        for u in key::A..=steno_common::hid::NKRO_MAX_USAGE {
            if now.contains(u) && !before.contains(u) {
                let c = (0u8..128)
                    .find(|&c| ascii_key(c) == Some(u | if shift { SHIFT } else { 0 }))
                    .unwrap_or_else(|| panic!("the OS got usage {u:#x}, shift {shift}"));
                text.push(c as char);
            }
        }
        before = now;
    }
    text
}

const SENTENCE: &str = "The quick brown fox jumps over the lazy dog, 42 times! Setup: Enter.";

/// The scan's keymap in a BIOS, with every profile active in turn (steno included).
fn bios_keymaps() -> Vec<Keymap> {
    let mut svc = ProfileService::from_pages(&[0xFF; 64], &[0xFF; 64]);
    (0..NUM_SLOTS as u8)
        .map(|slot| {
            svc.board_toggle(slot);
            *svc.keymap_for(true)
        })
        .collect()
}

#[test]
fn a_bios_types_a_sentence_at_full_speed_whatever_the_profile() {
    let (kb, boot) = interface();
    edk2_starts(kb);
    assert!(kb.boot_format());
    assert!(boot.load(Relaxed), "the scan's BIOS mode is on");
    for (slot, map) in bios_keymaps().iter().enumerate() {
        // every phase of the host's frame against the scan
        for phase in 0..8 {
            let got = type_to_host(kb, map, SENTENCE, 8, phase);
            assert_eq!(
                bios_reads(&boot_reports(&got)),
                SENTENCE,
                "profile {slot}, phase {phase}"
            );
        }
    }
}

/// Why the BIOS mode needs its own keymap: the steno profile's keymap has no keys for half the letters (they are
/// steno keys there), so without it a BIOS would get "the quik row fo ...".
#[test]
fn the_steno_keymap_alone_would_not_type_in_a_bios() {
    let (kb, _) = interface();
    edk2_starts(kb);
    let steno = KeymapSet::defaults().slots[STENO_SLOT];
    let got = type_to_host(kb, &steno, SENTENCE, 8, 3);
    assert_ne!(bios_reads(&boot_reports(&got)), SENTENCE);
}

/// A KVM switch or another host that parses every keyboard as a boot keyboard: it reads no report descriptor and
/// sets no protocol. It gets boot reports and the BIOS mode all the same.
#[test]
fn a_host_that_never_chooses_gets_boot_reports() {
    let (kb, boot) = interface();
    for s in [
        setup(0x80, 6, 0x0100, 0, 64),
        setup(0x00, 5, 9, 0, 0),
        setup(0x80, 6, 0x0200, 0, 255),
        setup(0x00, 9, 1, 0, 0),
        setup(0x21, 0x0A, 0, u16::from(IF_KEYBOARD), 0),
    ] {
        kb.setup(s);
    }
    assert_eq!(kb.protocol_set(), None);
    assert!(kb.boot_format() && boot.load(Relaxed));
    for phase in [0, 5] {
        let got = type_to_host(kb, &bios_keymaps()[STENO_SLOT], SENTENCE, 8, phase);
        assert_eq!(bios_reads(&boot_reports(&got)), SENTENCE);
    }
}

/// An OS behind a full-speed hub: NKRO reports polled once a millisecond, the typing profile with its home-row mods
/// (taps the engine makes up and holds for one full-speed frame, `keyengine::queue::DEFAULT_TAP_SCANS`). Nothing is
/// lost at any phase.
#[test]
fn an_os_at_full_speed_gets_every_key_of_the_typing_profile() {
    let (kb, _) = interface();
    kb.setup(setup(0x81, 6, 0x2200, u16::from(IF_KEYBOARD), 121));
    let map = KeymapSet::defaults().slots[DEFAULT_BOOT_SLOT];
    for phase in 0..8 {
        let got = type_to_host(kb, &map, SENTENCE, 8, phase);
        assert_eq!(os_reads(&got), SENTENCE, "phase {phase}");
    }
    // and at high speed (one poll per scan)
    let got = type_to_host(kb, &map, SENTENCE, 1, 0);
    assert_eq!(os_reads(&got), SENTENCE);
}

/// An operating system reads the report descriptor before it polls, and gets the NKRO report from then on: also
/// after a port reset that is not followed by a new read (Windows' HID driver recovering from an error).
#[test]
fn an_os_gets_nkro_reports_and_keeps_them_over_a_reset() {
    let (kb, boot) = interface();
    kb.setup(setup(0x80, 6, 0x0100, 0, 64));
    assert!(kb.boot_format(), "until the host has read the descriptor");
    kb.setup(setup(0x00, 9, 1, 0, 0));
    kb.setup(setup(0x81, 6, 0x2200, u16::from(IF_KEYBOARD), 121));
    assert!(!kb.boot_format() && !boot.load(Relaxed));
    let map = KeymapSet::defaults().slots[DEFAULT_BOOT_SLOT];
    let got = type_to_host(kb, &map, "ok", 1, 0);
    assert!(got.iter().all(|r| r.len() == NKRO_REPORT_LEN));
    kb.bus_reset();
    assert!(
        !kb.boot_format(),
        "a reset does not forget the descriptor read"
    );
}

/// A BIOS hands over to an OS without the board losing power: the bus reset ends the boot protocol, and the OS's
/// descriptor read decides; an OS that sets the report protocol explicitly gets NKRO without reading anything.
#[test]
fn bios_then_os_and_explicit_report_protocol() {
    let (kb, boot) = interface();
    edk2_starts(kb);
    assert!(kb.boot_format());
    kb.bus_reset();
    assert_eq!(kb.protocol_set(), None);
    assert!(kb.boot_format(), "no descriptor read yet: still boot");
    kb.setup(setup(0x81, 6, 0x2200, u16::from(IF_KEYBOARD), 121));
    assert!(!kb.boot_format() && !boot.load(Relaxed));

    let (kb, _) = interface();
    let _ = kb.requests().set_protocol(HidProtocolMode::Report);
    assert!(!kb.boot_format(), "SET_PROTOCOL(report) is a choice too");
    // only the keyboard's own report descriptor counts, not another interface's nor the HID descriptor
    let (kb, _) = interface();
    kb.setup(setup(0x81, 6, 0x2200, 2, 121));
    kb.setup(setup(0x81, 6, 0x2100, u16::from(IF_KEYBOARD), 9));
    assert!(kb.boot_format());
}

/// The requests HID 1.11 Appendix G requires of a boot keyboard, answered: GET_REPORT in the format in force,
/// GET_IDLE / SET_IDLE (indefinite by default and after a reset), GET_PROTOCOL as the reports go out.
#[test]
fn boot_keyboard_requests_are_answered() {
    let (kb, _) = interface();
    let mut r = kb.requests();
    let mut buf = [0u8; 64];
    kb.set_current(&{
        let mut n = NkroReport::default();
        n.set(key::LSHIFT);
        n.set(key::A);
        n
    });
    assert_eq!(r.get_protocol(), HidProtocolMode::Boot);
    assert_eq!(r.get_report(ReportId::In(0), &mut buf), Some(8));
    assert_eq!(buf[..8], [0x02, 0, key::A, 0, 0, 0, 0, 0]);
    let _ = r.set_protocol(HidProtocolMode::Report);
    assert_eq!(
        r.get_report(ReportId::In(0), &mut buf),
        Some(NKRO_REPORT_LEN)
    );
    assert_eq!(buf[0], 0x02);
    assert_eq!(r.get_protocol(), HidProtocolMode::Report);
    assert_eq!(r.get_report(ReportId::Out(0), &mut buf), Some(1));
    assert_eq!(buf[0], 0, "no LEDs set yet");
    let _ = r.set_report(ReportId::Out(0), &[0x02]);
    assert_eq!(r.get_report(ReportId::Out(0), &mut buf), Some(1));
    assert_eq!(buf[0], 0x02);
    assert_eq!(r.get_report(ReportId::Feature(0), &mut buf), None);

    assert_eq!(r.get_idle_ms(None), Some(usbkbd::INDEFINITE));
    assert_eq!(kb.idle_ms(), None);
    r.set_idle_ms(None, 500);
    assert_eq!(kb.idle_ms(), Some(500));
    assert_eq!(r.get_idle_ms(Some(ReportId::In(0))), Some(500));
    r.set_idle_ms(Some(ReportId::In(3)), 20);
    assert_eq!(
        kb.idle_ms(),
        Some(500),
        "another report ID's rate is not the keyboard's"
    );
    kb.bus_reset();
    assert_eq!(kb.idle_ms(), None, "a reset goes back to indefinite");
}

/// What a BIOS or UEFI setup screen needs (HID 1.11 F.3 asks for the usages of an 84-key keyboard), in the BIOS mode's
/// keymap: on the base layer or under Fn. Letters, digits, Esc, F1-F12, Enter, Backspace, Tab, Space, the arrows,
/// Insert, Delete, Home, End, Page Up and Down, Shift, Ctrl, Alt.
#[test]
fn the_bios_keymap_reaches_the_setup_keys() {
    let map = &bios_keymaps()[STENO_SLOT];
    let reach = |u: u8| {
        (0..NUM_KEYS)
            .any(|i| map.layers[0][i] == Action::Key(u) || map.layers[1][i] == Action::Key(u))
    };
    let need = (key::A..=key::Z)
        .chain(key::N1..=key::N0)
        .chain(key::F1..=key::F12)
        .chain([
            key::ESC,
            key::ENTER,
            key::BACKSPACE,
            key::TAB,
            key::SPACE,
            key::UP,
            key::DOWN,
            key::LEFT,
            key::RIGHT,
            key::INSERT,
            key::DELETE,
            key::HOME,
            key::END,
            key::PAGE_UP,
            key::PAGE_DOWN,
            key::LSHIFT,
            key::LCTRL,
            key::LALT,
        ]);
    let missing: Vec<u8> = need.filter(|&u| !reach(u)).collect();
    assert!(
        missing.is_empty(),
        "usages the BIOS mode cannot type: {missing:02x?}"
    );
}
