//! `typetest`: characters lost between the board's typer and the screen, counted layer by layer.
//!
//! The board types a fixed text (`steno_protocol::tagteam::TYPE_TEST_TEXT`) through its real typer when asked
//! (tag-team 0x93), and this tool counts what arrived at every layer on the way to the screen:
//!
//! - **board**: its keyboard-report counters (handed over by the scan task, written to the USB endpoint, write
//!   errors, written over, taken by the radio task). They add up when nothing was lost on the board.
//! - **usb**: the keyboard interface's hidraw node, every report as the kernel's HID layer got it.
//! - **kernel**: the keyboard's evdev node, read without a grab (what the compositor or a remapper reads). Needs
//!   read access to `/dev/input/event*` (`sudo`, or the `input` group); left out without it.
//! - **terminal**: this tool's own standard input in raw mode: what the compositor and the terminal passed on.
//!
//! `typetest watch` types nothing: it reads the usb and kernel layers while the board types on its own (a held
//! stroke) and counts what cannot happen in a healthy stream (the same report twice, a key replaced by another with
//! no release between). It works with any firmware. Only counts are printed, never what was typed.

use crate::brain::Wire;
use std::fmt::Write as _;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};
use steno_common::hid::{NKRO_REPORT_LEN, NkroReport, key as k};
use steno_common::usb_ids;
use steno_hands::typing::ascii_key;
use steno_protocol::tagteam::{REPORT_LEN, TYPE_TEST_TEXT, TypeTest, status};

pub const USAGE: &str = "typetest (characters lost between the board's typer and the screen):
  typetest [--count N] [--yes]   THE BOARD TYPES a fixed test text N times (20; 1 to 200) into the focused window.
                               Run it in a scratch terminal and keep that terminal focused: this tool reads the
                               text itself (nothing is run or sent) and counts what each layer got: the board's
                               report counters, usb (hidraw), kernel (evdev, needs sudo or the input group),
                               terminal. Asks before it starts unless --yes. Exit code 1 when a layer lost something
  typetest --elsewhere [--delay S]   the same, typed into another window (an editor, a chat box you will clear):
                               S seconds (5) to focus it; the terminal layer is left out, count that window yourself
  typetest watch [--seconds S]   types nothing: counts the reports and key events of what the board types on its own
                               for S seconds (30) and what a lost report leaves behind; any firmware
  typetest counters            the board's keyboard-report counters";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Type {
        count: usize,
        yes: bool,
        /// Typed into another window, after this many seconds
        elsewhere: Option<u64>,
    },
    Watch {
        seconds: u64,
    },
    Counters,
}

pub fn parse(args: &[String]) -> Result<Cmd, String> {
    let number = |it: &mut std::slice::Iter<'_, String>, what: &str, max: u64| {
        it.next()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&v| (1..=max).contains(&v))
            .ok_or_else(|| format!("{what} needs a number from 1 to {max}"))
    };
    match args.first().map(String::as_str) {
        Some("counters") if args.len() == 1 => return Ok(Cmd::Counters),
        Some("watch") => {
            let mut seconds = 30;
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--seconds" => seconds = number(&mut it, "--seconds", 3600)?,
                    other => return Err(format!("typetest watch: unknown option {other}")),
                }
            }
            return Ok(Cmd::Watch { seconds });
        }
        _ => {}
    }
    let (mut count, mut yes, mut elsewhere, mut delay) = (20, false, false, 5);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--count" => count = number(&mut it, "--count", 200)? as usize,
            "--yes" => yes = true,
            "--elsewhere" => elsewhere = true,
            "--delay" => delay = number(&mut it, "--delay", 60)?,
            other => return Err(format!("typetest: unknown option {other}")),
        }
    }
    Ok(Cmd::Type {
        count,
        yes,
        elsewhere: elsewhere.then_some(delay),
    })
}

/// The character a keyboard usage types on a US QWERTY host, with Shift or not.
fn usage_char(usage: u8, shift: bool) -> Option<char> {
    (0u8..128)
        .find(|&c| ascii_key(c).is_some_and(|x| x & 0x7F == usage && (x & 0x80 != 0) == shift))
        .map(char::from)
}

