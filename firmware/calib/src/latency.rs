//! `lykboard-calib latency wasd`: how long W, A, S and D take from their actuation point to the host, measured by the
//! board itself (`steno_common::wasd_meter`) with each of the scan's switches off and on, while the owner taps them.
//!
//! Every row sets the switches (RAM only), waits for the scan to settle, asks for a few seconds of tapping and reads
//! the meter and the fast path's page (`Diag` 12 and 11). At the end, or on Ctrl-C, the switches are put back as they
//! were and what was typed into the terminal meanwhile is thrown away. The board has to be in the gaming profile.

use std::fmt::Write as _;
use std::io::Write as _;
use std::time::{Duration, Instant};

use radio_link::vendor::{Request as Vendor, bench, result};
use steno_common::diag::{DiagMeter, DiagWasd, wasd_state};
use steno_common::profile::GAMING_SLOT;
use steno_common::protocol::{Request, Response};
use steno_common::wasd::{PREDICT_US, flag};
use steno_common::wasd_meter::{HIST_US, Timed};

use crate::profiles::Link;
use crate::radio::Device;

pub const USAGE: &str = "\
usage: lykboard-calib latency wasd [SECONDS]    each switch in turn, SECONDS of tapping each (default 5)
       lykboard-calib latency wasd set [fast] [rc] [quick] [predict] [margin=US]    the switches for playing
       lykboard-calib latency wasd off          all of them off again (so does a power cycle)
";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    Measure { seconds: u32 },
    Set { flags: u8, margin: u8 },
}

pub fn parse(args: &[String]) -> Result<Cmd, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["wasd"] => Ok(Cmd::Measure { seconds: 5 }),
        ["wasd", "off"] => Ok(Cmd::Set {
            flags: 0,
            margin: 0,
        }),
        ["wasd", "set", which @ ..] if !which.is_empty() => {
            let (mut flags, mut margin) = (0, 0);
            for w in which {
                flags |= match *w {
                    "fast" => flag::FAST,
                    "rc" => flag::RC,
                    "quick" => flag::QUICK,
                    "predict" => flag::PREDICT,
                    m => {
                        margin = m
                            .strip_prefix("margin=")
                            .and_then(|m| m.parse().ok())
                            .filter(|m| (1..=60).contains(m))
                            .ok_or_else(|| format!("'{m}' is no switch\n{USAGE}"))?;
                        0
                    }
                };
            }
            if flags & flag::FAST == 0 {
                return Err("the others only work with 'fast'".into());
            }
            Ok(Cmd::Set { flags, margin })
        }
        ["wasd", n] => n
            .parse()
            .ok()
            .filter(|n| (1..=60).contains(n))
            .map(|seconds| Cmd::Measure { seconds })
            .ok_or_else(|| USAGE.into()),
        _ => Err(USAGE.into()),
    }
}

/// A row of the comparison.
struct Case {
    name: &'static str,
    flags: u8,
    lead: bool,
}

const CASES: [Case; 6] = [
    Case {
        name: "as it ships (all off)",
        flags: 0,
        lead: false,
    },
    Case {
        name: "newest reading (diag lead)",
        flags: 0,
        lead: true,
    },
    Case {
        name: "fast path",
        flags: flag::FAST,
        lead: false,
    },
    Case {
        name: "fast path, RC undone",
        flags: flag::FAST | flag::RC,
        lead: false,
    },
    Case {
        name: "... and quick releases",
        flags: flag::FAST | flag::RC | flag::QUICK,
        lead: false,
    },
    Case {
        name: "... and prediction",
        flags: flag::FAST | flag::RC | flag::QUICK | flag::PREDICT,
        lead: false,
    },
];

/// What was read after a row's tapping.
#[derive(Clone, Copy, Default)]
struct Row {
    meter: DiagMeter,
    path: DiagWasd,
}

