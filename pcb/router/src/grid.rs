//! The routing raster: two layers of `cell`-sized cells.
//!
//! Per layer and cell:
//! * `owner`    0 free, -1 blocked, k > 0 net k (its copper or its clearance halo): fixed obstacles, built once;
//! * `copper`   net code of actual fixed copper (0 none);
//! * `rm_copper` net code of actual REMOVABLE copper (unlocked tracks / vias of routable nets);
//! * `ripown`   net code of removable copper plus its halo, -2 where several nets overlap.
//!
//! Removable copper never touches `owner`, so it can be added and ripped up incrementally: adding is a halo pass and
//! a copper pass over the item's own cells, removing clears the item's neighbourhood and redraws the removable items
//! that are still alive there.

use crate::geom::dist_to_convex;
use crate::items::{B, F, Item, Keepout, Kind, Oriented, Pad};
use rayon::prelude::*;

#[derive(Clone, Copy, Debug)]
pub enum Mask {
    Circle {
        x: f64,
        y: f64,
        r: f64,
    },
    Seg {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        r: f64,
    },
    Rect {
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
        g: f64,
    },
    /// Rounded rectangle rotated around its centre, grown by `g`.
    Orient {
        o: Oriented,
        g: f64,
    },
}

impl Mask {
    fn bounds(&self) -> [f64; 4] {
        match *self {
            Mask::Circle { x, y, r } => [x - r, y - r, x + r, y + r],
            Mask::Seg { x1, y1, x2, y2, r } => [
                x1.min(x2) - r,
                y1.min(y2) - r,
                x1.max(x2) + r,
                y1.max(y2) + r,
            ],
            Mask::Rect { x0, y0, x1, y1, g } => [x0 - g, y0 - g, x1 + g, y1 + g],
            Mask::Orient { o, g } => {
                let ex = o.cos.abs() * o.hx + o.sin.abs() * o.hy + g;
                let ey = o.sin.abs() * o.hx + o.cos.abs() * o.hy + g;
                [o.cx - ex, o.cy - ey, o.cx + ex, o.cy + ey]
            }
        }
    }

    pub fn hit_at(&self, gx: f64, gy: f64) -> bool {
        self.hit(gx, gy)
    }

