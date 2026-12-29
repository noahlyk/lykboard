//! `lykboard-calib knob`: the analog knobs' tunings and the measured spring speeds (commands 0xD0-0xDF).

use std::fmt::Write as _;

use steno_common::keytable::{KEY_IDS, NUM_KEYS};
use steno_common::knob::{NUM_TUNES, Socd, TUNE_NAMES, Tune};
use steno_common::protocol::Status;
use steno_common::protocol_knob::{Request, Response};

/// A connection that answers one knob request with one response.
pub trait KnobLink {
    fn knob(&self, req: Request) -> Result<Response, String>;
}

pub const USAGE: &str = "\
knob commands (analog knobs; changes apply at once and are RAM only until `knob save`):
  knob get                                  every tuning
  knob set <name> [--zero D] [--full D] [--rate N] [--power 1-4] [--knee PCT] [--onset MS] [--shape 1-4] [--hold MS] [--stab on|off]
                   [--socd off|depth|depth+velocity] [--velocity-gain PCT] [--velocity-decay-ms MS]
  knob save                                 write the tunings to flash
  knob reset                                default tunings (RAM); the measured speeds stay
  knob speeds                               spring-return speed of every key (calibrate to measure them)
names: volume mic brightness scroll hscroll arrows led. D is a depth 0-1000 (1000 = bottom).
zero: no repeat down to here; full: the top rate from here; rate: steps/s at the bottom (1-125); power: curve shape
between zero and full; onset/shape: spin-up time and its exponent (halves, e.g. 1.5; 0 ms = off); knee: percent of the
spring speed from which a rising key counts as let go; hold: ms (0-10) a repeat step waits so a release can cancel
it; stab: a hard stroke adds a step.
socd: the two keys of a pair held together: off = each repeats on its own; depth = one rate, up's minus down's;
depth+velocity (default) = the same, and for a moment a key going down fast counts for more: velocity-gain percent
more at its spring speed (0-400), fading over velocity-decay-ms (10-1000).";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Get,
    Set {
        index: u8,
        opts: Vec<(String, String)>,
    },
    Save,
    Reset,
    Speeds,
}

/// `args` starts after `knob`.
pub fn parse(args: &[String]) -> Result<Cmd, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["get"] => Ok(Cmd::Get),
        ["save"] => Ok(Cmd::Save),
        ["reset"] => Ok(Cmd::Reset),
        ["speeds"] => Ok(Cmd::Speeds),
        ["set", name, rest @ ..] if !rest.is_empty() && rest.len() % 2 == 0 => {
            let index = TUNE_NAMES
                .iter()
                .position(|n| n == name)
                .ok_or_else(|| format!("unknown tuning {name:?} ({})", TUNE_NAMES.join(", ")))?;
            let opts = rest
                .chunks(2)
                .map(|p| (p[0].to_string(), p[1].to_string()))
                .collect();
            Ok(Cmd::Set {
                index: index as u8,
                opts,
            })
        }
        _ => Err(format!("knob: bad arguments\n{USAGE}")),
    }
}

fn apply(mut t: Tune, opts: &[(String, String)]) -> Result<Tune, String> {
    for (o, v) in opts {
        let bad = || format!("bad value {v:?} for {o}");
        let number = || v.parse::<u16>().map_err(|_| bad());
        let byte = || v.parse::<u8>().map_err(|_| bad());
        match o.as_str() {
            "--zero" => t.zero = number()?,
            "--full" => t.full = number()?,
            "--rate" => t.rate = number()?,
            "--power" => t.power = byte()?,
            "--knee" => t.knee = byte()?,
            "--onset" => t.onset = number()?,
            "--hold" => t.hold = byte()?,
            "--shape" => {
                let (whole, half) = v.split_once('.').unwrap_or((v, "0"));
                let half = match half {
                    "0" => 0,
                    "5" => 1,
                    _ => return Err(format!("--shape goes in halves, not {v}")),
                };
                t.shape_halves = whole
                    .parse::<u8>()
                    .ok()
                    .and_then(|w| w.checked_mul(2))
                    .ok_or_else(bad)?
                    + half;
            }
            "--socd" => t.socd = socd_of(v).ok_or_else(bad)?,
            "--velocity-gain" => t.velocity_gain = number()?,
            "--velocity-decay-ms" => t.velocity_decay = number()?,
            "--stab" => {
                t.stab = match v.as_str() {
                    "on" => true,
                    "off" => false,
                    _ => return Err(bad()),
                }
            }
            _ => return Err(format!("knob set: unknown option {o}")),
        }
    }
    t.validate()?;
    Ok(t)
}

