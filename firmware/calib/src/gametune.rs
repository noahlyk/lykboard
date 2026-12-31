//! `lykboard-calib gametune ...`: the gaming slot's keys on the least travel their own noise allows
//! (`steno_common::gametune`). `show` only reads; `on` and `off` set and clear a mark on the keys in the board's RAM
//! (their numbers are never touched, so `off` is the whole way back); `save` is the only one that writes flash.
//!
//! What `show` prints is worked out here with the board's own code from what the board answers: its calibration, its
//! profile and its keymap.

use std::fmt::Write as _;

use steno_common::calib::KeyCal;
use steno_common::gametune::{self, Verdict, magnet_mm100, unscaled, unscaled_step};
use steno_common::keytable::{KEY_IDS, NUM_KEYS};
use steno_common::noisefloor::{NoiseFloor, noise_pm};
use steno_common::profile::{GAMING_SLOT, KeyParams, field};
use steno_common::protocol::{
    KEYS_PER_LEARN, KEYS_PER_STATUS, KeyStatus, Request, Response, Status, Target, flag, flag2,
};
use steno_common::rt::RtConfig;

use crate::profiles::{
    KeySel, Link, ack, info, json_str, key_label, mm_text, parse_key, read_extras, read_keys,
    rt_status, slot_name,
};