pub fn run(b: &(impl Device + Link), cmd: Cmd) -> Result<String, String> {
    let (flags, margin) = switches(b, None)?;
    let seconds = match cmd {
        Cmd::Set { flags, margin } => {
            switches(b, Some((flags, margin)))?;
            return Ok(if flags == 0 {
                "The WASD switches are off.\n".into()
            } else {
                "Set, in the gaming profile, until the next power-up (`latency wasd off` ends it; `diag` says whether it runs).\n".into()
            });
        }
        Cmd::Measure { seconds } => seconds,
    };
    if active_slot(b)? != GAMING_SLOT {
        return Err(
            "the board is not in the gaming profile: switch to it (keymux may do that by the window in front), then run this again"
                .into(),
        );
    }
    let status = Device::exchange(b, &Vendor::Status.encode())?;
    let bench_before = status[17];
    let terminal = Quiet::enter();
    let measured = measure(b, bench_before, margin, seconds, &terminal);
    // whatever happened: as it was
    let back = (
        switches(b, Some((flags, margin))),
        set_bench(b, bench_before),
    );
    drop(terminal);
    let rows = measured?;
    back.0?;
    back.1?;
    Ok(table(&rows))
}

/// One pass through the rows; it stops at Ctrl-C with what it has.
fn measure(
    b: &(impl Device + Link),
    bench_before: u8,
    margin: u8,
    seconds: u32,
    terminal: &Quiet,
) -> Result<Vec<(&'static str, Row)>, String> {
    println!(
        "Tap W, A, S and D as in a game, A and D against each other too. Each switch in turn, {seconds} s each.\r"
    );
    let mut rows = Vec::new();
    for (n, case) in CASES.iter().enumerate() {
        let lead = if case.lead { bench::LEAD } else { 0 };
        set_bench(b, bench_before & !(bench::LEAD | bench::SOF_FOLLOW) | lead)?;
        switches(b, Some((case.flags | flag::METER, margin)))?;
        print!("{}/{}  {}: hands off ...", n + 1, CASES.len(), case.name);
        let _ = std::io::stdout().flush();
        // the lock (4 ms), the scan steered to its place (50 ms), the keys taken over
        if terminal.wait(Duration::from_millis(1500)) {
            break;
        }
        // the counts start with the tapping
        switches(b, Some((case.flags | flag::METER, margin)))?;
        print!(" tap now ...");
        let _ = std::io::stdout().flush();
        let stopped = terminal.wait(Duration::from_secs(seconds.into()));
        let row = Row {
            meter: match b.call(Request::Diag { page: 12 })? {
                Response::DiagMeter(m) => m,
                other => return Err(format!("unexpected answer {other:?}")),
            },
            path: match b.call(Request::Diag { page: 11 })? {
                Response::DiagWasd(p) => p,
                other => return Err(format!("unexpected answer {other:?}")),
            },
        };
        println!(
            " {} presses, {} releases\r",
            row.meter.press.n, row.meter.release.n
        );
        rows.push((case.name, row));
        if stopped {
            break;
        }
        if active_slot(b)? != GAMING_SLOT {
            return Err("the board left the gaming profile while measuring".into());
        }
    }
    Ok(rows)
}

