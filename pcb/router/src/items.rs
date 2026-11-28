//! Board items in the router's own form (pads, tracks, vias) and their shapes.

use crate::geom::Prim;
use crate::model::{BoardJson, PadJson};

pub const F: usize = 0;
pub const B: usize = 1;

pub fn layer_index(name: &str) -> Option<usize> {
    match name {
        "F.Cu" => Some(F),
        "B.Cu" => Some(B),
        _ => None,
    }
}

pub fn layer_name(l: usize) -> &'static str {
    if l == F { "F.Cu" } else { "B.Cu" }
}

#[derive(Debug, Clone)]
pub struct Pad {
    pub net: i32,
    pub reference: String,
    pub bbox: [f64; 4],
    pub on: [bool; 2],
    /// `(x, y, drill diameter)`
    pub hole: Option<(f64, f64, f64)>,
    pub prims: [Option<Prim>; 2],
}

impl Pad {
    pub fn from_json(p: &PadJson) -> Pad {
        let mut on = [false; 2];
        let mut prims: [Option<Prim>; 2] = [None, None];
        for l in &p.layers {
            if let Some(i) = layer_index(l) {
                on[i] = true;
                prims[i] = Some(match p.polys.get(l) {
                    Some(poly) if poly.len() >= 3 => Prim::Poly(poly.clone()),
                    _ => Prim::rect(p.bbox),
                });
            }
        }
        Pad {
            net: p.net,
            reference: p.reference.clone(),
            bbox: p.bbox,
            on,
            hole: p.drill.map(|d| (p.pos[0], p.pos[1], d[0].max(d[1]))),
            prims,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Kind {
    Track {
        layer: usize,
        a: [f64; 2],
        b: [f64; 2],
        w: f64,
    },
    Via {
        pos: [f64; 2],
        d: f64,
        drill: f64,
    },
}

#[derive(Debug, Clone)]
pub struct Item {
    /// Uuid of an item that came from the input board; `None` for copper the router drew.
    pub uuid: Option<String>,
    pub net: i32,
    pub kind: Kind,
    pub locked: bool,
    /// Unlocked copper of a routable net: counted in the removable raster instead of as a fixed obstacle.
    pub removable: bool,
    pub alive: bool,
}

impl Item {
    /// One shape per layer the item is on.
    pub fn prims(&self) -> Vec<(usize, Prim)> {
        match &self.kind {
            Kind::Track { layer, a, b, w } => vec![(
                *layer,
                Prim::Cap {
                    a: *a,
                    b: *b,
                    r: w / 2.0,
                },
            )],
            Kind::Via { pos, d, .. } => (0..2)
                .map(|l| {
                    (
                        l,
                        Prim::Cap {
                            a: *pos,
                            b: *pos,
                            r: d / 2.0,
                        },
                    )
                })
                .collect(),
        }
    }
}

/// Everything of the input board that is not copper that may move.
pub struct Prepared {
    pub pads: Vec<Pad>,
    pub items: Vec<Item>,
}

pub fn prepare(b: &BoardJson, skip_codes: &std::collections::HashSet<i32>) -> Prepared {
    let pads = b.pads.iter().map(Pad::from_json).collect();
    let mut items = Vec::new();
    for t in &b.tracks {
        let Some(layer) = layer_index(&t.layer) else {
            continue;
        };
        items.push(Item {
            uuid: Some(t.uuid.clone()),
            net: t.net,
            kind: Kind::Track {
                layer,
                a: t.a,
                b: t.b,
                w: t.w,
            },
            locked: t.locked,
            removable: !t.locked && t.net > 0 && !skip_codes.contains(&t.net),
            alive: true,
        });
    }
    for v in &b.vias {
        items.push(Item {
            uuid: Some(v.uuid.clone()),
            net: v.net,
            kind: Kind::Via {
                pos: v.pos,
                d: v.d,
                drill: v.drill,
            },
            locked: v.locked,
            removable: !v.locked && v.net > 0 && !skip_codes.contains(&v.net),
            alive: true,
        });
    }
    Prepared { pads, items }
}
