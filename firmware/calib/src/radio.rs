//! `lykboard-calib radio`: the wireless revision's keyboard and dongle (`radio_link::vendor`).
//!
//! `pair` makes the 2.4 GHz key here and writes it to both ends over their USB cables; it never goes over the air.
//! Each end wants a hand on it (`Fn+Space` held on the keyboard, the button on the dongle), so no program can re-pair
//! them by itself. Opening Bluetooth pairing wants the same hold.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use radio_link::air::{KEY_LEN, PairKey, fingerprint};
use radio_link::hosts::{Host, HostsView, LINK_VERSION, SlotState};
use radio_link::settings::SLOTS;
use radio_link::uart::{LinkState, Mode};
use radio_link::vendor::{DeviceStatus, HostsAnswer, REPORT_LEN, Request, result};
use steno_common::power::{Source, Tier};

use crate::{radio_swd, radio_update};

pub const USAGE: &str = "\
radio (wireless board and dongle):
  radio status                 link, mode, battery, pairing of whatever is plugged in
  radio pair                   new 2.4 GHz key on keyboard and dongle (both plugged in; the dongle's button, then
                               Fn+Space held 2 s on the keyboard)
  radio mode off|ble|2g4       cable only, Bluetooth, or the dongle (also Fn+Enter = Bluetooth, a tap of Fn+Space = dongle)
  radio hosts                  the Bluetooth slots: which are paired, which one is live, the last error
  radio host dongle|1|2|3      make the dongle or a Bluetooth slot the live host (Fn+Space tap = dongle, Fn+Enter held
                               + 1/2/3 = slot)
  radio pair-slot 1|2|3        open pairing in that slot, a minute; its old host stays until a new one is paired
                               (hold Fn+Space 2 s when asked; the keys alone: Fn+Del + 1/2/3 held 2 s)
  radio forget-slot 1|2|3      delete that slot's host (hold Fn+Space 2 s when asked)
  radio forget                 pair a new Bluetooth host into the live slot (as pair-slot; Fn+Del held 2 s)
  radio battery-leds on|off    LEDs without a cable (also Fn+Backspace)
  radio switch-off-usb [on|off]
                               on: the power switch out turns the keyboard off with USB in too (it disconnects from the
                               computer and keeps charging); off (default): on USB the switch only connects the cell.
                               Stored on the keyboard; no argument prints it
  radio keygen <seed-file>     new Ed25519 signing key (seed file, mode 600) and its public key (<seed-file>.pub, 32 bytes:
                               copy it to firmware/radio-fw/keys/update.pub, rebuild, flash the bootloader once)
  radio image <fw.bin> --kind keyboard|dongle --key <seed-file> -o <image>
                               pad, sign and write an update image (fw.bin: arm-none-eabi-objcopy -O binary)
  radio verify <image> [--pub <file>]   check an image's signature and header (default key: the one built in)
  radio update keyboard <image>   update the keyboard's radio module over the F723 (keyboard plugged in by USB)
  radio update dongle <image>     reboot the dongle into its DFU mode and run dfu-util -D (dfu-util installed)
  radio swd-flash --dry-run [--khz N]
                               connect to the keyboard's radio module through the F723's SWD pins and print the debug port
                               ID, FICR part and flash size, lock state and UICR; changes nothing (the first thing to run on
                               a real board). Hold Fn+Space 2 s on the keyboard when asked
  radio swd-flash --bootloader <bin|elf> --app <bin|elf> [--kind keyboard|dongle] [--no-uicr] [--khz N]
                  [--reset aircr|ctrl-ap|pin]
                               first flash without a probe: full erase (recovers a locked chip), bootloader at 0, app at
                               0x7000 (a .bin goes there; an ELF carries its own addresses), UICR.PSELRESET = 18, every byte
                               read back, module reset. Hold Fn+Space 2 s when asked
  radio swd-recover [--khz N]  full erase only, a locked chip too; writes nothing
                               (--khz: SWCLK 50 to 4000 kHz, default 1000)";