/// What the keyboard interface's reports type, and what a lost report leaves behind in them.
#[derive(Debug, Default)]
pub struct UsbLayer {
    last: Option<NkroReport>,
    pub text: String,
    pub reports: usize,
    pub presses: usize,
    /// The same report twice in a row. The board sends a report only when it changed: the one between them (a
    /// press, or the release between two presses of one key) never came
    pub same_twice: usize,
    /// One key replaced by another in one report: the release between them never came (or two keys changed within
    /// one scan, which a hand can do and the typer never does)
    pub no_release: usize,
}

impl UsbLayer {
    pub fn report(&mut self, bytes: &[u8]) {
        let Some(bytes) = bytes.get(..NKRO_REPORT_LEN) else {
            return;
        };
        let mut r = NkroReport::default();
        r.0.copy_from_slice(bytes);
        self.reports += 1;
        let keys =
            |r: &NkroReport| -> Vec<u8> { r.usages().filter(|&u| !k::is_modifier(u)).collect() };
        let last = self.last.unwrap_or_default();
        if self.last == Some(r) {
            self.same_twice += 1;
        }
        let (was, now) = (keys(&last), keys(&r));
        if was.len() == 1 && now.len() == 1 && was != now {
            self.no_release += 1;
        }
        let shift = r.contains(k::LSHIFT) || r.contains(k::RSHIFT);
        for u in now.into_iter().filter(|&u| !last.contains(u)) {
            self.presses += 1;
            self.text.push(usage_char(u, shift).unwrap_or('\u{fffd}'));
        }
        self.last = Some(r);
    }
}

/// The character a Linux key code types on a US QWERTY layout.
fn evdev_char(code: u16, shift: bool) -> Option<char> {
    const ROWS: [(u16, &str, &str); 4] = [
        (2, "1234567890-=", "!@#$%^&*()_+"),
        (16, "qwertyuiop[]", "QWERTYUIOP{}"),
        (30, "asdfghjkl;'`", "ASDFGHJKL:\"~"),
        (44, "zxcvbnm,./", "ZXCVBNM<>?"),
    ];
    match code {
        57 => return Some(' '),
        28 => return Some('\n'),
        15 => return Some('\t'),
        43 => return Some(if shift { '|' } else { '\\' }),
        _ => {}
    }
    ROWS.iter().find_map(|&(first, plain, shifted)| {
        let i = usize::from(code.checked_sub(first)?);
        (if shift { shifted } else { plain }).chars().nth(i)
    })
}

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const SYN_DROPPED: u16 = 3;
const KEY_LEFTSHIFT: u16 = 42;
const KEY_RIGHTSHIFT: u16 = 54;

/// What the keyboard's input events type.
#[derive(Debug, Default)]
pub struct KernelLayer {
    shift: u8,
    pub text: String,
    pub events: usize,
    pub presses: usize,
    /// The kernel threw this reader's queue away (this tool read too slowly: its count is short, nobody else's)
    pub dropped: usize,
}

impl KernelLayer {
    pub fn event(&mut self, kind: u16, code: u16, value: i32) {
        self.events += 1;
        if kind == EV_SYN && code == SYN_DROPPED {
            self.dropped += 1;
        }
        if kind != EV_KEY || value == 2 {
            return;
        }
        let bit = match code {
            KEY_LEFTSHIFT => 1,
            KEY_RIGHTSHIFT => 2,
            _ => 0,
        };
        if bit != 0 {
            self.shift = if value == 1 {
                self.shift | bit
            } else {
                self.shift & !bit
            };
        } else if value == 1 {
            self.presses += 1;
            self.text
                .push(evdev_char(code, self.shift != 0).unwrap_or('\u{fffd}'));
        }
    }
}

/// The length of the longest common subsequence: what of `a` is in `b`, in order.
fn common(a: &[char], b: &[char]) -> usize {
    let mut row = vec![0usize; b.len() + 1];
    for &x in a {
        let mut diagonal = 0;
        for (j, &y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if x == y {
                diagonal + 1
            } else {
                above.max(row[j])
            };
            diagonal = above;
        }
    }
    row[b.len()]
}

