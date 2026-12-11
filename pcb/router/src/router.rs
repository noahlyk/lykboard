//! Island detection, connection of the islands of a net, rip-up and revert.

use crate::astar::{self, AParams, Req};
use crate::geom::{Prim, contains, touch};
use crate::grid::Grid;
use crate::items::{Item, Keepout, Kind, Pad, layer_name, prepare};
use crate::model::{BoardJson, OutTrack, OutVia, ResultJson, Stats};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct Settings {
    /// Relaxed second pass: track width and clearance (never below `MIN_RULE`).
    pub relaxed_width: f64,
    pub relaxed_clr: f64,
    /// Retry the nets that stay open with the relaxed rules before (and after) rip-up.
    pub second_pass: bool,
    /// Nets to explain when they stay open.
    pub explain: Vec<String>,
    /// Grid pitch in mm.
    pub cell: f64,
    /// Track width of new copper, mm.
    pub width: f64,
    /// Copper clearance, mm.
    pub clearance: f64,
    pub via_d: f64,
    pub via_drill: f64,
    /// Via cost in cells.
    pub via_cost: f64,
    /// Cost of crossing one cell of another net's removable copper, in cells.
    pub rip_cost: f64,
    /// Keep-out beyond a drilled hole's radius, mm (0.3 as in the Python original; the board's hole-to-track
    /// rule is 0.25 mm edge to edge, so use about 0.4 to stay clear of it on the grid).
    pub hole_margin: f64,
    /// Board-edge band that is closed to routing, mm.
    pub edge_band: f64,
    /// Search window margins in mm: first attempt and retry.
    pub margins: [f64; 2],
    /// Expanded-node cap of one search.
    pub expand_cap: u64,
    /// Iterations of `connect` (joins) per net.
    pub connect_limit: usize,
    /// Extra cost per step on B.Cu in cells (0 = none): `--bcu-extra`.
    pub bcu_extra: f64,
    /// Rip-up: most nets that may be ripped up at once.
    pub max_rip_nets: usize,
    /// How many nearest island pairs are tried.
    pub pair_tries: usize,
    /// Nets that are planes (never routed, their copper is fixed).
    pub skip_nets: Vec<String>,
    pub rip_up: bool,
    /// Optimisation passes over the connected nets instead of joining (0 = off).
    pub improve: usize,
    /// Negotiated rip-up instead of the passes' join: the most rip steps (0 = off).
    pub negotiate: usize,
    /// Wall-clock budget of one negotiated pass, s (the best state so far is returned).
    pub negotiate_secs: u64,
    /// Only these nets (empty: every net with more than one island).
    pub nets: Vec<String>,
    pub verbose: bool,
    /// Allow vias inside SMD pads (off by default: solder wicks down the barrel and starves the joint).
    pub allow_pad_vias: bool,
    /// Part keep-outs on (the default): foreign nets stay out of the area between and around the pads of 2-pad parts.
    pub keepouts: bool,
    /// Keep-out margin in mm; `None` = the board's `keepout_margin`.
    pub keepout_margin: Option<f64>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            relaxed_width: 0.15,
            relaxed_clr: 0.13,
            second_pass: false,
            explain: Vec::new(),
            cell: 0.1,
            width: 0.2,
            clearance: 0.18,
            via_d: 0.6,
            via_drill: 0.3,
            via_cost: 12.0,
            rip_cost: 18.0,
            hole_margin: 0.3,
            edge_band: 0.8,
            margins: [20.0, 40.0],
            expand_cap: 5_000_000,
            connect_limit: 12,
            bcu_extra: 0.0,
            max_rip_nets: 8,
            pair_tries: 3,
            skip_nets: vec!["GND".into(), "+3V3S".into(), String::new()],
            rip_up: false,
            negotiate: 0,
            improve: 0,
            negotiate_secs: 400,
            nets: Vec::new(),
            verbose: true,
            allow_pad_vias: false,
            keepouts: true,
            keepout_margin: None,
        }
    }
}

/// Lowest rule the relaxed pass may use, mm: the fab's regular 5 mil. The house spec is 0.15 (`pcb/fab_spec.json`); the relaxed pass is only the last resort for nets that cannot close at the normal rules, in practice the MCU escape area where the house spec grants this 0.127.
pub const MIN_RULE: f64 = 0.127;

impl Settings {
    /// Rejects rules below the fab minimum.
    pub fn validate(&self) -> Result<(), String> {
        for (name, v) in [
            ("width", self.width),
            ("clr", self.clearance),
            ("relaxed width", self.relaxed_width),
            ("relaxed clr", self.relaxed_clr),
        ] {
            if v < MIN_RULE - 1e-9 {
                return Err(format!(
                    "{name} {v} mm is below the fab minimum {MIN_RULE} mm"
                ));
            }
        }
        Ok(())
    }