const SOCDS: [(&str, Socd); 3] = [
    ("off", Socd::Off),
    ("depth", Socd::Depth),
    ("depth+velocity", Socd::DepthVelocity),
];

fn socd_of(word: &str) -> Option<Socd> {
    SOCDS.iter().find(|(n, _)| *n == word).map(|&(_, s)| s)
}

fn line(index: usize, t: Tune) -> String {
    let socd = SOCDS
        .iter()
        .find(|(_, s)| *s == t.socd)
        .map_or("?", |(n, _)| n);
    format!(
        "{:<11} zero {:>4}  full {:>4}  rate {:>3}  power {}  knee {:>3}  onset {:>4}  shape {}  hold {:>2}  stab {:<3}  socd {socd} (gain {} %, decay {} ms)\n",
        TUNE_NAMES[index],
        t.zero,
        t.full,
        t.rate,
        t.power,
        t.knee,
        t.onset,
        f32::from(t.shape_halves) / 2.0,
        t.hold,
        if t.stab { "on" } else { "off" },
        t.velocity_gain,
        t.velocity_decay
    )
}

/// Sets one tuning (RAM), and reads it back: firmware without the opposing-key settings would drop them silently.
pub fn set(link: &(impl KnobLink + ?Sized), index: u8, t: Tune) -> Result<(), String> {
    expect_ok(link.knob(Request::Set(index, t))?)?;
    if get(link, index)? == t {
        Ok(())
    } else {
        Err("the board kept something else: its firmware is older than this tool".into())
    }
}

pub fn expect_ok(r: Response) -> Result<(), String> {
    match r {
        Response::Ack {
            status: Status::Ok, ..
        } => Ok(()),
        other => Err(format!("board refused: {other:?}")),
    }
}