/// What a layer got of the text typed `count` times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tally {
    /// Repeats that arrived whole
    pub whole: usize,
    /// Characters of the text that never arrived, and characters that are not the text's
    pub lost: usize,
    pub extra: usize,
}

impl Tally {
    pub fn of(text: &str, count: usize, got: &str) -> Self {
        let want: Vec<char> = text.repeat(count).chars().collect();
        let got_chars: Vec<char> = got.chars().collect();
        let kept = common(&want, &got_chars);
        Self {
            whole: got.matches(text).count().min(count),
            lost: want.len() - kept,
            extra: got_chars.len() - kept,
        }
    }

    pub const fn clean(&self, count: usize) -> bool {
        self.whole == count && self.lost == 0 && self.extra == 0
    }
}

/// Where the board's keyboard interface (interface 0) is: its hidraw node and its evdev node.
fn keyboard_nodes() -> (Option<PathBuf>, Option<PathBuf>) {
    let id = format!("0003:{:04X}:{:04X}.", usb_ids::VID, usb_ids::PID_APP);
    let ours = |sys: &Path| {
        std::fs::canonicalize(sys.join("device"))
            .ok()
            .and_then(|p| p.to_str().map(str::to_owned))
            .is_some_and(|p| p.contains(":1.0/") && p.contains(&id))
    };
    let find = |class: &str, prefix: &str, dev: &str, also: &dyn Fn(&Path) -> bool| {
        let mut names: Vec<String> = std::fs::read_dir(class)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| ours(&e.path()) && also(&e.path()))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.starts_with(prefix))
            .collect();
        names.sort();
        names.first().map(|n| Path::new(dev).join(n))
    };
    // The node with the letter keys (KEY_A is bit 30 of the lowest word of its key capabilities)
    let has_letters = |sys: &Path| {
        std::fs::read_to_string(sys.join("device/capabilities/key"))
            .ok()
            .and_then(|caps| {
                let low = caps.split_whitespace().last()?;
                u64::from_str_radix(low, 16).ok()
            })
            .is_some_and(|low| low & (1 << 30) != 0)
    };
    (
        find("/sys/class/hidraw", "hidraw", "/dev", &|_| true),
        find("/sys/class/input", "event", "/dev/input", &has_letters),
    )
}

enum Seen {
    Usb(Vec<u8>),
    Kernel(u16, u16, i32),
    Terminal(Vec<u8>),
}

/// Reads `file` in a thread of its own, `chunk` bytes at a time, until it fails or the tool ends.
fn reader(mut file: File, chunk: usize, tx: Sender<Seen>, make: fn(&[u8], &Sender<Seen>)) {
    std::thread::spawn(move || {
        let mut buf = vec![0u8; chunk];
        while let Ok(n) = file.read(&mut buf) {
            if n == 0 {
                break;
            }
            make(&buf[..n], &tx);
        }
    });
}

/// `struct input_event` on a 64-bit kernel: two 8-byte times, type, code, value.
const INPUT_EVENT: usize = 24;

fn kernel_events(bytes: &[u8], tx: &Sender<Seen>) {
    for e in bytes.as_chunks::<INPUT_EVENT>().0 {
        let kind = u16::from_ne_bytes([e[16], e[17]]);
        let code = u16::from_ne_bytes([e[18], e[19]]);
        let value = i32::from_ne_bytes([e[20], e[21], e[22], e[23]]);
        let _ = tx.send(Seen::Kernel(kind, code, value));
    }
}

/// The layers this run can read, each in its own thread.
struct Capture {
    rx: Receiver<Seen>,
    usb: Option<(PathBuf, UsbLayer)>,
    kernel: Option<(PathBuf, KernelLayer)>,
    terminal: Option<String>,
    notes: Vec<String>,
    last_seen: Instant,
}

