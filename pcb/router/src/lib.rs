//! Two-layer grid maze router that finishes the connections an autorouter left open.
//! See `README.md` for the design, the JSON interchange and the known differences from the Python original.
// Grid maths: mm <-> cell index casts are deliberate and bounded by the grid size.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::suboptimal_flops,
    clippy::use_self,
    clippy::must_use_candidate,
    clippy::missing_const_for_fn,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::implicit_hasher
)]

pub mod astar;
pub mod explain;
pub mod geom;
pub mod grid;
pub mod items;
pub mod model;
pub mod pipeline;
pub mod router;

pub use pipeline::complete;
pub use router::Settings;
