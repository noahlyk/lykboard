//! Layer stack with priorities (keymux `layer_stack.rs`, `actions/layer.rs`).
//!
//! Layer 0 is the base: always on, always at the bottom, priority 0. Every other layer has a priority (default
//! `DEFAULT_PRIORITY`); the stack is kept in priority order, and among layers of equal priority the newest is on
//! top. A key's action is looked up from the top of the stack down, skipping transparent entries.
//!
//! - `MO(l)`: on while the key is held (`activate` on press, `deactivate` on release).
//! - `TG(l)`: toggles on press; release does nothing.
//! - `TO(l)`: every other layer off, `l` on and staying on; `TO(0)` is the way back to base.
//!
//! The board latches a key's action when it goes down (`steno_common::keymap`), so a layer change never changes
//! what a held key is doing; keymux does the same (its `HeldAction`).

pub const MAX_LAYERS: usize = 8;
/// Priority of a layer that does not say (keymux `DEFAULT_LAYER_PRIORITY`).
pub const DEFAULT_PRIORITY: u8 = 1;

pub type LayerId = u8;

/// **The** rule of the stack, the same in every profile: `stack` is walked from its top, and the first layer whose
/// `binding` is not transparent (`None`) wins. Returns that layer and its binding.
pub fn resolve<T>(
    stack: impl DoubleEndedIterator<Item = LayerId>,
    binding: impl Fn(LayerId) -> Option<T>,
) -> Option<(LayerId, T)> {
    stack.rev().find_map(|l| binding(l).map(|b| (l, b)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerStack {
    /// Layers that are on, bottom first; `on[0]` is always 0.
    on: [LayerId; MAX_LAYERS],
    len: usize,
    priority: [u8; MAX_LAYERS],
    /// Layers that exist (ids `0..count`); others are ignored.
    count: usize,
}

impl LayerStack {
    /// `count` layers (at most `MAX_LAYERS`) with these priorities (entry 0 is ignored: base is 0).
    pub const fn new(count: usize, priority: [u8; MAX_LAYERS]) -> Self {
        let count = if count > MAX_LAYERS {
            MAX_LAYERS
        } else if count == 0 {
            1
        } else {
            count
        };
        Self {
            on: [0; MAX_LAYERS],
            len: 1,
            priority,
            count,
        }
    }

    /// Layers that are on, bottom (base) first.
    pub fn layers(&self) -> &[LayerId] {
        &self.on[..self.len]
    }

    /// The top layer.
    pub const fn current(&self) -> LayerId {
        self.on[self.len - 1]
    }

    pub fn is_on(&self, layer: LayerId) -> bool {
        self.layers().contains(&layer)
    }

    pub const fn priority(&self, layer: LayerId) -> u8 {
        if layer == 0 {
            0
        } else {
            self.priority[layer as usize]
        }
    }

    const fn exists(&self, layer: LayerId) -> bool {
        (layer as usize) < self.count
    }

    /// Turn a layer on. It goes above every layer with a lower or equal priority, so of the layers with the same
    /// priority the newest is on top. A layer that is already on is raised the same way.
    pub fn activate(&mut self, layer: LayerId) {
        if layer == 0 || !self.exists(layer) {
            return;
        }
        self.remove(layer);
        let p = self.priority(layer);
        // The stack is in priority order, so the layers that stay below are a prefix of it (base always is).
        let mut above = 1;
        for i in (0..self.len).rev() {
            if self.priority(self.on[i]) <= p {
                above = i + 1;
                break;
            }
        }
        let mut j = self.len;
        while j > above {
            self.on[j] = self.on[j - 1];
            j -= 1;
        }
        self.on[above] = layer;
        self.len += 1;
    }

    fn remove(&mut self, layer: LayerId) {
        if let Some(i) = self.layers().iter().position(|&l| l == layer) {
            for j in i..self.len - 1 {
                self.on[j] = self.on[j + 1];
            }
            self.len -= 1;
        }
    }

    pub fn deactivate(&mut self, layer: LayerId) {
        if layer != 0 {
            self.remove(layer);
        }
    }

    pub fn toggle(&mut self, layer: LayerId) {
        if self.is_on(layer) {
            self.deactivate(layer);
        } else {
            self.activate(layer);
        }
    }

    /// Every layer off, back to the base layer.
    pub const fn leave_to_base(&mut self) {
        self.len = 1;
        self.on[0] = 0;
    }

    /// `TO(layer)`: every other layer goes, this one stays on.
    pub fn to(&mut self, layer: LayerId) {
        self.leave_to_base();
        self.activate(layer);
    }

    /// New priorities (a keymap edit). The layers that are on stay on, re-sorted by the new priorities (stable for
    /// equal ones).
    pub fn set_priorities(&mut self, count: usize, priority: [u8; MAX_LAYERS]) {
        let old = *self;
        *self = Self::new(count, priority);
        for &l in &old.layers()[1..] {
            self.activate(l);
        }
    }
}