impl Capture {
    fn start(terminal: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let (hidraw, event) = keyboard_nodes();
        let mut notes = Vec::new();
        let mut open = |path: Option<PathBuf>, what: &str, hint: &str| {
            let Some(path) = path else {
                notes.push(format!("{what}: the board's keyboard node was not found"));
                return None;
            };
            match File::open(&path) {
                Ok(f) => Some((path, f)),
                Err(e) => {
                    notes.push(format!("{what}: {}: {e}{hint}", path.display()));
                    None
                }
            }
        };
        let usb = open(hidraw, "usb", "").map(|(path, f)| {
            reader(f, 64, tx.clone(), |b, tx| {
                let _ = tx.send(Seen::Usb(b.to_vec()));
            });
            (path, UsbLayer::default())
        });
        let kernel =
            open(event, "kernel", " (run with sudo, or join the input group)").map(|(path, f)| {
                reader(f, INPUT_EVENT * 64, tx.clone(), kernel_events);
                (path, KernelLayer::default())
            });
        if terminal {
            // SAFETY: descriptor 0 is this process's standard input for its whole life; the thread only reads it
            let stdin = unsafe { <File as std::os::fd::FromRawFd>::from_raw_fd(0) };
            reader(stdin, 4096, tx, |b, tx| {
                let _ = tx.send(Seen::Terminal(b.to_vec()));
            });
        }
        Self {
            rx,
            usb,
            kernel,
            terminal: terminal.then(String::new),
            notes,
            last_seen: Instant::now(),
        }
    }

    /// Take in what arrived, waiting up to `wait` for the first of it.
    fn pump(&mut self, wait: Duration) {
        let mut next = self.rx.recv_timeout(wait).ok();
        while let Some(seen) = next {
            self.last_seen = Instant::now();
            match seen {
                Seen::Usb(bytes) => {
                    if let Some((_, l)) = &mut self.usb {
                        l.report(&bytes);
                    }
                }
                Seen::Kernel(kind, code, value) => {
                    if let Some((_, l)) = &mut self.kernel {
                        l.event(kind, code, value);
                    }
                }
                Seen::Terminal(bytes) => {
                    if let Some(t) = &mut self.terminal {
                        t.push_str(&String::from_utf8_lossy(&bytes));
                    }
                }
            }
            next = self.rx.try_recv().ok();
        }
    }

    /// Pump until nothing has arrived for `quiet` (at most `limit`).
    fn settle(&mut self, quiet: Duration, limit: Duration) {
        let end = Instant::now() + limit;
        self.last_seen = Instant::now();
        while self.last_seen.elapsed() < quiet && Instant::now() < end {
            self.pump(Duration::from_millis(20));
        }
    }

    /// Forget what was read so far.
    fn clear(&mut self) {
        if let Some((_, l)) = &mut self.usb {
            *l = UsbLayer::default();
        }
        if let Some((_, l)) = &mut self.kernel {
            *l = KernelLayer::default();
        }
        if let Some(t) = &mut self.terminal {
            t.clear();
        }
    }
}

/// The terminal without echo and line editing while the board types into it; as it was when dropped.
struct RawTerminal(libc::termios);

impl RawTerminal {
    fn enter() -> Option<Self> {
        // SAFETY: plain calls on descriptor 0 with a zeroed struct the first one fills
        unsafe {
            if libc::isatty(0) == 0 {
                return None;
            }
            let mut saved: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &raw mut saved) != 0 {
                return None;
            }
            let mut raw = saved;
            // Ctrl-C still interrupts (ISIG stays)
            raw.c_lflag &= !(libc::ICANON | libc::ECHO);
            raw.c_iflag &= !(libc::ICRNL | libc::IXON);
            raw.c_cc[libc::VMIN] = 1;
            raw.c_cc[libc::VTIME] = 0;
            (libc::tcsetattr(0, libc::TCSANOW, &raw const raw) == 0).then_some(Self(saved))
        }
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        // SAFETY: the settings read in `enter`, put back; what was typed and not read is thrown away
        unsafe {
            libc::tcflush(0, libc::TCIFLUSH);
            libc::tcsetattr(0, libc::TCSANOW, &raw const self.0);
        }
    }
}

