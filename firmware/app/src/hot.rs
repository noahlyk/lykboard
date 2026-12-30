//! The every-pass stages of the scan that run from the ITCM (`itcm.rs`, section `.itcm`): thin wrappers whose
//! callee is inlined into them, so the stage's code is where the wrapper is linked.

use steno_common::engine::Engine;
use steno_common::keytable::NUM_KEYS;

/// The rapid-trigger engine's pass (`Engine::process`).
#[unsafe(link_section = ".itcm.hot")]
#[inline(never)]
pub fn rapid_trigger(engine: &mut Engine, depths: &[u16; NUM_KEYS]) {
    engine.process(depths);
}
