//! Following plain typing, so the brain knows what was typed outside steno.
//!
//! keymux's `steno::typing` (the `Typist`), over this keyboard's own reports. A printable key adds its character (US layout), Backspace takes one
//! off, anything that can move the caret (arrows, Delete, a shortcut) makes the brain forget what was typed, and a
//! key held long enough to repeat, or a mouse button of the board's mouse keys, stops the text being trusted.
//!
//! Only this keyboard is seen: another keyboard, the PC's mouse and a window change are keymux's to report.

use steno_common::hid::{NkroReport, key as k};
use steno_protocol::link::keys;

/// A key held this long may have repeated in the application.
const REPEATS_AFTER_MS: u32 = 200;
/// Keys whose press time is kept at once.
const HELD: usize = 16;

/// The unshifted and shifted characters of a usage on a US keyboard.
fn us_pair(usage: u8) -> Option<(char, char)> {
    const DIGITS: &[u8; 10] = b"!@#$%^&*()";
    const PUNCT: &[(u8, char, char)] = &[
        (k::SPACE, ' ', ' '),
        (k::ENTER, '\n', '\n'),
        (k::TAB, '\t', '\t'),
        (k::GRAVE, '`', '~'),
        (k::MINUS, '-', '_'),
        (k::EQUAL, '=', '+'),
        (k::LBRACKET, '[', '{'),
        (k::RBRACKET, ']', '}'),
        (k::BACKSLASH, '\\', '|'),
        (k::SEMICOLON, ';', ':'),
        (k::QUOTE, '\'', '"'),
        (k::COMMA, ',', '<'),
        (k::DOT, '.', '>'),
        (k::SLASH, '/', '?'),
    ];
    if (k::A..k::A + 26).contains(&usage) {
        let c = (b'a' + (usage - k::A)) as char;
        return Some((c, c.to_ascii_uppercase()));
    }
    if (k::N1..k::N1 + 10).contains(&usage) {
        let i = usage - k::N1;
        let digit = (b'0' + (i + 1) % 10) as char;
        return Some((digit, DIGITS[usize::from(i)] as char));
    }
    PUNCT
        .iter()
        .find(|(u, ..)| *u == usage)
        .map(|&(_, a, b)| (a, b))
}

/// The keyboard reports and mouse buttons seen, turned into `link::keys` characters.
#[derive(Clone, Copy, Debug)]
pub struct Typist {
    prev: NkroReport,
    buttons: u8,
    caps: bool,
    held: [(u8, u32); HELD],
}

impl Default for Typist {
    fn default() -> Self {
        Self::new()
    }
}

impl Typist {
    pub const fn new() -> Self {
        Self {
            prev: NkroReport([0; steno_common::hid::NKRO_REPORT_LEN]),
            buttons: 0,
            caps: false,
            held: [(0, 0); HELD],
        }
    }

    /// The report the PC gets this scan and the mouse buttons down, at `ms`. `steno`: the steno profile is on.
    /// `caps`: the host's Caps Lock LED, when it sent one. Calls `emit` for each thing that happened.
    pub fn observe(
        &mut self,
        report: &NkroReport,
        buttons: u8,
        caps: Option<bool>,
        ms: u32,
        mut emit: impl FnMut(char),
    ) {
        if buttons & !self.buttons != 0 {
            emit(keys::DISTRUST);
        }
        self.buttons = buttons;
        if *report == self.prev {
            return;
        }
        self.changed(report, caps, ms, emit);
    }

    /// The report is not the one before: what went down and what came up. A function of its own, not inlined: the
    /// scan calls [`Self::observe`] on every pass from the ITCM, where only the comparison above belongs.
    #[inline(never)]
    fn changed(
        &mut self,
        report: &NkroReport,
        caps: Option<bool>,
        ms: u32,
        mut emit: impl FnMut(char),
    ) {
        if let Some(caps) = caps {
            self.caps = caps;
        }
        let mods = report.0[0];
        // Ctrl, Alt or Super (either side): the next key is a shortcut, not text
        let shortcut = mods & 0b1101_1101 != 0;
        let shift = mods & 0b0010_0010 != 0;
        let prev = self.prev;
        self.prev = *report;
        for usage in prev.usages().filter(|&u| !report.contains(u)) {
            if let Some(slot) = self.held.iter_mut().find(|(u, _)| *u == usage) {
                if ms.wrapping_sub(slot.1) >= REPEATS_AFTER_MS {
                    emit(keys::DISTRUST);
                }
                slot.0 = 0;
            }
        }
        for usage in report.usages().filter(|&u| !prev.contains(u)) {
            if k::is_modifier(usage) {
                continue;
            }
            if let Some(slot) = self.held.iter_mut().find(|(u, _)| *u == 0) {
                *slot = (usage, ms);
            }
            match usage {
                k::CAPS_LOCK => self.caps = !self.caps,
                k::NUM_LOCK | k::SCROLL_LOCK => {}
                _ if shortcut => emit(keys::FENCE),
                k::BACKSPACE => emit(keys::BACKSPACE),
                _ => match us_pair(usage) {
                    Some((plain, shifted)) => {
                        // Caps Lock flips the case of letters only
                        let upper = shift != (self.caps && plain.is_alphabetic());
                        emit(if upper { shifted } else { plain });
                    }
                    // Arrows, Delete, Escape, function keys: the caret may have moved
                    None => emit(keys::FENCE),
                },
            }
        }
    }
}
