//! Every decision about how a character reaches the screen.
//!
//! [`decide`] (what to do), [`expand`] (the key sequence),
//! [`Choice`] (the mode the user picked, saved on the board) and [`Detector`] (which OS the USB port belongs to).
//! `crate::typing` only plays what comes out of here; `crate::tagteam` only passes the choice and keymux's state in.
//!
//! # Decision table
//!
//! The first row that matches wins. "Spell" is the ASCII spelling (`é` as `e`, `—` as `--`); a character without
//! one is dropped.
//!
//! | # | Condition | Output |
//! |---|---|---|
//! | 1 | US QWERTY has a key (printable ASCII, `\n`, `\t`) | the key |
//! | 2 | any other control character | drop |
//! | 3 | boot protocol (BIOS, boot menu) | spell |
//! | 4 | keymux connected and it agreed to type Unicode | keymux |
//! | 5 | otherwise: the mode, or in `auto` the detected OS | below |
//!
//! | Mode | Detected OS | U+0080 up, in Windows-1252 | other BMP | above U+FFFF |
//! |---|---|---|---|---|
//! | auto | Linux | `Ctrl+Shift+U` hex | `Ctrl+Shift+U` hex | `Ctrl+Shift+U` hex |
//! | auto | Windows | `Alt`+`0nnn` | spell | spell |
//! | auto | macOS, iOS, unknown | spell | spell | spell |
//! | linux | any | `Ctrl+Shift+U` hex | `Ctrl+Shift+U` hex | `Ctrl+Shift+U` hex |
//! | windows | any | `Alt`+`0nnn` | `Alt`+`+`hex | spell |
//! | mac | any | `Option`+hex | `Option`+hex | `Option`+hex (surrogate pair) |
//! | ascii | any | spell | spell | spell |
//!
//! `auto` never uses a method that needs something switched on in the OS, because the board cannot ask whether it
//! is: macOS with a US layout turns `Option`+digits into other symbols, and Windows without `EnableHexNumpad` turns
//! `Alt`+letters into menu shortcuts. Those two are only used after the mode was picked by hand.
//!
//! Around a sequence ([`Plan`]): physical modifiers are not in the typer's reports, so they are released first (one
//! empty report) and come back when it is done; Caps Lock is switched off for `Ctrl+Shift+U` and Num Lock on for
//! the Windows keypad, then restored.
//!
//! # The sequences and their limits
//!
//! - **Linux**: `Ctrl+Shift+U`, modifiers released, the code point in hex, `Space`. GTK's built-in input method
//!   (`gtk/gtkimcontextsimple.c`: `Ctrl-Shift-U`, digits, then `Space` or `Enter`; `Escape` cancels; the start key
//!   must arrive as capital `U`, which Caps Lock prevents) and IBus (its `unicode-hotkey`). It does **not** work in
//!   apps that use neither (many Qt apps without IBus, several terminals): there the hex digits appear as typed.
//! - **Windows `Alt`+`0nnn`**: the decimal code in the ANSI code page (Raymond Chen, "The Old New Thing",
//!   2010-05-13 and 2024-07-02: with the leading zero the ANSI page, without it the OEM page). Assumes that page is
//!   Windows-1252 (Western languages); on a Cyrillic, Greek, ... system the same codes give other letters.
//! - **Windows `Alt`+keypad `+`+hex**: needs `HKCU\Control Panel\Input Method\EnableHexNumpad` = `"1"` (`REG_SZ`)
//!   and a new sign-in. BMP only. Microsoft documents neither; see Wikipedia "Unicode input". Some programs take
//!   `Alt` shortcuts first.
//! - **macOS**: the "Unicode Hex Input" input source must be the active one. `Option` held, four hex digits per
//!   UTF-16 unit, so two groups (the surrogate pair) above U+FFFF (as QMK's `quantum/unicode/unicode.c` does).
//!
//! The pause after a sequence is started ([`SETTLE`], 10 reports: 10 ms at the typer's one report a millisecond) is
//! QMK's `UNICODE_TYPE_DELAY`; between all other reports the typer already waits for the host to take each one.
//!
//! # OS detection
//!
//! [`Detector`] looks at the `wLength` of the host's `GET_DESCRIPTOR(string)` requests. The idea and the patterns
//! (and the recorded sequences in the tests) are QMK's `quantum/os_detection.c` and its tests (Ruslan Sayfutdinov,
//! GPL-2.0-or-later, from keyboardio's FingerprintUSBHost); the code here is written anew. It is a guess: it can be
//! wrong, and then the mode picked by hand wins.

