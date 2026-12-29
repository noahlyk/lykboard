//! `lykboard-calib leds ...`: the LED chain's settings and state (vendor protocol 6 addition, commands 0xC0-0xC4;
//! `firmware/docs/leds.md`).

use std::fmt::Write as _;
use std::time::Duration;

use steno_common::protocol::{REPORT_LEN, Status};
use steno_common::protocol_led::{LedStatus, Request, TEST_STOP, field, flag};
use steno_leds::color::Rgb;
use steno_leds::config::{Curve, LedConfig, Mode, SLOTS, Sync};
use steno_leds::power::MAX_TOTAL_MA;

use crate::brain::Wire;

pub const USAGE: &str = "\
leds (the 76 key LEDs; vendor protocol 6 addition):
  leds get                       settings and live state (power, current estimate, what is unsaved)
  leds on | off                  master switch (RAM; `leds save` keeps it)
  leds set [--brightness 24-192] [--mode solid|reactive|breathe|dark|wave|aurora|ripple] [--idle MINUTES (0 = never)]
           [--sync gapped|free] [--cap MA (at most 120)] [--enabled on|off] [--steno-look on|off]
           [--color gaming|typing|steno|raw=RRGGBB ...]
           [--base-curve AT:LEVEL] [--effect-curve AT:LEVEL]   brightness curves, percent (defaults 50:40, 50:100)
  leds save                      write the settings to flash (one flash write)
  leds defaults                  factory settings into RAM (not saved)
  leds test [walk|colors|stop]   test pattern for 15 s: `walk` moves one white LED along the chain (chain order check),
                                 `colors` cycles red, green, blue, white
  leds depth on | off            depth view: every key shows its travel, red at rest to green at the bottom; dim blue =
                                 no calibrated depth (RAM only, never saved, off at power-up)
steno look (on by default): in the steno profile only the steno keys are lit, dim, and the keys of the stroke being
built are white; off = the mode, as in the other profiles
curves: the brightness is the knob's place in its range; the resting look (base) and the effects (pressed keys, stroke,
hints, meters) each rise from a dim floor to LEVEL % of full at AT % of the range, then to full at the top
keys: Fn+U / Fn+I brightness down / up, Fn+' next mode, Fn+` LEDs on / off (RAM; `leds save` keeps them);
      `led:depth` toggles the depth view (no key by default; `keymap set`)";

pub const SLOT_NAMES: [&str; SLOTS] = ["gaming", "typing", "steno", "raw"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Get,
    Save,
    Defaults,
    Set(Request),
    Test(u8),
}

