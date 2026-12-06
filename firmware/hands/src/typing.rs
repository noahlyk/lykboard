//! Typing the brain's output as keyboard reports: backspaces, text as US QWERTY keycodes, key combinations.
//!
//! The host's layout is assumed to be US QWERTY (ARCHITECTURE.md 5.3). A character that has no key there goes as
//! the [`Unicode`] policy says: to keymux (a Unicode request, when the tag-team agreed it), as GTK/IBus's
//! `Ctrl+Shift+U` hex entry, as an ASCII spelling (`“` as `"`, `é` as `e`, `—` as `--`), or not at all.
//!
//! Everything is queued as steps; [`Typer::poll`] gives one keyboard report per call (the scan task calls it once a
//! scan, so a tap is two reports, 250 us at 8 kHz) but only once the last report it gave has been taken by the USB
//! side: the report the scan task hands over is a latest-value signal, and a host polling every millisecond would
//! never see the presses and releases written over in between. The same key twice in a row gets its release in
//! between.
//!
//! The brain counts the characters it asked to type; the screen gets what the typer spelled (`...` for `\u{2026}`,
//! nothing for a character with no spelling), so the typer remembers how many characters each one made
//! ([`HISTORY`] of them) and [`Typer::backspaces`] translates the brain's count.

use crate::combo;
use steno_common::hid::{NkroReport, key as k};

/// What to do with a character US QWERTY cannot type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unicode {
    /// Ask keymux to type it (the caller sends the request when [`Step::Unicode`] comes up).
    Keymux,
    /// `Ctrl+Shift+U`, the hex digits, `Space`: GTK and IBus applications only.
    CtrlShiftU,
    /// An ASCII spelling when there is one, else nothing.
    Ascii,
    /// Nothing.
    Drop,
}

/// The shifted flag of [`ascii_key`].
const SHIFT: u8 = 0x80;

/// A printable ASCII character (or `\n`, `\t`) as a US QWERTY usage, `SHIFT` set when it needs Shift.
pub const fn ascii_key(c: u8) -> Option<u8> {
    let u = match c {
        b'a'..=b'z' => k::A + (c - b'a'),
        b'A'..=b'Z' => SHIFT | (k::A + (c - b'A')),
        b'1'..=b'9' => k::N1 + (c - b'1'),
        b'0' => k::N1 + 9,
        b'\n' => k::ENTER,
        b'\t' => k::TAB,
        b' ' => k::SPACE,
        b'-' => k::MINUS,
        b'_' => SHIFT | k::MINUS,
        b'=' => k::EQUAL,
        b'+' => SHIFT | k::EQUAL,
        b'[' => k::LBRACKET,
        b'{' => SHIFT | k::LBRACKET,
        b']' => k::RBRACKET,
        b'}' => SHIFT | k::RBRACKET,
        b'\\' => k::BACKSLASH,
        b'|' => SHIFT | k::BACKSLASH,
        b';' => k::SEMICOLON,
        b':' => SHIFT | k::SEMICOLON,
        b'\'' => k::QUOTE,
        b'"' => SHIFT | k::QUOTE,
        b'`' => k::GRAVE,
        b'~' => SHIFT | k::GRAVE,
        b',' => k::COMMA,
        b'<' => SHIFT | k::COMMA,
        b'.' => k::DOT,
        b'>' => SHIFT | k::DOT,
        b'/' => k::SLASH,
        b'?' => SHIFT | k::SLASH,
        b'!' => SHIFT | k::N1,
        b'@' => SHIFT | (k::N1 + 1),
        b'#' => SHIFT | (k::N1 + 2),
        b'$' => SHIFT | (k::N1 + 3),
        b'%' => SHIFT | (k::N1 + 4),
        b'^' => SHIFT | (k::N1 + 5),
        b'&' => SHIFT | (k::N1 + 6),
        b'*' => SHIFT | (k::N1 + 7),
        b'(' => SHIFT | (k::N1 + 8),
        b')' => SHIFT | (k::N1 + 9),
        _ => return None,
    };
    Some(u)
}

/// An ASCII spelling of a character US QWERTY lacks, when there is a usual one.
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

/// One queued step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Press these modifiers (bits of the report's modifier byte) and this usage, then release both.
    Tap {
        mods: u8,
        usage: u8,
    },
    /// Hold a usage down (a key combination's `name(`) until its [`Step::Up`].
    Down(u8),
    Up(u8),
    /// A character for keymux to type (a Unicode request), by its index in the [`Typer::unicode`] ring. The typer
    /// pauses `UNICODE_PAUSE` reports after it, so keymux types it before what follows.
    Unicode(char),
}