/// How long to wait for the hand on the button.
const HAND_FOR: Duration = Duration::from_secs(30);
const GESTURE: &str = "On the keyboard, hold Fn+Space for 2 s ...";
/// The radio module answers the keyboard within a second or two.
const SETTLE_FOR: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Status,
    Pair,
    Mode(Mode),
    Forget,
    /// The slot table.
    Hosts,
    /// Make this host live.
    Host(Host),
    /// Open pairing in this slot (0-based).
    PairSlot(u8),
    /// Delete this slot's bond (0-based).
    ForgetSlot(u8),
    BatteryLeds(bool),
    /// The switch rule (`None`: print it).
    SwitchOffUsb(Option<bool>),
    /// Signed images and updates (`radio_update`).
    Update(radio_update::Cmd),
    /// The first flash and the recovery of the keyboard's module over SWD from the F723 (`radio_swd`).
    Swd(radio_swd::Cmd),
}

impl Cmd {
    /// Works on files only: no device is opened.
    pub const fn offline(&self) -> bool {
        matches!(
            self,
            Self::Update(
                radio_update::Cmd::Keygen { .. }
                    | radio_update::Cmd::Image { .. }
                    | radio_update::Cmd::Verify { .. }
            )
        )
    }
}

pub fn parse(args: &[String]) -> Result<Cmd, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    if radio_update::is_update(&words) {
        return radio_update::parse(&words).map(Cmd::Update);
    }
    if radio_swd::is_swd(&words) {
        return radio_swd::parse(&words).map(Cmd::Swd);
    }
    Ok(match words.as_slice() {
        [] | ["status"] => Cmd::Status,
        ["pair"] => Cmd::Pair,
        ["mode", "off"] => Cmd::Mode(Mode::Off),
        ["mode", "ble"] => Cmd::Mode(Mode::Ble),
        ["mode", "2g4"] => Cmd::Mode(Mode::Dongle),
        ["forget"] => Cmd::Forget,
        ["hosts"] => Cmd::Hosts,
        ["host", h] => Cmd::Host(match *h {
            "dongle" | "2g4" => Host::Dongle,
            n => Host::Ble(slot_number(n)?),
        }),
        ["pair-slot", n] => Cmd::PairSlot(slot_number(n)?),
        ["forget-slot", n] => Cmd::ForgetSlot(slot_number(n)?),
        ["battery-leds", "on"] => Cmd::BatteryLeds(true),
        ["battery-leds", "off"] => Cmd::BatteryLeds(false),
        ["switch-off-usb"] => Cmd::SwitchOffUsb(None),
        ["switch-off-usb", "on"] => Cmd::SwitchOffUsb(Some(true)),
        ["switch-off-usb", "off"] => Cmd::SwitchOffUsb(Some(false)),
        _ => return Err(format!("radio: unknown command\n{USAGE}")),
    })
}

/// A slot as typed (1 to `SLOTS`), 0-based.
fn slot_number(s: &str) -> Result<u8, String> {
    match s.parse::<u8>() {
        Ok(n) if (1..=SLOTS as u8).contains(&n) => Ok(n - 1),
        _ => Err(format!("radio: a slot is 1 to {SLOTS}, not {s:?}")),
    }
}

/// A device's vendor interface.
pub trait Device {
    fn exchange(&self, body: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], String>;

    fn ask(&self, r: Request) -> Result<(u8, DeviceStatus), String> {
        Ok(DeviceStatus::decode(&self.exchange(&r.encode())?))
    }
}

const fn explain(code: u8) -> &'static str {
    match code {
        result::OK => "ok",
        result::NEEDS_HAND => "it needs a hand on it",
        result::NO_RADIO => "no answer from the radio module",
        result::FLASH => "writing its flash failed",
        _ => "it does not know this command (an older firmware, or a wired board)",
    }
}

/// The slot table, for `radio hosts`.
pub fn hosts_text(v: &HostsView) -> String {
    let mut out = format!(
        "Bluetooth slots (link version {}, live slot {})\n",
        v.version,
        v.active + 1
    );
    for i in 0..SLOTS {
        let state = match v.slots[i] {
            SlotState::Empty => "empty",
            SlotState::Bonded => "paired",
            SlotState::Active => "connected",
            SlotState::Pairing => "open for pairing",
        };
        let t = v.tails[i];
        let host = if v.slots[i] == SlotState::Empty {
            String::new()
        } else {
            format!("  host ..:{:02x}:{:02x}:{:02x}", t[0], t[1], t[2])
        };
        let _ = writeln!(
            out,
            "  {}{} {state}{host}",
            i + 1,
            if usize::from(v.active) == i { "*" } else { " " }
        );
    }
    let _ = writeln!(out, "last problem: {}", v.error.text());
    if v.version != LINK_VERSION {
        let _ = writeln!(out, "(this tool speaks link version {LINK_VERSION})");
    }
    out
}