fn ask(w: &dyn Wire, type_it: bool) -> Result<(u8, TypeTest), String> {
    let a: [u8; REPORT_LEN] = w
        .exchange(&TypeTest::request(type_it), Duration::from_secs(2))
        .map_err(|e| {
            format!("{e} (a firmware without the type test? `typetest watch` needs none)")
        })?;
    if a[1] == status::UNKNOWN_COMMAND {
        return Err(
            "this firmware has no type test (flash a newer one); `typetest watch` needs none"
                .into(),
        );
    }
    TypeTest::decode(&a)
        .map(|t| (a[1], t))
        .ok_or_else(|| "bad answer".into())
}

fn counters_text(t: &TypeTest) -> String {
    format!(
        "keyboard reports: {} handed over, {} written to USB, {} write errors, {} written over, {} taken by the \
         radio task; {} unaccounted for{}",
        t.given,
        t.sent,
        t.write_errors,
        t.overwritten,
        t.radio,
        t.unaccounted(),
        if t.busy {
            " (the typer is busy: one may be on its way)"
        } else {
            ""
        }
    )
}

/// The board's part of the report: what its counters gained over the run, and whether that is a loss.
fn board_line(before: &TypeTest, after: &TypeTest) -> (String, bool) {
    let d = |f: fn(&TypeTest) -> u32| f(after).wrapping_sub(f(before));
    let lost = after.unaccounted().wrapping_sub(before.unaccounted());
    let bad =
        lost != 0 || d(|t| t.write_errors) != 0 || d(|t| t.overwritten) != 0 || d(|t| t.radio) != 0;
    (
        format!(
            "board     {} reports handed over, {} written to USB, {} write errors, {} written over, {} taken by \
             the radio task, {} lost",
            d(|t| t.given),
            d(|t| t.sent),
            d(|t| t.write_errors),
            d(|t| t.overwritten),
            d(|t| t.radio),
            lost
        ),
        bad,
    )
}

fn layer_line(name: &str, node: &str, t: &Tally, count: usize, extra: &str) -> String {
    format!(
        "{name:<9} {}/{count} repeats whole, {} characters lost, {} extra{extra}  ({node})",
        t.whole, t.lost, t.extra
    )
}

