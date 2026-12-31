//! lykboard-calib: per-key calibration and sensor status for the lykboard, over its vendor HID interface.
//!
//! ```text
//! lykboard-calib info         board, firmware version, calibration state, scan time
//! lykboard-calib status       per key: raw, rest, bottom, span, rest noise, held-down noise, clipping margin; then the faults
//! lykboard-calib diag         the board's fault counters, self-test, USB and SOF-lock state, suspend policy
//! lykboard-calib calibrate    rest (hands off), then press every key to the bottom once; stores the page in flash
//! lykboard-calib reset        erase the stored calibration
//! lykboard-calib learn        per key: what the range learner knows (state, rest, bottom, span in mm, presses, noise,
//!                             spring speed); live
//! lykboard-calib wipe [KEY..] wipe the calibration of the keys (all without a key): back to learning
//! lykboard-calib calibrate noswitch [--clear] KEY..   keys with no switch fitted: a fixed calibration (1.5 V / 0.4 V)
//!                             that never types without a magnet; `--clear` sends them back to learning
//! lykboard-calib bootloader   reboot the board into its DFU bootloader
//! lykboard-calib profile ...  live sensitivity profiles (list, get, set, activate, save, defaults)
//! lykboard-calib socd ...     SOCD pairs (get, set); see `profile` and `socd` in the usage text
//! lykboard-calib brain ...    the brain (rev B): status, flash, recover, bootlog; `dict push`, `lexicon push` (brain.rs)
//! lykboard-calib dict put ...  the brain's dictionary overlay: put, del, revert, get, list, overlay status / clear;
//!                              `settings fingerprint` (dictsync.rs, docs/board-sync.md)
//! ```
//!
//! Key names come from the same generated key table as the firmware; `info` warns when the board was built from a
//! different table (TABLE_HASH), in which case the names may not match.

// Same pedantic opt-outs as common/src/lib.rs.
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
    clippy::unused_self
)]

mod brain;
mod config;
mod crackfit;
mod dictsync;
mod gametune;
mod kc;
mod keymaps;
mod knobs;
mod latency;
mod leds;
mod practice;
mod profiles;
mod radio;
mod radio_swd;
mod radio_update;
mod ronlite;
mod stroke;
mod typetest;

use std::fmt::Write as _;
use std::io::{BufRead, Write as _};
use std::process::ExitCode;
use std::thread::sleep;
use std::time::{Duration, Instant};

use hidapi::{HidApi, HidDevice};
use steno_common::calib::{
    ADC_MAX, CLIP_MARGIN, HELD_NOISY_PM, Kept, NO_SWITCH_BOTTOM_MV, NO_SWITCH_MARGIN,
    NO_SWITCH_REST_MV, NOISY_REST_P2P, Phase, counts_to_mv, no_switch_rest_below,
};
use steno_common::dry;
use steno_common::keymap::{BASE, legend};
use steno_common::keytable::{KEY_IDS, NUM_KEYS, TABLE_HASH};
use steno_common::learn::LearnState;
use steno_common::protocol::{
    self, Info, KEYS_PER_LEARN, KEYS_PER_STATUS, KeyStatus, LearnEntry, REPORT_LEN, Request,
    Response, Status, Target, flag, flag2,
};
use steno_common::protocol_keymap as pk;
use steno_common::settings::{TRAVEL_FULL, TRAVEL_MM100, travel_mm100};
use steno_common::usb_ids;

const USAGE: &str = "\
usage: lykboard-calib <command> [--yes]
       lykboard-calib --version     this tool's version (the board's firmware version: `info`)

