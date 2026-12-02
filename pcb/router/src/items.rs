//! Board items in the router's own form (pads, tracks, vias) and their shapes.

use crate::geom::Prim;
use crate::model::{BoardJson, KeepoutJson, PadJson};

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

/// Oriented rounded rectangle: half sizes, corner radius, rotation (cos, sin) around `(cx, cy)`.
#[derive(Debug, Clone, Copy)]
pub struct Oriented {
    pub cx: f64,
    pub cy: f64,
    pub hx: f64,
    pub hy: f64,
    pub rad: f64,
    pub cos: f64,
    pub sin: f64,
}

impl Oriented {
    /// Polygon outline (corner arcs in 6 steps) in board coordinates.
    pub fn outline(&self) -> Vec<[f64; 2]> {
        let (ix, iy) = (self.hx - self.rad, self.hy - self.rad);
        let mut pts = Vec::new();
        let corners = [
            (ix, iy, 0.0),
            (-ix, iy, 90.0),
            (-ix, -iy, 180.0),
            (ix, -iy, 270.0),
        ];
        for (ox, oy, a0) in corners {
            let steps = if self.rad > 0.0 { 6 } else { 0 };
            for k in 0..=steps {
                let a = (a0 + 90.0 * f64::from(k) / f64::from(steps.max(1))).to_radians();
                let (u, v) = (ox + self.rad * a.cos(), oy + self.rad * a.sin());
                pts.push([
                    self.cx + u * self.cos + v * self.sin,
                    self.cy - u * self.sin + v * self.cos,
                ]);
            }
        }
        pts
    }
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
    /// True shape for the raster; `None` -> `bbox`.
    pub shape: Option<Oriented>,
}

impl Pad {
    pub fn from_json(p: &PadJson) -> Pad {
        let shape = p.shape.as_ref().map(|s| {
            let a = s.angle.to_radians();
            let (hx, hy) = (s.size[0] / 2.0, s.size[1] / 2.0);
            Oriented {
                cx: p.pos[0],
                cy: p.pos[1],
                hx,
                hy,
                rad: s.r.clamp(0.0, hx.min(hy)),
                cos: a.cos(),
                sin: a.sin(),
            }
        });
        let mut on = [false; 2];
        let mut prims: [Option<Prim>; 2] = [None, None];
        for l in &p.layers {
            if let Some(i) = layer_index(l) {
                on[i] = true;
                prims[i] = Some(match p.polys.get(l) {
                    Some(poly) if poly.len() >= 3 => Prim::Poly(poly.clone()),
                    _ => shape.map_or_else(|| Prim::rect(p.bbox), |o| Prim::Poly(o.outline())),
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
            shape,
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

/// Part keep-out: the hull of a part's pad copper on one layer, closed to every net that is not one of the part's own.
#[derive(Debug, Clone)]
pub struct Keepout {
    pub reference: String,
    pub layer: usize,
    pub nets: Vec<i32>,
    pub hull: Vec<[f64; 2]>,
}

impl Keepout {
    /// `None` for a layer the router does not know or an empty hull.
    pub fn from_json(k: &KeepoutJson) -> Option<Keepout> {
        let layer = layer_index(&k.layer)?;
        (!k.hull.is_empty()).then(|| Keepout {
            reference: k.reference.clone(),
            layer,
            nets: k.nets.clone(),
            hull: k.hull.clone(),
        })
    }
}

/// Everything of the input board that is not copper that may move.
pub struct Prepared {
    pub pads: Vec<Pad>,
    pub items: Vec<Item>,
    pub keepouts: Vec<Keepout>,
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
    let keepouts = b.keepouts.iter().filter_map(Keepout::from_json).collect();
    Prepared {
        pads,
        items,
        keepouts,
    }
}