fn type_it(
    w: &dyn Wire,
    count: usize,
    yes: bool,
    elsewhere: Option<u64>,
) -> Result<String, String> {
    let (_, before) = ask(w, false)?;
    let here = elsewhere.is_none();
    println!(
        "THE BOARD WILL TYPE this text {count} times into whatever window has the keyboard focus:\n  \
         \"{TYPE_TEST_TEXT}\"\nIt has no Enter in it, but an editor or a chat box will take it as typed."
    );
    if let Some(delay) = elsewhere {
        println!(
            "After the start, focus the window to test: typing begins {delay} s later. Ctrl-C here stops it."
        );
    } else {
        println!(
            "Keep THIS terminal focused and type nothing until it is done: this tool reads the text itself (nothing \
             is run)."
        );
        // SAFETY: a plain query on descriptor 0
        if unsafe { libc::isatty(0) } == 0 {
            return Err(
                "standard input is not a terminal: run it in one, or use --elsewhere".into(),
            );
        }
    }
    if !yes && !crate::confirm("Start?") {
        return Err("not started".into());
    }
    let caught = crate::interrupt::catch();
    if let Some(delay) = elsewhere {
        let end = Instant::now() + Duration::from_secs(delay);
        while Instant::now() < end {
            if crate::interrupt::hit() {
                return Err("stopped before anything was typed".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let raw = here.then(RawTerminal::enter).flatten();
    if here && raw.is_none() {
        return Err("cannot switch the terminal's echo off".into());
    }
    let mut cap = Capture::start(here);
    // What was typed before the first repeat is not the test's
    cap.settle(Duration::from_millis(150), Duration::from_secs(1));
    cap.clear();
    let started = Instant::now();
    let mut typed = 0;
    let mut stopped = false;
    'repeats: while typed < count {
        // The board takes the next one once the last is typed
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if crate::interrupt::hit() {
                stopped = true;
                break 'repeats;
            }
            match ask(w, true)? {
                (status::OK, _) => break,
                (status::BUSY, _) if Instant::now() < deadline => {
                    cap.pump(Duration::from_millis(5));
                }
                (status::BUSY, _) => {
                    return Err(
                        "the board's typer stayed busy for 10 s (suspended, dry mode or calibrating?)"
                            .into(),
                    );
                }
                (other, _) => return Err(format!("the board refused: status {other}")),
            }
        }
        typed += 1;
        cap.pump(Duration::from_millis(1));
    }
    // The last one out of the typer, then through every layer
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut after = ask(w, false)?.1;
    while after.busy && Instant::now() < deadline {
        cap.pump(Duration::from_millis(10));
        after = ask(w, false)?.1;
    }
    let took = started.elapsed();
    cap.settle(Duration::from_millis(300), Duration::from_secs(3));
    drop(raw);
    drop(caught);

    let mut out = String::new();
    let mut bad = stopped;
    let _ = writeln!(
        out,
        "\n{typed} repeats of {} characters in {:.2} s ({:.0} characters a second){}",
        TYPE_TEST_TEXT.len(),
        took.as_secs_f32(),
        (typed * TYPE_TEST_TEXT.len()) as f32 / took.as_secs_f32().max(0.001),
        if stopped { ", stopped by Ctrl-C" } else { "" }
    );
    let (line, board_bad) = board_line(&before, &after);
    bad |= board_bad;
    let _ = writeln!(out, "{line}");
    if let Some((path, l)) = &cap.usb {
        let t = Tally::of(TYPE_TEST_TEXT, typed, &l.text);
        bad |= !t.clean(typed) || l.same_twice != 0 || l.no_release != 0;
        let extra = format!(
            "; {} reports, {} the same twice, {} with no release between two keys",
            l.reports, l.same_twice, l.no_release
        );
        let _ = writeln!(
            out,
            "{}",
            layer_line("usb", &path.display().to_string(), &t, typed, &extra)
        );
    }
    if let Some((path, l)) = &cap.kernel {
        let t = Tally::of(TYPE_TEST_TEXT, typed, &l.text);
        bad |= !t.clean(typed);
        let extra = if l.dropped > 0 {
            format!(
                "; this tool's own queue overflowed {} times: its count is short",
                l.dropped
            )
        } else {
            format!("; {} events", l.events)
        };
        let _ = writeln!(
            out,
            "{}",
            layer_line("kernel", &path.display().to_string(), &t, typed, &extra)
        );
    }
    if let Some(text) = &cap.terminal {
        let t = Tally::of(TYPE_TEST_TEXT, typed, text);
        bad |= !t.clean(typed);
        let _ = writeln!(
            out,
            "{}",
            layer_line("terminal", "this window", &t, typed, "")
        );
    } else {
        let _ = writeln!(
            out,
            "terminal  not read: count the {typed} repeats in the window they went to"
        );
    }
    for note in &cap.notes {
        let _ = writeln!(out, "not read  {note}");
    }
    let _ = writeln!(
        out,
        "{}",
        if bad {
            "LOST: the first layer above that is short is where it went."
        } else {
            "Nothing lost in the layers read."
        }
    );
    if bad { Err(out) } else { Ok(out) }
}

fn watch(seconds: u64) -> Result<String, String> {
    let mut cap = Capture::start(false);
    if cap.usb.is_none() && cap.kernel.is_none() {
        return Err(cap.notes.join("\n"));
    }
    println!(
        "Counting what the board types for {seconds} s (hold a stroke with a long word); nothing typed is shown."
    );
    let caught = crate::interrupt::catch();
    let end = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < end && !crate::interrupt::hit() {
        cap.pump(Duration::from_millis(50));
    }
    drop(caught);
    let mut out = String::new();
    let mut bad = false;
    if let Some((path, l)) = &cap.usb {
        bad |= l.same_twice != 0;
        let _ = writeln!(
            out,
            "usb       {} reports, {} key presses; {} times the same report twice (a press, or the release between \
             two presses of one key, never came), {} times one key replaced by another with no release (a release \
             never came, or two keys changed in one scan by hand)  ({})",
            l.reports,
            l.presses,
            l.same_twice,
            l.no_release,
            path.display()
        );
    }
    if let Some((path, l)) = &cap.kernel {
        let _ = writeln!(
            out,
            "kernel    {} events, {} key presses{}  ({})",
            l.events,
            l.presses,
            if l.dropped > 0 {
                format!(", this tool's own queue overflowed {} times", l.dropped)
            } else {
                String::new()
            },
            path.display()
        );
        if let Some((_, u)) = &cap.usb
            && l.dropped == 0
            && u.presses != l.presses
        {
            bad = true;
            let _ = writeln!(
                out,
                "          the kernel made {} key presses of the {} in the reports",
                l.presses, u.presses
            );
        }
    }
    for note in &cap.notes {
        let _ = writeln!(out, "not read  {note}");
    }
    let _ = writeln!(
        out,
        "{}",
        if bad {
            "LOST on the way: see the counts above."
        } else {
            "Every report that came was whole and in order (what the screen got is not seen from here)."
        }
    );
    if bad { Err(out) } else { Ok(out) }
}

/// `typetest watch` opens no vendor interface: it only reads. `None` for the commands that need the board.
pub fn run_watch(cmd: &Cmd) -> Option<Result<String, String>> {
    match *cmd {
        Cmd::Watch { seconds } => Some(watch(seconds)),
        _ => None,
    }
}

pub fn run(w: &dyn Wire, cmd: &Cmd) -> Result<String, String> {
    match *cmd {
        Cmd::Counters => Ok(format!("{}\n", counters_text(&ask(w, false)?.1))),
        Cmd::Type {
            count,
            yes,
            elsewhere,
        } => type_it(w, count, yes, elsewhere),
        Cmd::Watch { seconds } => watch(seconds),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use steno_hands::typing::Typer;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn the_command_line() {
        assert_eq!(
            parse(&[]),
            Ok(Cmd::Type {
                count: 20,
                yes: false,
                elsewhere: None
            })
        );
        assert_eq!(
            parse(&args("--count 50 --yes")),
            Ok(Cmd::Type {
                count: 50,
                yes: true,
                elsewhere: None
            })
        );
        assert_eq!(
            parse(&args("--elsewhere --delay 8")),
            Ok(Cmd::Type {
                count: 20,
                yes: false,
                elsewhere: Some(8)
            })
        );
        assert_eq!(
            parse(&args("watch --seconds 60")),
            Ok(Cmd::Watch { seconds: 60 })
        );
        assert_eq!(parse(&args("watch")), Ok(Cmd::Watch { seconds: 30 }));
        assert_eq!(parse(&args("counters")), Ok(Cmd::Counters));
        assert!(parse(&args("--count 0")).is_err());
        assert!(parse(&args("--count 201")).is_err());
        assert!(parse(&args("--now")).is_err());
    }

    /// The typer's own reports for `text`, as the keyboard interface sends them.
    fn reports(text: &str) -> Vec<NkroReport> {
        let mut t = Typer::new();
        t.text(text).unwrap();
        let mut out: Vec<NkroReport> = Vec::new();
        while let Some((r, _)) = t.next_report() {
            if out.last() != Some(&r) {
                out.push(r);
            }
        }
        out
    }

    fn without(all: &[NkroReport], skip: usize) -> UsbLayer {
        let mut l = UsbLayer::default();
        for (i, r) in all.iter().enumerate() {
            if i != skip {
                l.report(&r.0);
            }
        }
        l
    }

    #[test]
    fn the_usb_layer_reads_the_typers_reports_as_the_text() {
        let mut l = UsbLayer::default();
        for r in reports(&TYPE_TEST_TEXT.repeat(3)) {
            l.report(&r.0);
        }
        assert_eq!(l.text, TYPE_TEST_TEXT.repeat(3));
        assert_eq!((l.same_twice, l.no_release), (0, 0));
        assert_eq!(l.presses, TYPE_TEST_TEXT.len() * 3);
        assert!(Tally::of(TYPE_TEST_TEXT, 3, &l.text).clean(3));
    }

    #[test]
    fn a_report_that_never_came_shows_in_the_usb_layer() {
        let all = reports("off again");
        // The press of the second f: the host gets the release before it and the release after it
        let press = all
            .iter()
            .enumerate()
            .filter(|(_, r)| r.contains(k::F))
            .nth(1)
            .unwrap()
            .0;
        let l = without(&all, press);
        assert_eq!(l.text, "of again");
        assert_eq!((l.same_twice, l.no_release), (1, 0));
        // A release between two different keys: the next press replaces the key, nothing is missing on screen
        let release = all.iter().position(|r| r.contains(k::G)).unwrap() + 1;
        let l = without(&all, release);
        assert_eq!(l.text, "off again");
        assert_eq!((l.same_twice, l.no_release), (0, 1));
        // A release between two presses of one key: the second press changes nothing for the host
        let release = all.iter().position(|r| r.contains(k::F)).unwrap() + 1;
        let l = without(&all, release);
        assert_eq!(l.text, "of again");
        assert_eq!((l.same_twice, l.no_release), (1, 0));
    }

    #[test]
    fn the_kernel_layer_reads_key_events_as_the_text() {
        let mut l = KernelLayer::default();
        // Shift+Q, u, space, 0, f, f as the kernel reports them (a scan code, the key, the report's end)
        let taps: [(u16, bool); 6] = [
            (16, true),
            (22, false),
            (57, false),
            (11, false),
            (33, false),
            (33, false),
        ];
        for (code, shift) in taps {
            if shift {
                l.event(EV_KEY, KEY_LEFTSHIFT, 1);
            }
            l.event(4, 4, 0);
            l.event(EV_KEY, code, 1);
            l.event(EV_SYN, 0, 0);
            l.event(EV_KEY, code, 0);
            // the kernel's own repeat is not a press
            l.event(EV_KEY, code, 2);
            if shift {
                l.event(EV_KEY, KEY_LEFTSHIFT, 0);
            }
        }
        assert_eq!(l.text, "Qu 0ff");
        assert_eq!(l.presses, 6);
        assert_eq!(l.dropped, 0);
        l.event(EV_SYN, SYN_DROPPED, 0);
        assert_eq!(l.dropped, 1);
        // Every character of the test text has a key code here
        for c in TYPE_TEST_TEXT.chars() {
            let found = (0u16..128).any(|code| {
                evdev_char(code, false) == Some(c) || evdev_char(code, true) == Some(c)
            });
            assert!(found, "{c:?}");
        }
    }

    #[test]
    fn the_tally_counts_whole_repeats_and_single_letters() {
        let text = "abc fff x ";
        assert_eq!(
            Tally::of(text, 3, &text.repeat(3)),
            Tally {
                whole: 3,
                lost: 0,
                extra: 0
            }
        );
        // One f of the second repeat missing, a stray z in the third
        let got = "abc fff x abc ff x abc fffz x ";
        assert_eq!(
            Tally::of(text, 3, got),
            Tally {
                whole: 1,
                lost: 1,
                extra: 1
            }
        );
        assert!(!Tally::of(text, 3, got).clean(3));
        assert_eq!(
            Tally::of(text, 2, ""),
            Tally {
                whole: 0,
                lost: 20,
                extra: 0
            }
        );
    }

    #[test]
    fn the_boards_counters_show_a_report_lost_on_the_board() {
        let before = TypeTest {
            given: 100,
            sent: 99,
            radio: 1,
            ..TypeTest::default()
        };
        let whole = TypeTest {
            given: 324,
            sent: 323,
            radio: 1,
            ..TypeTest::default()
        };
        let (line, bad) = board_line(&before, &whole);
        assert!(!bad, "{line}");
        assert!(
            line.contains("224 reports handed over, 224 written to USB"),
            "{line}"
        );
        // Two taken by the radio task, one gone without a trace
        let short = TypeTest {
            given: 324,
            sent: 320,
            radio: 3,
            ..TypeTest::default()
        };
        let (line, bad) = board_line(&before, &short);
        assert!(bad);
        assert!(line.contains("2 taken by the radio task, 1 lost"), "{line}");
    }
}
