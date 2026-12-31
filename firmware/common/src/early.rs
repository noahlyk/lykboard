//! A key edge's report first: the keyboard report of a pass that a key made run in full, handed to the host before
//! the pass's other stages run.
//!
//! A pass with a key edge runs every stage after the rapid-trigger engine (`app/src/main.rs` `full_stages`): the
//! Fn + Space gesture, the radio's chords, the steno capture, key modes, the rescue light, the keymap's presses and
//! releases, profile keys, the reports, mouse and knobs, then the stream, the power plan, dry mode and the typer. It
//! is the first pass in full after thousands that rested, so its code comes from flash through a cache that holds
//! none of it: 250 to 330 us on the board from the engine's end to the report handed over (`firmware/README.md`,
//! round seven), for a report that depends on almost none of it.
//!
//! [`first`] does the part the report does depend on, in the order the full walk does it (the keyboard's switch and
//! clock, then the presses and releases of the keys the engine moved, then `Keyboard::reports`), and the pass hands
//! that report over at once. **The full walk then runs as ever**, on a keyboard that already has the keys: it finds
//! no edge of its own, is told there was one ([`First::edges`]), does not tick the keyboard's clock a second time
//! ([`First::ticked`]) and reads the layers for the Fn light as they were before the keys
//! ([`First::layers`]). What it builds at its end is the same report, which is then not sent again.
//!
//! That only holds when no stage before the keymap would have changed the keys (`down`) and no stage after it
//! changes the report. The caller answers for these, each one a "this stage does nothing for these keys":
//!
//! - **the pass before was calm and the probe is the same** (`Rest::calm_at`): no report step pending, no tap dance
//!   or one-shot on the clock, no event waiting, no mouse or knob key held, no switch in flight, the steno filter and
//!   the radio keys with nothing owed; so whatever is different now is this pass's keys;
//! - not calibrating, not the boot protocol, not dry, no steno filter state touched, no depths read by a skipped
//!   stage (depth strokes, crack assist), no stroke asking to leave steno;
//! - **not the steno profile**: its keys are the capture's (and a stroke's latency is the link's, not the scan's);
//! - the knobs idle (an arrow knob's step is a key in the report), the typer with nothing to type (while it types
//!   the report is its own), the radio's keys calm on the wireless board.
//!
//! [`first`] itself answers for the rest: the Fn key is up and was up (Fn + Space is the raw gesture's and the
//! radio's, and Fn's own layer is not worth a microsecond), a key the host has in raw mode is not pressed
//! (`Modes::raw` as the calm pass left it: a key that was up then has the mode it would get now), only keyboard
//! usages came of the keys ([`Keyboard::only_keys`]: an event, a toggle, a mouse or knob key leaves the report to
//! the full walk), and the consumer usage and the bootloader key are as they were.
//!
//! `hands/tests/rest.rs` holds a board that does this against one that never does, pass by pass, on the same
//! random sessions as the rest passes: every output and every state the same, and every report handed over early
//! the report its pass ends with.

use crate::keymap::{Keyboard, Reports};
use crate::keytable::NUM_KEYS;
use crate::rawgesture::FN_KEY;
use crate::service::ProfileService;
use keyengine::layers::MAX_LAYERS;

/// The layers that were on before [`first`]'s presses and releases, bottom first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Layers {
    on: [u8; MAX_LAYERS],
    len: u8,
}

impl Layers {
    pub fn of(kb: &Keyboard) -> Self {
        let mut on = [0; MAX_LAYERS];
        let l = kb.layers();
        let len = l.len().min(on.len());
        on[..len].copy_from_slice(&l[..len]);
        Self { on, len: len as u8 }
    }

    pub fn get(&self) -> &[u8] {
        &self.on[..self.len as usize]
    }
}

/// What the caller of [`first`] has found out on this pass: the module comment's conditions, in one place for the
/// firmware (`app/src/main.rs`) and its test (`hands/tests/rest.rs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct Gate {
    /// The pass before was quiet and the probe is the same (`Rest::quiet_at`).
    pub quiet: bool,
    /// The steno side hands every key on, its typer has nothing to type and no stroke asks to leave steno.
    pub steno_rests: bool,
    pub knobs_idle: bool,
    /// The wireless board's radio keys have nothing owed (always true without them).
    pub radio_calm: bool,
    /// None of these may hold: a calibration runs, the steno filter's state was touched, the host reads boot
    /// reports, dry mode cuts the output, the steno profile's keys run,
    pub calibrating: bool,
    pub touched: bool,
    pub boot: bool,
    pub dry: bool,
    pub steno: bool,
    /// a bench measures the reports, the host is suspended (a report is to wake it), the bench switch says no.
    pub measuring: bool,
    pub suspended: bool,
    pub off: bool,
}

impl Gate {
    /// The keys' report may go first.
    #[inline]
    pub const fn open(&self) -> bool {
        self.quiet && self.knobs_idle && self.own_output()
    }

    /// The keyboard's report is the keymap's alone, whatever other keys are doing: nothing cuts it, waits for it or
    /// types into it.
    #[inline]
    pub const fn own_output(&self) -> bool {
        self.steno_rests
            && self.radio_calm
            && !(self.calibrating
                || self.touched
                || self.boot
                || self.dry
                || self.steno
                || self.measuring
                || self.suspended
                || self.off)
    }
}

/// What [`first`] did, for the full walk that follows it on the same pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct First {
    /// The keyboard's switch and clock ran for this pass (`sync_keyboard`, `tick`): not again.
    pub ticked: bool,
    /// A key was pressed or released in the keymap: the walk's own loop will find none, and the reports are rebuilt.
    pub edges: bool,
    /// The layers before those keys, when `ticked` (the Fn light reads the layers a key was pressed on).
    pub layers: Layers,
    /// The reports as the keymap has them now, when nothing but the walk's own `Keyboard::reports` makes them.
    pub report: Option<Reports>,
}

/// The keymap's part of a pass for the keys the engine moved, and the reports they make.
///
/// `before`: the engine's outputs at the last pass that ran in full. The caller has found [`Gate::open`].
/// `text_keys`: as `ProfileService::set_text_keys` gets it on this pass. `held`: the reports of the last rebuild.
#[inline(never)]
pub fn first<K: AsRef<[crate::keymaps::Keymap]> + AsMut<[crate::keymaps::Keymap]>>(
    svc: &mut ProfileService<K>,
    kb: &mut Keyboard,
    before: &[bool; NUM_KEYS],
    text_keys: bool,
    ms: u32,
    held: &Reports,
) -> First {
    let mut done = First::default();
    if before[FN_KEY] || svc.engine.outputs()[FN_KEY] {
        return done;
    }
    svc.set_text_keys(text_keys);
    svc.sync_keyboard(kb);
    let map = svc.keymap_for(false);
    done.layers = Layers::of(kb);
    kb.tick(map, ms);
    done.ticked = true;
    let out = svc.engine.outputs();
    let raw = svc.modes.raw();
    for i in 0..NUM_KEYS {
        if out[i] == before[i] {
            continue;
        }
        let d = out[i] && !raw[i];
        if d != kb.is_pressed(i) {
            done.edges = true;
            if d {
                kb.press_in(map, i);
            } else {
                kb.release_in(map, i);
            }
        }
    }
    if kb.only_keys() {
        let r = kb.reports();
        if r.consumer == held.consumer && r.bootloader == held.bootloader {
            done.report = Some(r);
        }
    }
    done
}