use crate::typing::ascii_key;
use steno_common::hid::key as k;
use steno_protocol::tagteam::{host_os, unicode_mode};

/// The mode the user picked (`protocol::tagteam::unicode_mode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Auto,
    Linux,
    Windows,
    MacOs,
    Ascii,
}

impl Mode {
    pub const fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            unicode_mode::AUTO => Self::Auto,
            unicode_mode::LINUX => Self::Linux,
            unicode_mode::WINDOWS => Self::Windows,
            unicode_mode::MAC => Self::MacOs,
            unicode_mode::ASCII => Self::Ascii,
            _ => return None,
        })
    }

    /// The byte on the wire and in flash (0, an unset flash byte, is [`Self::Auto`]).
    pub const fn code(self) -> u8 {
        match self {
            Self::Auto => unicode_mode::AUTO,
            Self::Linux => unicode_mode::LINUX,
            Self::Windows => unicode_mode::WINDOWS,
            Self::MacOs => unicode_mode::MAC,
            Self::Ascii => unicode_mode::ASCII,
        }
    }
}

/// The host's operating system as [`Detector`] guesses it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Os {
    #[default]
    Unknown,
    Linux,
    Windows,
    MacOs,
    Ios,
}

impl Os {
    pub const fn code(self) -> u8 {
        match self {
            Self::Unknown => host_os::UNKNOWN,
            Self::Linux => host_os::LINUX,
            Self::Windows => host_os::WINDOWS,
            Self::MacOs => host_os::MAC,
            Self::Ios => host_os::IOS,
        }
    }
}

/// Bits of the keyboard's LED output report.
pub const LED_NUM: u8 = 1;
pub const LED_CAPS: u8 = 2;

/// Everything a decision depends on, besides the character.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Env {
    pub mode: Mode,
    pub os: Os,
    /// keymux is connected and agreed to type Unicode.
    pub keymux: bool,
    /// The host asked for the boot protocol.
    pub boot: bool,
    /// The modifier byte the keys themselves hold now.
    pub mods: u8,
    /// The host's keyboard LEDs; `None` before it set any (then Caps Lock counts as off, Num Lock as on).
    pub leds: Option<u8>,
}

/// A way of entering a code point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// `Ctrl+Shift+U`, hex, `Space`.
    Linux,
    /// `Alt` + keypad `0nnn`, the Windows-1252 code.
    WindowsAnsi(u8),
    /// `Alt` + keypad `+` + hex.
    WindowsHex,
    /// `Option` + UTF-16 hex.
    MacHex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// A US QWERTY key ([`ascii_key`]'s value).
    Key(u8),
    Keymux,
    Enter(Method),
    /// Type this ASCII instead.
    Spell(&'static str),
    Drop,
}

/// What [`decide`] chose, and what has to happen around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub output: Output,
    /// Physical modifiers to release first (they come back when the typing is done).
    pub lift: u8,
    /// Switch Caps Lock off around the sequence.
    pub caps_off: bool,
    /// Switch Num Lock on around the sequence.
    pub num_on: bool,
}

impl Plan {
    /// Characters this puts on screen, for later backspaces (as far as the board can know).
    pub const fn width(&self) -> u8 {
        match self.output {
            Output::Key(_) | Output::Keymux | Output::Enter(_) => 1,
            Output::Spell(s) => s.len() as u8,
            Output::Drop => 0,
        }
    }
}

/// The decision table (top of this file).
pub fn decide(c: char, env: &Env) -> Plan {
    let output = output(c, *env);
    let lock = |bit: u8| env.leds.map(|l| l & bit != 0);
    Plan {
        output,
        lift: env.mods,
        caps_off: output == Output::Enter(Method::Linux) && lock(LED_CAPS) == Some(true),
        num_on: matches!(
            output,
            Output::Enter(Method::WindowsAnsi(_) | Method::WindowsHex)
        ) && lock(LED_NUM) == Some(false),
    }
}