pub fn get(link: &(impl KnobLink + ?Sized), index: u8) -> Result<Tune, String> {
    match link.knob(Request::Get(index))? {
        Response::Tune(_, t) => Ok(t),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

pub fn run(link: &impl KnobLink, cmd: &Cmd) -> Result<String, String> {
    match cmd {
        Cmd::Get => (0..NUM_TUNES)
            .map(|i| get(link, i as u8).map(|t| line(i, t)))
            .collect(),
        Cmd::Set { index, opts } => {
            let t = apply(get(link, *index)?, opts)?;
            set(link, *index, t)?;
            Ok(line(usize::from(*index), t) + "RAM only: `knob save` keeps it\n")
        }
        Cmd::Save => {
            expect_ok(link.knob(Request::Save)?)?;
            Ok("saved\n".into())
        }
        Cmd::Reset => {
            expect_ok(link.knob(Request::Defaults)?)?;
            Ok("default tunings (RAM only: `knob save` keeps them)\n".into())
        }
        Cmd::Speeds => {
            let speeds = speeds(link)?;
            let mut out = String::new();
            for (k, v) in speeds.iter().enumerate() {
                if *v > 0 {
                    let _ = writeln!(out, "{:<6} {v:>3} units/ms", KEY_IDS[k]);
                }
            }
            let n = speeds.iter().filter(|&&v| v > 0).count();
            let _ = writeln!(
                out,
                "{n} of {NUM_KEYS} keys measured; the others use the default"
            );
            Ok(out)
        }
    }
}

/// Every key's speed.
pub fn speeds(link: &impl KnobLink) -> Result<[u8; NUM_KEYS], String> {
    let mut all = [0; NUM_KEYS];
    let mut first = 0;
    while first < NUM_KEYS {
        match link.knob(Request::Speeds(first as u8))? {
            Response::Speeds { count, speeds, .. } if count > 0 => {
                let n = usize::from(count).min(NUM_KEYS - first);
                all[first..first + n].copy_from_slice(&speeds[..n]);
                first += n;
            }
            other => return Err(format!("unexpected answer {other:?}")),
        }
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use steno_common::knob::{KnobSettings, tune};
    use steno_common::protocol_knob::{PAGE_LEN, from_page, handle, to_page};

    use super::*;

    /// The board's side over the wire bytes.
    struct Fake(RefCell<(KnobSettings, Option<[u8; PAGE_LEN]>)>);

    impl KnobLink for Fake {
        fn knob(&self, req: Request) -> Result<Response, String> {
            let (settings, page) = &mut *self.0.borrow_mut();
            let got = Request::decode(&req.encode()).map_err(|e| format!("{e:?}"))?;
            let stored = settings.speeds;
            let (answer, save) = handle(got, settings, |k| stored[k]);
            if save {
                *page = Some(to_page(settings));
            }
            Response::decode(&req, &answer.encode()).ok_or_else(|| "bad answer".into())
        }
    }

    fn go(f: &Fake, line: &str) -> Result<String, String> {
        let args: Vec<String> = line.split_whitespace().map(String::from).collect();
        run(f, &parse(&args)?)
    }

    #[test]
    fn session() {
        let mut s = KnobSettings::DEFAULT;
        s.speeds[0] = 180;
        s.speeds[NUM_KEYS - 1] = 90;
        let f = Fake(RefCell::new((s, None)));
        let all = go(&f, "get").unwrap();
        assert_eq!(all.lines().count(), NUM_TUNES);
        assert!(
            all.contains("arrows      zero  750  full  950  rate 120"),
            "{all}"
        );
        go(
            &f,
            "set arrows --rate 80 --onset 200 --shape 1.5 --knee 60 --stab off",
        )
        .unwrap();
        let t = f.0.borrow().0.tunes[tune::ARROWS];
        assert_eq!((t.rate, t.onset, t.shape_halves, t.knee), (80, 200, 3, 60));
        let out = go(
            &f,
            "set scroll --socd depth --velocity-gain 250 --velocity-decay-ms 200",
        )
        .unwrap();
        assert!(
            out.contains("socd depth (gain 250 %, decay 200 ms)"),
            "{out}"
        );
        let t = f.0.borrow().0.tunes[tune::SCROLL];
        assert_eq!(
            (t.socd, t.velocity_gain, t.velocity_decay),
            (Socd::Depth, 250, 200)
        );
        assert!(go(&f, "set scroll --socd both").is_err());
        assert!(go(&f, "set scroll --velocity-decay-ms 0").is_err());
        assert!(go(&f, "set scroll --velocity-gain 401").is_err());
        assert!(go(&f, "set arrows --rate 200").is_err());
        assert!(go(&f, "set arrows --shape 1.2").is_err());
        assert!(go(&f, "set nothing --rate 2").is_err());
        assert!(f.0.borrow().1.is_none(), "not saved yet");
        go(&f, "save").unwrap();
        let page = f.0.borrow().1.unwrap();
        assert_eq!(from_page(&page), f.0.borrow().0);
        // a damaged page gives the defaults
        let mut bad = page;
        bad[10] ^= 1;
        assert_eq!(from_page(&bad), KnobSettings::DEFAULT);
        assert_eq!(from_page(&[0xFF; PAGE_LEN]), KnobSettings::DEFAULT);
        go(&f, "reset").unwrap();
        assert_eq!(f.0.borrow().0.tunes, KnobSettings::DEFAULT.tunes);
        let speeds = go(&f, "speeds").unwrap();
        assert!(speeds.contains("2 of 76 keys"), "{speeds}");
    }
}
