//! Calibration without a chore: keys learn their range while they are used, lock in once the learner is sure, and the
//! locked values are stored (`steno_common::learn`, `steno_common::frontend`).
//!
//! - The scan task asks the frontend after every scan for keys that locked in or went back to learning
//!   (`on_scan`): the calibration in use changes at once (depth, actuation, noise floor, depth-stroke references), and
//!   the store is marked as behind.
//! - The vendor task writes the store when it is behind (`maybe_store`, on its own `TICK` as well as after
//!   requests, so a host that polls all the time or no USB at all does not hold it off), batched and rarely, and only
//!   once the board has been idle for `IDLE_MS` (no key down, no press in progress): a save erases one 16 KB flash
//!   sector and the CPU stalls through it (single-bank F7, code runs from the same flash; about 0.25-0.5 s by the
//!   datasheet class figure in `steno_common::store`, not measured on this board yet: `calib diag` "saves" shows the
//!   last and longest stall once one has run), so the scan stops that long and a press in it would be missed or split.
//!   Never while a brain update or recovery runs over the link (`steno::brain_update_running`): the stall would hold
//!   up its steps. The first change waits `BATCH_MS` for the others that come with it, saves are `GAP_MS` apart, at most
//!   `SAVES_PER_BOOT` a power-up. One save writes one store image.
//! - `calib wipe` (`wipe`): a key, or all, back to learning, stored at once.
//! - `CalSaveDone` (`save_done`): a manual calibration ended early (Cancel, `calibrate save`) keeps what it measured:
//!   the rest of every key once the rest phase has finished, the bottom of the keys pressed far enough.
//! - `CalNoSwitch` (`no_switch`): keys with no switch fitted get a fixed calibration, or go back to learning, stored
//!   at once (one save per request, whatever the number of keys; a host request, never a loop).

use steno_common::calib::{
    CalError, CalPage, KeyCalibration, Measured, Phase, VDDA_DEFAULT_MV, keep_measured,
    no_switch_cal,
};
use steno_common::frontend::KeyEvent;
use steno_common::keytable::NUM_KEYS;
use steno_common::protocol::{Response, Status, Target, cmd};
use steno_common::protocol_knob as knobp;

use crate::{Shared, ack, now_ms, peek_shared, refresh_refs, save_pages, store, with_shared};

/// A store change waits this long for the keys that lock in with it (ms).
pub const BATCH_MS: u32 = 60_000;
/// Saves of learned values are at least this far apart (ms) ...
pub const GAP_MS: u32 = 10 * 60_000;
/// ... and at most this many a power-up (each erases and writes one 16 KB sector; the A/B store alternates two).
pub const SAVES_PER_BOOT: u8 = 12;
/// ... and only after this long without a key down or a press in progress (ms): the erase stalls the scan.
pub const IDLE_MS: u32 = 5_000;

/// What the store still lacks.
#[derive(Clone, Copy, Debug, Default)]
pub struct State {
    /// When the calibration in use first differed from the store, ms (`None`: in step).
    dirty_since: Option<u32>,
    /// Counts changes, so a save that raced one does not mark the store in step.
    generation: u32,
    last_save: Option<u32>,
    saves: u8,
    /// The last scan with a key down or a press in progress, ms (`None`: none since power-up).
    last_active: Option<u32>,
}

impl State {
    pub const fn new() -> Self {
        Self {
            dirty_since: None,
            generation: 0,
            last_save: None,
            saves: 0,
            last_active: None,
        }
    }

    fn touch(&mut self, now: u32) {
        self.generation = self.generation.wrapping_add(1);
        self.dirty_since.get_or_insert(now);
    }
}

/// After a scan, at `now` (the pass's milliseconds: no clock reading of its own, which is a 64-bit division on every
/// pass with a key held): takes over the keys the frontend locked in or unlocked.
pub fn on_scan(s: &mut Shared, now: u32) {
    if s.front.keys_in_press() > 0 || s.any_pressed {
        s.autocal.last_active = Some(now);
    }
    if s.front.has_event() {
        take_events(s, now);
    }
}