fn hex(b: [u8; 4]) -> String {
    b.iter().fold(String::new(), |mut s, v| {
        let _ = write!(s, "{v:02x}");
        s
    })
}

const fn link_name(l: Option<LinkState>) -> &'static str {
    match l {
        None => "no radio",
        Some(LinkState::Off) => "off",
        Some(LinkState::Searching) => "searching",
        Some(LinkState::Connected) => "connected",
        Some(LinkState::Pairing) => "open for pairing",
        Some(LinkState::NoKey) => "no key",
    }
}

pub fn status_text(keyboard: bool, s: &DeviceStatus) -> String {
    let key = if s.fingerprint == [0; 4] {
        "none".into()
    } else {
        hex(s.fingerprint)
    };
    if !keyboard {
        return format!("dongle    link {}, 2.4 GHz key {key}\n", link_name(s.link));
    }
    let source = [Source::Wired, Source::Charger, Source::Battery]
        .iter()
        .find(|&&x| x as u8 == s.source)
        .map_or_else(|| "?".into(), |x| format!("{x:?}").to_lowercase());
    let tier = [
        Tier::Full,
        Tier::Active,
        Tier::Pause,
        Tier::Idle,
        Tier::Deep,
        Tier::Off,
        Tier::Empty,
    ]
    .iter()
    .find(|&&x| x as u8 == s.tier)
    .map_or_else(|| "?".into(), |x| format!("{x:?}").to_lowercase());
    format!(
        "keyboard  mode {}, link {}\n          2.4 GHz key {key}, Bluetooth host {}\n          power {source} ({tier}), \
         switch {}, battery {} mV ({} %{})\n          LEDs on battery {}\n",
        match s.mode {
            Mode::Off => "off",
            Mode::Ble => "ble",
            Mode::Dongle => "2g4",
        },
        link_name(s.link),
        if s.bonded { "paired" } else { "none" },
        if s.switch_on { "on" } else { "off" },
        s.battery_mv,
        s.battery_percent,
        if s.charging { ", charging" } else { "" },
        if s.battery_leds { "on" } else { "off" },
    )
}

