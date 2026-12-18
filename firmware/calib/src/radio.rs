//! `lykboard-calib radio`: the wireless revision's keyboard and dongle (`radio_link::vendor`).
//!
//! `pair` makes the 2.4 GHz key here and writes it to both ends over their USB cables; it never goes over the air.
//! Each end wants a hand on it (`Fn+Space` held on the keyboard, the button on the dongle), so no program can re-pair
//! them by itself. Opening Bluetooth pairing wants the same hold.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use radio_link::air::{KEY_LEN, PairKey, fingerprint};
use radio_link::uart::{LinkState, Mode};
use radio_link::vendor::{DeviceStatus, REPORT_LEN, Request, result};
use steno_common::power::{Source, Tier};

use crate::radio_update;

pub const USAGE: &str = "\
radio (wireless board and dongle):
  radio status                 link, mode, battery, pairing of whatever is plugged in
  radio pair                   new 2.4 GHz key on keyboard and dongle (both plugged in; the dongle's button, then
                               Fn+Space held 2 s on the keyboard)
  radio mode off|ble|2g4       cable only, Bluetooth, or the dongle (also Fn+Enter = Bluetooth, a tap of Fn+Space = dongle)
  radio forget                 Bluetooth: forget the host and pair a new one (hold Fn+Space 2 s when asked; the keys
                               alone: Fn+Del held 2 s)
  radio battery-leds on|off    LEDs without a cable (also Fn+Backspace)
  radio keygen <seed-file>     new Ed25519 signing key (seed file, mode 600) and its public key (<seed-file>.pub, 32 bytes:
                               copy it to firmware/radio-fw/keys/update.pub, rebuild, flash the bootloader once)
  radio image <fw.bin> --kind keyboard|dongle --key <seed-file> -o <image>
                               pad, sign and write an update image (fw.bin: arm-none-eabi-objcopy -O binary)
  radio verify <image> [--pub <file>]   check an image's signature and header (default key: the one built in)
  radio update keyboard <image>   update the keyboard's radio module over the F723 (keyboard plugged in by USB)
  radio update dongle <image>     reboot the dongle into its DFU mode and run dfu-util -D (dfu-util installed)";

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
    BatteryLeds(bool),
    /// Signed images and updates (`radio_update`).
    Update(radio_update::Cmd),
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
    Ok(match words.as_slice() {
        [] | ["status"] => Cmd::Status,
        ["pair"] => Cmd::Pair,
        ["mode", "off"] => Cmd::Mode(Mode::Off),
        ["mode", "ble"] => Cmd::Mode(Mode::Ble),
        ["mode", "2g4"] => Cmd::Mode(Mode::Dongle),
        ["forget"] => Cmd::Forget,
        ["battery-leds", "on"] => Cmd::BatteryLeds(true),
        ["battery-leds", "off"] => Cmd::BatteryLeds(false),
        _ => return Err(format!("radio: unknown command\n{USAGE}")),
    })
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
        Cmd::Update(c) => radio_update::run(c, keyboard, dongle),
        Cmd::BatteryLeds(on) => ask(Request::BatteryLeds(on))
            .map(|_| format!("LEDs on battery {}.\n", if on { "on" } else { "off" })),
    }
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

    #[test]
    fn parses() {
        let p = |s: &str| parse(&s.split_whitespace().map(str::to_owned).collect::<Vec<_>>());
        assert_eq!(p("pair"), Ok(Cmd::Pair));
        assert_eq!(p("mode 2g4"), Ok(Cmd::Mode(Mode::Dongle)));
        assert_eq!(p("battery-leds on"), Ok(Cmd::BatteryLeds(true)));
        assert!(p("mode fast").is_err());
    }
}