/// Steps the queue holds: a long translation of a few hundred characters with some room to spare.
pub const QUEUE: usize = 1024;
/// Reports of silence after a Unicode request (8 kHz: 160 = 20 ms), for keymux to type it in order.
pub const UNICODE_PAUSE: u16 = 160;

/// Characters whose width on screen the typer remembers, for the brain's backspaces.
pub const HISTORY: usize = 256;
/// Scans a report may wait to be taken before the typer goes on without (the host is not polling: suspended,
/// unplugged): 2000 at 8 kHz is 250 ms.
pub const STALL_SCANS: u16 = 2000;

/// The queue was full: the text was cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Full;

/// Queued typing, one report at a time.
pub struct Typer {
    steps: [Step; QUEUE],
    head: usize,
    len: usize,
    /// Usages held by [`Step::Down`]
    held: NkroReport,
    /// The report last given
    last: NkroReport,
    /// Half-done tap: pressed, release next
    releasing: bool,
    /// Reports left to wait (after a Unicode request)
    pause: u16,
    /// A report was given and not yet seen taken (see [`Self::poll`])
    unconfirmed: bool,
    /// Scans it has waited
    waited: u16,
    /// How many characters on screen each of the last typed characters made, oldest first in a ring
    widths: [u8; HISTORY],
    w_head: usize,
    w_len: usize,
    pub unicode: Unicode,
}

impl Default for Typer {
    fn default() -> Self {
        Self::new(Unicode::Ascii)
    }
}

impl Typer {
    pub const fn new(unicode: Unicode) -> Self {
        Self {
            steps: [Step::Up(0); QUEUE],
            head: 0,
            len: 0,
            held: NkroReport([0; steno_common::hid::NKRO_REPORT_LEN]),
            last: NkroReport([0; steno_common::hid::NKRO_REPORT_LEN]),
            releasing: false,
            pause: 0,
            unconfirmed: false,
            waited: 0,
            widths: [1; HISTORY],
            w_head: 0,
            w_len: 0,
            unicode,
        }
    }

    /// Nothing queued and nothing held.
    pub fn idle(&self) -> bool {
        self.len == 0 && !self.releasing && self.held == NkroReport::default() && self.pause == 0
    }

    pub const fn queued(&self) -> usize {
        self.len
    }

    const fn push(&mut self, step: Step) -> Result<(), Full> {
        if self.len == QUEUE {
            return Err(Full);
        }
        self.steps[(self.head + self.len) % QUEUE] = step;
        self.len += 1;
        Ok(())
    }

    /// Remember that the character just typed made `width` characters on screen.
    const fn remember(&mut self, width: u8) {
        if self.w_len == HISTORY {
            self.w_head = (self.w_head + 1) % HISTORY;
            self.w_len -= 1;
        }
        self.widths[(self.w_head + self.w_len) % HISTORY] = width;
        self.w_len += 1;
    }

    /// The width of the character typed last, forgotten (1 when it is not remembered).
    const fn forget(&mut self) -> u8 {
        if self.w_len == 0 {
            return 1;
        }
        self.w_len -= 1;
        self.widths[(self.w_head + self.w_len) % HISTORY]
    }

    /// Queue backspaces for the last `n` characters the brain asked to type: one per character on screen, which is
    /// not `n` when a character was spelled out (`...`) or had no spelling (nothing). A character the typer does
    /// not remember counts as one.
    pub fn backspaces(&mut self, n: usize) -> Result<(), Full> {
        for _ in 0..n {
            for _ in 0..self.forget() {
                self.push(Step::Tap {
                    mods: 0,
                    usage: k::BACKSPACE,
                })?;
            }
        }
        Ok(())
    }

    fn ascii(&mut self, c: u8) -> Result<bool, Full> {
        let Some(u) = ascii_key(c) else {
            return Ok(false);
        };
        let mods = if u & SHIFT != 0 {
            1 << (k::LSHIFT - k::LCTRL)
        } else {
            0
        };
        self.push(Step::Tap {
            mods,
            usage: u & !SHIFT,
        })?;
        Ok(true)
    }