    #[inline]
    fn hit(&self, gx: f64, gy: f64) -> bool {
        match *self {
            Mask::Circle { x, y, r } => {
                let (dx, dy) = (gx - x, gy - y);
                dx * dx + dy * dy <= r * r
            }
            Mask::Seg { x1, y1, x2, y2, r } => {
                let (dx, dy) = (x2 - x1, y2 - y1);
                let l2 = dx * dx + dy * dy;
                let t = if l2 > 0.0 {
                    (((gx - x1) * dx + (gy - y1) * dy) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let (px, py) = (gx - x1 - t * dx, gy - y1 - t * dy);
                px * px + py * py <= r * r
            }
            Mask::Orient { o, g } => {
                let (dx, dy) = (gx - o.cx, gy - o.cy);
                let (u, v) = (dx * o.cos - dy * o.sin, dx * o.sin + dy * o.cos);
                let qx = (u.abs() - (o.hx - o.rad)).max(0.0);
                let qy = (v.abs() - (o.hy - o.rad)).max(0.0);
                let rr = o.rad + g;
                qx * qx + qy * qy <= rr * rr
            }
            Mask::Rect { x0, y0, x1, y1, g } => {
                let ddx = (x0 - gx).max(gx - x1).max(0.0);
                let ddy = (y0 - gy).max(gy - y1).max(0.0);
                ddx * ddx + ddy * ddy <= g * g
            }
        }
    }
}

/// Cell window `[i0, i1) x [j0, j1)` (rows, columns).
pub type Win = [usize; 4];

#[derive(Clone)]
pub struct Layer {
    pub owner: Vec<i32>,
    pub copper: Vec<i32>,
    pub rm_copper: Vec<i32>,
    pub ripown: Vec<i32>,
    /// 0, or 1 + the index of the part keep-out that closed this cell (`owner` is -1 there); empty until
    /// `block_keepouts` runs.
    pub keepout: Vec<u16>,
}

pub struct Grid {
    pub nx: usize,
    pub ny: usize,
    pub x0: f64,
    pub y0: f64,
    pub cell: f64,
    pub halo: f64,
    /// Keep-out beyond a drilled hole's radius, mm.
    pub hole_margin: f64,
    /// Cells inside the outline and clear of the edge band (empty before `build`).
    pub inner: Vec<bool>,
    /// Cells where no via centre may go (the via disc would overlap an SMD pad); empty = rule off.
    pub no_via: Vec<bool>,
    pub layers: [Layer; 2],
}

impl Grid {
    pub fn new(bbox: [f64; 4], cell: f64, halo: f64) -> Grid {
        let x0 = bbox[0] - 1.0;
        let y0 = bbox[1] - 1.0;
        let nx = ((bbox[2] - x0 + 1.0) / cell) as usize;
        let ny = ((bbox[3] - y0 + 1.0) / cell) as usize;
        let mk = || Layer {
            owner: vec![0; nx * ny],
            copper: vec![0; nx * ny],
            rm_copper: vec![0; nx * ny],
            ripown: vec![0; nx * ny],
            keepout: Vec::new(),
        };
        Grid {
            nx,
            ny,
            x0,
            y0,
            cell,
            halo,
            hole_margin: 0.3,
            inner: Vec::new(),
            no_via: Vec::new(),
            layers: [mk(), mk()],
        }
    }

    pub fn cx(&self, x: f64) -> i64 {
        ((x - self.x0) / self.cell).round() as i64
    }

    pub fn cy(&self, y: f64) -> i64 {
        ((y - self.y0) / self.cell).round() as i64
    }

    pub fn px(&self, ix: usize) -> f64 {
        self.x0 + ix as f64 * self.cell
    }

    pub fn py(&self, iy: usize) -> f64 {
        self.y0 + iy as f64 * self.cell
    }

    /// Window covering a rectangle in mm, clipped to the grid; `None` when empty.
    pub fn win(&self, b: [f64; 4]) -> Option<Win> {
        let i0 = self.cy(b[1]).max(0);
        let i1 = (self.cy(b[3]) + 1).min(self.ny as i64);
        let j0 = self.cx(b[0]).max(0);
        let j1 = (self.cx(b[2]) + 1).min(self.nx as i64);
        if i1 <= i0 || j1 <= j0 {
            None
        } else {
            Some([i0 as usize, i1 as usize, j0 as usize, j1 as usize])
        }
    }

    /// Calls `f(index)` for every cell of `m` (optionally clipped to `clip`).
    pub fn for_cells(&self, m: &Mask, clip: Option<Win>, mut f: impl FnMut(usize)) {
        let Some(mut w) = self.win(m.bounds()) else {
            return;
        };
        if let Some(c) = clip {
            w = [
                w[0].max(c[0]),
                w[1].min(c[1]),
                w[2].max(c[2]),
                w[3].min(c[3]),
            ];
            if w[1] <= w[0] || w[3] <= w[2] {
                return;
            }
        }
        for i in w[0]..w[1] {
            let gy = self.py(i);
            for j in w[2]..w[3] {
                if m.hit(self.px(j), gy) {
                    f(i * self.nx + j);
                }
            }
        }
    }

    pub fn item_masks(&self, it: &Item, grow: bool) -> Vec<(usize, Mask)> {
        let h = if grow { self.halo } else { 0.0 };
        match &it.kind {
            Kind::Track { layer, a, b, w } => vec![(
                *layer,
                Mask::Seg {
                    x1: a[0],
                    y1: a[1],
                    x2: b[0],
                    y2: b[1],
                    r: w / 2.0 + h,
                },
            )],
            Kind::Via { pos, d, .. } => (0..2)
                .map(|l| {
                    (
                        l,
                        Mask::Circle {
                            x: pos[0],
                            y: pos[1],
                            r: d / 2.0 + h,
                        },
                    )
                })
                .collect(),
        }
    }

    fn pad_rect(&self, p: &Pad, grow: bool) -> Mask {
        if let Some(o) = p.shape {
            return Mask::Orient {
                o,
                g: if grow { self.halo } else { 0.0 },
            };
        }
        Mask::Rect {
            x0: p.bbox[0],
            y0: p.bbox[1],
            x1: p.bbox[2],
            y1: p.bbox[3],
            g: if grow { self.halo } else { 0.0 },
        }
    }

    // ------------------------------------------------------------------ fixed obstacles

    /// Fixed copper of one layer, in the order that matters: halos of everything first, actual copper last.
    fn build_fixed_layer(&self, l: usize, lay: &mut Layer, pads: &[Pad], items: &[Item]) {
        for grow in [true, false] {
            for p in pads {
                if let Some((hx, hy, d)) = p.hole {
                    let m = Mask::Circle {
                        x: hx,
                        y: hy,
                        r: d / 2.0 + self.hole_margin,
                    };
                    if p.net == 0 {
                        // a hole without a net (mounting hole): closed to everybody
                        self.for_cells(&m, None, |k| lay.owner[k] = -1);
                    } else if grow {
                        // a pad's own net may reach its copper through the keep-out ring (the DRC does not
                        // measure hole clearance between a pad and its own net); everybody else is shut out
                        self.put_fixed(lay, &m, p.net, false);
                    }
                }
                if p.on[l] {
                    let code = if p.net != 0 { p.net } else { -1 };
                    self.put_fixed(lay, &self.pad_rect(p, grow), code, !grow);
                }
            }
            for it in items.iter().filter(|i| i.alive && !i.removable) {
                for (il, m) in self.item_masks(it, grow) {
                    if il == l {
                        self.put_fixed(lay, &m, it.net, !grow);
                    }
                }
            }
        }
    }

    fn put_fixed(&self, lay: &mut Layer, m: &Mask, code: i32, actual: bool) {
        self.for_cells(m, None, |k| {
            if actual {
                lay.copper[k] = code;
                lay.owner[k] = code;
            } else {
                let o = lay.owner[k];
                if o == 0 {
                    lay.owner[k] = code;
                } else if o != code && lay.copper[k] == 0 {
                    lay.owner[k] = -1;
                }
            }
        });
    }

    /// Builds the fixed obstacles (pads, locked and plane-net copper, holes) and the board-edge band; the removable
    /// copper of `items` goes into its own raster.
    pub fn build(&mut self, pads: &[Pad], items: &[Item], outline: &[[f64; 2]], edge_band: f64) {
        let mut layers = std::mem::replace(&mut self.layers, [empty_layer(), empty_layer()]);
        {
            let this: &Grid = self;
            layers
                .par_iter_mut()
                .enumerate()
                .for_each(|(l, lay)| this.build_fixed_layer(l, lay, pads, items));
        }
        self.layers = layers;
        let inner = self.inner_mask(outline, edge_band);
        for lay in &mut self.layers {
            lay.owner
                .par_iter_mut()
                .zip(inner.par_iter())
                .for_each(|(o, &inn)| {
                    if !inn {
                        *o = -1;
                    }
                });
        }
        self.inner = inner;
        let all: Vec<usize> = (0..items.len())
            .filter(|&i| items[i].alive && items[i].removable)
            .collect();
        for &i in &all {
            self.rm_add(&items[i]);
        }
    }

    /// Part keep-outs ("no trespassing", `pcb/tools/check_trespass.py`): every still free cell (`owner` 0) whose centre
    /// lies within `reach` of a keep-out hull on that layer is closed to every net.  `reach` = the keep-out margin plus
    /// half the track width, so a track's copper edge stays a margin away from the pads' hull.  Cells that already
    /// belong to a net (a pad's own copper and clearance halo) keep their owner: a pad's own net reaches it, every
    /// other net is shut out by the halo as before.  What the keep-out adds is the gap between the pads and the corners
    /// around them.  Call after `build`.
    pub fn block_keepouts(&mut self, kos: &[Keepout], reach: f64) {
        for l in 0..2 {
            if self.layers[l].keepout.is_empty() {
                self.layers[l].keepout = vec![0; self.nx * self.ny];
            }
        }
        for (id, ko) in kos.iter().enumerate() {
            let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
            for p in &ko.hull {
                x0 = x0.min(p[0]);
                x1 = x1.max(p[0]);
                y0 = y0.min(p[1]);
                y1 = y1.max(p[1]);
            }
            let Some(w) = self.win([x0 - reach, y0 - reach, x1 + reach, y1 + reach]) else {
                continue;
            };
            let id = u16::try_from(id + 1).unwrap_or(u16::MAX);
            for i in w[0]..w[1] {
                let gy = self.py(i);
                for j in w[2]..w[3] {
                    let k = i * self.nx + j;
                    if self.layers[ko.layer].owner[k] == 0
                        && dist_to_convex([self.px(j), gy], &ko.hull) <= reach
                    {
                        self.layers[ko.layer].owner[k] = -1;
                        self.layers[ko.layer].keepout[k] = id;
                    }
                }
            }
        }
    }

    /// Forbids via centres whose disc (diameter `via_d`) would overlap the copper of an SMD pad (a pad without a
    /// hole) on either outer layer, whatever the net: solder wicks down a via barrel inside a pad.
    pub fn block_pad_vias(&mut self, pads: &[Pad], via_d: f64) {
        let mut no_via = vec![false; self.nx * self.ny];
        for p in pads
            .iter()
            .filter(|p| p.hole.is_none() && (p.on[F] || p.on[B]))
        {
            let mut m = self.pad_rect(p, false);
            let grow = via_d / 2.0 + 0.005;
            match &mut m {
                Mask::Orient { g, .. } | Mask::Rect { g, .. } => *g = grow,
                _ => {}
            }
            self.for_cells(&m, None, |k| no_via[k] = true);
        }
        self.no_via = no_via;
    }

    /// Cells inside the board outline and at least `band` mm from the edge (conservative: the erosion looks along
    /// the four axes and four diagonals only, as the reference implementation does).
    pub fn inner_mask(&self, outline: &[[f64; 2]], band: f64) -> Vec<bool> {
        let (nx, ny) = (self.nx, self.ny);
        let mut inside = vec![false; nx * ny];
        inside.par_chunks_mut(nx).enumerate().for_each(|(i, row)| {
            let gy = self.py(i);
            let mut xs: Vec<f64> = Vec::new();
            let n = outline.len();
            for k in 0..n {
                let (a, b) = (outline[k], outline[(k + 1) % n]);
                if (a[1] > gy) != (b[1] > gy) {
                    xs.push((b[0] - a[0]) * (gy - a[1]) / (b[1] - a[1]) + a[0]);
                }
            }
            xs.sort_by(|p, q| p.partial_cmp(q).unwrap());
            for pair in xs.chunks(2) {
                if pair.len() < 2 {
                    break;
                }
                // cells with pair[0] <= gx < pair[1]
                let j0 = (((pair[0] - self.x0) / self.cell).ceil().max(0.0)) as usize;
                let j1 = (((pair[1] - self.x0) / self.cell).ceil().max(0.0) as usize).min(nx);
                for v in row.iter_mut().take(j1).skip(j0) {
                    *v = true;
                }
            }
        });
        let e = (band / self.cell).round() as i64;
        let mut inner = vec![false; nx * ny];
        let dirs: [(i64, i64); 8] = [
            (1, 0),
            (-1, 0),
            (0, 1),
            (0, -1),
            (1, 1),
            (1, -1),
            (-1, 1),
            (-1, -1),
        ];
        inner.par_chunks_mut(nx).enumerate().for_each(|(i, row)| {
            for (j, out) in row.iter_mut().enumerate() {
                if !inside[i * nx + j] {
                    continue;
                }
                let mut ok = true;
                'o: for s in 1..=e {
                    for (dy, dx) in dirs {
                        let (yy, xx) = (i as i64 - dy * s, j as i64 - dx * s);
                        if yy >= 0
                            && yy < ny as i64
                            && xx >= 0
                            && xx < nx as i64
                            && !inside[yy as usize * nx + xx as usize]
                        {
                            ok = false;
                            break 'o;
                        }
                    }
                }
                *out = ok;
            }
        });
        inner
    }

    // ------------------------------------------------------------------ removable copper

    fn put_rm(&self, lay: &mut Layer, m: &Mask, clip: Option<Win>, code: i32, actual: bool) {
        self.for_cells(m, clip, |k| {
            if actual {
                lay.rm_copper[k] = code;
                lay.ripown[k] = code;
            } else if lay.rm_copper[k] == 0 {
                let ro = lay.ripown[k];
                if ro == 0 {
                    lay.ripown[k] = code;
                } else if ro != code {
                    lay.ripown[k] = -2;
                }
            }
        });
    }

    /// Adds a removable item (halo, then copper).
    pub fn rm_add(&mut self, it: &Item) {
        self.rm_draw(it, None);
    }

    fn rm_draw(&mut self, it: &Item, clip: Option<Win>) {
        for grow in [true, false] {
            for (l, m) in self.item_masks(it, grow) {
                let mut lay = std::mem::replace(&mut self.layers[l], empty_layer());
                self.put_rm(&mut lay, &m, clip, it.net, !grow);
                self.layers[l] = lay;
            }
        }
    }

    /// Redraws the removable raster around `regions` (window per layer) from the alive removable items; call after
    /// changing `alive` flags.
    pub fn rm_refresh(&mut self, items: &[Item], regions: &[(usize, Win)]) {
        let mut done: Vec<(usize, Win)> = Vec::new();
        for &(l, w) in regions {
            if done.contains(&(l, w)) {
                continue;
            }
            done.push((l, w));
            let nx = self.nx;
            for i in w[0]..w[1] {
                let r = i * nx;
                self.layers[l].ripown[r + w[2]..r + w[3]].fill(0);
                self.layers[l].rm_copper[r + w[2]..r + w[3]].fill(0);
            }
            let bb = [
                self.px(w[2]),
                self.py(w[0]),
                self.px(w[3] - 1),
                self.py(w[1] - 1),
            ];
            for grow in [true, false] {
                for it in items.iter().filter(|i| i.alive && i.removable) {
                    for (il, m) in self.item_masks(it, grow) {
                        if il != l {
                            continue;
                        }
                        let mb = m.bounds();
                        if mb[2] < bb[0] || mb[0] > bb[2] || mb[3] < bb[1] || mb[1] > bb[3] {
                            continue;
                        }
                        let mut lay = std::mem::replace(&mut self.layers[l], empty_layer());
                        self.put_rm(&mut lay, &m, Some(w), it.net, !grow);
                        self.layers[l] = lay;
                    }
                }
            }
        }
    }

    /// True when the item's clearance zone (copper + halo) covers a cell of the path `(layer, row, column)`.
    pub fn item_covers_any(&self, it: &Item, path: &[(usize, usize, usize)]) -> bool {
        let masks = self.item_masks(it, true);
        path.iter().any(|&(l, y, x)| {
            masks
                .iter()
                .any(|(il, m)| *il == l && m.hit_at(self.px(x), self.py(y)))
        })
    }

    /// The cell windows an item's removable raster can touch (its halo), one per layer it is on.
    pub fn rm_regions(&self, it: &Item) -> Vec<(usize, Win)> {
        self.item_masks(it, true)
            .into_iter()
            .filter_map(|(l, m)| self.win(m.bounds()).map(|w| (l, w)))
            .collect()
    }
}

fn empty_layer() -> Layer {
    Layer {
        owner: Vec::new(),
        copper: Vec::new(),
        rm_copper: Vec::new(),
        ripown: Vec::new(),
        keepout: Vec::new(),
    }
}

pub const LAYERS: [usize; 2] = [F, B];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::Pad;