fn output(c: char, env: Env) -> Output {
    if c.is_ascii()
        && let Some(key) = ascii_key(c as u8)
    {
        return Output::Key(key);
    }
    if c.is_control() {
        return Output::Drop;
    }
    let spell = ascii_spelling(c).map_or(Output::Drop, Output::Spell);
    if env.boot {
        return spell;
    }
    if env.keymux {
        return Output::Keymux;
    }
    // The method, and whether it may use what needs setting up in the OS (only a mode picked by hand)
    let (mode, by_hand) = match env.mode {
        Mode::Auto => (
            match env.os {
                Os::Linux => Mode::Linux,
                Os::Windows => Mode::Windows,
                Os::MacOs | Os::Ios | Os::Unknown => Mode::Ascii,
            },
            false,
        ),
        mode => (mode, true),
    };
    match mode {
        Mode::Linux => Output::Enter(Method::Linux),
        Mode::Windows => match cp1252(c) {
            Some(code) => Output::Enter(Method::WindowsAnsi(code)),
            None if by_hand && u32::from(c) <= 0xFFFF => Output::Enter(Method::WindowsHex),
            None => spell,
        },
        Mode::MacOs => Output::Enter(Method::MacHex),
        Mode::Ascii | Mode::Auto => spell,
    }
}

/// An ASCII spelling of a character US QWERTY lacks, when there is a usual one (at most [`SPELLING_MAX`] bytes).
pub const fn ascii_spelling(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{2032}' => "'",
        '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{2033}' | '\u{ab}' | '\u{bb}' => "\"",
        '\u{2013}' | '\u{2212}' | '\u{2010}' | '\u{2011}' => "-",
        '\u{2014}' | '\u{2015}' => "--",
        '\u{2026}' => "...",
        '\u{a0}' | '\u{2009}' | '\u{202f}' | '\u{2002}' | '\u{2003}' => " ",
        '\u{d7}' => "x",
        '\u{f7}' => "/",
        '\u{b7}' | '\u{2022}' => "*",
        '\u{a9}' => "(c)",
        '\u{ae}' => "(R)",
        '\u{2122}' => "(TM)",
        '\u{b0}' => " deg",
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => "a",
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'Ā' => "A",
        'æ' => "ae",
        'Æ' => "AE",
        'ç' | 'ć' | 'č' => "c",
        'Ç' | 'Ć' | 'Č' => "C",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => "e",
        'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ę' | 'Ě' => "E",
        'ì' | 'í' | 'î' | 'ï' | 'ī' => "i",
        'Ì' | 'Í' | 'Î' | 'Ï' | 'Ī' => "I",
        'ñ' | 'ń' | 'ň' => "n",
        'Ñ' | 'Ń' | 'Ň' => "N",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => "o",
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'Ō' => "O",
        'œ' => "oe",
        'Œ' => "OE",
        'ß' => "ss",
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' => "u",
        'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ū' | 'Ů' => "U",
        'ý' | 'ÿ' => "y",
        'Ý' | 'Ÿ' => "Y",
        'ž' | 'ź' | 'ż' => "z",
        'Ž' | 'Ź' | 'Ż' => "Z",
        'š' | 'ś' => "s",
        'Š' | 'Ś' => "S",
        'ł' => "l",
        'Ł' => "L",
        'đ' | 'ď' => "d",
        'Đ' | 'Ď' => "D",
        'ř' => "r",
        'Ř' => "R",
        'ť' => "t",
        'Ť' => "T",
        _ => return None,
    })
}

/// The longest [`ascii_spelling`].
pub const SPELLING_MAX: usize = 4;

/// The characters Windows-1252 has at 0x80-0x9F (0: unused).
const CP1252_HIGH: [char; 32] = [
    '€', '\0', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\0', 'Ž', '\0', '\0', '‘',
    '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\0', 'ž', 'Ÿ',
];

/// `c`'s Windows-1252 code above ASCII, if it has one.
fn cp1252(c: char) -> Option<u8> {
    match c {
        '\u{a0}'..='\u{ff}' => Some(c as u8),
        '\0' => None,
        _ => CP1252_HIGH
            .iter()
            .position(|&h| h == c)
            .map(|i| 0x80 + i as u8),
    }
}