const SLOT: u8 = GAMING_SLOT as u8;
/// Finger speeds the gain is given for, mm/s: a slow, a normal and a fast press. Assumed, not measured.
pub const SPEEDS: [(&str, f64); 3] = [("slow", 30.0), ("normal", 100.0), ("fast", 300.0)];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Keys {
    /// The gaming slot's W A S D.
    Wasd,
    Sel(KeySel),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TuneCmd {
    Show { keys: Keys },
    On { keys: Keys },
    Off { keys: Keys },
    Save,
}

pub const USAGE: &str = "\
gametune: the gaming profile's keys on the least travel their own noise allows (off until you turn it on; --json works):
  gametune [show] [--keys wasd|all|R3C3,...]   dry run: present and proposed per key, mm; changes nothing
  gametune on [--keys wasd|all|R3C3,...]       use them now (RAM only; default wasd). The profile's numbers stay
  gametune off [--keys wasd|all|R3C3,...]      back to the profile's numbers (RAM only; default all)
  gametune save                                store the gaming profile, marks included (the boot profile is not made gaming)";

pub fn parse(words: &[&str], flags: &[(&str, &str)]) -> Result<TuneCmd, String> {
    let mut keys = None;
    for (f, v) in flags {
        match (*f, *v) {
            ("--keys", "all") => keys = Some(Keys::Sel(KeySel::All)),
            ("--keys", "wasd") => keys = Some(Keys::Wasd),
            ("--keys", v) => {
                let l = v.split(',').map(parse_key).collect::<Result<_, _>>()?;
                keys = Some(Keys::Sel(KeySel::List(l)));
            }
            _ => return Err(format!("gametune: unknown option {f}")),
        }
    }
    match words {
        [] | ["show"] => Ok(TuneCmd::Show {
            keys: keys.unwrap_or(Keys::Wasd),
        }),
        ["on"] => Ok(TuneCmd::On {
            keys: keys.unwrap_or(Keys::Wasd),
        }),
        ["off"] => Ok(TuneCmd::Off {
            keys: keys.unwrap_or(Keys::Sel(KeySel::All)),
        }),
        ["save"] if keys.is_none() => Ok(TuneCmd::Save),
        ["save"] => Err("gametune save: stores the whole gaming profile, no --keys".into()),
        _ => Err(format!("unknown gametune command: {}", words.join(" "))),
    }
}

/// One key as the board runs it now without tuning, and as it would tuned.
struct Row {
    key: usize,
    /// Rest and held-down noise, thousandths of the range (0: not measured).
    noise: (u16, u16),
    present: RtConfig,
    proposed: RtConfig,
    why: &'static str,
    marked: bool,
    /// The stored calibration no longer fits the key: not marked by `on`.
    misfit: bool,
}

impl Row {
    fn lowered(&self) -> bool {
        self.proposed != self.present
    }

    /// Actuation points as thousandths of the range: present, proposed.
    const fn actuation(&self) -> (u16, u16) {
        (
            unscaled(&self.present, self.present.actuation),
            unscaled(&self.proposed, self.proposed.actuation),
        )
    }

    /// Travel saved, mm: on the linear scale, and by the magnet estimate.
    fn saved_mm(&self) -> (f64, f64) {
        let (a, b) = self.actuation();
        let linear = f64::from(a - b) * f64::from(steno_common::settings::TRAVEL_MM100) / 1e5;
        let magnet = f64::from(magnet_mm100(a) - magnet_mm100(b)) / 100.0;
        (linear, magnet)
    }
}

/// The calibration entry of a key that has one of its own (not learning, disabled or without a switch).
fn calibration(s: &KeyStatus) -> Option<KeyCal> {
    let usable = s.flags & flag::CALIBRATED != 0
        && s.flags & flag::DISABLED == 0
        && s.flags2 & flag2::NO_SWITCH == 0;
    usable.then_some(KeyCal {
        rest: s.rest,
        bottom: s.bottom,
        noise: s.noise,
        noise_bottom: s.noise_bottom,
    })
}

fn statuses(link: &dyn Link) -> Result<Vec<KeyStatus>, String> {
    let mut all = Vec::with_capacity(NUM_KEYS);
    for first in (0..NUM_KEYS).step_by(KEYS_PER_STATUS) {
        match link.call(Request::KeyStatus { first: first as u8 })? {
            Response::KeyStatus { count, keys, .. } => {
                all.extend_from_slice(&keys[..count as usize]);
            }
            other => return Err(format!("unexpected answer {other:?}")),
        }
    }
    Ok(all)
}

fn misfits(link: &dyn Link) -> Result<Vec<bool>, String> {
    let mut all = Vec::with_capacity(NUM_KEYS);
    for first in (0..NUM_KEYS).step_by(KEYS_PER_LEARN) {
        match link.call(Request::LearnStatus { first: first as u8 })? {
            Response::LearnStatus { count, keys, .. } => {
                all.extend(keys[..count as usize].iter().map(|k| k.misfit));
            }
            other => return Err(format!("unexpected answer {other:?}")),
        }
    }
    Ok(all)
}

fn select(link: &dyn Link, keys: &Keys) -> Result<Vec<usize>, String> {
    Ok(match keys {
        Keys::Wasd => read_extras(link, SLOT)?.1.map(usize::from).to_vec(),
        Keys::Sel(KeySel::All) => (0..NUM_KEYS).collect(),
        Keys::Sel(KeySel::List(l)) => l.clone(),
    })
}

fn rows(link: &dyn Link, keys: &Keys) -> Result<Vec<Row>, String> {
    let status = statuses(link)?;
    let misfit = misfits(link)?;
    let params = read_keys(link, SLOT)?;
    let layers = link.keymap_layers(SLOT);
    Ok(select(link, keys)?
        .into_iter()
        .map(|key| {
            let cal = calibration(&status[key]);
            // no calibration: no noise, which raises nothing
            let noise = cal.as_ref().map_or((0, 0), noise_pm);
            let mut present = NoiseFloor::raise(noise.0, params[key].to_rt());
            present.rapid_trigger = rt_status(SLOT, key, &params[key], layers.as_deref()).0;
            let (proposed, verdict) = gametune::tune(noise.0, noise.1, &present);
            let why = if misfit[key] {
                "the calibration no longer fits: calibrate it first"
            } else if verdict == Verdict::Lowered && noise.1 == 0 {
                "tuned; held-down noise not measured, rapid trigger steps stay"
            } else {
                verdict.text()
            };
            Row {
                key,
                noise,
                present,
                proposed: if misfit[key] { present } else { proposed },
                why,
                marked: params[key].tune,
                misfit: misfit[key],
            }
        })
        .collect())
}

fn table(rows: &[Row]) -> String {
    let mut s = String::from(
        "gaming profile, present -> proposed, mm. Press point: where the finger really is, by an ESTIMATED field curve (not\n\
         measured). The other columns: the linear scale of `profile get` (3.50 mm = the sensor's whole range)\n\
         key            on   press point    linear         zone ends      RT press       RT release     noise rest/held\n",
    );
    let pair = |a: u16, b: u16| format!("{} -> {}", mm_text(a), mm_text(b));
    for r in rows {
        let (p, q) = (&r.present, &r.proposed);
        let (a, b) = r.actuation();
        let zone = |c: &RtConfig| unscaled(c, c.actuation - c.release_hysteresis);
        let step = |x: u16, y: u16| pair(unscaled_step(p, x), unscaled_step(q, y));
        let noise = |n: u16| {
            if n == 0 { "?".to_owned() } else { mm_text(n) }
        };
        let _ = writeln!(
            s,
            "{:<14} {:<4} {:<14} {:<14} {:<14} {:<14} {:<14} {:<15} {}",
            key_label(r.key),
            if r.marked { "yes" } else { "no" },
            format!(
                "{:.2} -> {:.2}",
                f64::from(magnet_mm100(a)) / 100.0,
                f64::from(magnet_mm100(b)) / 100.0
            ),
            pair(a, b),
            pair(zone(p), zone(q)),
            step(p.rt_press_sensitivity, q.rt_press_sensitivity),
            step(p.rt_release_sensitivity, q.rt_release_sensitivity),
            format!("{}/{}", noise(r.noise.0), noise(r.noise.1)),
            r.why
        );
    }
    let lowered: Vec<&Row> = rows.iter().filter(|r| r.lowered()).collect();
    if !lowered.is_empty() {
        let mean = |f: &dyn Fn(&Row) -> f64| {
            lowered.iter().map(|r| f(r)).sum::<f64>() / lowered.len() as f64
        };
        let (l, m) = (mean(&|r| r.saved_mm().0), mean(&|r| r.saved_mm().1));
        let _ = writeln!(
            s,
            "a press counts earlier by (calculated, mean of the {} tuned keys, finger at a steady speed):",
            lowered.len()
        );
        for (name, v) in SPEEDS {
            let _ = writeln!(
                s,
                "  {name:<7} {v:>4} mm/s: {:.1} ms by the estimated field curve ({:.1} ms if it were linear)",
                m / v * 1000.0,
                l / v * 1000.0
            );
        }
    }
    s
}

fn row_json(r: &Row) -> String {
    let cfg = |c: &RtConfig| {
        format!(
            "{{\"actuation\":{},\"release_hysteresis\":{},\"rt_press\":{},\"rt_release\":{},\"top_deadzone\":{},\"bottom_deadzone\":{}}}",
            c.actuation,
            c.release_hysteresis,
            c.rt_press_sensitivity,
            c.rt_release_sensitivity,
            c.top_deadzone,
            c.bottom_deadzone
        )
    };
    let (l, m) = r.saved_mm();
    format!(
        "{{\"index\":{},\"id\":{},\"on\":{},\"rest_noise\":{},\"held_noise\":{},\"present\":{},\"proposed\":{},\
         \"saved_mm_linear\":{l:.3},\"saved_mm_field_estimate\":{m:.3},\"why\":{}}}",
        r.key,
        json_str(KEY_IDS[r.key]),
        r.marked,
        r.noise.0,
        r.noise.1,
        cfg(&r.present),
        cfg(&r.proposed),
        json_str(r.why)
    )
}

/// Sets or clears the mark on `keys`; the count of keys written.
fn mark(link: &dyn Link, keys: &[usize], on: bool) -> Result<u16, String> {
    let req = Request::SetKeyParams {
        slot: SLOT,
        mask: field::TUNE,
        target: Target::keys(keys),
        params: KeyParams {
            tune: on,
            ..KeyParams::gaming()
        },
    };
    match link.call(req)? {
        Response::Ack {
            status: Status::BadArgument,
            ..
        } => Err("this firmware has no gametune: flash a newer one".into()),
        Response::Ack {
            status: Status::Ok,
            detail,
            ..
        } => Ok(detail),
        other => Err(format!("board refused: {other:?}")),
    }
}

pub fn run(link: &dyn Link, cmd: &TuneCmd, json: bool) -> Result<String, String> {
    match cmd {
        TuneCmd::Show { keys } => {
            let rows = rows(link, keys)?;
            if json {
                let l: Vec<String> = rows.iter().map(row_json).collect();
                return Ok(format!("{{\"ok\":true,\"keys\":[{}]}}\n", l.join(",")));
            }
            Ok(format!(
                "{}nothing was changed; `gametune on` uses the proposed values (RAM only)\n",
                table(&rows)
            ))
        }
        TuneCmd::On { keys } => {
            let rows = rows(link, keys)?;
            let on: Vec<usize> = rows.iter().filter(|r| !r.misfit).map(|r| r.key).collect();
            if on.is_empty() {
                return Err("no key to tune: their calibration no longer fits".into());
            }
            let n = mark(link, &on, true)?;
            if json {
                return Ok(format!("{{\"ok\":true,\"keys_on\":{n}}}\n"));
            }
            Ok(format!(
                "{}{n} keys marked, {} of them run lower thresholds in the gaming profile now (RAM only)\n\
                 back: `gametune off` (or a replug); keep: `gametune save`\n",
                table(&rows),
                rows.iter().filter(|r| r.lowered()).count()
            ))
        }
        TuneCmd::Off { keys } => {
            let n = mark(link, &select(link, keys)?, false)?;
            Ok(if json {
                format!("{{\"ok\":true,\"keys_off\":{n}}}\n")
            } else {
                format!(
                    "{n} keys back on the gaming profile's numbers (RAM only; `gametune save` if they were saved on)\n"
                )
            })
        }
        TuneCmd::Save => {
            ack(link, Request::SaveProfile { slot: SLOT })?;
            let boot = info(link)?.boot;
            Ok(if json {
                format!("{{\"ok\":true,\"saved\":{SLOT},\"boot\":{boot}}}\n")
            } else {
                format!(
                    "gaming profile saved, tuning marks included; the board boots into slot {boot} ({})\n",
                    slot_name(boot)
                )
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use steno_common::calib::{CalPage, Calibration};
    use steno_common::keymap::Action;
    use steno_common::profile::ProfileSet;
    use steno_common::protocol::LearnEntry;
    use steno_common::service::{Handled, ProfileService};

    use super::*;
    use crate::profiles;

    const W: usize = 0;
    const UNMEASURED: usize = 1;
    const MISFIT: usize = 2;

    /// The device logic with a calibration beside it, real wire encoding both ways.
    struct Fake {
        svc: RefCell<ProfileService>,
        flash: RefCell<ProfileSet>,
        writes: RefCell<usize>,
    }

    /// The gaming slot's W A S D: W normal, A without a held-down noise, S with a calibration that no longer fits.
    fn wasd() -> [usize; 4] {
        ProfileSet::defaults().slots[GAMING_SLOT]
            .extras
            .wasd
            .map(usize::from)
    }

    fn cal(key: usize) -> KeyCal {
        KeyCal {
            rest: 2100,
            bottom: 600,
            noise: 20,
            noise_bottom: if key == wasd()[UNMEASURED] { 0 } else { 25 },
        }
    }

    impl Fake {
        fn new() -> Self {
            let mut set = ProfileSet::defaults();
            set.boot_slot = SLOT;
            let mut svc = ProfileService::from_set(set.clone(), 0);
            let page = CalPage {
                keys: core::array::from_fn(cal),
                radio: false,
            };
            svc.engine
                .set_noise_floor(Some(NoiseFloor::from_calibration(&Calibration::from_page(
                    &page,
                ))));
            Self {
                svc: RefCell::new(svc),
                flash: RefCell::new(set),
                writes: RefCell::new(0),
            }
        }

        fn running(&self, key: usize) -> RtConfig {
            let mut svc = self.svc.borrow_mut();
            svc.engine.process(&[0; NUM_KEYS]);
            *svc.engine.running_config(key).unwrap()
        }

        fn go(&self, line: &str, json: bool) -> Result<String, String> {
            let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
            profiles::run(self, &profiles::parse("gametune", &args)?, json)
        }
    }

    impl Link for Fake {
        fn keymap_layers(&self, slot: u8) -> Option<Vec<Vec<Action>>> {
            let m = steno_common::keymaps::Keymap::default_for_slot(slot as usize);
            Some(m.layers.iter().map(|l| l.to_vec()).collect())
        }

        fn call(&self, req: Request) -> Result<Response, String> {
            let raw = req.encode();
            let req = Request::decode_checked(&raw).map_err(|s| format!("decode {s:?}"))?;
            let r = match req {
                Request::KeyStatus { first } => {
                    let first = first as usize;
                    let count = (NUM_KEYS - first).min(KEYS_PER_STATUS);
                    let mut keys = [KeyStatus::default(); KEYS_PER_STATUS];
                    for (n, k) in keys[..count].iter_mut().enumerate() {
                        let c = cal(first + n);
                        k.rest = c.rest;
                        k.bottom = c.bottom;
                        k.noise = c.noise;
                        k.noise_bottom = c.noise_bottom;
                        k.flags = flag::CALIBRATED;
                    }
                    Response::KeyStatus {
                        first: first as u8,
                        count: count as u8,
                        keys,
                    }
                }
                Request::LearnStatus { first } => {
                    let count = (NUM_KEYS - first as usize).min(KEYS_PER_LEARN);
                    let mut keys = [LearnEntry::default(); KEYS_PER_LEARN];
                    for (n, k) in keys[..count].iter_mut().enumerate() {
                        k.state = steno_common::learn::LearnState::Locked as u8;
                        k.misfit = first as usize + n == wasd()[MISFIT];
                    }
                    Response::LearnStatus {
                        first,
                        count: count as u8,
                        median: 1500,
                        keys,
                    }
                }
                req => {
                    let mut svc = self.svc.borrow_mut();
                    match svc.handle(&req) {
                        Handled::Reply(r) => r,
                        Handled::NotProfile => return Err("not profile".into()),
                        Handled::Save { slot } => {
                            let set = svc
                                .plan_save(slot, Some(self.flash.borrow().clone()))
                                .map_err(|r| format!("{r:?}"))?;
                            *self.writes.borrow_mut() += 1;
                            *self.flash.borrow_mut() = set.clone();
                            svc.commit_save(&set)
                        }
                    }
                }
            };
            Response::decode(raw[0], &r.encode()).ok_or_else(|| "bad response".into())
        }
    }

    #[test]
    fn show_reads_only_and_says_what_on_would_do() {
        let f = Fake::new();
        let t = f.go("", false).unwrap();
        println!("{t}");
        assert!(t.contains("1.52 -> 0.86   0.50 -> 0.22"), "{t}");
        assert!(t.contains("held-down noise not measured"), "{t}");
        assert!(t.contains("no longer fits"), "{t}");
        assert!(t.contains("nothing was changed"), "{t}");
        assert!(
            !f.svc
                .borrow()
                .engine
                .slot(GAMING_SLOT)
                .unwrap()
                .keys
                .iter()
                .any(|k| k.tune)
        );
        assert_eq!(*f.writes.borrow(), 0);
    }

    /// What `show` proposes is what the board's engine runs once it is on.
    #[test]
    fn on_runs_what_show_printed_off_is_the_way_back_and_only_save_writes() {
        let f = Fake::new();
        let before: Vec<RtConfig> = wasd().iter().map(|&k| f.running(k)).collect();
        let proposed = rows(&f, &Keys::Wasd).unwrap();
        f.go("on", false).unwrap();
        for (r, was) in proposed.iter().zip(&before) {
            assert_eq!(r.present, *was, "{}", KEY_IDS[r.key]);
            assert_eq!(f.running(r.key), r.proposed, "{}", KEY_IDS[r.key]);
            assert_eq!(r.lowered(), r.key != wasd()[MISFIT]);
        }
        let other = (0..NUM_KEYS).find(|k| !wasd().contains(k)).unwrap();
        assert!(!f.svc.borrow().engine.slot(GAMING_SLOT).unwrap().keys[other].tune);

        f.go("off", false).unwrap();
        for (&k, was) in wasd().iter().zip(&before) {
            assert_eq!(f.running(k), *was);
        }
        assert_eq!(*f.writes.borrow(), 0);

        f.go("on --keys all", false).unwrap();
        // gaming is active, which boots as typing: the answer says so
        let t = f.go("save", false).unwrap();
        assert!(t.contains("boots into slot 1 (typing)"), "{t}");
        assert_eq!(*f.writes.borrow(), 1);
        assert!(f.flash.borrow().slots[GAMING_SLOT].keys[wasd()[W]].tune);
    }

    #[test]
    fn json_and_bad_lines() {
        let f = Fake::new();
        let j = f.go("show --keys all --json", true).unwrap();
        assert_eq!(j.matches("\"proposed\"").count(), NUM_KEYS);
        assert!(j.starts_with("{\"ok\":true"));
        for bad in [
            "save --keys wasd",
            "on --keys R99C1",
            "fast",
            "show --speed 3",
        ] {
            assert!(f.go(bad, false).is_err(), "{bad}");
        }
    }
}