/// Sends `r` until the device takes it: while it wants a hand, `hint` is shown and it is asked again.
fn insist(d: &dyn Device, r: Request, hint: &str, wait: Duration) -> Result<(), String> {
    let until = Instant::now() + wait;
    let mut told = false;
    loop {
        match d.ask(r)?.0 {
            result::OK => return Ok(()),
            result::NEEDS_HAND if Instant::now() < until => {
                if !told {
                    println!("{hint}");
                    told = true;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            code => return Err(explain(code).into()),
        }
    }
}

/// Writes `key` to both ends and checks that both hold it.
pub fn pair(keyboard: &dyn Device, dongle: &dyn Device, key: PairKey) -> Result<String, String> {
    // the keyboard must be able to take it before the dongle's old key goes
    let (code, s) = keyboard.ask(Request::Status)?;
    if code != result::OK {
        return Err(format!("keyboard: {}", explain(code)));
    }
    let before = s.fingerprint;
    insist(
        dongle,
        Request::SetKey(key),
        "Hold the button on the dongle (under 5 s) ...",
        HAND_FOR,
    )
    .map_err(|e| format!("dongle: {e}"))?;
    insist(keyboard, Request::SetKey(key), GESTURE, HAND_FOR).map_err(|e| {
        format!("keyboard: {e} (the dongle has the new key: run `radio pair` again)")
    })?;
    let want = fingerprint(&key);
    let until = Instant::now() + SETTLE_FOR;
    loop {
        let k = keyboard.ask(Request::Status)?.1.fingerprint;
        if k == want {
            break;
        }
        if Instant::now() >= until {
            return Err(format!(
                "the keyboard still reports key {} (was {}): run `radio pair` again",
                hex(k),
                hex(before)
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let d = dongle.ask(Request::Status)?.1.fingerprint;
    if d != want {
        return Err(format!("the dongle reports key {}", hex(d)));
    }
    Ok(format!(
        "Paired (key {}). `radio mode 2g4` or Fn+Space selects the dongle.\n",
        hex(want)
    ))
}

pub fn run(
    cmd: Cmd,
    keyboard: Result<&dyn Device, String>,
    dongle: Result<&dyn Device, String>,
) -> Result<String, String> {
    let ask = |r| -> Result<String, String> {
        let (code, s) = keyboard.as_ref().map_err(Clone::clone)?.ask(r)?;
        if code == result::OK {
            Ok(status_text(true, &s))
        } else {
            Err(explain(code).into())
        }
    };
    match cmd {
        Cmd::Status => {
            let mut out = String::new();
            if let Ok(k) = &keyboard {
                // the first answer asks the radio, the second has its reply
                k.ask(Request::Status)?;
                std::thread::sleep(Duration::from_millis(100));
                out.push_str(&status_text(true, &k.ask(Request::Status)?.1));
            }
            if let Ok(d) = &dongle {
                out.push_str(&status_text(false, &d.ask(Request::Status)?.1));
            }
            if out.is_empty() {
                return Err(keyboard.err().unwrap_or_default());
            }
            Ok(out)
        }
        Cmd::Pair => {
            let mut key = [0u8; KEY_LEN];
            getrandom::fill(&mut key).map_err(|e| format!("no randomness: {e}"))?;
            pair(keyboard?, dongle?, key)
        }
        Cmd::Mode(m) => ask(Request::SetMode(m)).map(|_| "Mode set; the radio restarts.\n".into()),
        Cmd::Forget => insist(
            *keyboard.as_ref().map_err(Clone::clone)?,
            Request::Forget,
            GESTURE,
            HAND_FOR,
        )
        .map(|()| {
            "Open for a new Bluetooth host for a minute (on USB: unplug the cable now).\n".into()
        }),
        Cmd::Hosts => {
            let k = keyboard?;
            // the first answer asks the radio, the second has its reply
            k.exchange(&Request::Hosts.encode())?;
            std::thread::sleep(Duration::from_millis(100));
            let a = HostsAnswer::decode(&k.exchange(&Request::Hosts.encode())?);
            match (a.result, a.view) {
                (result::OK, Some(v)) => Ok(hosts_text(&v)),
                (result::OK | result::NO_RADIO, None) => Err(
                    "the radio module has not sent its slot table: it runs a firmware from before the slots, or does not answer (update it: `radio update keyboard`)".into(),
                ),
                (code, _) => Err(explain(code).into()),
            }
        }
        Cmd::Host(h) => ask(Request::SelectHost(h)).map(|_| {
            match h {
                Host::Dongle => "The dongle is the live host; the radio restarts.\n".to_string(),
                Host::Ble(k) => format!("Bluetooth slot {} is the live host.\n", k + 1),
            }
        }),
        Cmd::PairSlot(k) => insist(
            *keyboard.as_ref().map_err(Clone::clone)?,
            Request::PairSlot(k),
            GESTURE,
            HAND_FOR,
        )
        .map(|()| {
            format!(
                "Slot {} is open for a new Bluetooth host for a minute (its old host stays until the new one is paired).\n",
                k + 1
            )
        }),
        Cmd::ForgetSlot(k) => insist(
            *keyboard.as_ref().map_err(Clone::clone)?,
            Request::ForgetSlot(k),
            GESTURE,
            HAND_FOR,
        )
        .map(|()| format!("Slot {} is empty.\n", k + 1)),
        Cmd::Update(c) => radio_update::run(c, keyboard, dongle),
        Cmd::Swd(c) => radio_swd::run(c, keyboard),
        Cmd::BatteryLeds(on) => ask(Request::BatteryLeds(on))
            .map(|_| format!("LEDs on battery {}.\n", if on { "on" } else { "off" })),
        Cmd::SwitchOffUsb(set) => switch_off_usb(keyboard?, set),
    }
}

/// `diag sampler [timer|loop]`: who takes the scan's samples, the timer (`steno_common::sampler`, the default) or the
/// scan task's loop as before it, through the keyboard's bench flags (`vendor::bench::LOOP_SCAN`; RAM only, the other
/// flags stay as they are). No argument prints it.
pub fn loop_scan(k: &dyn Device, set: Option<bool>) -> Result<String, String> {
    use radio_link::vendor::bench;
    let status = k.exchange(&Request::Status.encode())?;
    let mut flags = status[17];
    if let Some(looped) = set {
        flags = if looped {
            flags | bench::LOOP_SCAN
        } else {
            flags & !bench::LOOP_SCAN
        };
        let a = k.exchange(&Request::Bench(flags).encode())?;
        if (a[1] != result::OK && a[1] != result::NO_RADIO) || a[17] != flags {
            return Err(
                "the keyboard did not take the flag: its firmware is from before the scan's timer; flash the current one"
                    .into(),
            );
        }
    }
    Ok(if flags & bench::LOOP_SCAN != 0 {
        "The scan task's loop takes the samples (until the next power-up, or `diag sampler timer`).\n"
    } else {
        "The timer takes the samples when it can (the default; `lykboard-calib diag` says whether it runs).\n"
    }
    .into())
}

/// A switch of the scan that is a bench flag of the keyboard (RAM only, back to the default at the next power-up; the
/// other flags stay as they are): the flag is set when the thing is **off**.
pub struct BenchSwitch {
    off: u8,
    on_text: &'static str,
    off_text: &'static str,
}

/// `diag first [on|off]`: a key edge's report ahead of its pass's walk (`steno_common::early`).
pub const FIRST: BenchSwitch = BenchSwitch {
    off: radio_link::vendor::bench::WALK_FIRST,
    on_text: "A key's report goes to the host ahead of its pass's other stages (the default).\n",
    off_text: "Every report is handed over at its pass's end, as before (until the next power-up, or `diag first on`).\n",
};

/// `diag lead [on|off]`: a moving key's newest reading decides (`Frontend::set_lead`; the bench flag `LEAD`, set when
/// it is **on**; RAM only, off at every power-up).
pub fn lead(k: &dyn Device, set: Option<bool>) -> Result<String, String> {
    on_flag(
        k,
        radio_link::vendor::bench::LEAD,
        set,
        "The press of a key moving faster than its noise is read where the key is, outside steno; releases stay filtered (until the next power-up, or `diag lead off`).\n",
        "The filtered travel alone decides, a scan behind a moving key (the default).\n",
    )
}

/// `diag sof [on|off]`: the timer's scan follows the host's start of frame (the bench flag `SOF_FOLLOW`, set when
/// it is **on**; RAM only, off at every power-up).
pub fn sof_follow(k: &dyn Device, set: Option<bool>) -> Result<String, String> {
    on_flag(
        k,
        radio_link::vendor::bench::SOF_FOLLOW,
        set,
        "The scan follows the host's start of frame (until the next power-up, or `diag sof off`); `lykboard-calib diag`, \"host's frames\", says whether it is in lock and where the report lands.\n",
        "The scan runs on its own clock (the default).\n",
    )
}

/// Reads (`None`) or sets a bench flag that is set when its thing is on.
fn on_flag(
    k: &dyn Device,
    flag: u8,
    set: Option<bool>,
    on_text: &str,
    off_text: &str,
) -> Result<String, String> {
    let status = k.exchange(&Request::Status.encode())?;
    let mut flags = status[17];
    if let Some(on) = set {
        flags = if on { flags | flag } else { flags & !flag };
        let a = k.exchange(&Request::Bench(flags).encode())?;
        if (a[1] != result::OK && a[1] != result::NO_RADIO) || a[17] != flags {
            return Err(
                "the keyboard did not take the switch: its firmware is from before it; flash the current one"
                    .into(),
            );
        }
    }
    Ok(if flags & flag != 0 { on_text } else { off_text }.into())
}

/// Reads (`None`) or sets a [`BenchSwitch`].
pub fn bench_switch(
    k: &dyn Device,
    which: &BenchSwitch,
    set: Option<bool>,
) -> Result<String, String> {
    // every answer carries the bench flags in force (byte 17)
    let status = k.exchange(&Request::Status.encode())?;
    let mut flags = status[17];
    if let Some(on) = set {
        flags = if on {
            flags & !which.off
        } else {
            flags | which.off
        };
        let a = k.exchange(&Request::Bench(flags).encode())?;
        if (a[1] != result::OK && a[1] != result::NO_RADIO) || a[17] != flags {
            return Err(
                "the keyboard did not take the switch: its firmware is from before it; flash the current one"
                    .into(),
            );
        }
    }
    Ok(if flags & which.off == 0 {
        which.on_text
    } else {
        which.off_text
    }
    .into())
}

/// `diag passes [full|rest]`: the scan's rest passes (`steno_common::rest`) off or on, through the keyboard's bench
/// flags (`vendor::bench::FULL_PASSES`; RAM only, the other flags stay as they are). No argument prints it.
pub fn full_passes(k: &dyn Device, set: Option<bool>) -> Result<String, String> {
    use radio_link::vendor::bench;
    // every answer carries the bench flags in force (byte 17)
    let status = k.exchange(&Request::Status.encode())?;
    let mut flags = status[17];
    if let Some(full) = set {
        flags = if full {
            flags | bench::FULL_PASSES
        } else {
            flags & !bench::FULL_PASSES
        };
        let a = k.exchange(&Request::Bench(flags).encode())?;
        if a[1] != result::OK && a[1] != result::NO_RADIO {
            return Err(format!(
                "the keyboard refused ({}): its firmware is from before the rest passes; flash the current one",
                explain(a[1])
            ));
        }
        if a[17] != flags {
            return Err(
                "the keyboard did not take the flag: its firmware is from before the rest passes; flash the current one"
                    .into(),
            );
        }
    }
    Ok(if flags & bench::FULL_PASSES != 0 {
        "Every scan pass runs in full (until the next power-up, or `diag passes rest`).\n"
    } else {
        "Scan passes rest when no key moves (the default).\n"
    }
    .into())
}

/// Reads or sets the switch rule. A firmware from before it answers `BAD_ARGUMENT` (or, wired, no wireless commands).
fn switch_off_usb(k: &dyn Device, set: Option<bool>) -> Result<String, String> {
    let a = k.exchange(&Request::SwitchOffUsb(set).encode())?;
    if a[1] != result::OK {
        return Err(format!(
            "the keyboard refused ({}): its firmware is from before the switch rule; flash the current one",
            explain(a[1])
        ));
    }
    let on = a[18] & steno_common::store::flag::SWITCH_OFF_WIRED != 0;
    Ok(if on {
        "Switch out = off, on USB too (the keyboard disconnects from the computer and keeps charging).\n"
    } else {
        "Switch out = off on battery only; on USB the cable wins (default).\n"
    }
    .into())
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    /// Refuses the key `refuse` times, as if no hand were on it yet.
    struct Fake {
        key: RefCell<Option<PairKey>>,
        refuse: Cell<u32>,
    }

    impl Fake {
        fn new(refuse: u32) -> Self {
            Self {
                key: RefCell::new(None),
                refuse: Cell::new(refuse),
            }
        }
    }

    impl Device for Fake {
        fn exchange(&self, body: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], String> {
            let code = match Request::decode(body) {
                Some(Request::SetKey(_)) if self.refuse.get() > 0 => {
                    self.refuse.set(self.refuse.get() - 1);
                    result::NEEDS_HAND
                }
                Some(Request::SetKey(k)) => {
                    *self.key.borrow_mut() = Some(k);
                    result::OK
                }
                _ => result::OK,
            };
            let s = DeviceStatus {
                fingerprint: self.key.borrow().map_or([0; 4], |k| fingerprint(&k)),
                ..DeviceStatus::default()
            };
            Ok(s.encode(body[0], code))
        }
    }

    #[test]
    fn pairing_waits_for_the_hands_and_leaves_both_with_the_key() {
        let (k, d) = (Fake::new(2), Fake::new(1));
        let out = pair(&k, &d, [3; 32]).expect("paired");
        assert!(out.contains(&hex(fingerprint(&[3; 32]))));
        assert_eq!(*k.key.borrow(), Some([3; 32]));
        assert_eq!(*d.key.borrow(), Some([3; 32]));
    }

    /// A keyboard that keeps its bench flags, and answers with them as the firmware does (byte 17).
    struct Flags(Cell<u8>);

    impl Device for Flags {
        fn exchange(&self, body: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], String> {
            if let Some(Request::Bench(f)) = Request::decode(body) {
                self.0.set(f);
            }
            let mut a = DeviceStatus::default().encode(body[0], result::NO_RADIO);
            a[17] = self.0.get();
            Ok(a)
        }
    }

    /// The report-first switch is a bench flag that is set when the thing is off; the newest-reading and
    /// start-of-frame ones are set when on. Each leaves the other flags.
    #[test]
    fn the_latency_switches_are_one_bench_flag_each() {
        use radio_link::vendor::bench;
        let k = Flags(Cell::new(bench::FULL_PASSES));
        assert!(
            bench_switch(&k, &FIRST, None)
                .unwrap()
                .contains("the default")
        );
        assert!(
            bench_switch(&k, &FIRST, Some(false))
                .unwrap()
                .contains("at its pass's end")
        );
        assert_eq!(k.0.get(), bench::FULL_PASSES | bench::WALK_FIRST);
        assert!(lead(&k, None).unwrap().contains("the default"));
        assert!(
            lead(&k, Some(true))
                .unwrap()
                .contains("read where the key is")
        );
        assert_eq!(
            k.0.get(),
            bench::FULL_PASSES | bench::WALK_FIRST | bench::LEAD
        );
        assert!(
            bench_switch(&k, &FIRST, Some(true))
                .unwrap()
                .contains("the default")
        );
        assert_eq!(k.0.get(), bench::FULL_PASSES | bench::LEAD);
        assert!(sof_follow(&k, None).unwrap().contains("its own clock"));
        assert!(
            sof_follow(&k, Some(true))
                .unwrap()
                .contains("follows the host")
        );
        assert_eq!(
            k.0.get(),
            bench::FULL_PASSES | bench::LEAD | bench::SOF_FOLLOW
        );
        assert!(
            sof_follow(&k, Some(false))
                .unwrap()
                .contains("its own clock")
        );
        assert!(lead(&k, Some(false)).unwrap().contains("the default"));
        assert_eq!(k.0.get(), bench::FULL_PASSES);
    }

    #[test]
    fn full_passes_is_one_bench_flag_and_leaves_the_others() {
        use radio_link::vendor::bench;
        let k = Flags(Cell::new(bench::BLANKING));
        assert!(
            full_passes(&k, None)
                .unwrap()
                .contains("rest when no key moves")
        );
        assert!(
            full_passes(&k, Some(true))
                .unwrap()
                .contains("runs in full")
        );
        assert_eq!(k.0.get(), bench::BLANKING | bench::FULL_PASSES);
        assert!(full_passes(&k, None).unwrap().contains("runs in full"));
        assert!(
            full_passes(&k, Some(false))
                .unwrap()
                .contains("rest when no key moves")
        );
        assert_eq!(k.0.get(), bench::BLANKING);
        // a firmware that does not know the flag refuses the request (`Request::decode` there has a smaller `ALL`)
        struct Old;
        impl Device for Old {
            fn exchange(&self, body: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], String> {
                Ok(DeviceStatus::default().encode(body[0], result::BAD_ARGUMENT))
            }
        }
        assert!(full_passes(&Old, Some(true)).is_err());
    }

    #[test]
    fn loop_scan_is_one_bench_flag_and_leaves_the_others() {
        use radio_link::vendor::bench;
        let k = Flags(Cell::new(bench::FULL_PASSES));
        assert!(loop_scan(&k, None).unwrap().contains("timer takes"));
        assert!(loop_scan(&k, Some(true)).unwrap().contains("loop takes"));
        assert_eq!(k.0.get(), bench::FULL_PASSES | bench::LOOP_SCAN);
        assert!(loop_scan(&k, Some(false)).unwrap().contains("timer takes"));
        assert_eq!(k.0.get(), bench::FULL_PASSES);
    }

    #[test]
    fn parses() {
        let p = |s: &str| parse(&s.split_whitespace().map(str::to_owned).collect::<Vec<_>>());
        assert_eq!(p("pair"), Ok(Cmd::Pair));
        assert_eq!(p("mode 2g4"), Ok(Cmd::Mode(Mode::Dongle)));
        assert_eq!(p("battery-leds on"), Ok(Cmd::BatteryLeds(true)));
        assert_eq!(p("switch-off-usb"), Ok(Cmd::SwitchOffUsb(None)));
        assert_eq!(p("switch-off-usb on"), Ok(Cmd::SwitchOffUsb(Some(true))));
        assert_eq!(p("switch-off-usb off"), Ok(Cmd::SwitchOffUsb(Some(false))));
        assert!(p("switch-off-usb maybe").is_err());
        assert!(p("mode fast").is_err());
        assert_eq!(p("hosts"), Ok(Cmd::Hosts));
        assert_eq!(p("host dongle"), Ok(Cmd::Host(Host::Dongle)));
        assert_eq!(p("host 2"), Ok(Cmd::Host(Host::Ble(1))));
        assert_eq!(p("pair-slot 3"), Ok(Cmd::PairSlot(2)));
        assert_eq!(p("forget-slot 1"), Ok(Cmd::ForgetSlot(0)));
        for bad in [
            "host 0",
            "host 4",
            "host x",
            "pair-slot 9",
            "forget-slot",
            "forget-slot -1",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_slot_table_reads_plainly() {
        use radio_link::hosts::HostError;
        let v = HostsView {
            version: LINK_VERSION,
            active: 1,
            slots: [SlotState::Bonded, SlotState::Active, SlotState::Empty],
            tails: [[1, 2, 3], [0xAA, 0xBB, 0xCC], [0; 3]],
            error: HostError::NoHostFound,
        };
        let t = hosts_text(&v);
        assert!(t.contains("live slot 2"));
        assert!(t.contains("1  paired  host ..:01:02:03"));
        assert!(t.contains("2* connected  host ..:aa:bb:cc"));
        assert!(t.contains("3  empty\n"));
        assert!(t.contains("did not answer"));
    }

    /// A keyboard that has a hand on it only when `hand` is set: the hosts commands reach it as vendor reports.
    struct Hosty {
        hand: bool,
        seen: RefCell<Vec<Request>>,
    }

    impl Device for Hosty {
        fn exchange(&self, body: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], String> {
            let r = Request::decode(body);
            if let Some(r) = r {
                self.seen.borrow_mut().push(r);
            }
            if r == Some(Request::Hosts) {
                return Ok(HostsAnswer {
                    result: result::OK,
                    view: Some(HostsView {
                        version: LINK_VERSION,
                        ..HostsView::default()
                    }),
                }
                .encode());
            }
            let needs = matches!(r, Some(Request::PairSlot(_) | Request::ForgetSlot(_)));
            let code = if needs && !self.hand {
                result::NEEDS_HAND
            } else {
                result::OK
            };
            Ok(DeviceStatus {
                link: Some(LinkState::Searching),
                ..DeviceStatus::default()
            }
            .encode(body[0], code))
        }
    }

    #[test]
    fn the_hosts_commands_reach_the_keyboard_and_the_hand_is_asked_for() {
        let k = Hosty {
            hand: true,
            seen: RefCell::new(vec![]),
        };
        let none: Result<&dyn Device, String> = Err("no dongle".into());
        run(Cmd::Host(Host::Ble(2)), Ok(&k), none.clone()).unwrap();
        run(Cmd::PairSlot(1), Ok(&k), none.clone()).unwrap();
        run(Cmd::ForgetSlot(0), Ok(&k), none.clone()).unwrap();
        let out = run(Cmd::Hosts, Ok(&k), none.clone()).unwrap();
        assert!(out.contains("Bluetooth slots"));
        assert_eq!(
            k.seen.borrow()[..3],
            [
                Request::SelectHost(Host::Ble(2)),
                Request::PairSlot(1),
                Request::ForgetSlot(0)
            ]
        );
        // with no hand on it, pairing is refused after the wait
        let k = Hosty {
            hand: false,
            seen: RefCell::new(vec![]),
        };
        assert!(insist(&k, Request::PairSlot(0), "", Duration::from_millis(1)).is_err());
    }
}