/// Keypad usages (USB HID Usage Tables, keyboard page).
const KP_PLUS: u8 = 0x57;
const KP_1: u8 = 0x59;
const KP_0: u8 = 0x62;

const fn keypad(digit: u8) -> u8 {
    if digit == 0 { KP_0 } else { KP_1 + digit - 1 }
}

/// [`ascii_key`]'s shifted flag.
const SHIFT: u8 = 0x80;
const MOD_CTRL: u8 = 1;
const MOD_SHIFT: u8 = 1 << (k::LSHIFT - k::LCTRL);

/// Reports to wait where the host needs a moment: 10 ms, QMK's `UNICODE_TYPE_DELAY`.
///
/// The typer gives the reports of a wait a millisecond apart (`Typer::poll_paced`), whatever its pace for keys. It
/// was 80 when it gave one every 8 kHz scan.
pub const SETTLE: u16 = 10;
/// Reports of silence after a request to keymux, for it to type the character before what follows: 160 ms.
///
/// At a report of a wait a millisecond that is room for keymux's helper; kept from the 8 kHz days (when it was
/// 20 ms) on purpose: a character typed out of order is worse than a slow one.
pub const KEYMUX_PAUSE: u16 = 160;

/// What an interrupted sequence has left changed on the host, as bits of [`Op::Mark`].
pub mod open {
    /// Linux hex entry is waiting for digits: `Escape` cancels it.
    pub const HEX: u8 = 1;
    /// Caps Lock was switched off.
    pub const CAPS: u8 = 2;
    /// Num Lock was switched on.
    pub const NUM: u8 = 4;
}

/// One step of a sequence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// A report with these modifiers and this usage, then one without them.
    Tap {
        mods: u8,
        usage: u8,
    },
    Down(u8),
    Up(u8),
    /// A report with nothing down.
    Lift,
    /// Wait this many reports, holding what is held.
    Wait(u16),
    /// Ask keymux for this character.
    Keymux(char),
    /// From here on these [`open`] bits are set or clear. Always right before the tap that makes it so, so that both
    /// happen in one report: an interruption sees one or neither.
    Mark {
        bits: u8,
        set: bool,
    },
}

/// Ops the longest sequence needs.
pub const SEQ: usize = 24;

/// The ops of one character (or a backspace's, or the cleanup after an interruption).
#[derive(Clone, Copy)]
pub struct Seq {
    ops: [Op; SEQ],
    len: usize,
    at: usize,
}

impl Default for Seq {
    fn default() -> Self {
        Self::new()
    }
}

impl Seq {
    pub const fn new() -> Self {
        Self {
            ops: [Op::Lift; SEQ],
            len: 0,
            at: 0,
        }
    }

    pub const fn clear(&mut self) {
        self.len = 0;
        self.at = 0;
    }

    pub const fn done(&self) -> bool {
        self.at == self.len
    }

    /// The next op, taken.
    pub const fn take(&mut self) -> Option<Op> {
        if self.done() {
            return None;
        }
        self.at += 1;
        Some(self.ops[self.at - 1])
    }

    /// Put the op just taken back.
    pub const fn untake(&mut self) {
        self.at -= 1;
    }

    /// The next op is a wait.
    pub const fn next_is_wait(&self) -> bool {
        !self.done() && matches!(self.ops[self.at], Op::Wait(_))
    }

    /// Every sequence built here fits [`SEQ`] (tested for the longest), so nothing is ever cut in the middle.
    pub const fn push(&mut self, op: Op) {
        self.ops[self.len] = op;
        self.len += 1;
    }

    pub const fn tap(&mut self, mods: u8, usage: u8) {
        self.push(Op::Tap { mods, usage });
    }

    const fn ascii(&mut self, c: u8) {
        if let Some(u) = ascii_key(c) {
            let mods = if u & SHIFT != 0 { MOD_SHIFT } else { 0 };
            self.tap(mods, u & !SHIFT);
        }
    }

    const fn mark(&mut self, bits: u8, set: bool) {
        self.push(Op::Mark { bits, set });
    }