fn active_slot(b: &impl Link) -> Result<usize, String> {
    match b.call(Request::ProfileInfo)? {
        Response::ProfileInfo(i) => Ok(i.active.into()),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

/// Reads or sets the switches and the margin; what is in force after it.
fn switches(b: &impl Device, set: Option<(u8, u8)>) -> Result<(u8, u8), String> {
    let a = b.exchange(&Vendor::Wasd(set).encode())?;
    if a[1] != result::OK || set.is_some_and(|s| s != (a[19], a[20])) {
        return Err(
            "the keyboard does not know the WASD fast path: its firmware is from before it; flash the current one"
                .into(),
        );
    }
    Ok((a[19], a[20]))
}

fn set_bench(b: &impl Device, flags: u8) -> Result<(), String> {
    let a = b.exchange(&Vendor::Bench(flags).encode())?;
    if a[17] == flags {
        Ok(())
    } else {
        Err("the keyboard did not take the bench switches".into())
    }
}

/// The comparison. The times are the board's own estimate from the key crossing its point to the host having the
/// report (`steno_common::wasd_meter`).
fn table(rows: &[(&str, Row)]) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "\nus from the key crossing its point (estimated by the board from its own readings) to the host having the report\n"
    );
    let _ = writeln!(
        s,
        "{:<28} {:>7} {:>16} {:>7} {:>9} {:>16} {:>7}   the fast path",
        "", "press", "least / most", "<= 100", "release", "least / most", "<= 100"
    );
    let cells = |t: &Timed| {
        if t.n == 0 {
            return ("-".to_string(), "-".to_string(), "-".to_string());
        }
        let quick: u32 = t
            .hist
            .iter()
            .zip(HIST_US)
            .filter(|(_, edge)| *edge <= 100)
            .map(|(&n, _)| u32::from(n))
            .sum();
        (
            t.mean_us().to_string(),
            format!("{} / {}", t.min, t.max),
            format!("{} %", quick * 100 / u32::from(t.n)),
        )
    };
    for (name, r) in rows {
        let (p, r2) = (cells(&r.meter.press), cells(&r.meter.release));
        let _ = writeln!(
            s,
            "{name:<28} {:>7} {:>16} {:>7} {:>9} {:>16} {:>7}   {}",
            p.0,
            p.1,
            p.2,
            r2.0,
            r2.1,
            r2.2,
            path(&r.path)
        );
    }
    let socd: u32 = rows.iter().map(|(_, r)| u32::from(r.meter.socd)).sum();
    let n: u32 = rows
        .iter()
        .map(|(_, r)| u32::from(r.meter.press.n) + u32::from(r.meter.release.n))
        .sum();
    let _ = writeln!(
        s,
        "\n{n} edges timed; {socd} that SOCD made or took away are left out. A row under about 50 presses says little: one press is good to about 50 us, the mean of many to a few."
    );
    let _ = writeln!(
        s,
        "\"prediction\" reports a press up to {PREDICT_US} us before the key is at its point: that part of its number is not delay removed.\n\"quick releases\" may let go and press again when a key rebounds hard: watch the edges against your taps.\nThe switches are back as they were. To play with one: `lykboard-calib latency wasd set fast rc`"
    );
    s
}

/// The fast path's column: what it did, or why it did not.
fn path(d: &DiagWasd) -> String {
    if d.flags & flag::FAST == 0 {
        return "off".into();
    }
    if d.fault != 0 {
        return format!(
            "OFF: ADC{} did not finish a conversion (until the next power-up)",
            d.fault
        );
    }
    if d.arms == 0 && d.state & wasd_state::ARMED == 0 {
        let missing: Vec<&str> = [
            (wasd_state::HIGH_SPEED, "USB is not high speed"),
            (wasd_state::TIMER, "the timer does not scan"),
            (
                wasd_state::LOCKED,
                "the scan is not held to the host's frames (no lock, no key report yet, or not steered)",
            ),
        ]
        .iter()
        .filter(|(bit, _)| d.state & bit == 0)
        .map(|(_, why)| *why)
        .collect();
        return if missing.is_empty() {
            "NOT USED: the profile's W A S D are not something it stands in for (docs/wasd-latency.md)"
                .into()
        } else {
            format!("NOT USED: {}", missing.join(", "))
        };
    }
    let late = if d.taken == 0 {
        "-".to_string()
    } else {
        format!("{:.1} %", 100.0 * f64::from(d.late) / f64::from(d.taken))
    };
    format!(
        "{} reports, missed their token {late} (margin {} us), visit {:.1} / {:.1} us, {} refuted, scan {:.1} us off its place",
        d.reports,
        d.margin_us,
        f64::from(d.visit_mean_q4) / 16.0,
        f64::from(d.visit_max_q4) / 16.0,
        d.refuted,
        f64::from(d.off_q4) / 16.0
    )
}

/// The fast path's lines for `diag`; nothing while its switches are off.
pub fn format_diag(d: &DiagWasd) -> String {
    if d.flags == 0 {
        return String::new();
    }
    let on = |bit: u8, name: &str| {
        if d.flags & bit != 0 {
            format!(", {name}")
        } else {
            String::new()
        }
    };
    format!(
        "WASD path     {}{}{}{}{}: {}; {} visits, {} steps of moving keys, {} edges; taken over {} times; steering skipped {}, reports sent again {}, frame starts behind a visit {}\n",
        if d.state & wasd_state::ARMED != 0 {
            "runs"
        } else {
            "waits (gaming profile, all four keys up)"
        },
        on(flag::RC, "RC undone"),
        on(flag::QUICK, "quick releases"),
        on(flag::PREDICT, "prediction"),
        on(flag::METER, "meter"),
        path(d),
        d.visits,
        d.steps,
        d.edges,
        d.arms,
        d.skipped,
        d.healed,
        d.behind
    )
}