pub fn parse_color(v: &str) -> Result<Rgb, String> {
    let h = v.trim_start_matches('#');
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("colour {v:?}: six hex digits, e.g. ff2000"));
    }
    let n = u32::from_str_radix(h, 16).map_err(|e| e.to_string())?;
    Ok(Rgb::new((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

fn parse_bool(v: &str) -> Result<bool, String> {
    match v {
        "on" | "1" | "true" | "yes" => Ok(true),
        "off" | "0" | "false" | "no" => Ok(false),
        _ => Err(format!("{v:?}: on or off")),
    }
}

fn parse_mode(v: &str) -> Result<Mode, String> {
    let modes = || (0..Mode::COUNT).filter_map(Mode::from_u8);
    modes().find(|m| m.name() == v).ok_or_else(|| {
        let names: Vec<&str> = modes().map(Mode::name).collect();
        format!("unknown mode {v:?} ({})", names.join(", "))
    })
}

fn parse_sync(v: &str) -> Result<Sync, String> {
    [Sync::Gapped, Sync::Free]
        .into_iter()
        .find(|s| s.name() == v)
        .ok_or_else(|| format!("unknown sync {v:?} (gapped, free)"))
}

/// `AT:LEVEL`, percent.
pub fn parse_curve(v: &str) -> Result<Curve, String> {
    let bad = || format!("curve {v:?}: AT:LEVEL in percent, AT 1-99, LEVEL 0-100 (e.g. 50:40)");
    let (at, level) = v.split_once(':').ok_or_else(bad)?;
    let c = Curve {
        at: at.parse().map_err(|_| bad())?,
        level: level.parse().map_err(|_| bad())?,
    };
    if !(1..=99).contains(&c.at) || c.level > 100 {
        return Err(bad());
    }
    Ok(c)
}

pub fn curve(c: Curve) -> String {
    format!("{}:{}", c.at, c.level)
}

/// A `Set`'s settings before any is filled in: the curves as they are.
const fn blank() -> LedConfig {
    LedConfig {
        base_curve: Curve::KEEP,
        effect_curve: Curve::KEEP,
        ..LedConfig::DEFAULT
    }
}

fn set_request(mask: u8, f: impl FnOnce(&mut LedConfig), colors: u8) -> Cmd {
    let mut cfg = blank();
    f(&mut cfg);
    Cmd::Set(Request::Set { mask, cfg, colors })
}

pub fn parse(args: &[String]) -> Result<Cmd, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["get"] | [] => Ok(Cmd::Get),
        ["save"] => Ok(Cmd::Save),
        ["defaults"] => Ok(Cmd::Defaults),
        ["on"] => Ok(set_request(field::ENABLED, |c| c.enabled = true, 0)),
        ["off"] => Ok(set_request(field::ENABLED, |c| c.enabled = false, 0)),
        ["test"] | ["test", "walk"] => Ok(Cmd::Test(0)),
        ["test", "colors" | "colours"] => Ok(Cmd::Test(1)),
        ["test", "stop"] => Ok(Cmd::Test(TEST_STOP)),
        ["depth", v] => Ok(Cmd::Set(Request::DepthView(parse_bool(v)?))),
        ["set", rest @ ..] => {
            let mut cfg = blank();
            let (mut mask, mut colors) = (0u8, 0u8);
            let mut it = rest.iter();
            while let Some(&flag_) = it.next() {
                let v = it
                    .next()
                    .copied()
                    .ok_or_else(|| format!("{flag_} needs a value"))?;
                match flag_ {
                    "--brightness" => {
                        let range = || {
                            format!(
                                "brightness: {}-{} (`leds off` turns the LEDs off)",
                                LedConfig::MIN_BRIGHTNESS,
                                LedConfig::MAX_BRIGHTNESS
                            )
                        };
                        cfg.brightness = v.parse().map_err(|_| range())?;
                        if !(LedConfig::MIN_BRIGHTNESS..=LedConfig::MAX_BRIGHTNESS)
                            .contains(&cfg.brightness)
                        {
                            return Err(range());
                        }
                        mask |= field::BRIGHTNESS;
                    }
                    "--mode" => {
                        cfg.mode = parse_mode(v)?;
                        mask |= field::MODE;
                    }
                    "--idle" => {
                        cfg.idle_minutes = v.parse().map_err(|_| "idle: minutes, 0-255")?;
                        mask |= field::IDLE;
                    }
                    "--sync" => {
                        cfg.sync = parse_sync(v)?;
                        mask |= field::SYNC;
                    }
                    "--cap" => {
                        let most = || format!("cap: milliamps, at most {MAX_TOTAL_MA}");
                        cfg.cap_ma = v.parse().map_err(|_| most())?;
                        if u32::from(cfg.cap_ma) > MAX_TOTAL_MA {
                            return Err(most());
                        }
                        mask |= field::CAP;
                    }
                    "--enabled" => {
                        cfg.enabled = parse_bool(v)?;
                        mask |= field::ENABLED;
                    }
                    "--steno-look" => {
                        cfg.steno_look = parse_bool(v)?;
                        mask |= field::STENO_LOOK;
                    }
                    "--color" | "--colour" => {
                        let (slot, rgb) = v
                            .split_once('=')
                            .ok_or("colour: gaming|typing|steno|raw=RRGGBB")?;
                        let i = SLOT_NAMES
                            .iter()
                            .position(|n| *n == slot)
                            .or_else(|| slot.parse::<usize>().ok().filter(|&i| i < SLOTS))
                            .ok_or_else(|| format!("unknown profile {slot:?}"))?;
                        cfg.colors[i] = parse_color(rgb)?;
                        colors |= 1 << i;
                        mask |= field::COLORS;
                    }
                    "--base-curve" => cfg.base_curve = parse_curve(v)?,
                    "--effect-curve" => cfg.effect_curve = parse_curve(v)?,
                    other => return Err(format!("leds set: unknown option {other}")),
                }
            }
            if mask == 0 && cfg.base_curve == Curve::KEEP && cfg.effect_curve == Curve::KEEP {
                return Err(format!("leds set: nothing to set\n\n{USAGE}"));
            }
            Ok(Cmd::Set(Request::Set { mask, cfg, colors }))
        }
        _ => Err(format!(
            "unknown leds command: {}\n\n{USAGE}",
            words.join(" ")
        )),
    }
}

pub fn call(w: &dyn Wire, req: Request) -> Result<[u8; REPORT_LEN], String> {
    let body = req.encode();
    let a = w.exchange(&body, Duration::from_secs(5))?;
    if a[1] != 0 {
        let st = a[1];
        let detail = u16::from_le_bytes([a[2], a[3]]);
        return Err(if st == Status::UnknownCommand as u8 {
            "board: no LED commands (firmware older than the LED driver)".to_string()
        } else if st == Status::BadArgument as u8 {
            format!("board: bad argument (byte {detail})")
        } else if st == Status::FlashError as u8 {
            "board: flash write failed".to_string()
        } else {
            format!("board: status {st}")
        });
    }
    Ok(a)
}

pub fn hex(c: Rgb) -> String {
    format!("{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

pub fn describe(s: &LedStatus) -> String {
    let c = &s.cfg;
    let yes = |b: bool| if b { "yes" } else { "no" };
    let mut o = String::new();
    let _ = writeln!(
        o,
        "enabled {}  brightness {}  mode {}  idle {}  sync {}  cap {} mA",
        yes(c.enabled),
        c.brightness,
        c.mode.name(),
        if c.idle_minutes == 0 {
            "never".to_string()
        } else {
            format!("{} min", c.idle_minutes)
        },
        c.sync.name(),
        c.cap_ma
    );
    let _ = writeln!(o, "steno look {}", if c.steno_look { "on" } else { "off" });
    let _ = writeln!(
        o,
        "curves   base {}  effect {}",
        curve(c.base_curve),
        curve(c.effect_curve)
    );
    o += "colours ";
    for (n, col) in SLOT_NAMES.iter().zip(c.colors) {
        let _ = write!(o, " {n} {}", hex(col));
    }
    o += "\n";
    let _ = writeln!(
        o,
        "state    LED supply {}  frames {}  USB configured {}  test {}  depth view {}  est. current {} mA{}  slot shown {}",
        if s.flags & flag::POWERED != 0 {
            "on"
        } else {
            "off"
        },
        yes(s.flags & flag::SENDING != 0),
        yes(s.flags & flag::USB_CONFIGURED != 0),
        yes(s.flags & flag::TESTING != 0),
        if s.flags & flag::DEPTH_VIEW != 0 {
            "on"
        } else {
            "off"
        },
        s.ma,
        if s.limit < 256 {
            format!(" (capped to {}%)", u32::from(s.limit) * 100 / 256)
        } else {
            String::new()
        },
        SLOT_NAMES.get(usize::from(s.slot)).copied().unwrap_or("?")
    );
    if s.flags & flag::UNSAVED != 0 {
        o += "unsaved: RAM differs from flash (`leds save`)\n";
    }
    o
}

pub fn run(w: &dyn Wire, cmd: &Cmd) -> Result<String, String> {
    let status = |a: &[u8; REPORT_LEN]| {
        LedStatus::decode(a)
            .map(|s| describe(&s))
            .ok_or("bad answer")
    };
    match cmd {
        Cmd::Get => Ok(status(&call(w, Request::Get)?)?),
        Cmd::Set(r) => Ok(status(&call(w, *r)?)?),
        Cmd::Defaults => Ok(status(&call(w, Request::Defaults)?)?),
        Cmd::Save => {
            call(w, Request::Save)?;
            Ok("saved\n".into())
        }
        Cmd::Test(p) => {
            call(w, Request::Test(*p))?;
            Ok(if *p == TEST_STOP {
                "test stopped\n".into()
            } else {
                "test pattern running for 15 s (`leds test stop` ends it)\n".into()
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use steno_common::ledsvc::{LedService, Reply};
    use steno_common::protocol::Response;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    /// The board's side: the LED service answering the same reports.
    struct Sim(RefCell<LedService>, RefCell<Option<LedConfig>>);

    impl Sim {
        fn new() -> Self {
            Self(
                RefCell::new(LedService::new(LedConfig::DEFAULT)),
                RefCell::new(None),
            )
        }
    }

    impl Wire for Sim {
        fn exchange(
            &self,
            body: &[u8; REPORT_LEN],
            _t: Duration,
        ) -> Result<[u8; REPORT_LEN], String> {
            let cmd = body[0];
            let ack = |status, detail| {
                Response::Ack {
                    cmd,
                    status,
                    detail,
                }
                .encode()
            };
            let req = match Request::decode(body) {
                Err((st, d)) => return Ok(ack(st, d)),
                Ok(req) => req,
            };
            let reply = self.0.borrow_mut().handle(req, 0);
            Ok(match reply {
                Reply::Status(s) => s.encode(cmd),
                Reply::Ack(st, d) => ack(st, d),
                Reply::Save(cfg) => {
                    *self.1.borrow_mut() = Some(cfg);
                    self.0.borrow_mut().saved(cfg);
                    ack(Status::Ok, 0)
                }
            })
        }
    }

    #[test]
    fn parsing() {
        assert_eq!(parse(&args("get")), Ok(Cmd::Get));
        assert_eq!(parse(&args("save")), Ok(Cmd::Save));
        assert_eq!(parse(&args("test")), Ok(Cmd::Test(0)));
        assert_eq!(parse(&args("test colors")), Ok(Cmd::Test(1)));
        assert_eq!(parse(&args("test stop")), Ok(Cmd::Test(TEST_STOP)));
        assert_eq!(
            parse(&args("depth on")),
            Ok(Cmd::Set(Request::DepthView(true)))
        );
        assert_eq!(
            parse(&args("depth off")),
            Ok(Cmd::Set(Request::DepthView(false)))
        );
        let Ok(Cmd::Set(Request::Set { mask, cfg, colors })) = parse(&args(
            "set --brightness 40 --mode dark --color steno=00ff40 --cap 120",
        )) else {
            panic!()
        };
        assert_eq!(
            mask,
            field::BRIGHTNESS | field::MODE | field::COLORS | field::CAP
        );
        assert_eq!(
            (cfg.brightness, cfg.mode, cfg.cap_ma),
            (40, Mode::Dark, 120)
        );
        assert_eq!(colors, 0b0100);
        assert_eq!(cfg.colors[2], Rgb::new(0, 255, 64));
        let Ok(Cmd::Set(Request::Set { mask, cfg, .. })) = parse(&args("set --steno-look off"))
        else {
            panic!()
        };
        assert_eq!((mask, cfg.steno_look), (field::STENO_LOOK, false));
        for bad in [
            "set",
            "set --brightness 300",
            "set --brightness 193",
            "set --brightness 0",
            "set --brightness 23",
            "set --mode plaid",
            "set --cap 400",
            "set --cap 121",
            "set --color steno=12",
            "set --steno-look maybe",
            "set --color nobody=ff0000",
            "set --brightness",
            "depth",
            "depth maybe",
            "frobnicate",
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad}");
        }
        for (name, mode) in [
            ("wave", Mode::Wave),
            ("aurora", Mode::Aurora),
            ("ripple", Mode::Ripple),
        ] {
            let Ok(Cmd::Set(Request::Set { mask, cfg, .. })) =
                parse(&args(&format!("set --mode {name}")))
            else {
                panic!("{name}")
            };
            assert_eq!((mask, cfg.mode), (field::MODE, mode));
        }
        let err = parse(&args("set --mode plaid")).unwrap_err();
        assert!(err.contains("wave, aurora, ripple"), "{err}");
    }

    #[test]
    fn the_limits_in_the_help_are_the_firmware_ones() {
        assert!(USAGE.contains(&format!(
            "--brightness {}-{}",
            LedConfig::MIN_BRIGHTNESS,
            LedConfig::MAX_BRIGHTNESS
        )));
        assert!(USAGE.contains(&format!("(at most {MAX_TOTAL_MA})")));
        let top = format!(
            "set --brightness {} --cap {MAX_TOTAL_MA}",
            LedConfig::MAX_BRIGHTNESS
        );
        assert!(parse(&args(&top)).is_ok(), "{top}");
    }

    #[test]
    fn end_to_end_against_the_service() {
        let sim = Sim::new();
        let text = run(&sim, &parse(&args("get")).unwrap()).unwrap();
        assert!(
            text.contains("brightness 160") && text.contains("mode reactive"),
            "{text}"
        );
        assert!(text.contains("gaming ff1800"), "{text}");
        let text = run(
            &sim,
            &parse(&args("set --brightness 30 --color gaming=00ff00")).unwrap(),
        )
        .unwrap();
        assert!(
            text.contains("brightness 30") && text.contains("gaming 00ff00"),
            "{text}"
        );
        assert!(text.contains("unsaved"));
        let text = run(&sim, &parse(&args("off")).unwrap()).unwrap();
        assert!(text.contains("enabled no"));
        assert_eq!(run(&sim, &Cmd::Save).unwrap(), "saved\n");
        let saved = sim.1.borrow().unwrap();
        assert!(!saved.enabled && saved.brightness == 30);
        let text = run(&sim, &Cmd::Get).unwrap();
        assert!(!text.contains("unsaved"));
        assert!(run(&sim, &Cmd::Test(0)).unwrap().contains("15 s"));
        assert!(
            run(&sim, &Cmd::Test(TEST_STOP))
                .unwrap()
                .contains("stopped")
        );
        let text = run(&sim, &Cmd::Defaults).unwrap();
        assert!(text.contains("brightness 160"));
        assert!(text.contains("depth view off"), "{text}");
        let text = run(&sim, &parse(&args("depth on")).unwrap()).unwrap();
        assert!(text.contains("depth view on"), "{text}");
        assert!(sim.0.borrow().depth_view);
        let text = run(&sim, &parse(&args("depth off")).unwrap()).unwrap();
        assert!(text.contains("depth view off"), "{text}");
    }

    #[test]
    fn an_old_firmware_is_named() {
        struct Old;
        impl Wire for Old {
            fn exchange(
                &self,
                b: &[u8; REPORT_LEN],
                _t: Duration,
            ) -> Result<[u8; REPORT_LEN], String> {
                Ok(Response::Ack {
                    cmd: b[0],
                    status: Status::UnknownCommand,
                    detail: 0,
                }
                .encode())
            }
        }
        let e = run(&Old, &Cmd::Get).unwrap_err();
        assert!(e.contains("older than the LED driver"), "{e}");
    }
}