    /// `n` as at least `min` hex digits.
    fn hex(&mut self, n: u32, min: u32, mut digit: impl FnMut(&mut Self, u8)) {
        let digits = (32 - n.leading_zeros()).div_ceil(4).max(min);
        for i in (0..digits).rev() {
            digit(self, (n >> (4 * i) & 15) as u8);
        }
    }

    /// What undoes an interrupted sequence: everything up, hex entry cancelled, the locks back.
    pub const fn cleanup(&mut self, something_down: bool, bits: u8) {
        self.clear();
        if something_down {
            self.push(Op::Lift);
        }
        if bits & open::HEX != 0 {
            self.mark(open::HEX, false);
            self.tap(0, k::ESC);
        }
        if bits & open::CAPS != 0 {
            self.mark(open::CAPS, false);
            self.tap(0, k::CAPS_LOCK);
        }
        if bits & open::NUM != 0 {
            self.mark(open::NUM, false);
            self.tap(0, k::NUM_LOCK);
        }
    }
}

const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";

/// Appends the ops that carry out `plan` for `c`.
pub fn expand(c: char, plan: &Plan, seq: &mut Seq) {
    if plan.caps_off {
        seq.mark(open::CAPS, true);
        seq.tap(0, k::CAPS_LOCK);
    }
    if plan.num_on {
        seq.mark(open::NUM, true);
        seq.tap(0, k::NUM_LOCK);
    }
    match plan.output {
        Output::Key(key) => {
            let mods = if key & SHIFT != 0 { MOD_SHIFT } else { 0 };
            seq.tap(mods, key & !SHIFT);
        }
        Output::Keymux => {
            seq.push(Op::Keymux(c));
            seq.push(Op::Wait(KEYMUX_PAUSE));
        }
        Output::Spell(s) => s.bytes().for_each(|b| seq.ascii(b)),
        Output::Drop => {}
        Output::Enter(Method::Linux) => {
            seq.mark(open::HEX, true);
            seq.tap(MOD_CTRL | MOD_SHIFT, k::U);
            seq.push(Op::Wait(SETTLE));
            seq.hex(c.into(), 1, |s, d| s.ascii(HEX_DIGITS[usize::from(d)]));
            seq.mark(open::HEX, false);
            seq.tap(0, k::SPACE);
        }
        Output::Enter(Method::WindowsAnsi(code)) => {
            seq.push(Op::Down(k::LALT));
            seq.push(Op::Wait(SETTLE));
            for digit in [0, code / 100, code / 10 % 10, code % 10] {
                seq.tap(0, keypad(digit));
            }
            seq.push(Op::Up(k::LALT));
        }
        Output::Enter(Method::WindowsHex) => {
            seq.push(Op::Down(k::LALT));
            seq.push(Op::Wait(SETTLE));
            seq.tap(0, KP_PLUS);
            seq.hex(c.into(), 1, |s, d| match d {
                0..=9 => s.tap(0, keypad(d)),
                _ => s.tap(0, k::A + d - 10),
            });
            seq.push(Op::Up(k::LALT));
        }
        Output::Enter(Method::MacHex) => {
            seq.push(Op::Down(k::LALT));
            seq.push(Op::Wait(SETTLE));
            let mut units = [0u16; 2];
            for &unit in c.encode_utf16(&mut units).iter() {
                seq.hex(unit.into(), 4, |s, d| s.ascii(HEX_DIGITS[usize::from(d)]));
            }
            seq.push(Op::Up(k::LALT));
        }
    }
    // Restores, and a wait for the host to report its LEDs again before the next decision
    if plan.num_on {
        seq.mark(open::NUM, false);
        seq.tap(0, k::NUM_LOCK);
    }
    if plan.caps_off {
        seq.mark(open::CAPS, false);
        seq.tap(0, k::CAPS_LOCK);
    }
    if plan.num_on || plan.caps_off {
        seq.push(Op::Wait(SETTLE));
    }
}

/// The mode the user picked, and whether it still has to be written to flash.
#[derive(Clone, Copy, Debug, Default)]
pub struct Choice {
    mode: Mode,
    unsaved: bool,
}

impl Choice {
    pub const fn new() -> Self {
        Self {
            mode: Mode::Auto,
            unsaved: false,
        }
    }

    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// Pick the mode with this code; false for a code there is no mode for.
    pub fn set(&mut self, code: u8) -> bool {
        let Some(mode) = Mode::from_code(code) else {
            return false;
        };
        self.unsaved |= mode != self.mode;
        self.mode = mode;
        true
    }