/// The keys the frontend locked in or unlocked since the last scan: a few times in a session, so in flash and not in
/// the ITCM with the pass that asks (`scan_pass`).
#[cold]
#[inline(never)]
fn take_events(s: &mut Shared, now: u32) {
    let mut changed = false;
    while let Some((k, e)) = s.front.take_event() {
        match e {
            KeyEvent::Locked { cal, spring } => {
                s.cal.keys[k] = KeyCalibration::Calibrated(cal);
                if s.knobs.speeds[k] == 0 {
                    s.knobs.speeds[k] = spring;
                }
            }
            KeyEvent::Unlocked { rest } => s.cal.keys[k] = KeyCalibration::Fallback { rest },
        }
        changed = true;
    }
    if changed {
        s.autocal.touch(now);
        refresh_refs(s);
        #[cfg(feature = "wireless")]
        crate::wireless::calibration_changed();
    }
}

/// Writes the store if it is behind and a save is due (see the module comment). Called by the vendor task.
pub fn maybe_store(st: &mut store::Store) {
    let now = now_ms();
    // read only (asked after every request and on the vendor task's beat): the scan's passes rest through it
    let snapshot = peek_shared(|s| {
        let a = &s.autocal;
        let due = a
            .dirty_since
            .is_some_and(|t| now.wrapping_sub(t) >= BATCH_MS)
            && a.last_save.is_none_or(|t| now.wrapping_sub(t) >= GAP_MS)
            && a.saves < SAVES_PER_BOOT
            && !s.pressed.iter().any(|&p| p)
            && a.last_active.is_none_or(|t| now.wrapping_sub(t) >= IDLE_MS)
            && s.calibrator.phase() == Phase::Idle;
        due.then(|| (s.cal.clone(), s.knobs.speeds, a.generation))
    });
    let Some((cal, speeds, generation)) = snapshot else {
        return;
    };
    // Not while the brain is being written over the link: the erase stalls the whole F723 (its link to the brain and
    // USB too) for 0.25-0.5 s, enough for a step to miss its time (the save waits for the next tick)
    if crate::steno::brain_update_running() {
        return;
    }
    // Nor while steno output is on its way (a slow solver stroke can be typed seconds after the last key): a key the
    // typer pressed would stay down through the erase, and the host would repeat it
    if crate::steno::steno_busy() {
        return;
    }
    let ok = write(st, &cal, &speeds);
    with_shared(|s| {
        let a = &mut s.autocal;
        a.saves += 1;
        a.last_save = Some(now);
        if ok && a.generation == generation {
            a.dirty_since = None;
        }
    });
}

fn write(
    st: &mut store::Store,
    cal: &steno_common::calib::Calibration,
    speeds: &[u8; NUM_KEYS],
) -> bool {
    save_pages(st, |p| {
        let stored = CalPage::deserialize(&p.cal).ok();
        p.cal = CalPage::of_calibration(cal, stored.as_ref()).serialize();
        // the knob page only when a spring speed changed (the rest of it is the owner's settings, untouched)
        let mut knobs = knobp::from_page(&p.knobs);
        if knobs.speeds != *speeds {
            knobs.speeds = *speeds;
            p.knobs = knobp::to_page(&knobs);
        }
    })
}

/// `CalWipe` for one key: back to learning from the rest level in use (a disabled key: its power-up rest), stored
/// at once. Every key is `CalReset`'s job.
pub fn wipe(key: usize, st: &mut store::Store) -> Response {
    let (cal, speeds) = with_shared(|s| {
        let rest = match s.cal.keys[key] {
            KeyCalibration::Disabled => s.boot_rest[key],
            // a fixed rest is no rest level: the reading now is
            KeyCalibration::NoSwitch(_) => s.front.filtered(key),
            _ => s.front.rest(key),
        };
        let c = KeyCalibration::Fallback { rest };
        s.cal.keys[key] = c;
        s.front.set_key(key, c);
        s.knobs.speeds[key] = 0;
        refresh_refs(s);
        #[cfg(feature = "wireless")]
        crate::wireless::calibration_changed();
        s.autocal.touch(now_ms());
        (s.cal.clone(), s.knobs.speeds)
    });
    let ok = write(st, &cal, &speeds);
    if ok {
        with_shared(|s| s.autocal.dirty_since = None);
    }
    ack(
        cmd::CAL_WIPE,
        if ok { Status::Ok } else { Status::FlashError },
        key as u16,
    )
}

