//! lykboard-bench: measurement tool for the lykboard (see firmware/docs/benchmarking.md for the test protocols).
//!
//! ```text
//! lykboard-bench rate    host-side report timing: polling rate, gaps, histogram (hidraw or evdev)
//! lykboard-bench noise   ADC noise of one key at rest: mean, RMS, peak-to-peak, effective bits
//! lykboard-bench sweep   raw reading against time during a slow press, linearity against a straight line
//! lykboard-bench repeat  N presses: statistics of the actuation point
//! lykboard-bench scan    scan time, period jitter, report latency and counters from the board's own timers
//! ```
//!
//! Everything but `rate` uses the board's read-only measurement mode over the vendor HID interface (protocol 3);
//! the mode is switched off again when the command ends. `--json` prints the summary as JSON, `--csv FILE` writes
//! the data behind it, `--selftest` runs against a simulated board (the real recorder code on scripted scans), with
//! no hardware.

// Same pedantic opt-outs as common/src/lib.rs, plus the float ones: this crate is numeric code.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self,
    clippy::suboptimal_flops,
    clippy::imprecise_flops,
    clippy::option_if_let_else,
    clippy::single_match_else,
    clippy::suspicious_operation_groupings
)]

mod analyze;
mod capture;
mod commands;
mod diag;
mod json;
mod link;
mod rate;
mod sim;
mod stats;

use std::io::BufWriter;
use std::process::ExitCode;

use steno_common::keytable::{KEY_IDS, NUM_KEYS};

use json::Analysis;

const USAGE: &str = "\
usage: lykboard-bench <command> [options] [--json] [--csv FILE] [--selftest]