commands:
  info         board, firmware version, calibration state, scan time
  status       per key: raw, rest, bottom, span, rest noise, held-down noise, clipping margin; then the board's faults (as `diag`)
  diag         faults and counters: ADC timeouts, DMA restarts, late scans, report drops, boot self-test, reset cause,
               stack, USB core and PHY, SOF lock, suspend, save stall, the scan loop's times and its rest passes;
               `diag sampler [timer|loop]`: the timer or the scan task's loop takes the samples (RAM only);
               `diag suspend [keep|gate]`; `diag passes [full|rest]`: every scan pass in full, to compare (RAM only)
  dry on|off|status   dry mode (RAM only): the board keeps working (layers, depth, LEDs) but sends nothing to the host;
               `dry on [--seconds N]` keeps it on while it runs (the board ends dry 2 s after the last beat, and at
              once on Esc x3 or Fn x5)
  calibrate    rest (hands off the board), then press every key to the bottom and lean on it for a second; saves to flash
  calibrate save   partial save of a running calibration (also one started on the web page): every key's rest once
               the hands-off phase is done, the bottom of each key pressed and leant on; the others keep theirs.
               Ctrl-C in `calibrate` does the same (before the rest is done it cancels and saves nothing)
  reset        erase the stored calibration (asks first unless --yes)
  learn        per key, live: the range learner's state (learning, confident, clamped, locked), direction, rest,
               bottom, span, presses, rest and held-down noise, spring speed; distances also in mm (3.50 mm travel)
  wipe [KEY..] wipe the calibration of the named keys (R1C1 or an index; all keys without one, asks first unless --yes):
               they learn again from the next presses and lock in on their own
  calibrate noswitch KEY.. [--rest-mv 1500] [--bottom-mv 400] [--force]
               keys with no switch fitted: a fixed calibration (rest 1.5 V, bottom 0.4 V by default, converted with the
               board's measured 3V3A), stored. A bare sensor reads about half the supply, past that rest, so the key
               reads depth 0 and never types; only a magnet held to it moves it. Nothing learns it, and `calibrate`
               does not wait for it (pressing it there does replace it). Refused for a key that reads within 64
               counts (about 50 mV) of the rest or past it (it would read pressed) unless --force
  calibrate noswitch --clear KEY..
               a switch was fitted: those keys go back to learning (from their reading now), stored
  bootloader   reboot the board into its DFU bootloader
  profile ...  live sensitivity profiles, socd ...  SOCD pairs, wasd ...  analog WASD, bind ...  depth binds (below)
  gametune ... the gaming keys on the least travel their own noise allows: dry run, on, off, save (below)
  keymap ...   keymaps, layer ...  layer priorities, modtap ...  mod-tap settings, mode ...  key modes,
  taps         tap statistics, heartbeat  host heartbeat and switch state (below)
  brain ...    the brain (rev B): status, flash, recover, bootlog; dict push, lexicon push, unicode (below)
  dict put|del|revert|get|list|overlay ...   live dictionary edits on the brain; settings fingerprint (below)
  leds ...     the key LEDs: get, on, off, set, save, defaults, test (below)
  radio ...    wireless board and dongle: status, pair, mode, hosts, host, pair-slot, forget-slot, forget, battery-leds (below)
  stream       print the live depth stream (analog data for a host program)
               [--every N] [--seconds S] [--csv] [--deadband N --heartbeat MS: activity filter]
  latency wasd [SECONDS]   how long W A S D take from their actuation point to the host, measured by the board with
              each of the scan's switches off and on while you tap them; `latency wasd set fast [rc] [quick]
              [predict]` turns the WASD fast path on for playing (RAM only), `latency wasd off` off
  typetest ... characters lost between the typer and the screen: THE BOARD TYPES a test text, every layer counted;
               `typetest watch` only counts what the board types on its own (below)

The board must run the lykboard app firmware (USB 1209:0001). On Linux the hidraw node needs a udev rule,
see firmware/tools/50-lykboard.rules.";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Command {
    Info,
    /// `stroke practice`: the tuning session.
    Practice {
        dict: Option<String>,
        cycles: usize,
        /// Only the rounds of one finger on two keys.
        crack: bool,
    },
    /// `stroke practice-report DIR`.
    PracticeReport {
        dir: String,
    },
    Status,
    Diag,
    /// Read (`None`) or set the USB suspend policy (RAM only).
    Suspend(Option<steno_common::suspend::Policy>),
    /// Read (`None`) or set whether every scan pass runs in full (RAM only; `radio::full_passes`).
    Passes(Option<bool>),
    /// Read (`None`) or set whether the scan task's loop takes the samples instead of the timer (RAM only;
    /// `radio::loop_scan`).
    Sampler(Option<bool>),
    /// Read (`None`) or set whether a key edge's report goes first (RAM only; `radio::bench_switch`).
    First(Option<bool>),
    /// Read (`None`) or set whether a moving key's newest reading decides (RAM only; `radio::bench_switch`).
    Lead(Option<bool>),
    /// Read (`None`) or set whether the scan follows the host's start of frame (RAM only; `radio::sof_follow`).
    Sof(Option<bool>),
    /// Dry mode (RAM only): `on` beats until the end of `seconds` (or until the tool is stopped), `off`, `status`.
    Dry {
        mode: u8,
        millis: Option<u32>,
    },
    Calibrate,
    /// End a running calibration (started here, in another terminal or on the web page) and store the keys done.
    CalibrateSave,
    Reset {
        yes: bool,
    },
    Learn,
    /// Keys to wipe; empty: every key.
    Wipe {
        keys: Vec<usize>,
        yes: bool,
    },
    /// Keys with no switch fitted: a fixed calibration (`clear`: back to learning).
    NoSwitch {
        keys: Vec<usize>,
        clear: bool,
        force: bool,
        rest_mv: u16,
        bottom_mv: u16,
    },
    Bootloader,
    Profiles {
        cmd: profiles::Cmd,
        json: bool,
    },
    Keymaps {
        cmd: keymaps::Cmd,
        json: bool,
    },
    Brain(brain::Cmd),
    Sync(dictsync::Cmd),
    Leds(leds::Cmd),
    Knobs(knobs::Cmd),
    Config(config::Cmd),
    Radio(radio::Cmd),
    TypeTest(typetest::Cmd),
    /// The movement keys' latency, switch by switch, and the switches.
    Latency(latency::Cmd),
    Stream {
        every: u16,
        millis: u32,
        csv: bool,
        deadband: u16,
        heartbeat: u16,
    },
    Help,
}

/// `--version` or `-V` alone (`dict push FILE --version N` is the dictionary's version, so only on its own).
fn is_version_request(args: &[String]) -> bool {
    matches!(args, [a] if a == "--version" || a == "-V")
}

fn parse_args(args: &[String]) -> Result<Command, String> {
    if args.first().map(String::as_str) == Some("stroke") {
        match args.get(1).map(String::as_str) {
            Some("practice") => {
                let (mut dict, mut cycles, mut crack) = (None, 1usize, false);
                let mut it = args[2..].iter();
                while let Some(a) = it.next() {
                    match a.as_str() {
                        "--crack" => crack = true,
                        "--dict" => dict = Some(it.next().ok_or("--dict needs a folder")?.clone()),
                        "--rounds" => {
                            cycles = it
                                .next()
                                .and_then(|v| v.parse().ok())
                                .filter(|&v| (1..=10).contains(&v))
                                .ok_or("--rounds needs 1 to 10 (times through the rounds)")?;
                        }
                        other => return Err(format!("stroke practice: unknown option {other}")),
                    }
                }
                return Ok(Command::Practice {
                    dict,
                    cycles,
                    crack,
                });
            }
            Some("practice-report") => {
                return match &args[2..] {
                    [dir] => Ok(Command::PracticeReport { dir: dir.clone() }),
                    _ => Err("stroke practice-report DIR".into()),
                };
            }
            _ => {}
        }
    }
    if let Some(group @ ("profile" | "socd" | "wasd" | "bind" | "stroke" | "gametune")) =
        args.first().map(String::as_str)
    {
        return Ok(Command::Profiles {
            cmd: profiles::parse(group, &args[1..])?,
            json: args.iter().any(|a| a == "--json"),
        });
    }
    if let Some(group @ ("keymap" | "layer" | "modtap" | "mode" | "taps" | "heartbeat")) =
        args.first().map(String::as_str)
    {
        return Ok(Command::Keymaps {
            cmd: keymaps::parse(group, &args[1..])?,
            json: args.iter().any(|a| a == "--json"),
        });
    }
    if let Some(group @ ("dict" | "settings")) = args.first().map(String::as_str)
        && dictsync::handles(group, args.get(1).map(String::as_str))
    {
        return dictsync::parse(group, &args[1..]).map(Command::Sync);
    }
    if let Some(group @ ("brain" | "dict" | "lexicon" | "unicode")) =
        args.first().map(String::as_str)
    {
        return brain::parse(group, &args[1..]).map(Command::Brain);
    }
    if args.first().map(String::as_str) == Some("leds") {
        return leds::parse(&args[1..]).map(Command::Leds);
    }
    if args.first().map(String::as_str) == Some("radio") {
        return radio::parse(&args[1..]).map(Command::Radio);
    }
    if args.first().map(String::as_str) == Some("usb") {
        return Err(USB_HUBMODE_GONE.into());
    }
    if args.first().map(String::as_str) == Some("latency") {
        return latency::parse(&args[1..]).map(Command::Latency);
    }
    if args.first().map(String::as_str) == Some("typetest") {
        return typetest::parse(&args[1..]).map(Command::TypeTest);
    }
    if args.first().map(String::as_str) == Some("config") {
        return config::parse(&args[1..]).map(Command::Config);
    }
    if args.first().map(String::as_str) == Some("knob") {
        return knobs::parse(&args[1..]).map(Command::Knobs);
    }
    if args.first().map(String::as_str) == Some("stream") {
        let (mut every, mut seconds, mut csv) = (1u16, 5.0f32, false);
        let (mut deadband, mut heartbeat) = (0u16, steno_common::stream::DEFAULT_HEARTBEAT_MS);
        let mut it = args[1..].iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--csv" => csv = true,
                "--deadband" => {
                    deadband = it
                        .next()
                        .and_then(|v| v.parse().ok())
                        .ok_or("--deadband needs a travel (0-1000)")?;
                }
                "--heartbeat" => {
                    heartbeat = it
                        .next()
                        .and_then(|v| v.parse().ok())
                        .ok_or("--heartbeat needs milliseconds")?;
                }
                "--every" => {
                    every = it
                        .next()
                        .and_then(|v| v.parse().ok())
                        .filter(|&v| v > 0)
                        .ok_or("--every needs a number of scans, 1 or more")?;
                }
                "--seconds" => {
                    seconds = it
                        .next()
                        .and_then(|v| v.parse().ok())
                        .filter(|&v| v > 0.0)
                        .ok_or("--seconds needs a positive number")?;
                }
                other => return Err(format!("stream: unknown option {other}")),
            }
        }
        return Ok(Command::Stream {
            every,
            millis: (seconds * 1000.0) as u32,
            csv,
            deadband,
            heartbeat,
        });
    }
    if args.first().map(String::as_str) == Some("dry") {
        let mode = match args.get(1).map(String::as_str) {
            Some("on") => 1,
            Some("off") => 0,
            Some("status") => 2,
            _ => return Err("dry: on [--seconds N] | off | status".into()),
        };
        let mut seconds = None;
        let mut it = args[2..].iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--seconds" if mode == 1 => {
                    seconds = Some(
                        it.next()
                            .and_then(|v| v.parse::<f64>().ok())
                            .filter(|&v| v > 0.0)
                            .map(|v| (v * 1000.0) as u32)
                            .ok_or("--seconds needs a positive number")?,
                    );
                }
                other => return Err(format!("dry: unknown option {other}")),
            }
        }
        return Ok(Command::Dry {
            mode,
            millis: seconds,
        });
    }
    if args.first().map(String::as_str) == Some("calibrate")
        && args.get(1).map(String::as_str) == Some("noswitch")
    {
        return parse_no_switch(&args[2..]);
    }
    let yes = args.iter().any(|a| a == "--yes" || a == "-y");
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| !a.starts_with('-') || *a == "-h")
        .collect();
    match words.as_slice() {
        [] | ["help" | "-h"] => Ok(Command::Help),
        ["info"] => Ok(Command::Info),
        ["status"] => Ok(Command::Status),
        ["diag"] => Ok(Command::Diag),
        ["diag", "sampler"] => Ok(Command::Sampler(None)),
        ["diag", "sampler", "loop"] => Ok(Command::Sampler(Some(true))),
        ["diag", "sampler", "timer"] => Ok(Command::Sampler(Some(false))),
        ["diag", "first"] => Ok(Command::First(None)),
        ["diag", "first", "on"] => Ok(Command::First(Some(true))),
        ["diag", "first", "off"] => Ok(Command::First(Some(false))),
        ["diag", "sof"] => Ok(Command::Sof(None)),
        ["diag", "sof", "on"] => Ok(Command::Sof(Some(true))),
        ["diag", "sof", "off"] => Ok(Command::Sof(Some(false))),
        ["diag", "lead"] => Ok(Command::Lead(None)),
        ["diag", "lead", "on"] => Ok(Command::Lead(Some(true))),
        ["diag", "lead", "off"] => Ok(Command::Lead(Some(false))),
        ["diag", "passes"] => Ok(Command::Passes(None)),
        ["diag", "passes", "full"] => Ok(Command::Passes(Some(true))),
        ["diag", "passes", "rest"] => Ok(Command::Passes(Some(false))),
        ["diag", "suspend"] => Ok(Command::Suspend(None)),
        ["diag", "suspend", "keep"] => Ok(Command::Suspend(Some(
            steno_common::suspend::Policy::KeepSensors,
        ))),
        ["diag", "suspend", "gate"] => Ok(Command::Suspend(Some(
            steno_common::suspend::Policy::GateSensors,
        ))),
        ["calibrate"] => Ok(Command::Calibrate),
        ["calibrate", "save"] => Ok(Command::CalibrateSave),
        ["reset"] => Ok(Command::Reset { yes }),
        ["learn"] => Ok(Command::Learn),
        ["wipe", keys @ ..] => Ok(Command::Wipe {
            keys: keys
                .iter()
                .map(|k| profiles::parse_key(k))
                .collect::<Result<_, _>>()?,
            yes,
        }),
        ["bootloader"] => Ok(Command::Bootloader),
        _ => Err(format!("unknown command: {}", words.join(" "))),
    }
}

/// `calibrate noswitch [--clear] [--force] [--rest-mv N] [--bottom-mv N] KEY..`.
fn parse_no_switch(args: &[String]) -> Result<Command, String> {
    let (mut clear, mut force) = (false, false);
    let (mut rest_mv, mut bottom_mv) = (NO_SWITCH_REST_MV, NO_SWITCH_BOTTOM_MV);
    let mut keys = Vec::new();
    let mut it = args.iter();
    let mv = |v: Option<&String>, what: &str| {
        v.and_then(|v| v.parse::<u16>().ok())
            .filter(|&v| v <= 3600)
            .ok_or_else(|| format!("{what} needs millivolts (0-3600)"))
    };
    while let Some(a) = it.next() {
        match a.as_str() {
            "--clear" => clear = true,
            "--force" => force = true,
            "--rest-mv" => rest_mv = mv(it.next(), "--rest-mv")?,
            "--bottom-mv" => bottom_mv = mv(it.next(), "--bottom-mv")?,
            o if o.starts_with('-') => {
                return Err(format!("calibrate noswitch: unknown option {o}"));
            }
            k => keys.push(profiles::parse_key(k)?),
        }
    }
    if keys.is_empty() {
        return Err("calibrate noswitch: name the keys (R1C13 R3C3 ...)".into());
    }
    if clear && (force || rest_mv != NO_SWITCH_REST_MV || bottom_mv != NO_SWITCH_BOTTOM_MV) {
        return Err("calibrate noswitch --clear takes only keys".into());
    }
    if !clear && rest_mv.abs_diff(bottom_mv) < 300 {
        return Err("calibrate noswitch: rest and bottom must be at least 300 mV apart".into());
    }
    keys.sort_unstable();
    keys.dedup();
    Ok(Command::NoSwitch {
        keys,
        clear,
        force,
        rest_mv,
        bottom_mv,
    })
}

/// Volts with two decimals, from millivolts.
fn volts(mv: u16) -> String {
    let cv = (u32::from(mv) + 5) / 10;
    format!("{}.{:02} V", cv / 100, cv % 100)
}

/// `calibrate noswitch`: sends the request and says what the board did.
fn no_switch(
    b: &Board,
    keys: &[usize],
    clear: bool,
    force: bool,
    rest_mv: u16,
    bottom_mv: u16,
) -> Result<String, String> {
    let req = Request::CalNoSwitch {
        clear,
        force,
        rest_mv,
        bottom_mv,
        target: Target::keys(keys),
    };
    let vdda = b.diag().map_or(0, |(f, _)| f.vdda_mv);
    match b.call(req)? {
        Response::Ack {
            status: Status::Ok,
            detail,
            ..
        } => {
            let statuses = b.statuses()?;
            Ok(no_switch_report(&statuses, keys, clear, detail as usize, vdda))
        }
        Response::Ack {
            status: Status::BadKey,
            detail,
            ..
        } => {
            let k = detail as usize;
            let raw = b.statuses().ok().and_then(|v| v.get(k).map(|s| s.raw));
            // a bare sensor only a little above the default rest: a lower rest fits it
            let lower = raw
                .filter(|_| bottom_mv < rest_mv)
                .and_then(|r| no_switch_rest_below(counts_to_mv(r, vdda), bottom_mv))
                .filter(|&r| r < rest_mv)
                .map_or_else(String::new, |r| {
                    format!(" If no switch is fitted, a lower rest fits this key: --rest-mv {r}.")
                });
            Err(format!(
                "{} reads {} now: a key without a switch must read at least {NO_SWITCH_MARGIN} counts (about {} mV) \
                 {} the fixed rest ({}), or it would read pressed. Is a switch or a magnet on it? Nothing changed; \
                 --force sets it anyway.{lower}",
                key_name(k),
                raw.map_or_else(|| "?".into(), |r| format!("{r} ({})", volts(counts_to_mv(r, vdda)))),
                counts_to_mv(NO_SWITCH_MARGIN, vdda),
                if bottom_mv < rest_mv { "above" } else { "below" },
                volts(rest_mv)
            ))
        }
        Response::Ack {
            status: Status::BadArgument,
            ..
        } => Err(format!(
            "the board refused rest {} / bottom {} (beyond its supply, or too close together)",
            volts(rest_mv),
            volts(bottom_mv)
        )),
        Response::Ack {
            status: Status::WrongPhase,
            ..
        } => Err("a calibration is running (here, in another terminal or on the web page); finish it first".into()),
        Response::Ack {
            status: Status::UnknownCommand,
            ..
        } => Err("the board does not know CalNoSwitch (firmware older than protocol 10): update it".into()),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

/// What `calibrate noswitch` did, from the statuses read after it: `changed` keys changed (the answer's detail).
fn no_switch_report(
    statuses: &[KeyStatus],
    keys: &[usize],
    clear: bool,
    changed: usize,
    vdda: u16,
) -> String {
    let mut s = String::new();
    let marked: Vec<usize> = keys
        .iter()
        .copied()
        .filter(|&k| statuses[k].flags2 & flag2::NO_SWITCH != 0)
        .collect();
    if clear {
        let _ = writeln!(
            s,
            "{changed} keys back to learning (stored): they learn their range from the next presses."
        );
        let others = keys.len().saturating_sub(changed + marked.len());
        if others > 0 {
            let _ = writeln!(s, "{others} of the keys named had no such mark: unchanged.");
        }
        if !marked.is_empty() {
            let _ = writeln!(s, "still marked no switch: {}", names_of(&marked));
        }
        return s;
    }
    let _ = writeln!(
        s,
        "{changed} keys changed, {} already so; stored. No switch: they read depth 0 and never type without a magnet \
         held to the sensor.",
        keys.len().saturating_sub(changed)
    );
    for &k in keys {
        let st = &statuses[k];
        let _ = writeln!(
            s,
            "  {:<18} rest {} ({}), bottom {} ({}), reads {} ({}) now",
            key_name(k),
            st.rest,
            volts(counts_to_mv(st.rest, vdda)),
            st.bottom,
            volts(counts_to_mv(st.bottom, vdda)),
            st.raw,
            volts(counts_to_mv(st.raw, vdda))
        );
    }
    let _ = writeln!(
        s,
        "When a switch is fitted: `lykboard-calib calibrate noswitch --clear {}`",
        keys.iter()
            .map(|&k| KEY_IDS[k])
            .collect::<Vec<_>>()
            .join(" ")
    );
    s
}

/// Keys with no switch fitted (`flag2::NO_SWITCH`).
fn no_switch_keys(statuses: &[KeyStatus]) -> Vec<usize> {
    (0..statuses.len())
        .filter(|&k| statuses[k].flags2 & flag2::NO_SWITCH != 0)
        .collect()
}

/// The two things the tool does with a hidraw node (tests put a fake board here).
trait Hid {
    fn write(&self, data: &[u8]) -> Result<(), String>;
    /// The next input report, or 0 when none arrives within `ms`.
    fn read_timeout(&self, buf: &mut [u8], ms: i32) -> Result<usize, String>;
}

impl Hid for HidDevice {
    fn write(&self, data: &[u8]) -> Result<(), String> {
        Self::write(self, data)
            .map(drop)
            .map_err(|e| format!("write: {e}"))
    }

    fn read_timeout(&self, buf: &mut [u8], ms: i32) -> Result<usize, String> {
        Self::read_timeout(self, buf, ms).map_err(|e| format!("read: {e}"))
    }
}

/// Reports thrown away before a request at most (the kernel queues 64 per reader).
const STALE_REPORTS: usize = 256;

struct Board<D = HidDevice> {
    dev: D,
}

impl<D: Hid> Board<D> {
    /// Sends a request and waits for the matching response.
    fn call(&self, req: Request) -> Result<Response, String> {
        let body = req.encode();
        let buf = self.exchange(&body)?;
        Response::decode(body[0], &buf).ok_or_else(|| "bad answer".into())
    }

    /// Writes one report and returns the first report that answers it (`protocol::answers`: same command, same
    /// echoed parameters). Events the board sends on its own (protocol 5, 0x70-0x7F), reports already queued and
    /// answers to other programs' requests are skipped.
    fn exchange(&self, body: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], String> {
        self.exchange_within(body, Duration::from_secs(5))
    }

    fn exchange_within(
        &self,
        body: &[u8; REPORT_LEN],
        timeout: Duration,
    ) -> Result<[u8; REPORT_LEN], String> {
        let mut out = [0u8; REPORT_LEN + 1]; // byte 0: report ID 0 (the interface has none)
        out[1..].copy_from_slice(body);
        let mut buf = [0u8; REPORT_LEN];
        // answers that arrived before this request was sent cannot be its answer
        for _ in 0..STALE_REPORTS {
            if self.dev.read_timeout(&mut buf, 0)? == 0 {
                break;
            }
        }
        self.dev.write(&out)?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            let n = self.dev.read_timeout(&mut buf, 500)?;
            if n == REPORT_LEN && protocol::answers(body, &buf) && !pk::Event::is_event(&buf) {
                return Ok(buf);
            }
        }
        Err(format!(
            "no answer from the board within {} s",
            timeout.as_secs()
        ))
    }

    fn statuses(&self) -> Result<Vec<KeyStatus>, String> {
        let mut all = Vec::with_capacity(NUM_KEYS);
        for first in (0..NUM_KEYS).step_by(KEYS_PER_STATUS) {
            match self.call(Request::KeyStatus { first: first as u8 })? {
                Response::KeyStatus { count, keys, .. } => {
                    all.extend_from_slice(&keys[..count as usize]);
                }
                other => return Err(format!("unexpected answer {other:?}")),
            }
        }
        Ok(all)
    }
}

impl profiles::Link for Board {
    fn call(&self, req: Request) -> Result<Response, String> {
        Self::call(self, req)
    }

    fn spring_speeds(&self) -> Option<[u8; NUM_KEYS]> {
        knobs::speeds(self).ok()
    }

    fn keymap_layers(&self, slot: u8) -> Option<Vec<Vec<steno_common::keymap::Action>>> {
        (0..steno_common::keymaps::NUM_LAYERS as u8)
            .map(|l| keymaps::read_layer(self, slot, l).ok())
            .collect()
    }
}

impl knobs::KnobLink for Board {
    fn knob(
        &self,
        req: steno_common::protocol_knob::Request,
    ) -> Result<steno_common::protocol_knob::Response, String> {
        let buf = self.exchange(&req.encode())?;
        steno_common::protocol_knob::Response::decode(&req, &buf).ok_or_else(|| "bad answer".into())
    }
}

impl keymaps::KeyLink for Board {
    fn call5(&self, req: pk::Request) -> Result<pk::Response, String> {
        let body = req.encode();
        let buf = self.exchange(&body)?;
        pk::Response::decode(body[0], &buf).ok_or_else(|| "bad answer".into())
    }

    fn wasd(&self, slot: u8) -> Option<keymaps::WasdNow> {
        profiles::read_extras(self, slot)
            .ok()
            .map(|(mode, _, _, map, stick)| (mode, map, stick))
    }
}

impl<D: Hid> brain::Wire for Board<D> {
    fn exchange(
        &self,
        body: &[u8; REPORT_LEN],
        timeout: Duration,
    ) -> Result<[u8; REPORT_LEN], String> {
        self.exchange_within(body, timeout)
    }

    fn exchange_step(
        &self,
        body: &[u8; REPORT_LEN],
        timeout: Duration,
        accept: &dyn Fn(&[u8; REPORT_LEN]) -> bool,
    ) -> Result<[u8; REPORT_LEN], String> {
        let mut out = [0u8; REPORT_LEN + 1]; // byte 0: report ID 0 (the interface has none)
        out[1..].copy_from_slice(body);
        Hid::write(&self.dev, &out)?;
        let deadline = Instant::now() + timeout;
        let mut buf = [0u8; REPORT_LEN];
        while Instant::now() < deadline {
            let n = Hid::read_timeout(&self.dev, &mut buf, 500)?;
            if n == REPORT_LEN && buf[0] == body[0] && accept(&buf) {
                return Ok(buf);
            }
        }
        Err(format!(
            "no answer from the board within {} s",
            timeout.as_secs()
        ))
    }
}

impl radio::Device for Board {
    fn exchange(&self, body: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], String> {
        Self::exchange(self, body)
    }
}

impl Board {
    /// The 2.4 GHz dongle's vendor interface.
    fn open_dongle() -> Result<Self, String> {
        let api = HidApi::new().map_err(|e| format!("hidapi: {e}"))?;
        let info = api
            .device_list()
            .find(|d| {
                d.vendor_id() == usb_ids::VID
                    && d.product_id() == usb_ids::PID_RECEIVER
                    && (d.usage_page() == 0xFF00 || d.interface_number() == 4)
            })
            .ok_or_else(|| {
                format!(
                    "no dongle found (USB {:04x}:{:04x}; udev rule: firmware/tools/50-lykboard.rules)",
                    usb_ids::VID,
                    usb_ids::PID_RECEIVER
                )
            })?;
        let dev = info
            .open_device(&api)
            .map_err(|e| format!("open {}: {e}", info.path().to_string_lossy()))?;
        Ok(Self { dev })
    }

    fn open() -> Result<Self, String> {
        let api = HidApi::new().map_err(|e| format!("hidapi: {e}"))?;
        let info = api
            .device_list()
            .find(|d| {
                d.vendor_id() == usb_ids::VID
                    && d.product_id() == usb_ids::PID_APP
                    && (d.usage_page() == 0xFF00
                        || d.interface_number() == i32::from(usb_ids::IF_VENDOR))
            })
            .ok_or_else(|| {
                format!(
                    "no lykboard found (USB {:04x}:{:04x}, vendor interface). Is the app running, and can you \
                     read its hidraw node (firmware/tools/50-lykboard.rules)?",
                    usb_ids::VID,
                    usb_ids::PID_APP
                )
            })?;
        let dev = info
            .open_device(&api)
            .map_err(|e| format!("open {}: {e}", info.path().to_string_lossy()))?;
        Ok(Self { dev })
    }

    fn expect_ok(&self, req: Request) -> Result<u16, String> {
        match self.call(req)? {
            Response::Ack {
                status: Status::Ok,
                detail,
                ..
            } => Ok(detail),
            Response::Ack { status, detail, .. } => {
                Err(format!("board refused: {status:?} (detail {detail})"))
            }
            other => Err(format!("unexpected answer {other:?}")),
        }
    }

    fn info(&self) -> Result<Info, String> {
        match self.call(Request::Info)? {
            Response::Info(i) => Ok(i),
            other => Err(format!("unexpected answer {other:?}")),
        }
    }

    /// Both pages of the fault report; `None` from a firmware that does not have them.
    fn diag(&self) -> Option<(steno_common::diag::DiagFaults, steno_common::diag::DiagBus)> {
        let Ok(Response::DiagFaults(f)) = self.call(Request::Diag { page: 0 }) else {
            return None;
        };
        match self.call(Request::Diag { page: 1 }) {
            Ok(Response::DiagBus(b)) => Some((f, b)),
            _ => None,
        }
    }

    /// The LED page of the fault report; `None` from a firmware without it (before 2026-12-28).
    fn diag_leds(&self) -> Option<steno_common::diag::DiagLeds> {
        match self.call(Request::Diag { page: 2 }) {
            Ok(Response::DiagLeds(l)) => Some(l),
            _ => None,
        }
    }

    /// The USB power page; `None` from a firmware without it.
    fn diag_power(&self) -> Option<steno_common::diag::DiagPower> {
        match self.call(Request::Diag { page: 3 }) {
            Ok(Response::DiagPower(p)) => Some(p),
            _ => None,
        }
    }

    /// The scan loop's timing page; `None` from a firmware without it (before 2026-12-29).
    fn diag_scan(&self) -> Option<steno_common::diag::DiagScan> {
        match self.call(Request::Diag { page: 4 }) {
            Ok(Response::DiagScan(s)) => Some(s),
            _ => None,
        }
    }

    /// The executor tasks' page; `None` from a firmware without it.
    fn diag_pass(&self) -> Option<steno_common::diag::DiagPass> {
        match self.call(Request::Diag { page: 6 }) {
            Ok(Response::DiagPass(p)) => Some(p),
            _ => None,
        }
    }

    /// The scan's timer and the report latency; `None` from a firmware without the page.
    fn diag_sampler(&self) -> Option<steno_common::diag::DiagSampler> {
        match self.call(Request::Diag { page: 8 }) {
            Ok(Response::DiagSampler(p)) => Some(p),
            _ => None,
        }
    }

    /// A key edge's pass stage by stage and the report latency's spread; `None` from a firmware without the page.
    fn diag_edge(&self) -> Option<steno_common::diag::DiagEdge> {
        match self.call(Request::Diag { page: 9 }) {
            Ok(Response::DiagEdge(p)) => Some(p),
            _ => None,
        }
    }

    /// The reports that went first and the newest reading deciding; `None` from a firmware without the page.
    fn diag_first(&self) -> Option<steno_common::diag::DiagFirst> {
        match self.call(Request::Diag { page: 10 }) {
            Ok(Response::DiagFirst(p)) => Some(p),
            _ => None,
        }
    }

    /// A rest pass part by part; `None` from a firmware without the page.
    fn diag_rest(&self) -> Option<steno_common::diag::DiagRest> {
        match self.call(Request::Diag { page: 7 }) {
            Ok(Response::DiagRest(p)) => Some(p),
            _ => None,
        }
    }

    fn diag_tasks(&self) -> Option<steno_common::diag::DiagTasks> {
        match self.call(Request::Diag { page: 5 }) {
            Ok(Response::DiagTasks(t)) => Some(t),
            _ => None,
        }
    }

    fn progress(&self) -> Result<protocol::Progress, String> {
        match self.call(Request::CalProgress)? {
            Response::Progress(p) => Ok(p),
            other => Err(format!("unexpected answer {other:?}")),
        }
    }

    /// Every key's learner (`LearnStatus`) and the board's median span (0: too few confident keys).
    fn learn(&self) -> Result<(Vec<LearnEntry>, u16), String> {
        let mut all = Vec::with_capacity(NUM_KEYS);
        let mut median = 0;
        for first in (0..NUM_KEYS).step_by(KEYS_PER_LEARN) {
            match self.call(Request::LearnStatus { first: first as u8 })? {
                Response::LearnStatus {
                    count, median: m, keys, ..
                } => {
                    all.extend_from_slice(&keys[..count as usize]);
                    median = m;
                }
                Response::Ack {
                    status: Status::UnknownCommand,
                    ..
                } => return Err("the board does not answer LearnStatus (firmware from before the range learner)".into()),
                other => return Err(format!("unexpected answer {other:?}")),
            }
        }
        Ok((all, median))
    }
}

fn key_name(i: usize) -> String {
    format!("{} ({})", KEY_IDS[i], legend(BASE[i]))
}

/// The fault report as text. Counters that should be 0 on a healthy board say so; the lines that need a reading
/// from the bench (`docs/bringup.md`) show the number to compare.
fn format_diag(f: &steno_common::diag::DiagFaults, u: &steno_common::diag::DiagBus) -> String {
    use steno_common::diag::phy;
    let mut s = String::new();
    let hz = 216e6;
    let cyc = |c: u32| f64::from(c) / hz * 1e6;
    let names: Vec<&str> = f.reset.names().collect();
    let _ = writeln!(
        s,
        "reset         {}{}",
        if names.is_empty() {
            "none seen".to_owned()
        } else {
            names.join(", ")
        },
        if f.reset.unexpected() {
            "   <- not a power-up or a requested reset"
        } else {
            ""
        }
    );
    let _ = writeln!(
        s,
        "last stop     {}{}",
        f.stop.name(),
        match f.stop.0 {
            steno_common::diag::StopReason::NONE => {
                "   (the app did not stop itself: power-up, watchdog, power-down, or older firmware, whose brown-out guard did not record itself)".to_owned()
            }
            steno_common::diag::StopReason::BROWN_OUT => {
                steno_common::diag::StopReason::led_ma(f.stop_detail).map_or_else(
                    || "   LED supply off then".to_owned(),
                    |ma| format!("   LEDs on then, about {ma} mA estimated on the wire"),
                )
            }
            _ => String::new(),
        }
    );
    let failed: Vec<&str> = f.self_test.failed().collect();
    let _ = writeln!(
        s,
        "self-test     {}  (word {:#010x}, 3V3A {} mV)",
        if !f.self_test.ran() {
            "did not run".to_owned()
        } else if failed.is_empty() {
            "all passed".to_owned()
        } else {
            format!("FAILED: {}", failed.join(", "))
        },
        f.self_test.0,
        f.vdda_mv
    );
    let _ = writeln!(
        s,
        "scan faults   adc timeouts {}/{}/{}  dma restarts {}  late scans {}  report drops {}   (all 0 when healthy)",
        f.adc_timeouts[0],
        f.adc_timeouts[1],
        f.adc_timeouts[2],
        f.dma_restarts,
        f.late_scans,
        f.report_drops
    );
    let _ = writeln!(
        s,
        "longest scan  {:.1} us (first mux state to last reading)",
        cyc(f.max_scan_cycles)
    );
    let _ = writeln!(
        s,
        "stack         {} of {} bytes used at most ({:.1} %)",
        f.stack_used,
        f.stack_total,
        100.0 * f64::from(f.stack_used) / f64::from(f.stack_total.max(1))
    );
    let _ = writeln!(
        s,
        "usb core      id {:#010x}  phy ldo {} pll {}  {}  bus resets {}",
        u.otg_id,
        if u.phy & phy::LDO_READY != 0 {
            "ready"
        } else {
            "NOT ready"
        },
        if u.phy & phy::PLL_ENABLED != 0 {
            "on"
        } else {
            "OFF"
        },
        match u.speed {
            1 => "high speed",
            2 => "full speed",
            _ => "speed unknown",
        },
        u.bus_resets
    );
    let _ = writeln!(
        s,
        "suspend       policy {}  suspends {} resumes {} remote wakeups {}{}",
        if u.suspend_policy == 1 {
            "gate"
        } else {
            "keep"
        },
        u.suspends,
        u.resumes,
        u.remote_wakeups,
        if u.suspend_flags & 1 != 0 {
            "  (suspended now)"
        } else {
            ""
        }
    );
    let _ = writeln!(
        s,
        "sof lock      {}  sofs {} locks {} losses {}  phase mean {:.2} us peak {:.2} us  host vs board {} ppm",
        match u.sof_state {
            2 => "locked",
            1 => "acquiring",
            _ => "off / free-running",
        },
        u.sof_sofs,
        u.sof_locks,
        u.sof_losses,
        cyc(u32::from(u.sof_mean_err_q8)) / 256.0,
        cyc(u32::from(u.sof_peak_err)),
        u.sof_ppm
    );
    let _ = writeln!(
        s,
        "saves         {}  last stall {:.1} ms, longest {:.1} ms",
        u.saves,
        f64::from(u.save_last_us) / 1000.0,
        f64::from(u.save_max_us) / 1000.0
    );
    s
}

/// The LED page of the fault report as text.
fn format_diag_leds(l: &steno_common::diag::DiagLeds, wake_us: u32) -> String {
    use steno_leds::power::BURST_NC;
    let mut s = String::new();
    let _ = writeln!(
        s,
        "leds          frames {}  send errors {}  slow sends {} (over the wire time + {} us)  longest {} us",
        l.frames,
        l.send_errors,
        l.slow_sends,
        steno_common::diag::SLOW_SEND_US,
        l.max_send_us
    );
    // firmware before the DMA stamp sends 0 here, and its slow sends include the task's wake-up
    if l.frames > 0 && l.max_wake_us == 0 {
        let _ = writeln!(
            s,
            "              task wake-up after the DMA not measured by this firmware (its slow sends include it)"
        );
    } else {
        let _ = writeln!(
            s,
            "              task wake-up after the DMA: late {} (over {} us)  longest {} us  (line low then: harmless)",
            l.slow_wakes, wake_us, l.max_wake_us
        );
    }
    let _ = writeln!(
        s,
        "              supply on {}x  worst frame {} mA est.  worst burst {:.1} uC (limit {:.1})  capped {} (by the burst {})",
        l.power_ons,
        l.max_ma,
        f64::from(l.max_burst_nc) / 1000.0,
        f64::from(BURST_NC) / 1000.0,
        l.capped,
        l.burst_capped
    );
    s
}

/// The USB power page of the fault report as text.
/// The scan loop's timing page as text.
fn format_diag_scan(d: &steno_common::diag::DiagScan) -> String {
    use steno_common::diag::scan_phase;
    let mut s = String::new();
    let _ = writeln!(
        s,
        "scan loop     {} scans/s over {} s (period {} us)  missed slots {}  late starts {} (longest {} us late)   (missed 0 when on time)",
        d.rate_hz(),
        d.uptime_ms / 1000,
        d.period_us,
        d.missed_slots,
        d.late_starts,
        d.max_late_us
    );
    let phases: Vec<String> = (0..scan_phase::COUNT)
        .map(|n| {
            format!(
                "{} {} / {:.1}",
                scan_phase::NAMES[n],
                d.max_us[n],
                f64::from(d.mean_q4[n]) / 16.0
            )
        })
        .collect();
    let _ = writeln!(
        s,
        "              per pass, longest / mean us: {}",
        phases.join("  ")
    );
    s
}

/// The edge page as text: the spread of a key report's latency into the USB FIFO, the pass that made it stage by
/// stage, and how late the scan task is at the timer's scans.
fn format_diag_edge(d: &steno_common::diag::DiagEdge) -> String {
    use steno_common::diag::{FIFO_HIST_US, edge_stage};
    let mut s = String::new();
    let q4 = |v: u16| f64::from(v) / 16.0;
    let buckets: Vec<String> = d
        .fifo_hist
        .iter()
        .enumerate()
        .map(|(n, c)| {
            let count = if *c == u16::MAX {
                "65535+".to_string()
            } else {
                c.to_string()
            };
            FIFO_HIST_US.get(n).map_or_else(
                || format!("more: {count}"),
                |edge| format!("<{edge}: {count}"),
            )
        })
        .collect();
    let _ = writeln!(
        s,
        "key edge      {} reports of passes that ran in full, by us from the scan's start to the USB FIFO: {}",
        d.reports(),
        buckets.join("  ")
    );
    let under = |bucket: Option<usize>| {
        bucket.map_or_else(
            || "-".to_string(),
            |n| {
                FIFO_HIST_US.get(n).map_or_else(
                    || format!("over {}", FIFO_HIST_US[FIFO_HIST_US.len() - 1]),
                    |e| format!("under {e}"),
                )
            },
        )
    };
    let _ = writeln!(
        s,
        "              half of them {} us, all of them {} us   (the aim: half under 150, all under 250)",
        under(d.median_bucket()),
        under(d.fraction_bucket(1, 1))
    );
    let stages: Vec<String> = (0..edge_stage::COUNT)
        .map(|n| {
            format!(
                "{} {} / {:.1}",
                edge_stage::NAMES[n],
                d.stage_max_us[n],
                q4(d.stage_mean_q4[n])
            )
        })
        .collect();
    let _ = writeln!(
        s,
        "              the pass that made one, in order, longest / mean us: {}   (sample: scan start to the last key filtered; the means add up to \"pass done\")",
        stages.join("  ")
    );
    {
        use steno_common::diag::edge_split as sp;
        let _ = writeln!(
            s,
            "              of keys, before the keyboard's clock and the steno capture (learner, gesture, radio keys): {} / {:.1}   of keymap, to the reports built (before mouse, knobs, calm): {} / {:.1}   (0 from firmware before 2026-12-30)",
            d.split_max_us[sp::GESTURES],
            q4(d.split_mean_q4[sp::GESTURES]),
            d.split_max_us[sp::REPORTS],
            q4(d.split_mean_q4[sp::REPORTS])
        );
    }
    let _ = writeln!(
        s,
        "              every timer scan: its age when its last key is filtered {} / {:.1}   the scan task running after the timer's word {} / {:.1}",
        d.age_max_us,
        q4(d.age_mean_q4),
        d.wake_max_us,
        q4(d.wake_mean_q4)
    );
    s
}

/// The first page as text: the key reports that went ahead of their pass's walk, and whether a moving key's newest
/// reading decides.
fn format_diag_first(d: &steno_common::diag::DiagFirst) -> String {
    use steno_common::diag::{FIRST_HIST_US, first_flags};
    let mut s = String::new();
    let q4 = |v: u16| f64::from(v) / 16.0;
    let on = |bit: u8| if d.flags & bit != 0 { "on" } else { "off" };
    let buckets: Vec<String> = d
        .fifo_hist
        .iter()
        .enumerate()
        .map(|(n, &c)| {
            let count = if c == u16::MAX {
                "65535+".to_string()
            } else {
                c.to_string()
            };
            FIRST_HIST_US.get(n).map_or_else(
                || format!("more: {count}"),
                |edge| format!("<{edge}: {count}"),
            )
        })
        .collect();
    let under = |bucket: Option<usize>| {
        bucket.map_or_else(
            || "-".to_string(),
            |n| {
                FIRST_HIST_US.get(n).map_or_else(
                    || format!("over {}", FIRST_HIST_US[FIRST_HIST_US.len() - 1]),
                    |e| format!("under {e}"),
                )
            },
        )
    };
    let _ = writeln!(
        s,
        "report first  {}: {} key reports went ahead of their pass's walk ({} the walk then replaced: 0 is right); by us from the scan's start to the USB FIFO: {}",
        on(first_flags::FIRST),
        d.first,
        d.wrong,
        buckets.join("  ")
    );
    let _ = writeln!(
        s,
        "              half of them {} us, all of them {} us; scan start to handed over, longest / mean us: {} / {:.1}, of that after the gate (the keymap's presses, the report built) {} / {:.1}   (`diag first off`: every report at its pass's end again)",
        under(d.fraction_bucket(1, 2)),
        under(d.fraction_bucket(1, 1)),
        d.given_max_us,
        q4(d.given_mean_q4),
        d.own_max_us,
        q4(d.own_mean_q4)
    );
    let _ = writeln!(
        s,
        "newest reading {}: a key moving faster than its noise is read where it is, not a scan behind; {} key visits found one (0 while every key is still: noise alone does not do it)   (off by default: `diag lead on`, RAM only; always off in steno)",
        on(first_flags::LEAD),
        d.lead_visits
    );
    let place = |us: u8| {
        if us == 0 {
            "-".to_string()
        } else {
            us.to_string()
        }
    };
    let _ = writeln!(
        s,
        "host's frames {}{}: {} start-of-frames a second; us after one: the scan starts at {}, a key's report is in the FIFO at {}, the host has taken one at {}   (`diag sof on`: the scan is steered so the report is in the FIFO about 20 us before the host asks; off by default, never run on a board)",
        on(first_flags::SOF_ON),
        if d.flags & first_flags::SOF_LOCKED != 0 {
            ", in lock"
        } else if d.flags & first_flags::SOF_ON != 0 {
            ", no lock"
        } else {
            ""
        },
        d.sof_hz,
        place(d.scan_at_us),
        place(d.fifo_at_us),
        place(d.taken_at_us)
    );
    s
}

/// The sampler page as text: the timer-driven scan (rate, periods without a sample, the ring) and the keyboard
/// report's latency. `pass`: the pass page, for what a full pass costs.
fn format_diag_sampler(
    d: &steno_common::diag::DiagSampler,
    pass: Option<&steno_common::diag::DiagPass>,
) -> String {
    use steno_common::diag::{latency, pass_phase, sampler_flags as f};
    let mut s = String::new();
    let q4 = |v: u16| f64::from(v) / 16.0;
    if d.flags & f::RUNNING != 0 {
        let _ = writeln!(
            s,
            "sampler       timer: {} samples/s over {} s  periods without a sample {}  samples lost {}   (8000, 0 and 0 when right)",
            d.rate(),
            d.since_ms / 1000,
            d.missed,
            d.lost
        );
    } else {
        let why = [
            (
                f::SWITCHED_OFF,
                "switched to the loop (diag sampler timer brings it back)",
            ),
            (f::FAULT, "a step of a timer scan never finished"),
            (f::SILENT, "the timer went silent for 2 ms"),
            (
                f::AFTER_RESET,
                "this power-up followed a watchdog reset or a crash",
            ),
        ]
        .iter()
        .filter(|(bit, _)| d.flags & bit != 0)
        .map(|(_, why)| *why)
        .collect::<Vec<_>>();
        let _ = writeln!(
            s,
            "sampler       LOOP: the scan task takes the samples ({}); the scan loop line above has the rate",
            if why.is_empty() {
                "the timer runs at the full rate on the cable only, after the first scan"
                    .to_string()
            } else {
                why.join("; ")
            }
        );
    }
    let _ = writeln!(
        s,
        "              merged {} (filtered only: a newer sample was waiting)  most waiting at once {}  timer started {}x  faults {} (ADC{})  silences {}",
        d.merged,
        d.backlog_max,
        d.starts,
        d.faults,
        d.fault_adc + 1,
        d.silences
    );
    let _ = writeln!(
        s,
        "              a scan, first interrupt to last, longest / mean us: {} / {:.1}  longest interrupt {:.1} us  start off the grid by at most {:.1} us",
        d.chain_max_us,
        q4(d.chain_mean_q4),
        q4(d.handler_max_q4),
        q4(d.jitter_max_q4)
    );
    if let Some(p) = pass {
        let _ = writeln!(
            s,
            "              a pass after the filter, longest / mean us: rest {} / {:.1}  full {} / {:.1}",
            p.max_us[pass_phase::REST],
            q4(p.mean_q4[pass_phase::REST]),
            p.max_us[pass_phase::FULL],
            q4(p.mean_q4[pass_phase::FULL])
        );
    }
    let lat: Vec<String> = (0..latency::COUNT)
        .map(|n| {
            format!(
                "{} {} / {:.1}",
                latency::NAMES[n],
                d.lat_max_us[n],
                q4(d.lat_mean_q4[n])
            )
        })
        .collect();
    let _ = writeln!(
        s,
        "latency       {} keyboard reports of passes that ran in full (the typer's own are not timed), from the start of the scan that saw the key to, longest / mean us: {}",
        d.lat_reports,
        lat.join("  ")
    );
    let _ = writeln!(
        s,
        "              (the finger is 0 to 125 us before that scan, 62 on average; the host asks once every 125 us)"
    );
    s
}

/// The rest page as text: a pass that rested, part by part (everything but the ADC scan), and the ITCM.
fn format_diag_rest(d: &steno_common::diag::DiagRest) -> String {
    use steno_common::diag::rest_part;
    let mut s = String::new();
    let part = |n: usize| {
        format!(
            "{} {} / {:.1}",
            rest_part::NAMES[n],
            d.max_us[n],
            f64::from(d.mean_q4[n]) / 16.0
        )
    };
    let sum: f64 = d.mean_q4.iter().map(|&m| f64::from(m) / 16.0).sum();
    let _ = writeln!(
        s,
        "rest pass     {sum:.1} us without the ADC scan; its parts in order, longest / mean us:"
    );
    for row in (0..rest_part::COUNT).collect::<Vec<_>>().chunks(6) {
        let _ = writeln!(
            s,
            "              {}",
            row.iter().map(|&n| part(n)).collect::<Vec<_>>().join("  ")
        );
    }
    let _ = writeln!(
        s,
        "              {} scans filtered while the ADCs converted   ITCM {}",
        d.stepped,
        if d.itcm_bytes == 0 {
            "not used".to_string()
        } else {
            format!("{} of 16384 bytes", d.itcm_bytes)
        }
    );
    s
}

/// The pass page as text: the parts of a pass's engine phase, how many passes rested, what the CPU runs on.
fn format_diag_pass(d: &steno_common::diag::DiagPass) -> String {
    use steno_common::diag::{cpu_flags as c, pass_phase};
    let mut s = String::new();
    let total = u64::from(d.rested) + u64::from(d.full);
    let part = |n: usize| {
        format!(
            "{} {} / {:.1}",
            pass_phase::NAMES[n],
            d.max_us[n],
            f64::from(d.mean_q4[n]) / 16.0
        )
    };
    let _ = writeln!(
        s,
        "passes        {} rested, {} in full ({:.2} % in full){}",
        d.rested,
        d.full,
        if total == 0 {
            0.0
        } else {
            d.full as f64 * 100.0 / total as f64
        },
        if d.cpu & c::REST_OFF != 0 {
            "  REST PASSES OFF (bench)"
        } else {
            ""
        }
    );
    let _ = writeln!(
        s,
        "              engine phase, longest / mean us: {}  {}",
        part(pass_phase::REST),
        part(pass_phase::FULL)
    );
    let _ = writeln!(
        s,
        "              its parts: {}",
        [
            pass_phase::FRONT,
            pass_phase::RT,
            pass_phase::GATE,
            pass_phase::KEYS,
            pass_phase::KEYMAP,
            pass_phase::TAIL
        ]
        .map(part)
        .join("  ")
    );
    let _ = writeln!(
        s,
        "              the LED task's longest stretch between two awaits, us: {}   (a scan can start that late)",
        (0..steno_common::diag::led_part::COUNT)
            .map(|n| format!(
                "{} {}",
                steno_common::diag::led_part::NAMES[n],
                d.led_max_us[n]
            ))
            .collect::<Vec<_>>()
            .join("  ")
    );
    let on = |bit: u8| if d.cpu & bit != 0 { "on" } else { "OFF" };
    let _ = writeln!(
        s,
        "cpu           {} MHz by the PLL, {} cycles/ms counted{}  flash {} wait states  icache {} ({} KB)  dcache {} ({} KB)",
        d.hclk_mhz,
        d.cycles_per_ms,
        match d.cycles_per_ms {
            0 => " (not measured yet)".to_owned(),
            n if (i64::from(n) - i64::from(d.hclk_mhz) * 1000).abs() * 100
                > i64::from(d.hclk_mhz) * 1000 =>
                " (MORE THAN 1 % OFF THE PLL: the times here are not microseconds)".to_owned(),
            _ => String::new(),
        },
        d.flash_latency,
        on(c::ICACHE),
        d.icache_kb,
        on(c::DCACHE),
        d.dcache_kb
    );
    s
}

/// The executor tasks' page as text: the tasks by their longest poll.
fn format_diag_tasks(t: &steno_common::diag::DiagTasks) -> String {
    use steno_common::diag::{LONG_POLL_US, TASK_SLOTS, task};
    let mut slots: Vec<usize> = (0..TASK_SLOTS)
        .filter(|&n| t.code[n] != task::NONE)
        .collect();
    slots.sort_by_key(|&n| core::cmp::Reverse(t.max_us[n]));
    let list: Vec<String> = slots
        .iter()
        .map(|&n| {
            let sat = |v: u16| {
                if v == u16::MAX {
                    format!("{v}+")
                } else {
                    v.to_string()
                }
            };
            format!(
                "{} {} ({})",
                task::name(t.code[n]),
                sat(t.max_us[n]),
                sat(t.long[n])
            )
        })
        .collect();
    format!(
        "tasks         longest poll us (polls of {LONG_POLL_US} us or more): {}\n",
        if list.is_empty() {
            "not measured".to_owned()
        } else {
            list.join("  ")
        }
    )
}

/// `usb hubmode` (48f0c80 to 0450ee4) is gone: what to say to someone who types it.
const USB_HUBMODE_GONE: &str = "usb hubmode is gone: the board's one USB configuration asks 100 mA, so every host \
     configures it behind any hub, Windows too (docs/USAGE.md, \"Hubs\"). Nothing to set; `diag` shows the usb power line";

fn format_diag_power(p: steno_common::diag::DiagPower) -> String {
    use steno_common::diag::power_flags as f;
    let phase = match p.phase {
        0 => "waiting for the host (low power)",
        1 => "coming up",
        2 => "up",
        _ => "on the cell",
    };
    let grant = match p.grant {
        1 => format!("configured, asks {} mA", p.budget_ma),
        2 => "100 mA configuration (hub mode, LEDs off)".to_owned(),
        _ if p.host != 0 => "not configured".to_owned(),
        _ => "no host seen".to_owned(),
    };
    let on = |bit, name| if p.flags & bit != 0 { name } else { "-" };
    let vdd = if p.vdd_mv == 0 {
        String::new()
    } else {
        format!("; VDD {}.{:02} V", p.vdd_mv / 1000, p.vdd_mv % 1000 / 10)
    };
    let mut s = format!(
        "usb power     {phase}; {grant}; on: {} {} {}{}  about {} mA (estimate, without charging the cell){vdd}\n",
        on(f::SENSORS, "sensors"),
        on(f::BRAIN, "brain"),
        on(f::LEDS, "leds"),
        if p.flags & f::LOW_CLOCK != 0 {
            "  half clock"
        } else {
            ""
        },
        p.estimate_ma
    );
    let why = match steno_common::usbpower::Low::from_u8(p.session) {
        steno_common::usbpower::Low::None => None,
        steno_common::usbpower::Low::BrownOut => {
            Some("the brown-out guard tripped (VDD under about 2.9 V)")
        }
        steno_common::usbpower::Low::BorReset => Some("a brown-out reset"),
        steno_common::usbpower::Low::Sag => Some("VDD sagged under 3.10 V"),
    };
    if let Some(why) = why {
        let _ = writeln!(
            s,
            "              LOW-POWER PROFILE since {why} ({} brown-out{} this plug-in): LEDs off until the cable is \
             plugged in again. The supply is short: a bus-powered hub or a weak port; use a computer port or a powered hub",
            p.brown_outs,
            if p.brown_outs == 1 { "" } else { "s" }
        );
    }
    s
}

fn format_info(i: &Info) -> String {
    let version = String::from_utf8_lossy(&i.version)
        .trim_end_matches('\0')
        .to_owned();
    let mut s = String::new();
    let _ = writeln!(s, "firmware      {version}");
    let _ = writeln!(
        s,
        "keys          {} on {} muxes, key table {:08x}{}",
        i.num_keys,
        i.num_mux,
        i.table_hash,
        if i.table_hash == TABLE_HASH && i.num_keys as usize == NUM_KEYS {
            ""
        } else {
            "  (DIFFERS from this tool's table: rebuild lykboard-calib from the same checkout)"
        }
    );
    let _ = writeln!(
        s,
        "calibration   {}",
        protocol::page_error_text(i.page_error)
    );
    let _ = writeln!(
        s,
        "scan          {:.1} us measured (first mux state to last reading), {:.1} us calculated, 125 us budget",
        i.scan_ns_measured as f64 / 1000.0,
        i.scan_ns_calc as f64 / 1000.0
    );
    let _ = writeln!(s, "scan errors   {} since power-up", i.scan_errors);
    let _ = writeln!(
        s,
        "actuation     {:.1} % of travel, rapid trigger {} ({:.1} % press / {:.1} % release)",
        i.actuation as f64 / 10.0,
        if i.rapid_trigger { "on" } else { "off" },
        i.rt_press as f64 / 10.0,
        i.rt_release as f64 / 10.0
    );
    s
}

/// Hundredths of a millimetre as text, `1.23`.
fn mm(mm100: u16) -> String {
    format!("{}.{:02}", mm100 / 100, mm100 % 100)
}

/// The `learn` table: one row per key, then counts per state.
fn format_learn((keys, median): &(Vec<LearnEntry>, u16)) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "{:<18} {:<9} {:<4} {:>5} {:>5} {:>5} {:>5} {:>7} {:>6} {:>5} {:>4} {:>6}",
        "key",
        "state",
        "dir",
        "rest",
        "bott",
        "span",
        "own",
        "presses",
        "noise",
        "held",
        "mm",
        "spring"
    );
    let mut counts = [0usize; 5];
    let mut no_switch = 0;
    for (i, k) in keys.iter().enumerate() {
        if k.state == LearnEntry::STATE_NO_SWITCH {
            no_switch += 1;
            let _ = writeln!(
                s,
                "{:<18} {:<9} {:<4} {:>5} {:>5} {:>5}",
                key_name(i),
                "no switch",
                if k.way == LearnEntry::WAY_RISING {
                    "up"
                } else {
                    "down"
                },
                k.rest,
                k.bottom()
                    .map_or_else(|| "-".to_string(), |b| b.to_string()),
                k.span
            );
            continue;
        }
        let state = LearnState::from_u8(k.state);
        counts[state.map_or(0, |st| st as usize)] += 1;
        let Some(state) = state else {
            let _ = writeln!(s, "{:<18} {:<9}", key_name(i), "disabled");
            continue;
        };
        let dir = match k.way {
            LearnEntry::WAY_RISING => "up",
            LearnEntry::WAY_FALLING => "down",
            _ => "?",
        };
        let bottom = k
            .bottom()
            .map_or_else(|| "-".to_string(), |b| b.to_string());
        let unsettled = match (k.settled, k.misfit) {
            (false, _) => " (held at plug-in?)",
            // a stored calibration the presses no longer type on: it is kept, the owner decides
            (true, true) => {
                " (calibration no longer fits: deep presses did not type; calibrate or wipe it)"
            }
            (true, false) => "",
        };
        // the held-down noise in mm of travel: what a depth threshold must leave room for
        let held_mm = if k.span == 0 {
            "-".to_string()
        } else {
            mm(travel_mm100(
                (u32::from(k.bottom_noise) * u32::from(TRAVEL_FULL) / u32::from(k.span)).min(1000)
                    as u16,
            ))
        };
        let spring = if k.spring == 0 {
            "-".to_string()
        } else {
            // thousandths of travel per ms = 3.5 mm per second per unit
            format!(
                "{}mm/s",
                u32::from(k.spring) * u32::from(TRAVEL_MM100) / 100
            )
        };
        let _ = writeln!(
            s,
            "{:<18} {:<9} {:<4} {:>5} {:>5} {:>5} {:>5} {:>7} {:>6} {:>5} {:>4} {:>6}{}",
            key_name(i),
            state.name(),
            dir,
            k.rest,
            bottom,
            k.span,
            k.estimate,
            k.presses,
            k.rest_noise,
            k.bottom_noise,
            held_mm,
            spring,
            unsettled
        );
    }
    let _ = writeln!(
        s,
        "\n{} keys: {} locked, {} confident, {} learning, {} clamped (own estimate outside the sanity bounds), {} disabled{}",
        keys.len(),
        counts[LearnState::Locked as usize],
        counts[LearnState::Confident as usize],
        counts[LearnState::Learning as usize],
        counts[LearnState::Clamped as usize],
        counts[0],
        if no_switch > 0 {
            format!(", {no_switch} no switch (fixed, never learned)")
        } else {
            String::new()
        }
    );
    let _ = writeln!(
        s,
        "spans in LSB (span = in use, own = the key's estimate); noise and held = LSB p2p over 9.5 ms (mm = held as travel); \
         depth 1000 = {} mm. Board median span: {}",
        mm(TRAVEL_MM100),
        if *median == 0 {
            "not yet (fewer than 8 confident keys)".to_string()
        } else {
            median.to_string()
        }
    );
    s
}

fn format_status(keys: &[KeyStatus]) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "{:<18} {:>5} {:>5} {:>5} {:>5} {:>6} {:>6} {:>6}  flags",
        "key", "raw", "rest", "bott", "span", "noise", "held", "margin"
    );
    let (mut clipping, mut noisy, mut uncal, mut learned, mut no_switch) = (0, 0, 0, 0, 0);
    let (mut held_missing, mut held_large) = (0, 0);
    let mut min_margin = u16::MAX;
    let mut max_noise = 0;
    for (i, k) in keys.iter().enumerate() {
        let cal = k.flags & flag::CALIBRATED != 0;
        let learnt = k.flags & flag::LEARNED != 0;
        let mut flags = String::new();
        if k.flags & flag::PRESSED != 0 {
            flags.push_str("down ");
        }
        if k.flags2 & flag2::NO_SWITCH != 0 {
            // a fixed calibration: no margin, noise or held-down noise to judge
            no_switch += 1;
            flags.push_str("no switch");
            let _ = writeln!(
                s,
                "{:<18} {:>5} {:>5} {:>5} {:>5} {:>6} {:>6} {:>6}  {}",
                key_name(i),
                k.raw,
                k.rest,
                k.bottom,
                k.rest.abs_diff(k.bottom),
                "-",
                "-",
                "-",
                flags
            );
            continue;
        }
        if k.flags & flag::DISABLED != 0 {
            flags.push_str("DISABLED ");
        } else if learnt {
            flags.push_str("learned ");
            learned += 1;
        } else if !cal {
            flags.push_str("uncalibrated ");
            uncal += 1;
        }
        if let Some(st) = flag::learn_state(k.flags) {
            flags.push_str(st.name());
            flags.push(' ');
        }
        if k.flags & flag::CLIPPING != 0 {
            flags.push_str("CLIPPING ");
            clipping += 1;
        }
        if k.flags & flag::NOISY != 0 {
            flags.push_str("noisy ");
            noisy += 1;
        }
        if cal {
            let margin = if k.bottom >= k.rest {
                ADC_MAX - k.bottom
            } else {
                k.bottom
            };
            min_margin = min_margin.min(margin);
            max_noise = max_noise.max(k.noise);
            if k.noise_bottom == 0 {
                flags.push_str("held-noise-unmeasured ");
                held_missing += 1;
            } else if u32::from(k.noise_bottom) * 1000
                > u32::from(k.rest.abs_diff(k.bottom)) * HELD_NOISY_PM
            {
                flags.push_str("held-noise-large ");
                held_large += 1;
            }
            let _ = writeln!(
                s,
                "{:<18} {:>5} {:>5} {:>5} {:>5} {:>6} {:>6} {:>6}  {}",
                key_name(i),
                k.raw,
                k.rest,
                k.bottom,
                k.rest.abs_diff(k.bottom),
                k.noise,
                k.noise_bottom,
                margin,
                flags.trim_end()
            );
        } else if learnt {
            // learned on the fly, no calibration yet: rest, bottom and span are the learned ones, the noise as measured
            // so far (0: not yet)
            let _ = writeln!(
                s,
                "{:<18} {:>5} {:>5} {:>5} {:>5} {:>6} {:>6} {:>6}  {}",
                key_name(i),
                k.raw,
                k.rest,
                k.bottom,
                k.rest.abs_diff(k.bottom),
                k.noise,
                k.noise_bottom,
                "-",
                flags.trim_end()
            );
        } else {
            let _ = writeln!(
                s,
                "{:<18} {:>5} {:>5} {:>5} {:>5} {:>6} {:>6} {:>6}  {}",
                key_name(i),
                k.raw,
                k.rest,
                "-",
                "-",
                "-",
                "-",
                "-",
                flags.trim_end()
            );
        }
    }
    let _ = writeln!(
        s,
        "\n{} keys: {} uncalibrated, {} learned without a calibration, {} clipping (margin <= {} LSB), {} noisy (rest p2p > {} LSB)",
        keys.len(),
        uncal,
        learned,
        clipping,
        CLIP_MARGIN,
        noisy,
        NOISY_REST_P2P
    );
    if no_switch > 0 {
        let _ = writeln!(
            s,
            "{no_switch} keys have no switch (a fixed calibration: depth 0, they never type without a magnet; \
             `calibrate noswitch --clear KEY..` once a switch is fitted)"
        );
    }
    if keys
        .iter()
        .any(|k| k.flags & flag::CALIBRATED != 0 && k.flags2 & flag2::NO_SWITCH == 0)
    {
        let _ = writeln!(
            s,
            "worst clipping margin {min_margin} LSB, worst rest noise {max_noise} LSB p2p"
        );
        let _ = writeln!(
            s,
            "held-down noise (LSB p2p while leaning on the key): {held_missing} keys not measured (depth strokes use a multiple of the rest noise: a GUESS), {held_large} over {} % of the travel",
            HELD_NOISY_PM / 10
        );
    }
    s
}

/// `CalSaveDone`: ends a running calibration and keeps what it measured; `(rest, bottom)`: how many keys got a new rest
/// and how many a new bottom.
fn save_done(b: &Board) -> Result<(u8, u8), String> {
    match b.call(Request::CalSaveDone)? {
        Response::Ack {
            status: Status::Ok,
            detail,
            ..
        } => Ok(Kept::counts(detail)),
        Response::Ack {
            status: Status::WrongPhase,
            ..
        } => Err(
            "no calibration has measured the rest yet (start one with `calibrate`; one still in its hands-off \
             rest phase keeps nothing)"
                .into(),
        ),
        other => Err(format!("saving failed: {other:?}")),
    }
}

/// What a partial save kept, in words (the web page says the same after "Partial save: ").
fn kept_text(rest: u8, bottom: u8) -> String {
    if rest == 0 {
        return "nothing saved (no key finished its press, and keys still learning have no stored rest); every key \
                keeps what it had"
            .into();
    }
    let mut s =
        format!("rest for {rest} keys, bottom for {bottom}; the rest keep their old calibration");
    if usize::from(rest) < NUM_KEYS {
        s.push_str(" (keys still learning keep learning)");
    }
    s
}

/// Ctrl-C during `calibrate`: the run ends and keeps what it measured; a second Ctrl-C quits at once.
mod interrupt {
    use std::sync::atomic::{AtomicBool, Ordering};

    static HIT: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_sigint(_: libc::c_int) {
        if HIT.swap(true, Ordering::SeqCst) {
            // SAFETY: `_exit` is async-signal-safe.
            unsafe { libc::_exit(130) };
        }
    }

    /// Ctrl-C is caught until this is dropped.
    pub struct Caught;

    pub fn catch() -> Caught {
        HIT.store(false, Ordering::SeqCst);
        let handler: extern "C" fn(libc::c_int) = on_sigint;
        // SAFETY: the handler only touches an atomic and calls `_exit`, both async-signal-safe.
        unsafe { libc::signal(libc::SIGINT, handler as libc::sighandler_t) };
        Caught
    }

    impl Drop for Caught {
        fn drop(&mut self) {
            // SAFETY: back to the default action.
            unsafe { libc::signal(libc::SIGINT, libc::SIG_DFL) };
        }
    }

    pub fn hit() -> bool {
        HIT.load(Ordering::SeqCst)
    }
}

/// Ctrl-C after the rest phase: a partial save, and what it kept (as an error: the calibration did not finish).
fn cancel_keeping(b: &Board) -> Result<(), String> {
    let (rest, bottom) = save_done(b)?;
    Err(format!("partial save: {}", kept_text(rest, bottom)))
}

fn confirm(question: &str) -> bool {
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).is_ok() && line.trim().eq_ignore_ascii_case("y")
}

/// Keys that may be left out of a calibration without asking for it: a few dead sensors, not a forgotten row.
const MAX_SKIPPED: usize = 8;
/// ... after this long without a new key registering (the board is mute, so there is no key to confirm with) ...
const SKIP_AFTER: Duration = Duration::from_secs(30);
/// ... and with more than that left, the run is given up after this long.
const GIVE_UP_AFTER: Duration = Duration::from_secs(120);
/// Once the last key registers, it gets this long to reach the bottom and be leant on (its bottom and held-down noise),
/// like every other key, before the run moves on.
const LAST_KEY_LEAN: Duration = Duration::from_millis(1500);

#[derive(Debug, PartialEq, Eq)]
enum PressWait {
    Wait,
    SaveWithout,
    GiveUp,
}

/// What to do in the press phase with `left` keys still missing and no new one for `idle`.
fn press_wait(left: usize, idle: Duration) -> PressWait {
    if left <= MAX_SKIPPED && idle >= SKIP_AFTER {
        PressWait::SaveWithout
    } else if idle >= GIVE_UP_AFTER {
        PressWait::GiveUp
    } else {
        PressWait::Wait
    }
}

fn names_of(keys: &[usize]) -> String {
    keys.iter()
        .map(|&k| key_name(k))
        .collect::<Vec<_>>()
        .join(", ")
}

fn disabled_keys(statuses: &[KeyStatus]) -> Vec<usize> {
    (0..statuses.len())
        .filter(|&k| statuses[k].flags & flag::DISABLED != 0)
        .collect()
}

/// The optional last step: how fast each key's spring throws it back (the analog knobs tell letting go from easing
/// off by it). Enter ends it; with no fast release the defaults are used.
fn spring_speeds(b: &Board) -> Result<(), String> {
    println!(
        "3/3  Optional: press keys to the bottom and let go as fast as you can (flick the finger off), as often as \
         you like. Enter saves."
    );
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        let _ = done.send(());
    });
    let mut shown = usize::MAX;
    // each answer from the board also keeps its calibration alive
    while wait.recv_timeout(Duration::from_millis(500)).is_err() && !interrupt::hit() {
        let n = knobs::speeds(b)?.iter().filter(|&&v| v > 0).count();
        if n != shown {
            shown = n;
            println!("     {n} of {NUM_KEYS} keys measured");
        }
    }
    Ok(())
}

fn calibrate(b: &Board) -> Result<(), String> {
    let info = b.info()?;
    if info.table_hash != TABLE_HASH {
        return Err(
            "the board's key table differs from this tool's; rebuild both from the same checkout"
                .into(),
        );
    }
    let _ctrl_c = interrupt::catch();
    println!(
        "Calibration. The board types nothing until it is done. Ctrl-C: before the rest measurement is done it \
         cancels and saves nothing; after it, a partial save (every rest, the bottom of each key pressed and leant on)."
    );
    println!("1/3  Take your hands off the board. Measuring rest levels in 3 s...");
    let countdown = Instant::now();
    while countdown.elapsed() < Duration::from_secs(3) {
        if interrupt::hit() {
            return Err("cancelled, nothing saved".into());
        }
        sleep(Duration::from_millis(100));
    }
    b.expect_ok(Request::CalRest)?;
    loop {
        if interrupt::hit() {
            return Err("cancelled during the rest measurement, nothing saved".into());
        }
        let p = b.progress()?;
        if p.phase == Phase::RestDone {
            break;
        }
        if p.phase != Phase::Rest {
            return Err(format!("calibration left the rest phase ({:?})", p.phase));
        }
        sleep(Duration::from_millis(200));
    }
    println!("     rest done.");
    // keys with no switch fitted never register: not waited for (the board keeps their entry; one pressed with a
    // magnet over it is measured like any other)
    let skip = no_switch_keys(&b.statuses()?);
    b.expect_ok(Request::CalPress)?;
    if !skip.is_empty() {
        println!(
            "     not waiting for {} keys with no switch fitted: {}",
            skip.len(),
            names_of(&skip)
        );
    }
    println!(
        "2/3  Press every key to the bottom, one at a time (any order), and lean on it with your finger for about a \
         second (the bottom's held-down noise is measured while you do; a key you only tap has none measured)."
    );
    println!(
        "     A key with a dead or unsoldered sensor never registers: with {MAX_SKIPPED} or fewer left and no new key \
         for {} s, the rest is saved and those keys are disabled.",
        SKIP_AFTER.as_secs()
    );
    let mut shown = usize::MAX;
    let mut last_new = Instant::now();
    let partial = loop {
        if interrupt::hit() {
            return cancel_keeping(b);
        }
        let p = b.progress()?;
        if p.phase != Phase::Press {
            return Err(format!("calibration stopped ({:?}); run it again", p.phase));
        }
        let left: Vec<usize> = (0..NUM_KEYS)
            .filter(|&k| !p.is_done(k) && !skip.contains(&k))
            .collect();
        if left.len() != shown {
            shown = left.len();
            last_new = Instant::now();
            if left.is_empty() {
                println!("     all keys registered; keep leaning on the last one for a moment");
                let lean = Instant::now();
                while lean.elapsed() < LAST_KEY_LEAN {
                    if interrupt::hit() {
                        return cancel_keeping(b);
                    }
                    sleep(Duration::from_millis(100));
                }
                break false;
            }
            let names: Vec<String> = left.iter().take(12).map(|&k| key_name(k)).collect();
            println!(
                "     {} left: {}{}",
                left.len(),
                names.join(", "),
                if left.len() > 12 { ", ..." } else { "" }
            );
        }
        match press_wait(left.len(), last_new.elapsed()) {
            PressWait::Wait => sleep(Duration::from_millis(100)),
            PressWait::SaveWithout => break true,
            PressWait::GiveUp => {
                // too many keys left for a whole page: keep what was measured, leave the others as they were
                let (rest, bottom) = save_done(b)?;
                return Err(format!(
                    "{} keys never registered ({}); partial save: {}",
                    left.len(),
                    names_of(&left),
                    kept_text(rest, bottom)
                ));
            }
        }
    };
    spring_speeds(b)?;
    if interrupt::hit() {
        return cancel_keeping(b);
    }
    match b.call(Request::CalSave { partial })? {
        Response::Ack {
            status: Status::Ok, ..
        } => {}
        Response::Ack {
            status: Status::KeysMissing,
            detail,
            ..
        } => {
            return Err(format!(
                "board says {} was not pressed far enough",
                key_name(detail as usize)
            ));
        }
        other => return Err(format!("saving failed: {other:?}")),
    }
    println!("Saved to flash.\n");
    let statuses = b.statuses()?;
    print!("{}", format_status(&statuses));
    let disabled = disabled_keys(&statuses);
    if !disabled.is_empty() {
        println!(
            "\nDISABLED, no working sensor found: {}\nThese keys type nothing. Check their sensor and solder, then \
             calibrate again.",
            names_of(&disabled)
        );
    }
    Ok(())
}

fn run(cmd_: Command) -> Result<(), String> {
    if cmd_ == Command::Help {
        println!(
            "{USAGE}\n\n{}\n\n{}\n\n{}\n\n{}\n\n{}\n\n{}\n\n{}\n\n{}\n\n{}\n\n{}\n\n{}\n\n{}",
            typetest::USAGE,
            latency::USAGE,
            radio::USAGE,
            profiles::USAGE,
            stroke::USAGE,
            gametune::USAGE,
            keymaps::USAGE,
            brain::USAGE,
            dictsync::USAGE,
            leds::USAGE,
            knobs::USAGE,
            config::USAGE
        );
        return Ok(());
    }
    // either of the two may be the one plugged in
    if let Command::Radio(cmd) = cmd_ {
        // keys and images are files: no device is opened for them
        let (k, d) = if cmd.offline() {
            (Err("offline".to_owned()), Err("offline".to_owned()))
        } else {
            (Board::open(), Board::open_dongle())
        };
        fn device(r: &Result<Board, String>) -> Result<&dyn radio::Device, String> {
            r.as_ref()
                .map(|b| b as &dyn radio::Device)
                .map_err(Clone::clone)
        }
        print!("{}", radio::run(cmd, device(&k), device(&d))?);
        return Ok(());
    }
    if let Command::PracticeReport { dir } = &cmd_ {
        // the board's reference frames when it is there (read only), else the defaults
        let board = Board::open().ok();
        let (cfg, refs) = board
            .as_ref()
            .and_then(|b| {
                Some((
                    stroke::read_cfg(b, practice::SLOT).ok()?,
                    stroke::read_refs(b).ok()?,
                ))
            })
            .unwrap_or((
                steno_common::strokecfg::DepthStrokeCfg::OFF,
                steno_common::refs::DEFAULT_REFS,
            ));
        print!(
            "{}",
            practice::report(std::path::Path::new(dir), &cfg, &refs)?
        );
        return Ok(());
    }
    // `typetest watch` only reads the keyboard's own nodes
    if let Command::TypeTest(cmd) = &cmd_
        && let Some(done) = typetest::run_watch(cmd)
    {
        print!("{}", done?);
        return Ok(());
    }
    let b = Board::open()?;
    match cmd_ {
        Command::Latency(cmd) => print!("{}", latency::run(&b, cmd)?),
        Command::TypeTest(cmd) => print!("{}", typetest::run(&b, &cmd)?),
        Command::Practice {
            dict,
            cycles,
            crack,
        } => practice_session(&b, dict, cycles, crack)?,
        Command::PracticeReport { .. } => unreachable!(),
        Command::Info => print!("{}", format_info(&b.info()?)),
        Command::Learn => print!("{}", format_learn(&b.learn()?)),
        Command::CalibrateSave => {
            let (rest, bottom) = save_done(&b)?;
            println!("Partial save: {}.", kept_text(rest, bottom));
        }
        Command::Wipe { keys, yes } => {
            if keys.is_empty() {
                if !yes && !confirm("Wipe the calibration of every key (they learn again)?") {
                    println!("Nothing changed.");
                    return Ok(());
                }
                b.expect_ok(Request::CalWipe { key: None })?;
                println!(
                    "Every key wiped: they learn from the next presses and lock in on their own."
                );
            } else {
                for &k in &keys {
                    b.expect_ok(Request::CalWipe { key: Some(k as u8) })?;
                    println!("{} wiped: it learns again.", key_name(k));
                }
            }
        }
        Command::NoSwitch {
            keys,
            clear,
            force,
            rest_mv,
            bottom_mv,
        } => print!(
            "{}",
            no_switch(&b, &keys, clear, force, rest_mv, bottom_mv)?
        ),
        Command::Status => {
            print!("{}", format_status(&b.statuses()?));
            // faults after the table; a firmware older than protocol 7 has none
            if let Some((f, u)) = b.diag() {
                print!("\n{}", format_diag(&f, &u));
            }
        }
        Command::Diag => match b.diag() {
            Some((f, u)) => {
                print!("{}", format_diag(&f, &u));
                let scan = b.diag_scan();
                if let Some(l) = b.diag_leds() {
                    // the firmware that has the scan page counts a late LED wake-up from `SLOW_WAKE_US`; older ones
                    // from `SLOW_SEND_US`
                    let wake = if scan.is_some() {
                        steno_common::diag::SLOW_WAKE_US
                    } else {
                        steno_common::diag::SLOW_SEND_US
                    };
                    print!("{}", format_diag_leds(&l, wake));
                }
                if let Some(p) = b.diag_power() {
                    print!("{}", format_diag_power(p));
                }
                if let Some(s) = scan {
                    print!("{}", format_diag_scan(&s));
                }
                let pass = b.diag_pass();
                if let Some(d) = b.diag_sampler() {
                    print!("{}", format_diag_sampler(&d, pass.as_ref()));
                }
                if let Some(e) = b.diag_edge() {
                    print!("{}", format_diag_edge(&e));
                }
                if let Some(f) = b.diag_first() {
                    print!("{}", format_diag_first(&f));
                }
                if let Ok(Response::DiagWasd(w)) = b.call(Request::Diag { page: 11 }) {
                    print!("{}", latency::format_diag(&w));
                }
                if let Some(p) = pass {
                    print!("{}", format_diag_pass(&p));
                }
                if let Some(r) = b.diag_rest() {
                    print!("{}", format_diag_rest(&r));
                }
                if let Some(t) = b.diag_tasks() {
                    print!("{}", format_diag_tasks(&t));
                }
            }
            None => {
                return Err(
                    "the board does not answer Diag (firmware older than protocol 7)".into(),
                );
            }
        },
        Command::Dry { mode, millis } => {
            let ask = |m: u8| keymaps::KeyLink::call5(&b, pk::Request::Dry { mode: m });
            let on = |r: Result<pk::Response, String>| match r? {
                pk::Response::Ack {
                    status: Status::Ok,
                    detail,
                    ..
                } => Ok(detail),
                other => Err(format!(
                    "unexpected answer {other:?} (firmware without dry mode?)"
                )),
            };
            if mode == 1 {
                // the board ends dry 2 s after the last command: keep asking, so a stopped tool leaves it mute for
                // 2 s at most
                let start = Instant::now();
                println!(
                    "dry: the board sends nothing to the host while this runs{}; Ctrl-C ends it (typing is back within 2 s)",
                    millis.map_or(String::new(), |ms| format!(
                        " ({} s)",
                        f64::from(ms) / 1000.0
                    ))
                );
                if on(ask(dry::mode::ON))? & dry::detail::ON == 0 {
                    return Err(
                        "the board did not turn dry on (just left by Esc x3 / Fn x5? wait 5 s)"
                            .into(),
                    );
                }
                loop {
                    let d = on(ask(dry::mode::BEAT))?;
                    if d & dry::detail::ESCAPED != 0 {
                        println!("dry: left on the board (Esc x3 or Fn x5)");
                        return Ok(());
                    }
                    if d & dry::detail::ON == 0 {
                        return Err(
                            "the board ended dry (USB reset, suspend or a missed beat)".into()
                        );
                    }
                    if millis
                        .is_some_and(|ms| start.elapsed() >= Duration::from_millis(u64::from(ms)))
                    {
                        break;
                    }
                    sleep(Duration::from_millis(500));
                }
                let now = on(ask(dry::mode::OFF))? & dry::detail::ON != 0;
                println!("dry: {}", if now { "on" } else { "off" });
            } else {
                let now = on(ask(mode))? & dry::detail::ON != 0;
                println!("dry: {}", if now { "on" } else { "off" });
            }
        }
        Command::Passes(set) => print!("{}", radio::full_passes(&b, set)?),
        Command::Sampler(set) => print!("{}", radio::loop_scan(&b, set)?),
        Command::First(set) => print!("{}", radio::bench_switch(&b, &radio::FIRST, set)?),
        Command::Lead(set) => print!("{}", radio::lead(&b, set)?),
        Command::Sof(set) => print!("{}", radio::sof_follow(&b, set)?),
        Command::Suspend(policy) => match b.call(Request::SuspendPolicy { policy })? {
            Response::Ack {
                status: Status::Ok,
                detail,
                ..
            } => println!(
                "suspend policy: {}",
                if detail == 1 {
                    "gate (sensors off between polls)"
                } else {
                    "keep (sensors stay on)"
                }
            ),
            Response::Ack { status, .. } => {
                return Err(format!(
                    "board refused: {status:?} (gating needs the wireless board)"
                ));
            }
            other => return Err(format!("unexpected answer {other:?}")),
        },
        Command::Calibrate => {
            let r = calibrate(&b);
            if r.is_err() {
                let _ = b.call(Request::CalAbort);
            }
            r?;
        }
        Command::Reset { yes } => {
            if !yes && !confirm("Erase the stored calibration?") {
                println!("Nothing changed.");
                return Ok(());
            }
            b.expect_ok(Request::CalReset)?;
            println!("Calibration erased; the board now uses its power-up rest levels.");
        }
        Command::Bootloader => {
            b.expect_ok(Request::Bootloader)?;
            println!(
                "Rebooting into DFU (USB {:04x}:{:04x}).",
                usb_ids::VID,
                usb_ids::PID_BOOTLOADER
            );
        }
        Command::Profiles { cmd, json } => match profiles::run(&b, &cmd, json) {
            Ok(out) => print!("{out}"),
            Err(e) => {
                if json {
                    print!("{}", profiles::error_json(&e));
                }
                return Err(e);
            }
        },
        Command::Keymaps { cmd, json } => match keymaps::run(&b, &cmd, json) {
            Ok(out) => print!("{out}"),
            Err(e) => {
                if json {
                    print!("{}", profiles::error_json(&e));
                }
                return Err(e);
            }
        },
        Command::Stream {
            every,
            millis,
            csv,
            deadband,
            heartbeat,
        } => {
            if deadband > 0 {
                keymaps::KeyLink::call5(
                    &b,
                    pk::Request::StreamFilter {
                        deadband,
                        heartbeat_ms: heartbeat,
                    },
                )?;
            }
            stream(&b, every, millis as f32 / 1000.0, csv)?;
        }
        Command::Brain(cmd) => run_brain(&b, cmd)?,
        Command::Sync(cmd) => print!("{}", dictsync::run(&b, &cmd)?),
        Command::Leds(cmd) => print!("{}", leds::run(&b, &cmd)?),
        Command::Knobs(cmd) => print!("{}", knobs::run(&b, &cmd)?),
        Command::Config(cmd) => print!("{}", config::run(&b, &cmd)?),
        Command::Help | Command::Radio(_) => unreachable!(),
    }
    Ok(())
}

fn read_file(path: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{path}: {e}"))
}

/// A progress line on stderr, about every 2 %.
fn progress(what: &str, total: usize) -> impl FnMut(usize) {
    let what = what.to_string();
    let start = Instant::now();
    let mut shown = 0usize;
    move |done| {
        if done * 50 / total.max(1) > shown * 50 / total.max(1) || done >= total {
            shown = done;
            let secs = start.elapsed().as_secs_f64().max(0.001);
            eprint!(
                "\r{what}: {:5.1} %  {:.0} KB/s ",
                100.0 * done.min(total) as f64 / total.max(1) as f64,
                done as f64 / secs / 1000.0
            );
            if done >= total {
                eprintln!();
            }
        }
    }
}

fn run_brain(b: &Board, cmd: brain::Cmd) -> Result<(), String> {
    use steno_protocol::link::Part;
    // One tool writes the brain at a time: a second one waits here for the first to end
    let writes = matches!(
        cmd,
        brain::Cmd::Flash { .. }
            | brain::Cmd::DictPush { .. }
            | brain::Cmd::LexiconPush { .. }
            | brain::Cmd::Recover { .. }
    );
    let _lock = writes
        .then(|| {
            brain::update_lock(&brain::update_lock_path(), &mut || {
                eprintln!(
                    "another lykboard-calib is writing the brain (flash, dict push, lexicon push or recover): \
                     waiting for it to end"
                );
            })
        })
        .flatten();
    match cmd {
        brain::Cmd::Status => print!("{}", brain::status_text(b)?),
        brain::Cmd::Unicode { mode } => println!("unicode: {}", brain::unicode_mode(b, mode)?),
        brain::Cmd::Flash { image } => {
            let data = read_file(&image)?;
            brain::check_app(&data)?;
            brain::push(b, Part::Image, &data, 0, &mut progress("image", data.len()))?;
            println!("Image written and checked; the brain restarts into it.");
        }
        brain::Cmd::DictPush { file, version } => {
            let data = read_file(&file)?;
            let own = brain::check_dict(&data)?;
            let version = version.unwrap_or(own);
            brain::push(
                b,
                Part::Dict,
                &data,
                version,
                &mut progress("dictionary", data.len()),
            )?;
            println!(
                "Dictionary version {version} written and checked; the brain restarts to open it."
            );
        }
        brain::Cmd::LexiconPush { file } => {
            let (flat, version) = brain::lexicon_image(&read_file(&file)?)?;
            // Refused before the first byte when the brain cannot write it (no 4-byte flash writes)
            brain::require_lexicon_update(b)?;
            brain::push(
                b,
                Part::Lexicon,
                &flat,
                version,
                &mut progress("lexicon", flat.len()),
            )?;
            println!(
                "Lexicon version {version:#010x} written and checked; the brain restarts to open it (`brain status`: \
                 solver)."
            );
            println!(
                "Lexicon ({:.1} MB) written and checked; the brain restarts to open it.",
                flat.len() as f64 / 1e6
            );
        }
        brain::Cmd::Recover {
            image,
            offset,
            baud,
            keep_otadata,
            flash_mb,
        } => {
            let data = read_file(&image)?;
            let mut bar = progress("ROM loader", data.len());
            brain::recover(
                b,
                &data,
                offset,
                baud,
                keep_otadata,
                flash_mb,
                &mut |what, n| {
                    if what == "image" {
                        bar(n);
                    }
                },
            )?;
            println!("Recovery image written at {offset:#x} and verified; the brain restarts.");
        }
        brain::Cmd::BootLog { seconds } => {
            use std::io::Write as _;
            eprintln!("brain boot log ({seconds} s, through the ROM loader; no flash is written):");
            let mut stdout = std::io::stdout();
            brain::boot_log(b, seconds, &mut |bytes| {
                let _ = stdout.write_all(bytes);
                let _ = stdout.flush();
            })?;
            println!();
            eprintln!("The board restarted the brain normally.");
        }
    }
    Ok(())
}

/// Turns the depth stream on, reads it for `seconds`, turns it off. One line per frame with `--csv`
/// (`seq,time_us,slot,flags,depth0..depth75`), otherwise the keys that are down about ten times a second plus a summary.
fn stream(b: &Board, every: u16, seconds: f32, csv: bool) -> Result<(), String> {
    use steno_common::stream::{Frame, STREAM_REPORT_LEN};
    let api = HidApi::new().map_err(|e| format!("hidapi: {e}"))?;
    let info = api
        .device_list()
        .find(|d| {
            d.vendor_id() == usb_ids::VID
                && d.product_id() == usb_ids::PID_APP
                && (d.usage_page() == 0xFF01
                    || d.interface_number() == i32::from(usb_ids::IF_STREAM))
        })
        .ok_or("no depth stream interface (is the firmware new enough? `lykboard-calib info`)")?;
    let dev = info
        .open_device(&api)
        .map_err(|e| format!("open {}: {e}", info.path().to_string_lossy()))?;
    b.expect_ok(Request::Stream { every })?;
    let (start, mut last_print) = (Instant::now(), Instant::now());
    let (mut frames, mut dropped, mut prev) = (0u64, 0u64, None::<u32>);
    let mut buf = [0u8; STREAM_REPORT_LEN];
    let result = loop {
        if start.elapsed().as_secs_f32() >= seconds {
            break Ok(());
        }
        match dev.read_timeout(&mut buf, 200) {
            Ok(0) => continue,
            Ok(n) if n == STREAM_REPORT_LEN => {}
            Ok(_) => continue,
            Err(e) => break Err(format!("read: {e}")),
        }
        let Some(f) = Frame::decode(&buf) else {
            continue;
        };
        frames += 1;
        if let Some(p) = prev {
            dropped += u64::from(f.seq.wrapping_sub(p).wrapping_sub(1));
        }
        prev = Some(f.seq);
        if csv {
            let d: Vec<String> = f.depths.iter().map(u16::to_string).collect();
            println!(
                "{},{},{},{},{}",
                f.seq,
                f.time_us,
                f.slot,
                f.flags,
                d.join(",")
            );
        } else if last_print.elapsed() >= Duration::from_millis(100) {
            last_print = Instant::now();
            let held: Vec<String> = (0..NUM_KEYS)
                .filter(|&i| f.depths[i] >= 20)
                .map(|i| {
                    format!(
                        "{}:{}{}",
                        KEY_IDS[i],
                        f.depths[i],
                        if f.down[i] { "*" } else { "" }
                    )
                })
                .collect();
            println!(
                "#{} slot {}{} {}",
                f.seq,
                f.slot,
                if f.flags & 1 != 0 { " analog-WASD" } else { "" },
                held.join(" ")
            );
        }
    };
    let _ = b.expect_ok(Request::Stream { every: 0 });
    let _ = keymaps::KeyLink::call5(
        b,
        pk::Request::StreamFilter {
            deadband: 0,
            heartbeat_ms: steno_common::stream::DEFAULT_HEARTBEAT_MS,
        },
    );
    result?;
    let secs = start.elapsed().as_secs_f64();
    eprintln!(
        "{frames} frames in {secs:.1} s ({:.0}/s, {:.2} MB/s), {dropped} skipped (the board drops frames a slow host does not read; `--every N` thins the stream)",
        frames as f64 / secs,
        frames as f64 * STREAM_REPORT_LEN as f64 / secs / 1e6
    );
    Ok(())
}

/// `stroke practice`: the tuning session (`practice`). The board is dry while it runs; settings change in RAM between
/// rounds; saving asks first.
#[allow(clippy::too_many_lines)]
fn practice_session(
    b: &Board,
    dict: Option<String>,
    cycles: usize,
    crack_only: bool,
) -> Result<(), String> {
    use practice as pr;
    let order: &[pr::Round] = if crack_only {
        &pr::CRACK_ROUNDS
    } else {
        &pr::ROUNDS
    };
    use std::sync::mpsc;
    use steno_common::stream::{Frame as StreamFrame, STREAM_REPORT_LEN};
    let home = std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_default();
    let dir = dict.map_or_else(
        || home.join(".config/keymux/steno"),
        std::path::PathBuf::from,
    );
    let dicts: Vec<(String, String)> = pr::dictionary_files(&dir)
        .iter()
        .filter_map(|p| {
            Some((
                p.file_name()?.to_string_lossy().into_owned(),
                std::fs::read_to_string(p).ok()?,
            ))
        })
        .collect();
    let words = pr::word_outlines(&dicts, &pr::WORDS);
    if words.is_empty() {
        return Err(format!(
            "no one-stroke outlines of common words in the dictionaries under {} (`--dict DIR` names another folder)",
            dir.display()
        ));
    }
    println!("{}", pr::coverage_text(&words));
    let (mut params, mut cfg, refs) = pr::read_board(b)?;
    let (start_params, start_cfg) = (params.clone(), cfg);
    let session = pr::new_session_dir()?;
    let api = HidApi::new().map_err(|e| format!("hidapi: {e}"))?;
    let info = api
        .device_list()
        .find(|d| {
            d.vendor_id() == usb_ids::VID
                && d.product_id() == usb_ids::PID_APP
                && (d.usage_page() == 0xFF01
                    || d.interface_number() == i32::from(usb_ids::IF_STREAM))
        })
        .ok_or("no depth stream interface (is the firmware new enough? `lykboard-calib info`)")?;
    let dev = info
        .open_device(&api)
        .map_err(|e| format!("open {}: {e}", info.path().to_string_lossy()))?;
    let dry_ask = |m: u8| -> Result<u16, String> {
        match keymaps::KeyLink::call5(b, pk::Request::Dry { mode: m })? {
            pk::Response::Ack {
                status: Status::Ok,
                detail,
                ..
            } => Ok(detail),
            other => Err(format!(
                "unexpected answer {other:?} (firmware without dry mode?)"
            )),
        }
    };
    if dry_ask(dry::mode::ON)? & dry::detail::ON == 0 {
        return Err("the board did not go dry (just left by Esc x3 / Fn x5? wait 5 s)".into());
    }
    b.expect_ok(Request::Stream { every: 1 })?;
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            if tx.send(line.unwrap_or_default()).is_err() {
                break;
            }
        }
    });
    println!(
        "Tuning session: {} rounds{}, about {} minutes. The board is dry (it types nothing) while this runs.\n\
         Write each prompt as it says: a word and its outline (x6: six times in a row), at your own pace; lift your hands\n\
         after it and it moves on by itself (a prompt starts counting once every key is up).\n\
         Enter alone skips a prompt, q then Enter ends the session. Esc x3 on the board also ends dry.\n\
         Settings change on the board in RAM between rounds; nothing is saved unless you say so at the end.\n\
         Recording (depths and key states only, owner-only): {}",
        order.len() * cycles,
        if words.is_empty() {
            " (no dictionaries found)"
        } else {
            " of your own outlines"
        },
        if crack_only {
            2 * cycles
        } else {
            3 * cycles + 2
        },
        session.display()
    );
    let mut frames: Vec<pr::Frame> = Vec::new();
    let mut attempts: Vec<pr::Attempt> = Vec::new();
    let mut rounds: Vec<(String, pr::Tally)> = Vec::new();
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos() as u64);
    let mut rng = pr::Rng::new(seed);
    let mut live = pr::Live::new();
    let (mut last_raw, mut base) = (None::<u32>, 0u64);
    let mut last_beat = Instant::now();
    let mut buf = [0u8; STREAM_REPORT_LEN];
    let result = (|| -> Result<(), String> {
        let mut n = 0;
        for _ in 0..cycles {
            for &round in order {
                n += 1;
                let prompts = pr::round_prompts(round, &words, &mut rng);
                if prompts.is_empty() {
                    continue;
                }
                println!("\n== round {n}: {} ==", round.name());
                let first = attempts.len();
                for (i, p) in prompts.iter().enumerate() {
                    print!("  {:>2}/{}  {}   ", i + 1, prompts.len(), p.shown);
                    let _ = std::io::stdout().flush();
                    live.next();
                    live.set_assist(&params, &cfg.crack);
                    let (shown, mut hinted) = (Instant::now(), false);
                    loop {
                        if !hinted && !live.armed() && shown.elapsed() >= Duration::from_secs(1) {
                            print!("(lift every key to start) ");
                            let _ = std::io::stdout().flush();
                            hinted = true;
                        }
                        if last_beat.elapsed() >= Duration::from_millis(500) {
                            last_beat = Instant::now();
                            let mut d = dry_ask(dry::mode::BEAT)?;
                            if d & dry::detail::ESCAPED != 0 {
                                println!("\nEsc x3 on the board: the session ends");
                                return Ok(());
                            }
                            // the fit between rounds takes a moment: dry ended 2 s after the last beat, so again
                            if d & dry::detail::ON == 0 {
                                d = dry_ask(dry::mode::ON)?;
                            }
                            if d & dry::detail::ON == 0 {
                                return Err(
                                    "the board left dry mode (a USB reset, or Esc x3 just before)"
                                        .into(),
                                );
                            }
                        }
                        match rx.try_recv() {
                            Ok(l) if l.trim() == "q" => return Ok(()),
                            Ok(_) => {
                                println!("skipped");
                                break;
                            }
                            Err(_) => {}
                        }
                        match dev.read_timeout(&mut buf, 50) {
                            Ok(len) if len == STREAM_REPORT_LEN => {}
                            Ok(_) => continue,
                            Err(e) => return Err(format!("read: {e}")),
                        }
                        let Some(sf) = StreamFrame::decode(&buf) else {
                            continue;
                        };
                        if let Some(prev) = last_raw {
                            base += u64::from(sf.time_us.wrapping_sub(prev));
                        }
                        last_raw = Some(sf.time_us);
                        let mut down = 0u128;
                        for (k, d) in sf.down.iter().enumerate() {
                            if *d {
                                down |= 1 << k;
                            }
                        }
                        let f = pr::Frame {
                            t: base,
                            depth: sf.depths,
                            down,
                        };
                        let step =
                            live.step(&f, p.strokes.len(), cfg.enabled.then_some((&cfg, &refs)));
                        frames.push(f);
                        match step {
                            pr::Step::Going => {}
                            pr::Step::Skipped => {
                                println!("(nothing written: skipped)");
                                break;
                            }
                            pr::Step::Done(t0, t1) => {
                                let (c, _) = stroke::align(&live.strokes, &p.strokes);
                                if c.exact == p.strokes.len()
                                    && live.strokes.len() == p.strokes.len()
                                {
                                    println!("ok");
                                } else {
                                    let got: Vec<String> =
                                        live.strokes.iter().map(|&s| pr::notation(s)).collect();
                                    println!(
                                        "{} of {} exact; the board made: {}",
                                        c.exact,
                                        p.strokes.len(),
                                        got.join(" ")
                                    );
                                }
                                attempts.push(pr::Attempt {
                                    kind: p.kind,
                                    t0,
                                    t1,
                                    meant: p.strokes.clone(),
                                });
                                break;
                            }
                        }
                    }
                }
                let rule = if cfg.enabled {
                    pr::Rule::Depth(&cfg, &refs)
                } else if steno_common::crack::is_off(&cfg.crack) {
                    pr::Rule::Board
                } else {
                    pr::Rule::Assist(&params, &cfg.crack)
                };
                let t = pr::score(rule, &frames, &attempts[first..]);
                println!("round {n} on the board's settings as they were:");
                print!("{}", pr::tally_text(round.name(), &t));
                rounds.push((round.name().to_owned(), t));
                pr::save(&session, &frames, &attempts, &start_params, &start_cfg)?;
                // the fit on everything so far, applied in RAM
                println!("fitting on everything so far...");
                let f = pr::fit(&frames, &attempts, &params, &cfg, &refs);
                print!("{}", pr::fit_text(&f));
                if !f.changed.is_empty() || f.depth != cfg.enabled || f.crack != cfg.crack {
                    cfg = pr::apply(b, &f, &cfg)?;
                    params.clone_from(&f.params);
                    println!("applied to the board's steno slot (RAM only)");
                } else {
                    println!("nothing to change");
                }
            }
        }
        Ok(())
    })();
    let _ = b.expect_ok(Request::Stream { every: 0 });
    let _ = dry_ask(dry::mode::OFF);
    let saved = pr::save(&session, &frames, &attempts, &start_params, &start_cfg);
    result?;
    saved?;
    println!("\nRounds (exact strokes on the settings each round ran on):");
    for (i, (name, t)) in rounds.iter().enumerate() {
        println!(
            "  {:>2}  {:>4.0} %  ({} of {})  {name}",
            i + 1,
            t.accuracy(),
            t.all.exact,
            t.all.meant
        );
    }
    if !attempts.is_empty() {
        let now_rule = if cfg.enabled {
            practice::Rule::Depth(&cfg, &refs)
        } else {
            practice::fixed(&params, &cfg.crack)
        };
        println!("The whole recording replayed:");
        print!(
            "{}",
            pr::tally_text(
                "settings at the start",
                &pr::score(
                    pr::fixed(&start_params, &start_cfg.crack),
                    &frames,
                    &attempts
                )
            )
        );
        print!(
            "{}",
            pr::tally_text("settings now", &pr::score(now_rule, &frames, &attempts))
        );
        println!("The keys of one finger:");
        print!(
            "{}",
            crackfit::crack_text(&crackfit::pair_motion(&frames, &attempts, &params))
        );
        println!("How the keys moved:");
        print!(
            "{}",
            pr::motion_text(&pr::motion(&frames, &attempts, &params))
        );
    }
    let changed: Vec<usize> = (0..NUM_KEYS)
        .filter(|&k| params[k] != start_params[k])
        .collect();
    if changed.is_empty() && cfg.enabled == start_cfg.enabled && cfg.crack == start_cfg.crack {
        println!("Nothing changed on the board.");
        return Ok(());
    }
    print!("Save these settings to the board's flash (`profile save steno`)? [y/N] ");
    let _ = std::io::stdout().flush();
    let yes = rx
        .recv_timeout(Duration::from_secs(120))
        .is_ok_and(|l| matches!(l.trim(), "y" | "Y" | "yes"));
    if yes {
        profiles::ack(b, Request::SaveProfile { slot: pr::SLOT })?;
        println!("saved");
    } else {
        println!(
            "not saved: the board keeps them until it restarts (`profile save steno` saves, `profile defaults steno` or a restart undoes)"
        );
    }
    print!("{}", pr::config_ron_text(&params, &changed, &cfg));
    println!(
        "(keymux's settings sync sends config.ron to the board: without these lines a later sync puts the old values back)"
    );
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if is_version_request(&args) {
        println!("lykboard-calib {}", env!("LYKBOARD_VERSION"));
        return ExitCode::SUCCESS;
    }
    let command = match parse_args(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}\n\n{}", profiles::USAGE);
            return ExitCode::from(2);
        }
    };
    match run(command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("lykboard-calib: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    /// The diag's usb power line: what the board declares, its VDD, and the low-power profile with its reason.
    #[test]
    fn the_usb_power_line_says_the_profile() {
        use steno_common::diag::{DiagPower, power_flags as f};
        let up = DiagPower {
            phase: 2,
            grant: 1,
            host: 1,
            flags: f::SENSORS | f::BRAIN | f::LEDS,
            budget_ma: 100,
            estimate_ma: 443,
            session: 0,
            brown_outs: 0,
            vdd_mv: 3291,
        };
        let s = super::format_diag_power(up);
        assert!(
            s.starts_with("usb power     up; configured, asks 100 mA; on: sensors brain leds"),
            "{s}"
        );
        assert!(
            s.contains("about 443 mA") && s.ends_with("; VDD 3.29 V\n"),
            "{s}"
        );
        assert_eq!(s.lines().count(), 1);
        let low = DiagPower {
            flags: f::SENSORS | f::BRAIN,
            estimate_ma: 323,
            session: 1,
            brown_outs: 2,
            ..up
        };
        let s = super::format_diag_power(low);
        assert!(s.contains("on: sensors brain -"), "{s}");
        assert!(
            s.contains("LOW-POWER PROFILE since the brown-out guard tripped"),
            "{s}"
        );
        assert!(
            s.contains("(2 brown-outs this plug-in): LEDs off until the cable is plugged in again"),
            "{s}"
        );
        let sag = super::format_diag_power(DiagPower {
            session: 3,
            brown_outs: 1,
            ..low
        });
        assert!(
            sag.contains("since VDD sagged under 3.10 V (1 brown-out this"),
            "{sag}"
        );
        // firmware from before: 500 mA, no session, no VDD
        let old = super::format_diag_power(DiagPower {
            budget_ma: 500,
            vdd_mv: 0,
            ..up
        });
        assert!(
            old.contains("configured, asks 500 mA") && !old.contains("VDD"),
            "{old}"
        );
        let hub = super::format_diag_power(DiagPower { grant: 2, ..up });
        assert!(
            hub.contains("100 mA configuration (hub mode, LEDs off)"),
            "{hub}"
        );
    }

    #[test]
    fn a_calibration_with_dead_keys_ends_by_itself() {
        use super::{GIVE_UP_AFTER, MAX_SKIPPED, PressWait, SKIP_AFTER, press_wait};
        let s = std::time::Duration::from_secs(1);
        assert_eq!(press_wait(1, SKIP_AFTER.saturating_sub(s)), PressWait::Wait);
        assert_eq!(press_wait(1, SKIP_AFTER), PressWait::SaveWithout);
        assert_eq!(press_wait(MAX_SKIPPED, SKIP_AFTER), PressWait::SaveWithout);
        assert_eq!(press_wait(MAX_SKIPPED + 1, SKIP_AFTER), PressWait::Wait);
        assert_eq!(
            press_wait(MAX_SKIPPED + 1, GIVE_UP_AFTER),
            PressWait::GiveUp
        );
    }

    use super::*;

    /// A hidraw node with a second program on it (the web page's live table): every report the board sends
    /// reaches both, so this tool also reads the answers to the other program's requests, queued before its own
    /// request and between the request and its answer.
    #[derive(Default)]
    struct SharedNode {
        inbox: std::cell::RefCell<std::collections::VecDeque<[u8; REPORT_LEN]>>,
        /// The other program's next page.
        other: std::cell::Cell<usize>,
    }

    /// Key `i`'s status: `raw` says which key it is.
    fn status_page(first: usize) -> [u8; REPORT_LEN] {
        let count = (NUM_KEYS - first).min(KEYS_PER_STATUS);
        let mut keys = [KeyStatus::default(); KEYS_PER_STATUS];
        for (n, k) in keys.iter_mut().take(count).enumerate() {
            k.raw = 1000 + (first + n) as u16;
        }
        Response::KeyStatus {
            first: first as u8,
            count: count as u8,
            keys,
        }
        .encode()
    }

    impl SharedNode {
        fn other_answer(&self) {
            // pages out of step with this tool's, the short last page among them
            let page = self.other.get();
            self.other
                .set((page + 7) % NUM_KEYS.div_ceil(KEYS_PER_STATUS));
            let first = page * KEYS_PER_STATUS;
            self.inbox.borrow_mut().push_back(status_page(first));
        }
    }

    impl Hid for SharedNode {
        fn write(&self, data: &[u8]) -> Result<(), String> {
            let Some(Request::KeyStatus { first }) = Request::decode(&data[1..]) else {
                return Err("unexpected request".into());
            };
            self.other_answer();
            self.inbox
                .borrow_mut()
                .push_back(status_page(usize::from(first)));
            self.other_answer();
            Ok(())
        }

        fn read_timeout(&self, buf: &mut [u8], _ms: i32) -> Result<usize, String> {
            Ok(self.inbox.borrow_mut().pop_front().map_or(0, |r| {
                buf.copy_from_slice(&r);
                r.len()
            }))
        }
    }

    /// A board that answers update chunks, with a late answer to the step before and another program's report queued
    /// ahead of each answer.
    #[derive(Default)]
    struct UpdateNode {
        inbox: std::cell::RefCell<std::collections::VecDeque<[u8; REPORT_LEN]>>,
        writes: std::cell::Cell<u32>,
    }

    impl Hid for UpdateNode {
        fn write(&self, data: &[u8]) -> Result<(), String> {
            use steno_protocol::tagteam::{BrainUpdate, UpdateReply};
            let mut r = [0u8; REPORT_LEN];
            r.copy_from_slice(&data[1..]);
            let req = BrainUpdate::decode(&r).map_err(|e| format!("{e:?}"))?;
            self.writes.set(self.writes.get() + 1);
            let reply = |taken: u32| {
                UpdateReply {
                    status: 0,
                    code: 0,
                    target: req.target,
                    op: req.op,
                    taken,
                }
                .encode()
            };
            let mut inbox = self.inbox.borrow_mut();
            // the step before's answer, arriving late, and a report for another program
            inbox.push_back(reply(req.offset));
            inbox.push_back(status_page(0));
            inbox.push_back(reply(req.offset + req.data.len() as u32));
            Ok(())
        }

        fn read_timeout(&self, buf: &mut [u8], _ms: i32) -> Result<usize, String> {
            Ok(self.inbox.borrow_mut().pop_front().map_or(0, |r| {
                buf.copy_from_slice(&r);
                r.len()
            }))
        }
    }

    #[test]
    fn an_update_step_takes_its_own_answer_without_draining_first() {
        use steno_protocol::link::Part;
        use steno_protocol::tagteam::{BrainUpdate, UpdateOp, UpdateReply};
        let board = Board {
            dev: UpdateNode::default(),
        };
        let wire: &dyn brain::Wire = &board;
        for (i, at) in [0u32, 56, 112].into_iter().enumerate() {
            let body = BrainUpdate {
                target: Part::Image,
                op: UpdateOp::Chunk,
                offset: at,
                data: &[7; 56],
            }
            .encode()
            .unwrap();
            let end = at + 56;
            let a = wire
                .exchange_step(&body, Duration::from_secs(1), &|a| {
                    UpdateReply::decode(a).is_ok_and(|r| r.taken == end)
                })
                .unwrap();
            assert_eq!(UpdateReply::decode(&a).unwrap().taken, end);
            assert_eq!(board.dev.writes.get(), i as u32 + 1, "one write a step");
        }
    }

    #[test]
    fn every_status_row_is_its_own_keys_with_another_program_reading_the_board() {
        let board = Board {
            dev: SharedNode::default(),
        };
        board.dev.other_answer();
        for _ in 0..3 {
            let got = board.statuses().unwrap();
            assert_eq!(got.len(), NUM_KEYS);
            let table = format_status(&got);
            for (i, k) in got.iter().enumerate() {
                assert_eq!(usize::from(k.raw), 1000 + i, "key {}", key_name(i));
                let row = table
                    .lines()
                    .find(|l| l.starts_with(&format!("{:<18} ", key_name(i))))
                    .unwrap();
                assert!(row.contains(&format!(" {} ", 1000 + i)), "{row}");
            }
        }
    }

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn version_only_on_its_own() {
        assert!(is_version_request(&args("--version")));
        assert!(is_version_request(&args("-V")));
        assert!(!is_version_request(&args("dict push d.bin --version 3")));
        assert!(!is_version_request(&args("info --version")));
        assert!(!is_version_request(&args("")));
        // a git-hash build version, or the plain release version on a tag
        let v = env!("LYKBOARD_VERSION");
        assert!(v.starts_with(|c: char| c.is_ascii_digit()), "{v}");
    }

    #[test]
    fn diag_text_names_what_failed() {
        use steno_common::diag::{DiagBus, DiagFaults, ResetCause, SelfTest};
        let f = DiagFaults {
            self_test: SelfTest(SelfTest::RAN | SelfTest::CLOCKS),
            reset: ResetCause(ResetCause::WATCHDOG),
            vdda_mv: 3291,
            adc_timeouts: [0, 2, 0],
            stack_used: 20_000,
            stack_total: 150_000,
            max_scan_cycles: 10_800,
            ..DiagFaults::default()
        };
        let u = DiagBus {
            sof_state: 2,
            sof_ppm: -12,
            suspend_policy: 1,
            ..DiagBus::default()
        };
        let t = format_diag(&f, &u);
        assert!(
            t.contains("watchdog") && t.contains("not a power-up"),
            "{t}"
        );
        assert!(
            t.contains("FAILED: flash map, adc reference, 3V3A, otg id, usb phy"),
            "{t}"
        );
        assert!(t.contains("adc timeouts 0/2/0"), "{t}");
        assert!(t.contains("longest scan  50.0 us"), "{t}");
        assert!(
            t.contains("locked") && t.contains("-12 ppm") && t.contains("policy gate"),
            "{t}"
        );
        let ok = DiagFaults {
            self_test: SelfTest(SelfTest::RAN | SelfTest::ALL),
            ..f
        };
        assert!(format_diag(&ok, &u).contains("all passed"));
        assert!(format_diag(&DiagFaults::default(), &u).contains("did not run"));
        assert!(format_diag(&DiagFaults::default(), &u).contains("last stop     none recorded"));
        let fnb = DiagFaults {
            stop: steno_common::diag::StopReason(steno_common::diag::StopReason::BOOT_KEY),
            ..f
        };
        assert!(
            format_diag(&fnb, &u).contains("last stop     bootloader key (Fn+B)\n"),
            "{}",
            format_diag(&fnb, &u)
        );
        // the brown-out guard's own record, with the LEDs' estimate then
        let bo = DiagFaults {
            stop: steno_common::diag::StopReason(steno_common::diag::StopReason::BROWN_OUT),
            stop_detail: steno_common::diag::StopReason::led_detail(true, 151),
            ..f
        };
        assert!(
            format_diag(&bo, &u).contains(
                "last stop     brown-out guard (VDD fell below about 2.9 V)   LEDs on then, about 150 mA estimated"
            ),
            "{}",
            format_diag(&bo, &u)
        );
        let bo_dark = DiagFaults {
            stop_detail: 0,
            ..bo
        };
        assert!(format_diag(&bo_dark, &u).contains("LED supply off then"));
        let l = format_diag_leds(
            &steno_common::diag::DiagLeds {
                frames: 9000,
                slow_sends: 2,
                max_send_us: 2650,
                power_ons: 1,
                max_ma: 118,
                max_burst_nc: 20_650,
                capped: 300,
                burst_capped: 4,
                ..Default::default()
            },
            steno_common::diag::SLOW_WAKE_US,
        );
        assert!(
            l.contains("frames 9000  send errors 0  slow sends 2"),
            "{l}"
        );
        assert!(l.contains("not measured by this firmware"), "{l}");
        let leds = steno_common::diag::DiagLeds {
            frames: 9000,
            slow_wakes: 1700,
            max_wake_us: 938,
            ..Default::default()
        };
        let w = format_diag_leds(&leds, steno_common::diag::SLOW_SEND_US);
        assert!(
            w.contains("task wake-up after the DMA: late 1700 (over 50 us)  longest 938 us"),
            "{w}"
        );
        let w = format_diag_leds(&leds, steno_common::diag::SLOW_WAKE_US);
        assert!(w.contains("late 1700 (over 175 us)"), "{w}");
        // the scan loop and the tasks
        let sc = format_diag_scan(&steno_common::diag::DiagScan {
            scans: 16_905,
            uptime_ms: 10_000,
            missed_slots: 69_140,
            late_starts: 1_151,
            period_us: 125,
            max_late_us: 341,
            max_us: [77, 400, 60, 430],
            mean_q4: [67 * 16, 300 * 16 + 8, 26 * 16, 393 * 16],
        });
        assert!(
            sc.contains("1690 scans/s over 10 s (period 125 us)  missed slots 69140  late starts 1151 (longest 341 us late)"),
            "{sc}"
        );
        assert!(
            sc.contains(
                "scan start to filtered 77 / 67.0  engine 400 / 300.5  output 60 / 26.0  work 430 / 393.0"
            ),
            "{sc}"
        );
        let ps = format_diag_pass(&steno_common::diag::DiagPass {
            rested: 79_000,
            full: 1_000,
            max_us: [14, 9, 4, 120, 90, 6, 31, 260],
            mean_q4: [
                9 * 16 + 8,
                4 * 16,
                2 * 16,
                70 * 16,
                60 * 16,
                3 * 16,
                17 * 16 + 8,
                190 * 16,
            ],
            cpu: steno_common::diag::cpu_flags::ICACHE,
            flash_latency: 7,
            icache_kb: 8,
            dcache_kb: 8,
            hclk_mhz: 216,
            cycles_per_ms: 216_010,
            led_max_us: [41, 38, 44, 12, 30],
        });
        assert!(
            ps.contains("between two awaits, us: read 41  state 38  render 44  cap 12  send 30 "),
            "{ps}"
        );
        assert!(
            ps.contains("79000 rested, 1000 in full (1.25 % in full)\n"),
            "{ps}"
        );
        assert!(
            ps.contains("rest pass 31 / 17.5  full pass 260 / 190.0"),
            "{ps}"
        );
        assert!(
            ps.contains("its parts: front 14 / 9.5  rapid trigger 9 / 4.0  gate 4 / 2.0  keys 120 / 70.0  keymap 90 / 60.0  tail 6 / 3.0"),
            "{ps}"
        );
        assert!(
            ps.contains("216 MHz by the PLL, 216010 cycles/ms counted  flash 7 wait states  icache on (8 KB)  dcache OFF (8 KB)"),
            "{ps}"
        );
        {
            use steno_common::diag::{DiagPass, DiagSampler, pass_phase, sampler_flags};
            let mut d = DiagSampler {
                flags: sampler_flags::RUNNING,
                samples: 8_000 * 60,
                since_ms: 60_000,
                merged: 420,
                backlog_max: 3,
                jitter_max_q4: 24,
                chain_max_us: 52,
                chain_mean_q4: 16 * 47,
                handler_max_q4: 28,
                starts: 1,
                lat_reports: 1234,
                lat_max_us: [310, 318, 440],
                lat_mean_q4: [16 * 230, 16 * 236, 16 * 300],
                ..Default::default()
            };
            let mut pass = DiagPass::default();
            pass.max_us[pass_phase::FULL] = 482;
            pass.mean_q4[pass_phase::FULL] = 16 * 182;
            pass.max_us[pass_phase::REST] = 49;
            pass.mean_q4[pass_phase::REST] = 16 * 28;
            let ss = format_diag_sampler(&d, Some(&pass));
            assert!(
                ss.contains("sampler       timer: 8000 samples/s over 60 s  periods without a sample 0  samples lost 0"),
                "{ss}"
            );
            assert!(
                ss.contains("merged 420") && ss.contains("most waiting at once 3"),
                "{ss}"
            );
            assert!(ss.contains("longest / mean us: 52 / 47.0  longest interrupt 1.8 us  start off the grid by at most 1.5 us"), "{ss}");
            assert!(ss.contains("rest 49 / 28.0  full 482 / 182.0"), "{ss}");
            assert!(
                ss.contains("pass done 310 / 230.0  in the USB FIFO 318 / 236.0  taken by the host 440 / 300.0"),
                "{ss}"
            );
            d.flags = sampler_flags::FAULT | sampler_flags::SWITCHED_OFF;
            d.faults = 1;
            d.fault_adc = 2;
            let off = format_diag_sampler(&d, None);
            assert!(off.contains("sampler       LOOP"), "{off}");
            assert!(
                off.contains("switched to the loop") && off.contains("never finished"),
                "{off}"
            );
            assert!(off.contains("faults 1 (ADC3)"), "{off}");
            assert!(
                format_diag_sampler(&DiagSampler::default(), None)
                    .contains("on the cable only, after the first scan")
            );
            let e = steno_common::diag::DiagEdge {
                fifo_hist: [2, 60, 30, 8, 0, 0, 0, 0],
                stage_max_us: [70, 40, 90, 95, 30],
                stage_mean_q4: [16 * 47, 16 * 20, 16 * 30, 16 * 28, 16 * 12],
                age_max_us: 131,
                age_mean_q4: 16 * 48,
                wake_max_us: 86,
                wake_mean_q4: 16 * 3 + 8,
                split_max_us: [41, 77],
                split_mean_q4: [16 * 12, 16 * 20 + 4],
            };
            let es = format_diag_edge(&e);
            assert!(
                es.contains("key edge      100 reports")
                    && es.contains(
                        "<100: 2  <150: 60  <200: 30  <250: 8  <300: 0  <400: 0  <600: 0  more: 0"
                    ),
                "{es}"
            );
            assert!(
                es.contains("half of them under 150 us, all of them under 250 us"),
                "{es}"
            );
            assert!(
                es.contains("sample 70 / 47.0  engine 40 / 20.0  keys 90 / 30.0  keymap 95 / 28.0  out 30 / 12.0"),
                "{es}"
            );
            assert!(
                es.contains("is filtered 131 / 48.0") && es.contains("timer's word 86 / 3.5"),
                "{es}"
            );
            assert!(
                es.contains("radio keys): 41 / 12.0") && es.contains("calm): 77 / 20.2"),
                "{es}"
            );
            let slow = steno_common::diag::DiagEdge {
                fifo_hist: [0, 0, 0, 0, 0, 0, 1, 2],
                ..Default::default()
            };
            assert!(
                format_diag_edge(&slow)
                    .contains("half of them over 600 us, all of them over 600 us"),
                "{}",
                format_diag_edge(&slow)
            );
            assert!(
                format_diag_edge(&steno_common::diag::DiagEdge::default())
                    .contains("half of them - us")
            );
        }
        let mut rest = steno_common::diag::DiagRest {
            itcm_bytes: 4316,
            stepped: 123_456,
            ..Default::default()
        };
        for n in 0..steno_common::diag::rest_part::COUNT {
            rest.max_us[n] = 10 + n as u16;
            rest.mean_q4[n] = 16 * (n as u16 + 1) + 8;
        }
        let rs = format_diag_rest(&rest);
        assert!(
            rs.contains("rest pass     84.0 us without the ADC scan"),
            "{rs}"
        );
        assert!(
            rs.contains("top 10 / 1.5  after 11 / 2.5  front 12 / 3.5  rapid trigger 13 / 4.5  prelude 14 / 5.5  gate 15 / 6.5\n"),
            "{rs}"
        );
        assert!(
            rs.contains("notes 16 / 7.5  stream 17 / 8.5  power 18 / 9.5  dry 19 / 10.5  typer 20 / 11.5  reports 21 / 12.5\n"),
            "{rs}"
        );
        assert!(
            rs.contains(
                "123456 scans filtered while the ADCs converted   ITCM 4316 of 16384 bytes"
            ),
            "{rs}"
        );
        assert!(
            format_diag_rest(&steno_common::diag::DiagRest::default()).contains("ITCM not used")
        );
        let off = format_diag_pass(&steno_common::diag::DiagPass {
            hclk_mhz: 216,
            cycles_per_ms: 108_000,
            cpu: steno_common::diag::cpu_flags::REST_OFF,
            ..Default::default()
        });
        assert!(off.contains("REST PASSES OFF"), "{off}");
        assert!(off.contains("MORE THAN 1 % OFF THE PLL"), "{off}");
        let mut tk = steno_common::diag::DiagTasks::default();
        tk.code[0] = steno_common::diag::task::SCAN;
        tk.max_us[0] = 430;
        tk.long[0] = u16::MAX;
        tk.code[3] = steno_common::diag::task::VENDOR;
        tk.max_us[3] = 520;
        tk.long[3] = 3;
        let tt = format_diag_tasks(&tk);
        assert!(
            tt.contains("(polls of 50 us or more): vendor 520 (3)  scan 430 (65535+)\n"),
            "{tt}"
        );
        assert!(
            format_diag_tasks(&steno_common::diag::DiagTasks::default()).contains("not measured")
        );
        assert!(l.contains("worst frame 118 mA est.  worst burst 20.6 uC (limit 28.0)  capped 300 (by the burst 4)"), "{l}");
        // a plain plug-in on the F723 sets the brown-out flag too: not flagged
        let plug = DiagFaults {
            reset: ResetCause(ResetCause::POWER_ON | ResetCause::BROWN_OUT | ResetCause::PIN),
            ..f
        };
        assert!(!format_diag(&plug, &u).contains("not a power-up"));
    }

    #[test]
    fn parses_commands() {
        assert_eq!(parse_args(&args("")), Ok(Command::Help));
        assert_eq!(parse_args(&args("-h")), Ok(Command::Help));
        assert_eq!(parse_args(&args("info")), Ok(Command::Info));
        assert_eq!(parse_args(&args("status")), Ok(Command::Status));
        assert_eq!(parse_args(&args("diag")), Ok(Command::Diag));
        for gone in ["usb", "usb hubmode", "usb hubmode on", "usb hubmode off"] {
            assert_eq!(
                parse_args(&args(gone)),
                Err(USB_HUBMODE_GONE.into()),
                "{gone}"
            );
        }
        assert_eq!(
            parse_args(&args("diag suspend")),
            Ok(Command::Suspend(None))
        );
        assert_eq!(parse_args(&args("diag passes")), Ok(Command::Passes(None)));
        assert_eq!(
            parse_args(&args("diag passes full")),
            Ok(Command::Passes(Some(true)))
        );
        assert_eq!(
            parse_args(&args("diag passes rest")),
            Ok(Command::Passes(Some(false)))
        );
        assert!(parse_args(&args("diag passes maybe")).is_err());
        assert_eq!(parse_args(&args("diag first")), Ok(Command::First(None)));
        assert_eq!(
            parse_args(&args("diag first off")),
            Ok(Command::First(Some(false)))
        );
        assert_eq!(
            parse_args(&args("diag lead on")),
            Ok(Command::Lead(Some(true)))
        );
        assert_eq!(parse_args(&args("diag sof")), Ok(Command::Sof(None)));
        assert_eq!(
            parse_args(&args("diag sof on")),
            Ok(Command::Sof(Some(true)))
        );
        assert!(parse_args(&args("diag lead maybe")).is_err());
        {
            use steno_common::diag::{DiagFirst, first_flags};
            let f = format_diag_first(&DiagFirst {
                flags: first_flags::FIRST | first_flags::LEAD,
                first: 100,
                wrong: 0,
                given_max_us: 171,
                given_mean_q4: 16 * 118,
                own_max_us: 66,
                own_mean_q4: 16 * 29 + 8,
                fifo_hist: [0, 2, 30, 50, 12, 4, 2, 0],
                lead_visits: 412,
                ..DiagFirst::default()
            });
            assert!(
                f.contains("report first  on: 100 key reports")
                    && f.contains(
                        "<70: 0  <90: 2  <110: 30  <130: 50  <150: 12  <175: 4  <200: 2  more: 0"
                    )
                    && f.contains("half of them under 130 us, all of them under 200 us")
                    && f.contains("longest / mean us: 171 / 118.0")
                    && f.contains("report built) 66 / 29.5"),
                "{f}"
            );
            assert!(
                f.contains("newest reading on:") && f.contains("412 key visits"),
                "{f}"
            );
            assert!(
                f.contains("host's frames off: 0 start-of-frames a second")
                    && f.contains("the scan starts at -,"),
                "{f}"
            );
            let f = format_diag_first(&DiagFirst {
                flags: first_flags::SOF_ON | first_flags::SOF_LOCKED,
                scan_at_us: 101,
                fifo_at_us: 97,
                taken_at_us: 121,
                sof_hz: 8000,
                ..DiagFirst::default()
            });
            assert!(
                f.contains("report first  off") && f.contains("newest reading off"),
                "{f}"
            );
            assert!(
                f.contains("host's frames on, in lock: 8000 start-of-frames a second")
                    && f.contains("the scan starts at 101, a key's report is in the FIFO at 97, the host has taken one at 121"),
                "{f}"
            );
        }
        assert_eq!(
            parse_args(&args("diag sampler")),
            Ok(Command::Sampler(None))
        );
        assert_eq!(
            parse_args(&args("diag sampler loop")),
            Ok(Command::Sampler(Some(true)))
        );
        assert_eq!(
            parse_args(&args("diag sampler timer")),
            Ok(Command::Sampler(Some(false)))
        );
        assert!(parse_args(&args("diag sampler off")).is_err());
        assert_eq!(
            parse_args(&args("diag suspend gate")),
            Ok(Command::Suspend(Some(
                steno_common::suspend::Policy::GateSensors
            )))
        );
        assert_eq!(
            parse_args(&args("dry on --seconds 1.5")),
            Ok(Command::Dry {
                mode: 1,
                millis: Some(1500)
            })
        );
        assert_eq!(
            parse_args(&args("dry status")),
            Ok(Command::Dry {
                mode: 2,
                millis: None
            })
        );
        assert!(parse_args(&args("dry maybe")).is_err());
        assert_eq!(parse_args(&args("calibrate")), Ok(Command::Calibrate));
        assert_eq!(
            parse_args(&args("reset")),
            Ok(Command::Reset { yes: false })
        );
        assert_eq!(
            parse_args(&args("reset --yes")),
            Ok(Command::Reset { yes: true })
        );
        assert_eq!(parse_args(&args("bootloader")), Ok(Command::Bootloader));
        assert!(parse_args(&args("flash")).is_err());
        assert!(parse_args(&args("info status")).is_err());
    }

    #[test]
    fn status_table_flags_and_summary() {
        let mut keys = vec![KeyStatus::default(); NUM_KEYS];
        keys[0] = KeyStatus {
            raw: 2000,
            distance: 0,
            rest: 2000,
            bottom: 4090,
            noise: 3,
            noise_bottom: 0,
            flags: flag::CALIBRATED | flag::CLIPPING,
            flags2: 0,
        };
        keys[1] = KeyStatus {
            raw: 1800,
            distance: 300,
            rest: 2100,
            bottom: 1100,
            noise: 60,
            noise_bottom: 0,
            flags: flag::CALIBRATED | flag::NOISY | flag::PRESSED,
            flags2: 0,
        };
        let t = format_status(&keys);
        assert!(t.contains("R1C1 (Base)"));
        assert!(t.contains("CLIPPING"));
        assert!(t.contains("down noisy"));
        assert!(
            t.contains("76 keys: 74 uncalibrated, 0 learned without a calibration, 1 clipping")
        );
        assert!(t.contains("worst clipping margin 5 LSB, worst rest noise 60 LSB p2p"));
    }

    #[test]
    fn calibrate_noswitch_parses() {
        let ns = |s: &str| parse_args(&args(s));
        assert_eq!(
            ns("calibrate noswitch R3C3 R1C13 R3C3"),
            Ok(Command::NoSwitch {
                keys: vec![
                    profiles::parse_key("R1C13").unwrap(),
                    profiles::parse_key("R3C3").unwrap()
                ],
                clear: false,
                force: false,
                rest_mv: 1500,
                bottom_mv: 400,
            })
        );
        assert_eq!(
            ns("calibrate noswitch --rest-mv 1600 --bottom-mv 300 --force 5"),
            Ok(Command::NoSwitch {
                keys: vec![5],
                clear: false,
                force: true,
                rest_mv: 1600,
                bottom_mv: 300,
            })
        );
        assert!(matches!(
            ns("calibrate noswitch --clear R1C13"),
            Ok(Command::NoSwitch {
                clear: true,
                force: false,
                ..
            })
        ));
        assert!(ns("calibrate noswitch").is_err(), "no key");
        assert!(ns("calibrate noswitch --clear --force 3").is_err());
        assert!(ns("calibrate noswitch --rest-mv 5000 3").is_err());
        assert!(
            ns("calibrate noswitch --rest-mv 1500 --bottom-mv 1400 3").is_err(),
            "too close"
        );
        assert!(ns("calibrate noswitch --bogus 3").is_err());
        assert!(ns("calibrate noswitch R9C99").is_err());
        assert_eq!(
            ns("calibrate"),
            Ok(Command::Calibrate),
            "plain calibrate unchanged"
        );
    }

    #[test]
    fn status_and_learn_show_keys_without_a_switch() {
        let mut keys = vec![KeyStatus::default(); NUM_KEYS];
        keys[12] = KeyStatus {
            raw: 2110,
            distance: 0,
            rest: 1888,
            bottom: 503,
            noise: 8,
            noise_bottom: 0,
            flags: flag::CALIBRATED,
            flags2: flag2::NO_SWITCH,
        };
        let t = format_status(&keys);
        let row = t.lines().find(|l| l.starts_with(KEY_IDS[12])).unwrap();
        assert!(
            row.contains(" 1888   503  1385") && row.ends_with("no switch"),
            "{row}"
        );
        assert!(!row.contains("held-noise"), "{row}");
        assert!(t.contains("1 keys have no switch"), "{t}");
        assert!(
            !t.contains("worst clipping margin"),
            "a fixed calibration is no measured one"
        );
        assert_eq!(no_switch_keys(&keys), vec![12]);
        let report = no_switch_report(&keys, &[12], false, 1, 3254);
        assert!(
            report.contains("1 keys changed, 0 already so; stored"),
            "{report}"
        );
        assert!(
            report.contains("rest 1888 (1.50 V), bottom 503 (0.40 V), reads 2110 (1.68 V) now"),
            "{report}"
        );
        assert!(report.contains(&format!("calibrate noswitch --clear {}", KEY_IDS[12])));
        let mut learn = vec![LearnEntry::default(); NUM_KEYS];
        learn[12] = LearnEntry {
            state: LearnEntry::STATE_NO_SWITCH,
            way: LearnEntry::WAY_FALLING,
            settled: true,
            rest: 1888,
            span: 1385,
            estimate: 1385,
            ..LearnEntry::default()
        };
        let l = format_learn(&(learn, 0));
        let row = l.lines().find(|r| r.starts_with(KEY_IDS[12])).unwrap();
        assert!(
            row.contains("no switch") && row.contains(" 1888   503  1385"),
            "{row}"
        );
        assert!(l.contains(", 1 no switch (fixed, never learned)"), "{l}");
    }

    #[test]
    fn what_an_early_end_kept_in_words() {
        assert_eq!(
            kept_text(76, 12),
            "rest for 76 keys, bottom for 12; the rest keep their old calibration"
        );
        assert!(kept_text(70, 0).ends_with("(keys still learning keep learning)"));
        assert!(kept_text(0, 0).starts_with("nothing saved"));
    }

    #[test]
    fn learn_and_wipe_parse() {
        assert_eq!(parse_args(&args("learn")), Ok(Command::Learn));
        assert_eq!(
            parse_args(&args("calibrate save")),
            Ok(Command::CalibrateSave)
        );
        assert_eq!(
            parse_args(&args("wipe --yes")),
            Ok(Command::Wipe {
                keys: vec![],
                yes: true
            })
        );
        assert_eq!(
            parse_args(&args("wipe R1C1 5")),
            Ok(Command::Wipe {
                keys: vec![0, 5],
                yes: false
            })
        );
        assert!(parse_args(&args("wipe R99C99")).is_err());
    }

    #[test]
    fn learn_table_shows_state_bottom_noise_and_mm() {
        let mut keys = vec![LearnEntry::default(); NUM_KEYS];
        keys[0] = LearnEntry {
            state: LearnState::Locked as u8,
            way: LearnEntry::WAY_FALLING,
            settled: true,
            misfit: true,
            rest: 1600,
            span: 1200,
            estimate: 1200,
            presses: 9,
            rest_noise: 11,
            bottom_noise: 24,
            spring: 200,
        };
        keys[1] = LearnEntry {
            state: LearnState::Learning as u8,
            way: LearnEntry::WAY_UNKNOWN,
            settled: false,
            rest: 1500,
            span: 600,
            estimate: 600,
            ..LearnEntry::default()
        };
        let t = format_learn(&(keys, 1180));
        let row0 = t.lines().nth(1).unwrap();
        assert!(
            row0.contains("locked") && row0.contains(" 400 ") && row0.contains("700mm/s"),
            "{row0}"
        );
        // 24 LSB of 1200 = 20 thousandths = 0.07 mm
        assert!(row0.contains("0.07"), "{row0}");
        assert!(row0.contains("no longer fits"), "{row0}");
        let row1 = t.lines().nth(2).unwrap();
        assert!(
            row1.contains("learning") && row1.contains("held at plug-in"),
            "{row1}"
        );
        assert!(
            t.contains("1 locked, 0 confident, 1 learning, 0 clamped"),
            "{t}"
        );
        assert!(
            t.contains("74 disabled") && t.contains("median span: 1180"),
            "{t}"
        );
    }

    #[test]
    fn status_table_shows_learned_keys() {
        let mut keys = vec![KeyStatus::default(); NUM_KEYS];
        keys[0] = KeyStatus {
            raw: 2400,
            distance: 1000,
            rest: 1900,
            bottom: 2450,
            noise: 0,
            noise_bottom: 0,
            flags: flag::LEARNED | flag::PRESSED,
            flags2: 0,
        };
        keys[1].flags = flag::DISABLED;
        let t = format_status(&keys);
        let row = t.lines().find(|l| l.starts_with("R1C1")).unwrap();
        assert!(row.contains(" 1900  2450   550"), "{row}");
        assert!(row.ends_with("down learned"), "{row}");
        assert!(!row.contains("uncalibrated"));
        assert!(t.contains("76 keys: 74 uncalibrated, 1 learned without a calibration"));
        assert!(
            !t.contains("worst clipping margin"),
            "no calibrated key: no margin line"
        );
    }

    #[test]
    fn info_warns_on_table_mismatch() {
        let mut i = Info {
            protocol: 1,
            num_keys: NUM_KEYS as u8,
            num_mux: 10,
            table_hash: TABLE_HASH,
            page_error: 0,
            scan_ns_calc: 64_000,
            scan_ns_measured: 0,
            scan_errors: 0,
            actuation: 400,
            rt_press: 60,
            rt_release: 60,
            rapid_trigger: true,
            version: [0; 24],
        };
        assert!(!format_info(&i).contains("DIFFERS"));
        i.table_hash ^= 1;
        assert!(format_info(&i).contains("DIFFERS"));
        assert!(format_info(&i).contains("calibration   calibrated"));
    }
}