    /// The stored byte, at boot. An unknown value (newer firmware) is `auto`.
    pub fn restore(&mut self, stored: u8) {
        self.mode = Mode::from_code(stored).unwrap_or_default();
        self.unsaved = false;
    }

    /// A steno command from the brain: `board:unicode:NAME`. True when it is one (whether or not NAME is known).
    pub fn command(&mut self, text: &str) -> bool {
        let Some(name) = text.strip_prefix("board:unicode:") else {
            return false;
        };
        if let Some(code) = unicode_mode::parse(name) {
            self.set(code);
        }
        true
    }

    /// The byte to write to flash, once after a change.
    pub const fn take_save(&mut self) -> Option<u8> {
        if self.unsaved {
            self.unsaved = false;
            Some(self.mode.code())
        } else {
            None
        }
    }
}

/// A verdict that has stood this long without another string request is final until the next bus reset.
pub const DETECT_SETTLED_MS: u32 = 2_000;

/// Guesses the host OS from the `wLength` of its string descriptor requests.
#[derive(Clone, Copy, Debug, Default)]
pub struct Detector {
    os: Os,
    count: u8,
    two: u8,
    four: u8,
    full: u8,
    /// This count has given a verdict
    decided: bool,
    last_ms: u32,
}

impl Detector {
    pub const fn new() -> Self {
        Self {
            os: Os::Unknown,
            count: 0,
            two: 0,
            four: 0,
            full: 0,
            decided: false,
            last_ms: 0,
        }
    }

    pub const fn os(&self) -> Os {
        self.os
    }

    const fn settled(&self, now_ms: u32) -> bool {
        self.decided && now_ms.wrapping_sub(self.last_ms) >= DETECT_SETTLED_MS
    }

    /// Every SETUP packet of the control endpoint goes here; only `GET_DESCRIPTOR(string)` counts.
    pub const fn setup(&mut self, packet: [u8; 8], now_ms: u32) {
        // bmRequestType device-to-host standard device, GET_DESCRIPTOR, descriptor type 3 (string)
        if packet[0] == 0x80 && packet[1] == 6 && packet[3] == 3 {
            self.string_request(u16::from_le_bytes([packet[6], packet[7]]), now_ms);
        }
    }

    pub const fn string_request(&mut self, length: u16, now_ms: u32) {
        // Later requests come from programs reading the strings, not from the OS enumerating
        if self.settled(now_ms) {
            return;
        }
        self.last_ms = now_ms;
        self.count = self.count.saturating_add(1);
        match length {
            2 => self.two = self.two.saturating_add(1),
            4 => self.four = self.four.saturating_add(1),
            0xFF => self.full = self.full.saturating_add(1),
            _ => {}
        }
        if let Some(os) = self.guess(length) {
            self.os = os;
            self.decided = true;
        }
    }

    const fn guess(&self, last: u16) -> Option<Os> {
        let Self {
            count,
            two,
            four,
            full,
            ..
        } = *self;
        if count < 3 {
            None
        } else if full >= 2 && four >= 1 {
            Some(Os::Windows)
        } else if full == count {
            Some(Os::Linux)
        } else if count >= 5 && last == 0xFF && two >= 2 {
            Some(Os::MacOs)
        } else if count == 4 && full == 0 && two == 2 && four == 0 {
            Some(Os::Ios)
        } else {
            // Consoles and headsets (QMK files them under Linux; none takes Ctrl+Shift+U) and anything new
            None
        }
    }

    /// A USB bus reset. After a finished enumeration it starts a new count (another computer behind a KVM, a reboot
    /// into another system); the old verdict stands until the new count gives one, since a host that only resets a
    /// device it knows (waking from sleep) asks for too few strings to tell. Resets during an enumeration change
    /// nothing.
    pub const fn bus_reset(&mut self, now_ms: u32) {
        if self.settled(now_ms) {
            let (os, last_ms) = (self.os, self.last_ms);
            *self = Self::new();
            self.os = os;
            self.last_ms = last_ms;
        }
    }
}