    /// Queue `text`. Characters US QWERTY lacks go as [`Self::unicode`] says.
    pub fn text(&mut self, text: &str) -> Result<(), Full> {
        for c in text.chars() {
            if c.is_ascii() && self.ascii(c as u8)? {
                self.remember(1);
                continue;
            }
            let mut width = 0;
            match self.unicode {
                Unicode::Keymux => {
                    self.push(Step::Unicode(c))?;
                    width = 1;
                }
                Unicode::CtrlShiftU => {
                    // Modifier bits: Left Ctrl is bit 0, Left Shift bit 1
                    let ctrl_shift = 1 | (1 << (k::LSHIFT - k::LCTRL));
                    self.push(Step::Tap {
                        mods: ctrl_shift,
                        usage: k::U,
                    })?;
                    let mut digits = [0u8; 8];
                    let mut n = c as u32;
                    let mut len = 0;
                    loop {
                        digits[len] = b"0123456789abcdef"[(n & 15) as usize];
                        len += 1;
                        n >>= 4;
                        if n == 0 {
                            break;
                        }
                    }
                    for &d in digits[..len].iter().rev() {
                        self.ascii(d)?;
                    }
                    self.push(Step::Tap {
                        mods: 0,
                        usage: k::SPACE,
                    })?;
                    // The application turns the hex digits into the one character
                    width = 1;
                }
                Unicode::Ascii => {
                    if let Some(spelled) = ascii_spelling(c) {
                        for b in spelled.bytes() {
                            if self.ascii(b)? {
                                width += 1;
                            }
                        }
                    }
                }
                Unicode::Drop => {}
            }
            self.remember(width);
        }
        Ok(())
    }

    /// Queue a key combination in Plover's language (`Control_L(BackSpace)`, `Return`, `super(l)`). False (and
    /// nothing queued) when a key name is not known.
    pub fn combo(&mut self, text: &str) -> Result<bool, Full> {
        let mut events = [(0u8, false); combo::MAX_EVENTS];
        let Some(n) = combo::parse(text, &mut events) else {
            return Ok(false);
        };
        if QUEUE - self.len < n {
            return Err(Full);
        }
        for &(usage, down) in &events[..n] {
            self.push(if down {
                Step::Down(usage)
            } else {
                Step::Up(usage)
            })?;
        }
        Ok(true)
    }

    /// The next keyboard report, and the character to send keymux when a Unicode request comes up. `None` when
    /// nothing changes (idle). The same as [`Self::poll`] with the last report always taken.
    pub fn next_report(&mut self) -> Option<(NkroReport, Option<char>)> {
        self.poll(true)
    }

    /// Like [`Self::next_report`], for a caller whose reports go through a latest-value signal: `delivered` says
    /// the last report this gave has been taken. While it has not, the same report is given again (so the caller's
    /// keyboard report stays the typer's and nothing is written over) and the queue does not move. After
    /// [`STALL_SCANS`] without it the typer goes on regardless (a host that is not polling).
    pub fn poll(&mut self, delivered: bool) -> Option<(NkroReport, Option<char>)> {
        if delivered {
            self.unconfirmed = false;
        }
        if self.unconfirmed && self.pause == 0 {
            if self.waited < STALL_SCANS {
                self.waited += 1;
                return Some((self.last, None));
            }
            self.unconfirmed = false;
        }
        self.waited = 0;
        let report = self.advance();
        self.unconfirmed = report.is_some();
        report
    }

    fn advance(&mut self) -> Option<(NkroReport, Option<char>)> {
        if self.pause > 0 {
            self.pause -= 1;
            return None;
        }
        if self.releasing {
            self.releasing = false;
            self.last = self.held;
            return Some((self.held, None));
        }
        if self.len == 0 {
            return None;
        }
        let step = self.steps[self.head];
        self.head = (self.head + 1) % QUEUE;
        self.len -= 1;
        let mut r = self.held;
        match step {
            Step::Tap { mods, usage } => {
                // The same key still down from the last report: let it up first
                if self.last.contains(usage) && !self.held.contains(usage) {
                    self.head = (self.head + QUEUE - 1) % QUEUE;
                    self.len += 1;
                    self.last = self.held;
                    return Some((self.held, None));
                }
                r.0[0] |= mods;
                r.set(usage);
                self.releasing = true;
            }
            Step::Down(usage) => {
                self.held.set(usage);
                r = self.held;
            }
            Step::Up(usage) => {
                clear(&mut self.held, usage);
                r = self.held;
            }
            Step::Unicode(c) => {
                self.pause = UNICODE_PAUSE;
                return Some((self.held, Some(c)));
            }
        }
        self.last = r;
        Some((r, None))
    }

    /// Drop everything queued and let every held key up.
    pub const fn clear(&mut self) {
        self.len = 0;
        self.releasing = false;
        self.pause = 0;
        self.unconfirmed = false;
        // What was queued is not on screen: what is, is not known any more
        self.w_len = 0;
        self.held = NkroReport([0; steno_common::hid::NKRO_REPORT_LEN]);
    }
}

const fn clear(r: &mut NkroReport, usage: u8) {
    if k::is_modifier(usage) {
        r.0[0] &= !(1 << (usage - k::LCTRL));
    } else if usage <= steno_common::hid::NKRO_MAX_USAGE {
        r.0[1 + (usage as usize >> 3)] &= !(1 << (usage & 7));
    }
}