commands:
  rate    [--seconds 300] [--evdev /dev/input/eventN] [--gaps FILE]
          timing of the board's keyboard reports as the PC receives them (hidraw, or the kernel's evdev timestamps)
  noise   --key K [--samples 20000] [--decimate 4]
          rest noise of one key (hands off): mean, RMS, peak-to-peak, effective bits
  sweep   [--key K | --key all] [--seconds 10] [--decimate N]
          raw reading against time during one slow press; straight-line fit of the downstroke
  repeat  --key K [--presses 50] [--seconds 120] [--decimate 1]
          actuation and release point of N presses, from the raw stream
  scan    [--seconds 10] [--decimate 8]
          scan time, start-to-start jitter, missed scans, report latency (the board's cycle counter)

K is a key id such as R3C4 or an index 0-75. --selftest alone runs every analysis against a simulated board and
checks the numbers; with a command it runs that command on the simulation.";

#[derive(Debug, PartialEq)]
enum Cmd {
    Rate {
        seconds: f64,
        evdev: Option<String>,
        gaps: Option<String>,
    },
    Noise {
        key: usize,
        samples: usize,
        decimate: u8,
    },
    Sweep {
        key: Option<usize>,
        seconds: f64,
        decimate: Option<u8>,
    },
    Repeat {
        key: usize,
        presses: usize,
        seconds: f64,
        decimate: u8,
    },
    Scan {
        seconds: f64,
        decimate: u8,
    },
    SelfTestAll,
    Help,
}

#[derive(Debug, PartialEq)]
struct Args {
    cmd: Cmd,
    json: bool,
    csv: Option<String>,
    selftest: bool,
}

fn parse_key(s: &str) -> Result<usize, String> {
    if let Some(i) = KEY_IDS.iter().position(|k| k.eq_ignore_ascii_case(s)) {
        return Ok(i);
    }
    match s.parse::<usize>() {
        Ok(i) if i < NUM_KEYS => Ok(i),
        _ => Err(format!(
            "unknown key {s:?} (an id such as R3C4, or 0-{})",
            NUM_KEYS - 1
        )),
    }
}

fn num<T: std::str::FromStr>(flag: &str, v: &str) -> Result<T, String> {
    v.parse()
        .map_err(|_| format!("{flag}: {v:?} is not a valid number"))
}

fn positive(flag: &str, v: &str) -> Result<f64, String> {
    let x: f64 = num(flag, v)?;
    if x > 0.0 && x.is_finite() {
        Ok(x)
    } else {
        Err(format!("{flag}: must be greater than 0"))
    }
}

fn parse(args: &[String]) -> Result<Args, String> {
    let (mut words, mut flags) = (Vec::new(), Vec::new());
    let (mut json, mut selftest) = (false, false);
    let mut it = args.iter().map(String::as_str);
    while let Some(a) = it.next() {
        match a {
            "--json" => json = true,
            "--selftest" => selftest = true,
            "-h" | "--help" => words.push("help"),
            f if f.starts_with("--") => {
                flags.push((f, it.next().ok_or_else(|| format!("{f} needs a value"))?));
            }
            w => words.push(w),
        }
    }
    let mut csv = None;
    let (mut seconds, mut key, mut samples, mut decimate, mut presses) =
        (None, None, None, None, None);
    let (mut evdev, mut gaps) = (None, None);
    let mut all_keys = false;
    for (f, v) in flags {
        match f {
            "--csv" => csv = Some(v.to_owned()),
            "--seconds" => seconds = Some(positive(f, v)?),
            "--key" if v == "all" => all_keys = true,
            "--key" => key = Some(parse_key(v)?),
            "--samples" => samples = Some(num::<usize>(f, v)?),
            "--presses" => presses = Some(num::<usize>(f, v)?),
            "--decimate" => {
                let d: u8 = num(f, v)?;
                if d == 0 {
                    return Err("--decimate: must be at least 1".into());
                }
                decimate = Some(d);
            }
            "--evdev" => evdev = Some(v.to_owned()),
            "--gaps" => gaps = Some(v.to_owned()),
            _ => return Err(format!("unknown option {f}")),
        }
    }
    let need_key = |c: &str| key.ok_or_else(|| format!("{c}: --key is required"));
    let cmd = match words.as_slice() {
        [] if selftest => Cmd::SelfTestAll,
        [] | ["help"] => Cmd::Help,
        ["rate"] => Cmd::Rate {
            seconds: seconds.unwrap_or(300.0),
            evdev,
            gaps,
        },
        ["noise"] => Cmd::Noise {
            key: need_key("noise")?,
            samples: samples.unwrap_or(20_000).max(100),
            decimate: decimate.unwrap_or(4),
        },
        ["sweep"] => Cmd::Sweep {
            key: if all_keys {
                None
            } else {
                Some(need_key("sweep")?)
            },
            seconds: seconds.unwrap_or(10.0),
            decimate,
        },
        ["repeat"] => Cmd::Repeat {
            key: need_key("repeat")?,
            presses: presses.unwrap_or(50).max(2),
            seconds: seconds.unwrap_or(120.0),
            decimate: decimate.unwrap_or(1),
        },
        ["scan"] => Cmd::Scan {
            seconds: seconds.unwrap_or(10.0),
            decimate: decimate.unwrap_or(8),
        },
        other => return Err(format!("unknown command: {}", other.join(" "))),
    };
    Ok(Args {
        cmd,
        json,
        csv,
        selftest,
    })
}

fn analysis(cmd: &Cmd, link: &dyn link::Link) -> Result<Analysis, String> {
    match *cmd {
        Cmd::Noise {
            key,
            samples,
            decimate,
        } => commands::noise(link, key, samples, decimate),
        Cmd::Sweep {
            key,
            seconds,
            decimate,
        } => commands::sweep(
            link,
            key,
            seconds,
            decimate.unwrap_or_else(|| if key.is_some() { 2 } else { 200 }),
        ),
        Cmd::Repeat {
            key,
            presses,
            seconds,
            decimate,
        } => commands::repeat(link, key, presses, seconds, decimate),
        Cmd::Scan { seconds, decimate } => commands::scan(link, seconds, decimate),
        _ => Err("not a device command".into()),
    }
}

fn emit(a: &Analysis, args: &Args) -> Result<(), String> {
    if args.json {
        println!("{}", a.summary.render());
    } else {
        print!("{}", a.summary.text());
    }
    if let Some(p) = &args.csv {
        std::fs::write(p, a.table.to_csv()).map_err(|e| format!("write {p}: {e}"))?;
        if !args.json {
            println!("data: {p} ({} rows)", a.table.rows.len());
        }
    }
    Ok(())
}

fn run_rate(
    args: &Args,
    seconds: f64,
    evdev: Option<&str>,
    gaps: Option<&str>,
) -> Result<Analysis, String> {
    let mut file = match gaps {
        Some(p) => Some(BufWriter::new(
            std::fs::File::create(p).map_err(|e| format!("create {p}: {e}"))?,
        )),
        None => None,
    };
    let (stats, source) = if args.selftest {
        let mut src = sim::SimEvents::new((seconds * 8000.0) as u64);
        (
            rate::run(&mut src, seconds, file.as_mut())?,
            "simulated 8 kHz".to_owned(),
        )
    } else if let Some(path) = evdev {
        let mut src = rate::EvdevEvents::open(path)?;
        (
            rate::run(&mut src, seconds, file.as_mut())?,
            format!("evdev {path}"),
        )
    } else {
        let mut src = rate::HidEvents::open()?;
        (
            rate::run(&mut src, seconds, file.as_mut())?,
            "hidraw keyboard interface".to_owned(),
        )
    };
    if let Some(mut f) = file {
        std::io::Write::flush(&mut f).map_err(|e| e.to_string())?;
    }
    stats.analysis(&source)
}

fn run(args: &Args) -> Result<(), String> {
    match &args.cmd {
        Cmd::Help => {
            println!("{USAGE}");
            Ok(())
        }
        Cmd::SelfTestAll => {
            let mut failed = 0;
            for (name, r) in sim::selftest() {
                match r {
                    Ok(()) => println!("PASS  {name}"),
                    Err(e) => {
                        failed += 1;
                        println!("FAIL  {name}: {e}");
                    }
                }
            }
            if failed == 0 {
                Ok(())
            } else {
                Err(format!("{failed} self-test checks failed"))
            }
        }
        Cmd::Rate {
            seconds,
            evdev,
            gaps,
        } => emit(
            &run_rate(args, *seconds, evdev.as_deref(), gaps.as_deref())?,
            args,
        ),
        cmd => {
            let a = if args.selftest {
                let scenario = match cmd {
                    Cmd::Noise { .. } => sim::Scenario::Rest,
                    Cmd::Sweep { .. } => sim::Scenario::Sweep,
                    Cmd::Repeat { .. } => sim::Scenario::Repeat,
                    _ => sim::Scenario::Scan,
                };
                analysis(cmd, &sim::SimDevice::new(scenario, 1))?
            } else {
                analysis(cmd, &link::HidLink::open()?)?
            };
            emit(&a, args)
        }
    }
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("lykboard-bench: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if args.json {
                println!(
                    "{}",
                    json::obj([("ok", json::J::Bool(false)), ("error", json::s(&e))]).render()
                );
            }
            eprintln!("lykboard-bench: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn parses_commands() {
        let p = parse(&a("noise --key R3C4 --samples 500 --json --csv out.csv")).unwrap();
        assert!(p.json);
        assert_eq!(p.csv.as_deref(), Some("out.csv"));
        assert!(matches!(
            p.cmd,
            Cmd::Noise {
                samples: 500,
                decimate: 4,
                ..
            }
        ));
        assert!(matches!(
            parse(&a("sweep --key all")).unwrap().cmd,
            Cmd::Sweep { key: None, .. }
        ));
        assert!(matches!(
            parse(&a("repeat --key 5 --presses 30 --decimate 2"))
                .unwrap()
                .cmd,
            Cmd::Repeat {
                key: 5,
                presses: 30,
                decimate: 2,
                ..
            }
        ));
        assert!(matches!(
            parse(&a("scan")).unwrap().cmd,
            Cmd::Scan { decimate: 8, .. }
        ));
        assert!(matches!(
            parse(&a("rate --evdev /dev/input/event3 --seconds 60")).unwrap().cmd,
            Cmd::Rate { seconds, .. } if seconds == 60.0
        ));
        assert_eq!(parse(&a("--selftest")).unwrap().cmd, Cmd::SelfTestAll);
        assert_eq!(parse(&a("")).unwrap().cmd, Cmd::Help);
    }

    #[test]
    fn rejects_bad_input() {
        for l in [
            "noise",
            "noise --key R99C99",
            "noise --key 5 --samples many",
            "repeat",
            "scan --decimate 0",
            "scan --seconds -1",
            "scan --seconds",
            "scan --frobnicate 1",
            "launch",
        ] {
            assert!(parse(&a(l)).is_err(), "{l}");
        }
    }

    #[test]
    fn selftest_passes_on_every_analysis() {
        for (name, r) in sim::selftest() {
            assert_eq!(r, Ok(()), "{name}");
        }
    }

    #[test]
    fn commands_run_on_the_simulation_with_json_and_csv() {
        for (line, test) in [
            ("noise --key 10 --samples 2000 --selftest", "noise"),
            ("sweep --key 10 --seconds 6 --selftest", "sweep"),
            ("repeat --key 10 --presses 10 --selftest", "repeat"),
            ("scan --seconds 2 --selftest", "scan"),
        ] {
            let args = parse(&a(line)).unwrap();
            let scenario = match test {
                "noise" => sim::Scenario::Rest,
                "sweep" => sim::Scenario::Sweep,
                "repeat" => sim::Scenario::Repeat,
                _ => sim::Scenario::Scan,
            };
            let r = analysis(&args.cmd, &sim::SimDevice::new(scenario, 9)).unwrap();
            let j = r.summary.render();
            assert!(
                j.starts_with('{') && j.contains(&format!("\"test\":\"{test}\"")),
                "{j}"
            );
            assert!(!r.table.rows.is_empty(), "{test}: no csv rows");
            let csv = r.table.to_csv();
            assert_eq!(csv.lines().count(), r.table.rows.len() + 1);
            assert_ne!(r.summary.text(), "");
        }
    }

    #[test]
    fn analyses_refuse_unusable_captures() {
        use steno_common::debug::Sample;
        let s = |seq: u32, raw: u16| Sample { seq, key: 3, raw };
        // key down during the noise test
        let v: Vec<Sample> = (0..200)
            .map(|i| s(i, 0x03E8 | if i == 50 { 0x8000 } else { 0 }))
            .collect();
        assert!(
            analyze::noise(&v, 3, 125e-6, None)
                .unwrap_err()
                .contains("at rest")
        );
        assert!(analyze::noise(&v[..10], 3, 125e-6, None).is_err());
        // a flat line is not a sweep
        let flat: Vec<Sample> = (0..300).map(|i| s(i, 1000)).collect();
        assert!(analyze::sweep(&flat, Some(3), 125e-6).is_err());
        // no presses
        assert!(analyze::repeat(&flat, 3, 1, None).is_err());
    }

    #[test]
    fn effective_bits_of_an_ideal_converter_is_twelve() {
        assert!((analyze::effective_bits(1.0 / 12f64.sqrt()) - 12.0).abs() < 1e-9);
        assert!((analyze::effective_bits(0.0) - 12.0).abs() < 1e-9);
        assert!((analyze::effective_bits(4.0 / 12f64.sqrt()) - 10.0).abs() < 1e-9);
    }

    #[test]
    fn json_escapes_and_numbers() {
        use json::{J, i, n, obj, s};
        let j = obj([
            ("a", s("x\"y\n")),
            ("b", n(1.5)),
            ("c", i(-3)),
            ("d", J::Bool(true)),
            ("e", n(f64::NAN)),
        ]);
        assert_eq!(
            j.render(),
            "{\"a\":\"x\\\"y\\n\",\"b\":1.5,\"c\":-3,\"d\":true,\"e\":null}"
        );
        assert!(j.text().contains("b: 1.5"));
    }
}