/// `CalSaveDone`: ends the manual calibration early (Cancel, or Save before every key was pressed) and keeps what it
/// measured (`calib::keep_measured`): the rest of every key once the hands-off rest phase has finished, the whole entry
/// (and the spring speed timed) of every key pressed far enough; every other key keeps its calibration, or keeps
/// learning. Stored at once when anything changed. Before the rest phase has finished it is refused (`WrongPhase`)
/// and the run goes on; the host then aborts it.
pub fn save_done(st: &mut store::Store) -> Response {
    let done = with_shared(|s| {
        let measured = s.calibrator.finish_done()?;
        let speeds = s.calibrator.release_speeds();
        let kept = keep_measured(&mut s.cal, &measured);
        for (i, m) in measured.iter().enumerate() {
            if !kept.changed(i) {
                continue;
            }
            s.front.set_key(i, s.cal.keys[i]);
            if matches!(m, Measured::Key(_)) && speeds[i] != 0 {
                s.knobs.speeds[i] = speeds[i];
            }
        }
        s.calibrator.abort();
        if kept.changed != 0 {
            refresh_refs(s);
            #[cfg(feature = "wireless")]
            crate::wireless::calibration_changed();
            s.autocal.touch(now_ms());
        }
        Ok::<_, CalError>((kept, s.cal.clone(), s.knobs.speeds))
    });
    match done {
        Err(_) => ack(cmd::CAL_SAVE_DONE, Status::WrongPhase, 0),
        Ok((kept, _, _)) if kept.changed == 0 => ack(cmd::CAL_SAVE_DONE, Status::Ok, 0),
        Ok((kept, cal, speeds)) => {
            let ok = write(st, &cal, &speeds);
            if ok {
                with_shared(|s| s.autocal.dirty_since = None);
            }
            ack(
                cmd::CAL_SAVE_DONE,
                if ok { Status::Ok } else { Status::FlashError },
                kept.detail(),
            )
        }
    }
}

/// `CalNoSwitch`: marks the selected keys as having no switch (the fixed calibration from `rest_mv` and `bottom_mv`,
/// converted with the 3V3A measured at boot) or, `clear`, sends those that have none back to learning. All or nothing
/// (`Calibration::set_no_switch`: a key that reads near or past the fixed rest refuses the request unless `force`).
/// Refused while a calibration runs. Stored at once when anything changed; the answer's detail is how many keys did.
pub fn no_switch(
    clear: bool,
    force: bool,
    rest_mv: u16,
    bottom_mv: u16,
    target: &Target,
    st: &mut store::Store,
) -> Response {
    let mut list = [0usize; NUM_KEYS];
    let n = target.indices(&mut list);
    let keys = &list[..n];
    // the ADC's full scale is 3V3A; an implausible measurement (or none) is not used
    let vdda = match crate::diag::vdda_mv() {
        v @ 3000..=3600 => v,
        _ => VDDA_DEFAULT_MV,
    };
    let cal = if clear {
        None
    } else {
        match no_switch_cal(rest_mv, bottom_mv, vdda) {
            Some(c) => Some(c),
            None => return ack(cmd::CAL_NO_SWITCH, Status::BadArgument, 0),
        }
    };
    let changed = with_shared(|s| {
        if s.calibrator.phase() != Phase::Idle {
            return Err(ack(cmd::CAL_NO_SWITCH, Status::WrongPhase, 0));
        }
        let front = &s.front;
        let changed = match cal {
            Some(c) => s
                .cal
                .set_no_switch(keys, c, |k| front.filtered(k), force)
                .map_err(|k| ack(cmd::CAL_NO_SWITCH, Status::BadKey, k as u16))?,
            None => s.cal.clear_no_switch(keys, |k| front.filtered(k)),
        };
        for &k in keys {
            if changed & (1u128 << k) != 0 {
                s.front.set_key(k, s.cal.keys[k]);
                s.knobs.speeds[k] = 0;
            }
        }
        if changed != 0 {
            refresh_refs(s);
            #[cfg(feature = "wireless")]
            crate::wireless::calibration_changed();
            s.autocal.touch(now_ms());
        }
        Ok((changed, s.cal.clone(), s.knobs.speeds))
    });
    let (changed, cal, speeds) = match changed {
        Ok(c) => c,
        Err(refused) => return refused,
    };
    let count = changed.count_ones() as u16;
    if changed == 0 {
        return ack(cmd::CAL_NO_SWITCH, Status::Ok, 0);
    }
    let ok = write(st, &cal, &speeds);
    if ok {
        with_shared(|s| s.autocal.dirty_since = None);
    }
    ack(
        cmd::CAL_NO_SWITCH,
        if ok { Status::Ok } else { Status::FlashError },
        count,
    )
}

// the frontend's event masks are u128
const _: () = assert!(NUM_KEYS <= 128);