    fn pad(net: i32, bbox: [f64; 4]) -> Pad {
        Pad {
            net,
            reference: String::new(),
            bbox,
            on: [true, false],
            hole: None,
            prims: [None, None],
            shape: None,
        }
    }

    fn square() -> Vec<[f64; 2]> {
        vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]]
    }

    fn grid() -> Grid {
        Grid::new([0.0, 0.0, 20.0, 20.0], 0.1, 0.33)
    }

    #[test]
    fn pad_vias_are_blocked_by_the_via_disc() {
        let mut g = grid();
        let mut th = pad(6, [3.0, 3.0, 4.0, 4.0]);
        th.hole = Some((3.5, 3.5, 0.6));
        let pads = [pad(5, [10.0, 10.0, 11.0, 11.0]), th];
        g.build(&pads, &[], &square(), 0.8);
        assert!(g.no_via.is_empty(), "rule off until asked for");
        g.block_pad_vias(&pads, 0.6);
        let at = |x: f64, y: f64| g.no_via[g.cy(y) as usize * g.nx + g.cx(x) as usize];
        assert!(at(10.5, 10.5), "centre of the pad");
        assert!(at(11.2, 10.5), "disc (r 0.3) overlaps the pad edge");
        assert!(at(9.8, 9.8), "disc overlaps the corner");
        assert!(!at(11.4, 10.5), "disc clear of the pad");
        assert!(!at(10.5, 11.4));
        assert!(!at(3.5, 3.5), "through-hole pads are not SMD pads");
    }

    #[test]
    fn dimensions_and_window() {
        let g = grid();
        assert_eq!((g.nx, g.ny), (220, 220));
        let w = g.win([1.0, 1.0, 2.0, 2.0]).unwrap();
        assert_eq!(w, [20, 31, 20, 31]);
        assert!(g.win([-100.0, -100.0, -90.0, -90.0]).is_none());
    }

    #[test]
    fn pad_halo_and_copper() {
        let mut g = grid();
        g.build(&[pad(5, [10.0, 10.0, 11.0, 11.0])], &[], &square(), 0.8);
        let at = |x: f64, y: f64| g.layers[F].owner[g.cy(y) as usize * g.nx + g.cx(x) as usize];
        assert_eq!(at(10.5, 10.5), 5); // copper
        assert_eq!(at(9.8, 10.5), 5); // halo, 0.2 from the edge
        assert_eq!(at(9.5, 10.5), 0); // beyond the 0.33 halo
        assert_eq!(
            g.layers[B].owner[g.cy(10.5) as usize * g.nx + g.cx(10.5) as usize],
            0
        ); // not on B.Cu
    }

    #[test]
    fn edge_band_is_blocked() {
        let mut g = grid();
        g.build(&[], &[], &square(), 0.8);
        let at = |x: f64, y: f64| g.layers[F].owner[g.cy(y) as usize * g.nx + g.cx(x) as usize];
        assert_eq!(at(0.5, 10.0), -1); // inside the band
        assert_eq!(at(-0.5, 10.0), -1); // outside the board
        assert_eq!(at(1.2, 10.0), 0); // beyond 0.8 mm
        assert_eq!(at(10.0, 19.5), -1);
    }

    #[test]
    fn two_halos_conflict_blocks_but_own_copper_wins() {
        let mut g = grid();
        // two pads 0.4 mm apart (halos overlap), different nets
        g.build(
            &[pad(1, [5.0, 5.0, 6.0, 6.0]), pad(2, [6.4, 5.0, 7.4, 6.0])],
            &[],
            &square(),
            0.8,
        );
        let at = |x: f64, y: f64| g.layers[F].owner[g.cy(y) as usize * g.nx + g.cx(x) as usize];
        assert_eq!(at(6.2, 5.5), -1);
        assert_eq!(at(5.5, 5.5), 1);
        assert_eq!(at(6.9, 5.5), 2);
    }

    #[test]
    fn hole_blocks_other_nets_pad_copper_stays() {
        let mut g = grid();
        let mut p = pad(3, [10.0, 10.0, 11.0, 11.0]);
        p.on = [true, true];
        p.hole = Some((10.5, 10.5, 0.8));
        g.build(&[p], &[], &square(), 0.8);
        // pad copper of the own net is reachable on both layers
        assert_eq!(
            g.layers[B].owner[g.cy(10.5) as usize * g.nx + g.cx(10.5) as usize],
            3
        );
    }

    #[test]
    fn removable_copper_is_incremental() {
        let mut g = grid();
        g.build(&[], &[], &square(), 0.8);
        let mut items = vec![
            Item {
                uuid: None,
                net: 7,
                kind: Kind::Track {
                    layer: F,
                    a: [5.0, 5.0],
                    b: [10.0, 5.0],
                    w: 0.2,
                },
                locked: false,
                removable: true,
                alive: true,
            },
            Item {
                uuid: None,
                net: 8,
                kind: Kind::Track {
                    layer: F,
                    a: [5.0, 5.5],
                    b: [10.0, 5.5],
                    w: 0.2,
                },
                locked: false,
                removable: true,
                alive: true,
            },
        ];
        for it in &items {
            g.rm_add(it);
        }
        let (nx, x0, y0) = (g.nx, g.x0, g.y0);
        let k = move |x: f64, y: f64| {
            ((y - y0) / 0.1).round() as usize * nx + ((x - x0) / 0.1).round() as usize
        };
        assert_eq!(g.layers[F].rm_copper[k(7.0, 5.0)], 7);
        assert_eq!(g.layers[F].rm_copper[k(7.0, 5.5)], 8);
        assert_eq!(g.layers[F].ripown[k(7.0, 5.25)], -2); // both halos
        assert_eq!(g.layers[F].owner[k(7.0, 5.0)], 0); // never an obstacle in `owner`
        let before = g.layers[F].ripown.clone();
        // rip net 8 up: the halo of net 7 alone remains
        items[1].alive = false;
        let regions = g.rm_regions(&items[1]);
        g.rm_refresh(&items, &regions);
        assert_eq!(g.layers[F].rm_copper[k(7.0, 5.5)], 0);
        assert_eq!(g.layers[F].ripown[k(7.0, 5.25)], 7);
        // and the raster equals a rebuild from scratch
        let mut g2 = grid();
        g2.build(&[], &items, &square(), 0.8);
        assert_eq!(g.layers[F].ripown, g2.layers[F].ripown);
        assert_eq!(g.layers[F].rm_copper, g2.layers[F].rm_copper);
        // bring it back: identical to before
        items[1].alive = true;
        let regions = g.rm_regions(&items[1]);
        g.rm_refresh(&items, &regions);
        assert_eq!(g.layers[F].ripown, before);
    }

    #[test]
    fn rotated_pad_is_rasterised_in_its_true_shape() {
        use crate::items::Oriented;
        let mut g = grid();
        // 3.0 x 0.6 mm rectangle rotated 45 degrees (board convention: u = dx cos - dy sin, v = dx sin + dy cos)
        let a = 45f64.to_radians();
        let o = Oriented {
            cx: 10.0,
            cy: 10.0,
            hx: 1.5,
            hy: 0.3,
            rad: 0.0,
            cos: a.cos(),
            sin: a.sin(),
        };
        let mut p = pad(4, [8.5, 8.5, 11.5, 11.5]); // the axis-aligned box of the shape is much bigger
        p.shape = Some(o);
        g.build(&[p], &[], &square(), 0.8);
        let at = |x: f64, y: f64| g.layers[F].owner[g.cy(y) as usize * g.nx + g.cx(x) as usize];
        // along the long axis (direction (cos, -sin) in board coordinates... rotate the local x axis)
        let (ax, ay) = (a.cos(), -a.sin());
        assert_eq!(at(10.0 + 1.2 * ax, 10.0 + 1.2 * ay), 4, "on the long axis");
        assert_eq!(at(10.0 - 1.2 * ax, 10.0 - 1.2 * ay), 4);
        // the corner of the bounding box is far from the shape: not even in its halo
        assert_eq!(at(11.4, 8.6), 0);
        assert_eq!(at(8.6, 11.4), 0);
        // the same shape as the outline polygon used for connectivity
        let poly = o.outline();
        assert_eq!(poly.len(), 4);
        for q in &poly {
            let (dx, dy) = (q[0] - 10.0, q[1] - 10.0);
            let (u, v) = (dx * o.cos - dy * o.sin, dx * o.sin + dy * o.cos);
            assert!(
                (u.abs() - 1.5).abs() < 1e-9 && (v.abs() - 0.3).abs() < 1e-9,
                "{q:?} -> {u} {v}"
            );
        }
    }

    #[test]
    fn rounded_pad_corner_is_free_and_stadium_ends_are_round() {
        use crate::items::Oriented;
        let mut g = grid();
        let o = Oriented {
            cx: 10.0,
            cy: 10.0,
            hx: 1.0,
            hy: 0.5,
            rad: 0.5,
            cos: 1.0,
            sin: 0.0,
        }; // stadium
        let mut p = pad(4, [9.0, 9.5, 11.0, 10.5]);
        p.shape = Some(o);
        g.build(&[p], &[], &square(), 0.8);
        let at = |x: f64, y: f64| g.layers[F].owner[g.cy(y) as usize * g.nx + g.cx(x) as usize];
        assert_eq!(at(10.9, 10.0), 4);
        // the bounding-box corner (10.95, 10.45) lies outside the stadium, but inside its halo of the end cap
        assert_ne!(at(10.95, 10.45), 0);
        assert_eq!(at(10.0, 10.45), 4);
        let mut g2 = grid();
        let q = pad(4, [9.0, 9.5, 11.0, 10.5]);
        g2.build(&[q], &[], &square(), 0.8);
        let at2 =
            |x: f64, y: f64| g2.layers[F].owner[g2.cy(y) as usize * g2.nx + g2.cx(x) as usize];
        assert_eq!(at2(10.95, 10.45), 4); // axis-aligned box: the corner is copper
    }

    fn keepout(nets: &[i32]) -> Keepout {
        Keepout {
            reference: "C1".into(),
            layer: F,
            nets: nets.to_vec(),
            hull: vec![[9.0, 9.78], [11.0, 9.78], [11.0, 10.22], [9.0, 10.22]],
        }
    }

    #[test]
    fn keepout_closes_the_free_cells_around_the_hull_but_not_a_pads_own_halo() {
        let mut g = grid();
        // the part's two pads (nets 4 and 5) 2.0 mm apart: their halos (0.33) leave the middle of the gap free
        let pads = [
            pad(4, [8.7, 9.7, 9.3, 10.3]),
            pad(5, [10.7, 9.7, 11.3, 10.3]),
        ];
        g.build(&pads, &[], &square(), 0.8);
        let at = |g: &Grid, l: usize, x: f64, y: f64| {
            g.layers[l].owner[g.cy(y) as usize * g.nx + g.cx(x) as usize]
        };
        assert_eq!(
            at(&g, F, 10.0, 10.0),
            0,
            "the middle of the gap is free before"
        );
        assert_eq!(g.layers[F].keepout.len(), 0);
        g.block_keepouts(&[keepout(&[4, 5])], 0.3);
        assert_eq!(at(&g, F, 10.0, 10.0), -1, "closed to everybody now");
        assert_eq!(
            at(&g, F, 10.0, 10.5),
            -1,
            "0.28 beside the hull is inside the reach"
        );
        assert_eq!(
            at(&g, F, 10.0, 10.7),
            0,
            "0.48 beside the hull is outside the reach"
        );
        assert_eq!(
            at(&g, F, 9.0, 10.0),
            4,
            "a pad's own copper keeps its owner"
        );
        assert_eq!(at(&g, B, 10.0, 10.0), 0, "the other layer is not touched");
        let id = g.layers[F].keepout[g.cy(10.0) as usize * g.nx + g.cx(10.0) as usize];
        assert_eq!(id, 1, "the cell remembers its keep-out (for --explain)");
    }

    #[test]
    fn keepout_reach_follows_the_track_width() {
        let (mut thin, mut wide) = (grid(), grid());
        thin.build(&[], &[], &square(), 0.8);
        wide.build(&[], &[], &square(), 0.8);
        thin.block_keepouts(&[keepout(&[])], 0.2 + 0.075);
        wide.block_keepouts(&[keepout(&[])], 0.2 + 0.1);
        let at =
            |g: &Grid, y: f64| g.layers[F].owner[g.cy(y) as usize * g.nx + g.cx(10.0) as usize];
        assert_eq!(
            at(&thin, 10.5),
            0,
            "0.28 beside the hull: free for a 0.15 mm track (reach 0.275)"
        );
        assert_eq!(
            at(&wide, 10.5),
            -1,
            "and closed for a 0.2 mm track (reach 0.3)"
        );
    }
}