    /// Obstacle growth for a track centre line.
    pub fn halo(&self) -> f64 {
        self.clearance + self.width / 2.0 + 0.07
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ref {
    Pad(usize),
    Item(usize),
}

pub struct Router {
    pub(crate) s: Settings,
    pub(crate) g: Grid,
    pub(crate) pads: Vec<Pad>,
    pub(crate) items: Vec<Item>,
    pub(crate) n_orig: usize,
    pub(crate) names: BTreeMap<i32, String>,
    pub(crate) skip_codes: HashSet<i32>,
    pub(crate) net_pads: HashMap<i32, Vec<usize>>,
    pub(crate) net_items: HashMap<i32, Vec<usize>>,
    pub(crate) ap: AParams,
    pub(crate) keepouts: Vec<Keepout>,
    pub(crate) stats: Stats,
    pub(crate) log: Vec<String>,
    /// Rip-up history of the negotiated pass (`negotiate`).
    pub(crate) hist: Option<[Vec<u16>; 2]>,
}

fn find(p: &mut [usize], mut i: usize) -> usize {
    while p[i] != i {
        p[i] = p[p[i]];
        i = p[i];
    }
    i
}

fn sorted_dedup(mut v: Vec<u32>) -> Vec<u32> {
    v.sort_unstable();
    v.dedup();
    v
}

impl Router {
    pub fn new(b: &BoardJson, s: Settings) -> Router {
        let mut names = BTreeMap::new();
        for n in &b.nets {
            names.insert(n.code, n.name.clone());
        }
        let skip_codes: HashSet<i32> = b
            .nets
            .iter()
            .filter(|n| s.skip_nets.contains(&n.name))
            .map(|n| n.code)
            .chain([0])
            .collect();
        let prep = prepare(b, &skip_codes);
        let mut g = Grid::new(b.bbox, s.cell, s.halo());
        g.hole_margin = s.hole_margin;
        g.build(&prep.pads, &prep.items, &b.outline, s.edge_band);
        if !s.allow_pad_vias {
            g.block_pad_vias(&prep.pads, s.via_d);
        }
        let margin = s.keepout_margin.unwrap_or(b.keepout_margin);
        let keepouts = if s.keepouts && margin > 0.0 {
            prep.keepouts
        } else {
            Vec::new()
        };
        g.block_keepouts(&keepouts, margin + s.width / 2.0);
        let mut net_pads: HashMap<i32, Vec<usize>> = HashMap::new();
        for (i, p) in prep.pads.iter().enumerate() {
            net_pads.entry(p.net).or_default().push(i);
        }
        let mut net_items: HashMap<i32, Vec<usize>> = HashMap::new();
        for (i, it) in prep.items.iter().enumerate() {
            net_items.entry(it.net).or_default().push(i);
        }
        let ap = AParams {
            via_cost: (s.via_cost * 10.0).round() as u32,
            rip_cost: (s.rip_cost * 10.0).round() as u32,
            expand_cap: s.expand_cap,
            via_disc: (0.2 / s.cell).round() as i64 + 1,
            bcu_extra: (s.bcu_extra * 10.0).round() as u32,
        };
        Router {
            n_orig: prep.items.len(),
            s,
            g,
            pads: prep.pads,
            items: prep.items,
            names,
            skip_codes,
            net_pads,
            net_items,
            ap,
            keepouts,
            stats: Stats::default(),
            log: Vec::new(),
            hist: None,
        }
    }

    pub fn grid(&self) -> &Grid {
        &self.g
    }

    pub(crate) fn say(&mut self, msg: String) {
        if self.s.verbose {
            eprintln!("{msg}");
        }
        self.log.push(msg);
    }

    pub(crate) fn name(&self, code: i32) -> String {
        self.names
            .get(&code)
            .cloned()
            .unwrap_or_else(|| format!("net{code}"))
    }

    // ------------------------------------------------------------------ islands

    pub(crate) fn prims_of(&self, r: Ref) -> Vec<(usize, Prim)> {
        match r {
            Ref::Pad(i) => {
                let p = &self.pads[i];
                (0..2)
                    .filter_map(|l| p.prims[l].clone().map(|pr| (l, pr)))
                    .collect()
            }
            Ref::Item(i) => self.items[i].prims(),
        }
    }

    pub(crate) fn refs_of(&self, code: i32) -> Vec<Ref> {
        let mut v: Vec<Ref> = self
            .net_pads
            .get(&code)
            .map_or_else(Vec::new, |a| a.iter().map(|&i| Ref::Pad(i)).collect());
        if let Some(a) = self.net_items.get(&code) {
            v.extend(
                a.iter()
                    .filter(|&&i| self.items[i].alive)
                    .map(|&i| Ref::Item(i)),
            );
        }
        v
    }

    /// Groups of items of the net that touch each other (pads, tracks, vias), in first-seen order.
    pub(crate) fn islands(&self, code: i32) -> Vec<Vec<Ref>> {
        let refs = self.refs_of(code);
        let prims: Vec<Vec<(usize, Prim)>> = refs.iter().map(|&r| self.prims_of(r)).collect();
        let bbs: Vec<[f64; 4]> = prims
            .iter()
            .map(|ps| {
                let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
                for (_, p) in ps {
                    let q = p.bbox();
                    b = [
                        b[0].min(q[0]),
                        b[1].min(q[1]),
                        b[2].max(q[2]),
                        b[3].max(q[3]),
                    ];
                }
                b
            })
            .collect();
        let n = refs.len();
        let mut parent: Vec<usize> = (0..n).collect();
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|&a, &b| bbs[a][0].partial_cmp(&bbs[b][0]).unwrap());
        for oi in 0..n {
            let i = order[oi];
            for &j in &order[oi + 1..] {
                if bbs[j][0] > bbs[i][2] + 1e-6 {
                    break;
                }
                if bbs[j][1] > bbs[i][3] + 1e-6 || bbs[i][1] > bbs[j][3] + 1e-6 {
                    continue;
                }
                let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                if ri == rj {
                    continue;
                }
                let hit = prims[i].iter().any(|(li, pi)| {
                    prims[j]
                        .iter()
                        .any(|(lj, pj)| li == lj && touch(pi, pj, 1e-6))
                });
                if hit {
                    parent[ri.max(rj)] = ri.min(rj);
                }
            }
        }
        let mut groups: Vec<Vec<Ref>> = Vec::new();
        let mut gi: HashMap<usize, usize> = HashMap::new();
        for (i, &rf) in refs.iter().enumerate() {
            let r = find(&mut parent, i);
            let k = *gi.entry(r).or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            groups[k].push(rf);
        }
        groups
    }

    /// Cells (per layer) of the island's actual copper: for every shape, the cells inside the shape (within half a cell,
    /// the raster is cell-centre sampled) that carry the net's copper.  (The Python original took the whole bounding
    /// box, which for a long diagonal track also swallows the cells of other islands of the net.)
    pub(crate) fn island_cells(&self, group: &[Ref], code: i32) -> [Vec<u32>; 2] {
        let mut out: [Vec<u32>; 2] = [vec![], vec![]];
        let tol = self.s.cell * 0.5;
        for &r in group {
            for (l, pr) in self.prims_of(r) {
                let Some(w) = self.g.win(pr.bbox()) else {
                    continue;
                };
                let lay = &self.g.layers[l];
                for i in w[0]..w[1] {
                    for j in w[2]..w[3] {
                        let k = i * self.g.nx + j;
                        let c = if lay.rm_copper[k] != 0 {
                            lay.rm_copper[k]
                        } else {
                            lay.copper[k]
                        };
                        if c == code && contains(&pr, [self.g.px(j), self.g.py(i)], tol) {
                            out[l].push(k as u32);
                        }
                    }
                }
            }
        }
        [
            sorted_dedup(std::mem::take(&mut out[0])),
            sorted_dedup(std::mem::take(&mut out[1])),
        ]
    }

    pub(crate) fn centre(&self, c: &[Vec<u32>; 2]) -> (f64, f64) {
        let all = sorted_dedup(c[0].iter().chain(c[1].iter()).copied().collect());
        if all.is_empty() {
            return (0.0, 0.0);
        }
        let nx = self.g.nx;
        let (sy, sx) = all.iter().fold((0.0, 0.0), |a, &k| {
            (
                a.0 + (k as usize / nx) as f64,
                a.1 + (k as usize % nx) as f64,
            )
        });
        (sy / all.len() as f64, sx / all.len() as f64)
    }

    /// Island pairs, nearest first.
    pub(crate) fn pairs(&self, cells: &[[Vec<u32>; 2]]) -> Vec<(usize, usize)> {
        let cs: Vec<(f64, f64)> = cells.iter().map(|c| self.centre(c)).collect();
        let mut v: Vec<(f64, usize, usize)> = Vec::new();
        for i in 0..cells.len() {
            for j in 0..i {
                v.push(((cs[i].0 - cs[j].0).hypot(cs[i].1 - cs[j].1), i, j));
            }
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v.into_iter()
            .take(self.s.pair_tries)
            .map(|(_, i, j)| (i, j))
            .collect()
    }

    // ------------------------------------------------------------------ routing

    pub(crate) fn search(
        &self,
        code: i32,
        a: &[Vec<u32>; 2],
        b: &[Vec<u32>; 2],
        margin_mm: f64,
        rip: bool,
    ) -> (Option<astar::Found>, u64) {
        let rq = Req {
            code,
            src: a,
            dst: b,
            margin_cells: (margin_mm / self.s.cell).round() as usize,
            rip,
            hist: self.hist.as_ref(),
        };
        match astar::route(&self.g, &self.ap, &rq) {
            Ok(f) => {
                let n = f.expansions;
                (Some(f), n)
            }
            Err(e) => (None, e.expansions),
        }
    }

    /// Maze route between two islands: margin 1, then margin 2 when that fails.
    pub(crate) fn plain_route(
        &self,
        code: i32,
        a: &[Vec<u32>; 2],
        b: &[Vec<u32>; 2],
    ) -> (Option<astar::Found>, u64) {
        let (r, n1) = self.search(code, a, b, self.s.margins[0], false);
        if r.is_some() {
            return (r, n1);
        }
        let (r, n2) = self.search(code, a, b, self.s.margins[1], false);
        (r, n1 + n2)
    }

    fn add_item(&mut self, it: Item) {
        if it.removable {
            self.g.rm_add(&it);
        }
        self.net_items
            .entry(it.net)
            .or_default()
            .push(self.items.len());
        self.items.push(it);
    }

    /// Turns a cell path into tracks (corner to corner) and vias and adds them as removable copper.
    fn draw(&mut self, code: i32, path: &[(usize, usize, usize)]) {
        let mut segs: Vec<Vec<(usize, usize, usize)>> = Vec::new();
        let mut vias: Vec<(usize, usize)> = Vec::new();
        let mut cur = vec![path[0]];
        for &p in &path[1..] {
            if p.0 == cur.last().unwrap().0 {
                cur.push(p);
            } else {
                segs.push(std::mem::take(&mut cur));
                vias.push((p.1, p.2));
                cur = vec![p];
            }
        }
        segs.push(cur);
        let removable = !self.skip_codes.contains(&code);
        for seg in &segs {
            let simplified = self.simplify(code, seg);
            let seg = &simplified;
            let mut pts = vec![seg[0]];
            for i in 1..seg.len().saturating_sub(1) {
                let d1 = (
                    seg[i].1 as i64 - seg[i - 1].1 as i64,
                    seg[i].2 as i64 - seg[i - 1].2 as i64,
                );
                let d2 = (
                    seg[i + 1].1 as i64 - seg[i].1 as i64,
                    seg[i + 1].2 as i64 - seg[i].2 as i64,
                );
                if d1 != d2 {
                    pts.push(seg[i]);
                }
            }
            pts.push(*seg.last().unwrap());
            for w in pts.windows(2) {
                let (p, q) = (w[0], w[1]);
                if (p.1, p.2) == (q.1, q.2) {
                    continue;
                }
                let it = Item {
                    uuid: None,
                    net: code,
                    kind: Kind::Track {
                        layer: p.0,
                        a: [self.g.px(p.2), self.g.py(p.1)],
                        b: [self.g.px(q.2), self.g.py(q.1)],
                        w: self.s.width,
                    },
                    locked: false,
                    removable,
                    alive: true,
                };
                self.add_item(it);
            }
        }
        for (iy, ix) in vias {
            let it = Item {
                uuid: None,
                net: code,
                kind: Kind::Via {
                    pos: [self.g.px(ix), self.g.py(iy)],
                    d: self.s.via_d,
                    drill: self.s.via_drill,
                },
                locked: false,
                removable,
                alive: true,
            };
            self.add_item(it);
        }
    }

    /// Straightens a same-layer cell path: from each cell, the farthest later cell that an octilinear path of at most two
    /// straight runs (diagonal then straight, or straight then diagonal) reaches over cells that are free for the net (or
    /// already on the path, which keeps rip-up crossings legal) replaces the cells in between.  The search keeps ties
    /// from leaving staircases of one-cell diagonal steps; the replaced stretch is never longer (the octile distance is the
    /// shortest octilinear length between two cells).  Window of 200 cells ahead.
    fn simplify(&self, code: i32, seg: &[(usize, usize, usize)]) -> Vec<(usize, usize, usize)> {
        if seg.len() < 4 {
            return seg.to_vec();
        }
        let l = seg[0].0;
        let nx = self.g.nx;
        let on_path: HashSet<(usize, usize)> = seg.iter().map(|c| (c.1, c.2)).collect();
        let free = |y: i64, x: i64| -> bool {
            if y < 0 || x < 0 || y as usize >= self.g.ny || x as usize >= nx {
                return false;
            }
            let (y, x) = (y as usize, x as usize);
            if on_path.contains(&(y, x)) {
                return true;
            }
            let k = y * nx + x;
            let (o, ro) = (self.g.layers[l].owner[k], self.g.layers[l].ripown[k]);
            (o == code || o == 0) && (ro == 0 || ro == code)
        };
        // cells of a run from (y, x) by (dy, dx) steps of `n`; false when one is blocked or a diagonal step squeezes
        let run_ok = |y: i64, x: i64, dy: i64, dx: i64, n: i64| -> bool {
            for s in 1..=n {
                let (py, px) = (y + dy * (s - 1), x + dx * (s - 1));
                let (qy, qx) = (y + dy * s, x + dx * s);
                if !free(qy, qx) {
                    return false;
                }
                if dy != 0 && dx != 0 && !(free(py, qx) && free(qy, px)) {
                    return false;
                }
            }
            true
        };
        let mut out = vec![seg[0]];
        let mut i = 0;
        while i + 1 < seg.len() {
            let (y0, x0) = (seg[i].1 as i64, seg[i].2 as i64);
            let mut best: Option<(usize, Vec<(i64, i64)>)> = None;
            let hi = (i + 200).min(seg.len() - 1);
            for j in (i + 2..=hi).rev() {
                let (y1, x1) = (seg[j].1 as i64, seg[j].2 as i64);
                let (ady, adx) = ((y1 - y0).abs(), (x1 - x0).abs());
                let (sy, sx) = ((y1 - y0).signum(), (x1 - x0).signum());
                let dn = ady.min(adx);
                // a diagonal of dn cells plus a straight run of |ady - adx| cells, in either order
                let straight = if ady > adx {
                    (sy, 0, ady - adx)
                } else {
                    (0, sx, adx - ady)
                };
                let mut cands: Vec<Vec<(i64, i64)>> = Vec::new();
                for diag_first in [true, false] {
                    let mut pts = vec![(y0, x0)];
                    let (mut y, mut x) = (y0, x0);
                    let mut ok = true;
                    let legs = if diag_first {
                        [(sy, sx, dn), straight]
                    } else {
                        [straight, (sy, sx, dn)]
                    };
                    for (dy, dx, n) in legs {
                        if n == 0 {
                            continue;
                        }
                        if !run_ok(y, x, dy, dx, n) {
                            ok = false;
                            break;
                        }
                        y += dy * n;
                        x += dx * n;
                        pts.push((y, x));
                    }
                    if ok {
                        cands.push(pts);
                    }
                }
                if let Some(c) = cands.into_iter().min_by_key(Vec::len) {
                    best = Some((j, c));
                    break;
                }
            }
            if let Some((j, pts)) = best {
                for w in pts.windows(2) {
                    let (dy, dx) = ((w[1].0 - w[0].0).signum(), (w[1].1 - w[0].1).signum());
                    let n = (w[1].0 - w[0].0).abs().max((w[1].1 - w[0].1).abs());
                    for s in 1..=n {
                        out.push((l, (w[0].0 + dy * s) as usize, (w[0].1 + dx * s) as usize));
                    }
                }
                i = j;
            } else {
                out.push(seg[i + 1]);
                i += 1;
            }
        }
        out
    }

    /// Joins every island of the net, nearest pair first; true when one island is left.
    fn connect(&mut self, code: i32) -> bool {
        let mut n_it = 0;
        loop {
            let gs = self.islands(code);
            if gs.len() <= 1 {
                return true;
            }
            n_it += 1;
            if n_it > self.s.connect_limit {
                return false;
            }
            let cells: Vec<[Vec<u32>; 2]> = gs.iter().map(|g| self.island_cells(g, code)).collect();
            let pairs = self.pairs(&cells);
            let results: Vec<(Option<astar::Found>, u64)> = pairs
                .par_iter()
                .map(|&(i, j)| self.plain_route(code, &cells[i], &cells[j]))
                .collect();
            let mut done = false;
            for (found, n) in results {
                self.stats.routes += 1;
                self.stats.expansions += n;
                if done {
                    continue;
                }
                let Some(f) = found else { continue };
                if f.path.len() < 2 {
                    continue; // touching in the raster but not electrically: next pair
                }
                self.draw(code, &f.path);
                done = true;
            }
            if !done {
                return false;
            }
        }
    }

    /// Cheapest path for the net through other nets' removable copper; rip those nets up, route this net first, then
    /// re-route the ripped nets; on any failure restore everything.
    fn try_ripup(&mut self, name: &str, code: i32) -> bool {
        let gs = self.islands(code);
        if gs.len() <= 1 {
            return true;
        }
        let cells: Vec<[Vec<u32>; 2]> = gs.iter().map(|g| self.island_cells(g, code)).collect();
        let pairs = self.pairs(&cells);
        let results: Vec<(Option<astar::Found>, u64)> = pairs
            .par_iter()
            .map(|&(i, j)| self.search(code, &cells[i], &cells[j], self.s.margins[1], true))
            .collect();
        for (found, n) in results {
            self.stats.routes += 1;
            self.stats.expansions += n;
            let Some(f) = found else { continue };
            let mut crossed = f.crossed;
            crossed.sort_unstable();
            if crossed.is_empty() || crossed.len() > self.s.max_rip_nets {
                continue;
            }
            let names: Vec<String> = crossed.iter().map(|&c| self.name(c)).collect();
            self.say(format!("    rip-up {name}: crossing {names:?}"));
            // first rip up only the items under the path (the net is re-joined around them), then, if that does not
            // work, whole nets as the original did
            for whole in [false, true] {
                self.stats.rip_ups_tried += 1;
                if self.rip_attempt(name, code, &crossed, &f.path, whole) {
                    return true;
                }
            }
        }
        false
    }

    /// One rip-up attempt: kill the copper of the crossed nets (`whole`: every unlocked item of them, else only the
    /// items whose clearance covers a cell of `path`), join the stuck net, then re-join the ripped nets.  Reverts
    /// everything unless all of that works and no net that was closed is left open.
    fn rip_attempt(
        &mut self,
        name: &str,
        code: i32,
        crossed: &[i32],
        path: &[(usize, usize, usize)],
        whole: bool,
    ) -> bool {
        let open_before: HashSet<i32> = self.open_nets().into_iter().collect();
        let mark = self.items.len();
        let killed: Vec<usize> = (0..self.items.len())
            .filter(|&i| {
                let it = &self.items[i];
                it.alive
                    && it.removable
                    && !it.locked
                    && crossed.contains(&it.net)
                    && (whole || self.g.item_covers_any(it, path))
            })
            .collect();
        let mut regions = Vec::new();
        for &k in &killed {
            self.items[k].alive = false;
            regions.extend(self.g.rm_regions(&self.items[k]));
        }
        self.g.rm_refresh(&self.items, &regions);
        let mut ok = self.connect(code);
        if !ok {
            self.say(format!(
                "    rip-up {name}: the stuck net itself still cannot be joined"
            ));
        }
        for &c in crossed {
            if ok && !self.connect(c) {
                let victim = self.name(c);
                self.say(format!(
                    "    rip-up {name}: ripped net {victim} cannot be re-routed"
                ));
                ok = false;
            }
        }
        if ok {
            // invariant: a rip-up never leaves a net open that was closed before
            let broken: Vec<String> = self
                .open_nets()
                .into_iter()
                .filter(|c| !open_before.contains(c))
                .map(|c| self.name(c))
                .collect();
            if !broken.is_empty() {
                self.say(format!("    rip-up {name}: would leave {broken:?} open"));
                ok = false;
            }
        }
        let how = if whole {
            "whole nets"
        } else {
            "only the crossed items"
        };
        if ok {
            self.say(format!(
                "    rip-up {name}: ok ({how}, {} items ripped)",
                killed.len()
            ));
            self.stats.rip_ups_ok += 1;
            return true;
        }
        // revert: drop the new copper, bring the ripped copper back
        let mut regions = Vec::new();
        for i in mark..self.items.len() {
            if self.items[i].alive {
                self.items[i].alive = false;
                regions.extend(self.g.rm_regions(&self.items[i]));
            }
        }
        for &k in &killed {
            self.items[k].alive = true;
            regions.extend(self.g.rm_regions(&self.items[k]));
        }
        self.g.rm_refresh(&self.items, &regions);
        self.say(format!("    rip-up {name}: reverted ({how})"));
        false
    }

    /// Negotiated rip-up: while a net is open, join it; when no free path exists take the cheapest path through other
    /// nets' removable copper, remove just the items under it and put those nets back in the queue.  Every cell where copper
    /// was ripped gets dearer (history), so two nets stop trading the same spot.  The best state seen is kept.
    fn negotiate(&mut self, todo: &[i32], max_steps: usize) {
        let cells = self.g.nx * self.g.ny;
        self.hist = Some([vec![0; cells], vec![0; cells]]);
        let mut queue: std::collections::VecDeque<i32> = todo.iter().copied().collect();
        let mut open: HashSet<i32> = todo.iter().copied().collect();
        let mut best = (
            open.len(),
            self.items.iter().map(|i| i.alive).collect::<Vec<bool>>(),
        );
        let mut stuck: HashMap<i32, usize> = HashMap::new();
        let mut steps = 0;
        let t0 = Instant::now();
        while let Some(code) = queue.pop_front() {
            if steps >= max_steps || t0.elapsed().as_secs() >= self.s.negotiate_secs {
                break;
            }
            let mut joins = 0;
            loop {
                let gs = self.islands(code);
                if gs.len() <= 1 {
                    open.remove(&code);
                    break;
                }
                joins += 1;
                if joins > self.s.connect_limit {
                    break;
                }
                let cells: Vec<[Vec<u32>; 2]> =
                    gs.iter().map(|g| self.island_cells(g, code)).collect();
                let pairs = self.pairs(&cells);
                let free: Vec<(Option<astar::Found>, u64)> = pairs
                    .par_iter()
                    .map(|&(i, j)| self.plain_route(code, &cells[i], &cells[j]))
                    .collect();
                if let Some(f) = free
                    .into_iter()
                    .filter_map(|r| r.0)
                    .find(|f| f.path.len() >= 2)
                {
                    self.draw(code, &f.path);
                    continue;
                }
                steps += 1;
                let ripped: Vec<(Option<astar::Found>, u64)> = pairs
                    .par_iter()
                    .map(|&(i, j)| self.search(code, &cells[i], &cells[j], self.s.margins[1], true))
                    .collect();
                let Some(f) = ripped
                    .into_iter()
                    .filter_map(|r| r.0)
                    .find(|f| f.path.len() >= 2)
                else {
                    *stuck.entry(code).or_default() += 1;
                    break;
                };
                if let Some(h) = self.hist.as_mut() {
                    for &(l, y, x) in &f.path {
                        let k = y * self.g.nx + x;
                        let ro = self.g.layers[l].ripown[k];
                        if ro > 0 && ro != code {
                            h[l][k] = h[l][k].saturating_add(1).min(40);
                        }
                    }
                }
                // the path, plus the disc a via needs where it changes layer
                let mut area = f.path.clone();
                let rv = self.ap.via_disc;
                for w in f.path.windows(2).filter(|w| w[0].0 != w[1].0) {
                    for dy in -rv..=rv {
                        for dx in -rv..=rv {
                            let (y, x) = (w[0].1 as i64 + dy, w[0].2 as i64 + dx);
                            if dy * dy + dx * dx <= rv * rv
                                && y >= 0
                                && x >= 0
                                && (y as usize) < self.g.ny
                                && (x as usize) < self.g.nx
                            {
                                area.push((0, y as usize, x as usize));
                                area.push((1, y as usize, x as usize));
                            }
                        }
                    }
                }
                let killed: Vec<usize> = (0..self.items.len())
                    .filter(|&i| {
                        let it = &self.items[i];
                        it.alive
                            && it.removable
                            && !it.locked
                            && it.net != code
                            && self.g.item_covers_any(it, &area)
                    })
                    .collect();
                let mut crossed: Vec<i32> = killed.iter().map(|&k| self.items[k].net).collect();
                crossed.sort_unstable();
                crossed.dedup();
                let mut regions = Vec::new();
                for &k in &killed {
                    self.items[k].alive = false;
                    regions.extend(self.g.rm_regions(&self.items[k]));
                }
                self.g.rm_refresh(&self.items, &regions);
                self.draw(code, &f.path);
                for &c in &crossed {
                    if open.insert(c) {
                        queue.push_back(c);
                    }
                }
            }
            if self.islands(code).len() > 1 {
                if stuck.get(&code).copied().unwrap_or(0) < 20 {
                    queue.push_back(code);
                }
            } else {
                open.remove(&code);
            }
            if open.len() < best.0 {
                best = (open.len(), self.items.iter().map(|i| i.alive).collect());
                self.say(format!(
                    "  negotiate: {} open after {steps} rip steps",
                    best.0
                ));
            }
        }
        if open.len() > best.0 {
            let mut regions = Vec::new();
            for k in 0..self.items.len() {
                let alive = best.1.get(k).copied().unwrap_or(false);
                if self.items[k].alive != alive {
                    regions.extend(self.g.rm_regions(&self.items[k]));
                    self.items[k].alive = alive;
                }
            }
            self.g.rm_refresh(&self.items, &regions);
        }
        self.say(format!(
            "  negotiate: done after {steps} rip steps, {} open",
            best.0
        ));
        self.hist = None;
    }

    /// What a net's removable copper costs, in grid steps: length (narrow tracks dearer) plus a charge per via.
    fn cost_of(&self, items: &[usize]) -> f64 {
        items
            .iter()
            .map(|&i| match &self.items[i].kind {
                Kind::Track { a, b, w, .. } => {
                    let len = (a[0] - b[0]).hypot(a[1] - b[1]) / self.s.cell;
                    // a short piece is a kink: charge it a little
                    len * if *w < self.s.width - 1e-6 { 1.3 } else { 1.0 } + 2.0
                }
                Kind::Via { .. } => self.s.via_cost * 2.5,
            })
            .sum()
    }

    /// Optimisation: tear one connected net's removable copper out and route it again, alone, at this run's width and via
    /// cost; keep the new copper only if it closes the net and costs less.  Longest nets first, `passes` rounds.
    fn improve(&mut self, codes: &[i32], passes: usize) {
        let t0 = Instant::now();
        for pass in 0..passes {
            let mut order: Vec<(f64, i32)> = codes
                .iter()
                .map(|&c| {
                    let own: Vec<usize> = (0..self.items.len())
                        .filter(|&i| {
                            let it = &self.items[i];
                            it.net == c && it.alive && it.removable && !it.locked
                        })
                        .collect();
                    (self.cost_of(&own), c)
                })
                .filter(|&(k, _)| k > 0.0)
                .collect();
            order.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
            let (mut better, mut tried) = (0, 0);
            for (_, code) in order {
                if t0.elapsed().as_secs() >= self.s.negotiate_secs {
                    break;
                }
                if self.islands(code).len() != 1 {
                    continue;
                }
                let old: Vec<usize> = (0..self.items.len())
                    .filter(|&i| {
                        let it = &self.items[i];
                        it.net == code && it.alive && it.removable && !it.locked
                    })
                    .collect();
                let old_cost = self.cost_of(&old);
                let mut regions = Vec::new();
                for &k in &old {
                    self.items[k].alive = false;
                    regions.extend(self.g.rm_regions(&self.items[k]));
                }
                self.g.rm_refresh(&self.items, &regions);
                let mark = self.items.len();
                tried += 1;
                let joined = self.connect(code);
                let new: Vec<usize> = (mark..self.items.len())
                    .filter(|&i| self.items[i].alive)
                    .collect();
                if joined && self.cost_of(&new) < old_cost - 1.0 {
                    better += 1;
                    continue;
                }
                let mut regions = Vec::new();
                for k in mark..self.items.len() {
                    if self.items[k].alive {
                        self.items[k].alive = false;
                        regions.extend(self.g.rm_regions(&self.items[k]));
                    }
                }
                for &k in &old {
                    self.items[k].alive = true;
                    regions.extend(self.g.rm_regions(&self.items[k]));
                }
                self.g.rm_refresh(&self.items, &regions);
            }
            self.say(format!(
                "  improve pass {}: {better} of {tried} nets re-routed better, {:.0} s",
                pass + 1,
                t0.elapsed().as_secs_f64()
            ));
        }
    }

    /// Runs the whole completion and builds the result.
    pub fn run(&mut self) -> ResultJson {
        let t0 = Instant::now();
        self.stats.open_before = self.open_nets().len();
        let want: HashSet<String> = self.s.nets.iter().cloned().collect();
        let mut todo: Vec<(String, i32, usize)> = Vec::new();
        let codes: Vec<(i32, String)> = self.names.iter().map(|(c, n)| (*c, n.clone())).collect();
        let mut by_name = codes;
        by_name.sort_by(|a, b| a.1.cmp(&b.1));
        for (code, name) in by_name {
            if code <= 0
                || self.s.skip_nets.contains(&name)
                || (!want.is_empty() && !want.contains(name.as_str()))
            {
                continue;
            }
            let n = self.islands(code).len();
            if n > 1 {
                todo.push((name, code, n));
            }
        }
        let listing: Vec<(String, usize)> = todo.iter().map(|t| (t.0.clone(), t.2)).collect();
        self.say(format!("nets with more than one island: {listing:?}"));
        self.stats.nets_todo = todo.len();
        todo.sort_by_key(|t| t.2); // stable: ties stay in name order
        let (mut connected, mut by_rip, mut failed) = (Vec::new(), Vec::new(), Vec::new());
        if self.s.improve > 0 {
            let codes: Vec<i32> = self
                .names
                .iter()
                .filter(|(c, n)| {
                    **c > 0
                        && !self.skip_codes.contains(c)
                        && (want.is_empty() || want.contains(n.as_str()))
                })
                .map(|(c, _)| *c)
                .collect();
            self.improve(&codes, self.s.improve);
            todo.clear();
        }
        if self.s.negotiate > 0 && self.s.improve == 0 {
            let codes: Vec<i32> = todo.iter().map(|t| t.1).collect();
            self.negotiate(&codes, self.s.negotiate);
            for (name, code, _) in &todo {
                if self.islands(*code).len() > 1 {
                    failed.push(name.clone());
                } else {
                    connected.push(name.clone());
                }
            }
            // nets the negotiation ripped and could not put back
            for code in self.open_nets() {
                let name = self.name(code);
                if (want.is_empty() || want.contains(name.as_str())) && !failed.contains(&name) {
                    failed.push(name);
                }
            }
            todo.clear();
        }
        for (name, code, _) in &todo {
            if self.connect(*code) {
                self.say(format!("  {name:<12} connected"));
                connected.push(name.clone());
            } else if !self.s.rip_up {
                self.say(format!("  {name:<12} FAILED"));
                failed.push(name.clone());
            } else {
                self.say(format!(
                    "  {name:<12} not closed by the maze router: trying rip-up"
                ));
                if self.try_ripup(name, *code) {
                    self.say(format!("  {name:<12} connected (rip-up)"));
                    by_rip.push(name.clone());
                } else {
                    self.say(format!("  {name:<12} FAILED"));
                    failed.push(name.clone());
                }
            }
        }
        let mut res = ResultJson {
            version: 1,
            connected,
            connected_by_rip_up: by_rip,
            failed,
            ..Default::default()
        };
        for (i, it) in self.items.iter().enumerate() {
            if i < self.n_orig {
                if !it.alive {
                    res.removed.push(it.uuid.clone().unwrap_or_default());
                }
                continue;
            }
            if !it.alive {
                continue;
            }
            match &it.kind {
                Kind::Track { layer, a, b, w } => res.tracks.push(OutTrack {
                    net: it.net,
                    layer: layer_name(*layer).to_string(),
                    w: *w,
                    a: round6(*a),
                    b: round6(*b),
                }),
                Kind::Via { pos, d, drill } => res.vias.push(OutVia {
                    net: it.net,
                    pos: round6(*pos),
                    d: *d,
                    drill: *drill,
                }),
            }
        }
        self.stats.seconds = t0.elapsed().as_secs_f64();
        self.stats.open_after = self.open_nets().len();
        res.stats = self.stats.clone();
        res
    }

    /// Codes of the routable nets that have more than one island.
    pub fn open_nets(&self) -> Vec<i32> {
        self.names
            .iter()
            .filter(|(c, n)| {
                **c > 0 && !self.skip_codes.contains(c) && !self.s.skip_nets.contains(n)
            })
            .map(|(c, _)| *c)
            .filter(|&c| self.islands(c).len() > 1)
            .collect()
    }

    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    // test helpers
    pub fn islands_count(&self, code: i32) -> usize {
        self.islands(code).len()
    }
}

fn round6(p: [f64; 2]) -> [f64; 2] {
    [(p[0] * 1e6).round() / 1e6, (p[1] * 1e6).round() / 1e6]
}