/// The terminal without echo, line editing or signals: what is tapped goes nowhere.
struct Quiet(Option<libc::termios>);

impl Quiet {
    #[allow(unsafe_code)]
    fn enter() -> Self {
        // SAFETY: plain termios calls on standard input with a structure they fill in.
        unsafe {
            let mut saved: libc::termios = std::mem::zeroed();
            if libc::isatty(0) == 0 || libc::tcgetattr(0, &raw mut saved) != 0 {
                return Self(None);
            }
            let mut raw = saved;
            raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG);
            raw.c_cc[libc::VMIN] = 0;
            raw.c_cc[libc::VTIME] = 0;
            Self((libc::tcsetattr(0, libc::TCSANOW, &raw const raw) == 0).then_some(saved))
        }
    }

    /// Waits; true when Ctrl-C was pressed.
    #[allow(unsafe_code)]
    fn wait(&self, how_long: Duration) -> bool {
        let end = Instant::now() + how_long;
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
            if self.0.is_some() {
                let mut buf = [0u8; 256];
                // SAFETY: reads at most the buffer's length into it; VMIN 0: it never blocks.
                let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
                if n > 0 && buf[..n as usize].contains(&3) {
                    return true;
                }
            }
        }
        false
    }
}

impl Drop for Quiet {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if let Some(saved) = self.0 {
            // SAFETY: as `enter`; the settings are the ones it read.
            unsafe {
                libc::tcflush(0, libc::TCIFLUSH);
                libc::tcsetattr(0, libc::TCSANOW, &raw const saved);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn arguments() {
        assert_eq!(parse(&args("wasd")), Ok(Cmd::Measure { seconds: 5 }));
        assert_eq!(parse(&args("wasd 12")), Ok(Cmd::Measure { seconds: 12 }));
        assert_eq!(
            parse(&args("wasd set fast rc margin=14")),
            Ok(Cmd::Set {
                flags: flag::FAST | flag::RC,
                margin: 14
            })
        );
        assert_eq!(
            parse(&args("wasd off")),
            Ok(Cmd::Set {
                flags: 0,
                margin: 0
            })
        );
        for bad in [
            "",
            "wasd 0",
            "wasd set",
            "wasd set rc",
            "wasd set fast margin=90",
            "qwer",
        ] {
            assert!(parse(&args(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_table_says_what_ran_and_what_did_not() {
        let timed = |n: u16, mean: i32| Timed {
            n,
            sum: mean * i32::from(n),
            min: (mean - 60) as i16,
            max: (mean + 90) as i16,
            hist: [0, n / 2, n - n / 2, 0, 0, 0, 0, 0],
        };
        let off = Row {
            meter: DiagMeter {
                press: timed(80, 430),
                release: timed(79, 410),
                alone: 1,
                socd: 7,
            },
            path: DiagWasd::default(),
        };
        let on = Row {
            meter: DiagMeter {
                press: timed(80, 118),
                release: Timed::default(),
                alone: 0,
                socd: 7,
            },
            path: DiagWasd {
                flags: flag::FAST | flag::METER,
                state: wasd_state::ARMED,
                arms: 1,
                reports: 160,
                taken: 150,
                late: 3,
                margin_us: 10,
                visit_mean_q4: 16 * 7,
                visit_max_q4: 16 * 14,
                ..DiagWasd::default()
            },
        };
        let mut not = on;
        not.path.arms = 0;
        not.path.state = wasd_state::HIGH_SPEED | wasd_state::TIMER;
        let t = table(&[("as it ships", off), ("fast path", on), ("again", not)]);
        assert!(t.contains("430") && t.contains("370 / 520"), "{t}");
        assert!(
            t.contains("118") && t.contains("50 %") && t.contains("2.0 %"),
            "{t}"
        );
        assert!(t.contains("not held to the host's frames"), "{t}");
        assert!(t.contains("319 edges timed"), "{t}");
        assert_eq!(format_diag(&DiagWasd::default()), "");
        assert!(format_diag(&on.path).contains("runs, meter"));
    }
}
