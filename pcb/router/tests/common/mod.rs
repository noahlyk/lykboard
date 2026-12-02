#![allow(dead_code)]
//! Hand-made synthetic boards for the end-to-end tests.

use steno_router::Settings;
use steno_router::model::{BoardJson, NetJson, PadJson, ResultJson, TrackJson, ViaJson};

pub struct Synth {
    pub b: BoardJson,
    n: usize,
}

impl Synth {
    /// A `w` x `h` mm board whose outline is its bounding box.
    pub fn new(w: f64, h: f64) -> Synth {
        Synth {
            b: BoardJson {
                version: 1,
                bbox: [0.0, 0.0, w, h],
                outline: vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]],
                nets: vec![NetJson {
                    code: 0,
                    name: String::new(),
                }],
                pads: vec![],
                tracks: vec![],
                vias: vec![],
                keepout_margin: 0.0,
                keepouts: vec![],
            },
            n: 0,
        }
    }

    pub fn net(&mut self, name: &str) -> i32 {
        let code = self.b.nets.len() as i32;
        self.b.nets.push(NetJson {
            code,
            name: name.into(),
        });
        code
    }

    /// Square pad with half side `h` centred at (x, y).
    pub fn pad(&mut self, net: i32, x: f64, y: f64, h: f64, layers: &[&str]) {
        let bbox = [x - h, y - h, x + h, y + h];
        let poly = vec![
            [bbox[0], bbox[1]],
            [bbox[2], bbox[1]],
            [bbox[2], bbox[3]],
            [bbox[0], bbox[3]],
        ];
        self.b.pads.push(PadJson {
            net,
            reference: format!("P{}", self.b.pads.len()),
            layers: layers.iter().map(ToString::to_string).collect(),
            bbox,
            pos: [x, y],
            polys: layers
                .iter()
                .map(|s| (s.to_string(), poly.clone()))
                .collect(),
            drill: None,
            shape: None,
        });
    }

    /// Pad with a true oriented shape (`kind` rect / oval / roundrect / circle); the bounding box is the axis-aligned
    /// box of the rotated outline, as the exporter reports it.
    #[allow(clippy::too_many_arguments)]
    pub fn oriented_pad(
        &mut self,
        net: i32,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        angle: f64,
        kind: &str,
        layer: &str,
    ) {
        let a = angle.to_radians();
        let (ex, ey) = (
            a.cos().abs() * w / 2.0 + a.sin().abs() * h / 2.0,
            a.sin().abs() * w / 2.0 + a.cos().abs() * h / 2.0,
        );
        self.pad(net, x, y, 0.1, &[layer]);
        let p = self.b.pads.last_mut().unwrap();
        p.bbox = [x - ex, y - ey, x + ex, y + ey];
        p.polys.clear();
        let r = if kind == "oval" { w.min(h) / 2.0 } else { 0.0 };
        p.shape = Some(steno_router::model::PadShapeJson {
            kind: kind.into(),
            size: [w, h],
            angle,
            r,
        });
    }

    /// Polyline of tracks; returns their uuids.
    pub fn track(&mut self, net: i32, layer: &str, pts: &[[f64; 2]], locked: bool) -> Vec<String> {
        let mut ids = vec![];
        for w in pts.windows(2) {
            self.n += 1;
            let id = format!("t{}", self.n);
            ids.push(id.clone());
            self.b.tracks.push(TrackJson {
                uuid: id,
                net,
                layer: layer.into(),
                w: 0.2,
                a: w[0],
                b: w[1],
                locked,
            });
        }
        ids
    }

    pub fn via(&mut self, net: i32, x: f64, y: f64, locked: bool) {
        self.n += 1;
        self.b.vias.push(ViaJson {
            uuid: format!("v{}", self.n),
            net,
            pos: [x, y],
            d: 0.6,
            drill: 0.3,
            locked,
        });
    }

    /// Locks the whole B.Cu layer for the other nets (a big locked pad of net `plane`).
    pub fn block_layer(&mut self, plane: i32, layer: &str) {
        let (w, h) = (self.b.bbox[2], self.b.bbox[3]);
        self.pad(plane, w / 2.0, h / 2.0, w.max(h), &[layer]);
    }
}

pub fn settings(rip_up: bool) -> Settings {
    Settings {
        rip_up,
        verbose: false,
        ..Settings::default()
    }
}

/// The board with the router's result applied.
pub fn apply(b: &BoardJson, r: &ResultJson) -> BoardJson {
    let mut out = b.clone();
    out.tracks.retain(|t| !r.removed.contains(&t.uuid));
    out.vias.retain(|v| !r.removed.contains(&v.uuid));
    for (i, t) in r.tracks.iter().enumerate() {
        out.tracks.push(TrackJson {
            uuid: format!("new{i}"),
            net: t.net,
            layer: t.layer.clone(),
            w: t.w,
            a: t.a,
            b: t.b,
            locked: false,
        });
    }
    for (i, v) in r.vias.iter().enumerate() {
        out.vias.push(ViaJson {
            uuid: format!("newv{i}"),
            net: v.net,
            pos: v.pos,
            d: v.d,
            drill: v.drill,
            locked: false,
        });
    }
    out
}
