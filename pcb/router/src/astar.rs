//! A* over the two-layer raster inside a window around the two islands.
//!
//! Costs are integers in tenths of a cell: straight 10, diagonal 14, via `via_cost`, crossing a cell of another net's
//! removable copper `rip_cost` (rip-up mode only).  The heuristic is the exact obstacle-free octile distance to the
//! nearest target cell (a two-pass distance transform over the window), so it is consistent and tight.

use crate::grid::Grid;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

const NONE: u32 = u32::MAX;
pub const STRAIGHT: u32 = 10;
pub const DIAG: u32 = 14;

#[derive(Clone, Debug)]
pub struct AParams {
    /// Cost of a via, in tenths of a cell.
    pub via_cost: u32,
    /// Cost per crossed cell of another net's removable copper (rip-up mode), in tenths of a cell.
    pub rip_cost: u32,
    /// Give up after this many expanded nodes.
    pub expand_cap: u64,
    /// Radius in cells of the free disc a via needs on both layers.
    pub via_disc: i64,
    /// Extra cost per step on layer 1 (B.Cu), in tenths of a cell: 0 = none.  Used to keep a net that must stay off the
    /// layer above the sensor plane (the LED supply and data) on F.Cu where it can.
    pub bcu_extra: u32,
}

/// A route: `(layer, row, column)` cells from a source cell to a target cell.
pub type Path = Vec<(usize, usize, usize)>;

pub struct Found {
    pub path: Path,
    /// Net codes of the removable copper the path crosses (rip-up mode).
    pub crossed: Vec<i32>,
    pub expansions: u64,
}

#[derive(Debug)]
pub struct Failed {
    pub expansions: u64,
}

pub struct Req<'a> {
    pub code: i32,
    /// Cell indices (row * nx + column) of the source island per layer.
    pub src: &'a [Vec<u32>; 2],
    pub dst: &'a [Vec<u32>; 2],
    pub margin_cells: usize,
    pub rip: bool,
    /// Negotiated mode: per layer and cell, how often copper has been ripped up there; it scales `rip_cost`.
    pub hist: Option<&'a [Vec<u16>; 2]>,
}

pub fn route(g: &Grid, p: &AParams, rq: &Req) -> Result<Found, Failed> {
    let nx = g.nx;
    // window: bounding box of both islands plus the margin; everything outside is closed
    let (mut ymin, mut ymax, mut xmin, mut xmax) = (usize::MAX, 0usize, usize::MAX, 0usize);
    let mut any = false;
    for set in [rq.src, rq.dst] {
        for cells in set {
            for &k in cells {
                let (y, x) = (k as usize / nx, k as usize % nx);
                ymin = ymin.min(y);
                ymax = ymax.max(y);
                xmin = xmin.min(x);
                xmax = xmax.max(x);
                any = true;
            }
        }
    }
    if !any
        || rq.dst[0].is_empty() && rq.dst[1].is_empty()
        || rq.src[0].is_empty() && rq.src[1].is_empty()
    {
        return Err(Failed { expansions: 0 });
    }
    let mg = rq.margin_cells;
    let (wy0, wy1) = (ymin.saturating_sub(mg), (ymax + mg).min(g.ny));
    let (wx0, wx1) = (xmin.saturating_sub(mg), (xmax + mg).min(nx));
    let (ww, wh) = (wx1 - wx0, wy1 - wy0);
    let plane = ww * wh;
    let code = rq.code;

    let local = |k: u32| -> Option<usize> {
        let (y, x) = (k as usize / nx, k as usize % nx);
        (y >= wy0 && y < wy1 && x >= wx0 && x < wx1).then(|| (y - wy0) * ww + (x - wx0))
    };

    // target bitmap and distance-to-target heuristic
    let mut tgt = vec![false; 2 * plane];
    let mut h = vec![u32::MAX / 4; plane];
    for l in 0..2 {
        for &k in &rq.dst[l] {
            if let Some(i) = local(k) {
                tgt[l * plane + i] = true;
                h[i] = 0;
            }
        }
    }
    for y in 0..wh {
        for x in 0..ww {
            let i = y * ww + x;
            let mut v = h[i];
            if x > 0 {
                v = v.min(h[i - 1] + STRAIGHT);
            }
            if y > 0 {
                v = v.min(h[i - ww] + STRAIGHT);
                if x > 0 {
                    v = v.min(h[i - ww - 1] + DIAG);
                }
                if x + 1 < ww {
                    v = v.min(h[i - ww + 1] + DIAG);
                }
            }
            h[i] = v;
        }
    }
    for y in (0..wh).rev() {
        for x in (0..ww).rev() {
            let i = y * ww + x;
            let mut v = h[i];
            if x + 1 < ww {
                v = v.min(h[i + 1] + STRAIGHT);
            }
            if y + 1 < wh {
                v = v.min(h[i + ww] + STRAIGHT);
                if x + 1 < ww {
                    v = v.min(h[i + ww + 1] + DIAG);
                }
                if x > 0 {
                    v = v.min(h[i + ww - 1] + DIAG);
                }
            }
            h[i] = v;
        }
    }

    // passability of a window-local cell
    let lay = &g.layers;
    let rip = rq.rip;
    let cell_state = |l: usize, i: usize| -> (bool, bool, u32) {
        // (strict ok, mode ok, extra cost)
        let (ly, lx) = (i / ww, i % ww);
        let k = (wy0 + ly) * nx + wx0 + lx;
        let o = lay[l].owner[k];
        let ro = lay[l].ripown[k];
        let base = o == code || o == 0;
        let strict = base && (ro == 0 || ro == code);
        if rip {
            let h = rq.hist.map_or(0, |h| u32::from(h[l][k]));
            let extra = if ro > 0 && ro != code {
                p.rip_cost * (1 + h)
            } else {
                0
            };
            if ro == -2 && rq.hist.is_some() {
                // negotiated: a cell several nets crowd is dear but open; what covers it is ripped up
                return (strict, base, p.rip_cost * 2 * (1 + h));
            }
            (strict, base && ro != -2, extra)
        } else {
            (strict, strict, 0)
        }
    };
    let strict_at = |l: usize, y: i64, x: i64| -> bool {
        if y < wy0 as i64 || y >= wy1 as i64 || x < wx0 as i64 || x >= wx1 as i64 {
            return false;
        }
        let k = y as usize * nx + x as usize;
        let o = lay[l].owner[k];
        let ro = lay[l].ripown[k];
        (o == code || o == 0) && (ro == 0 || ro == code)
    };
    let rv = p.via_disc;
    let disc: Vec<(i64, i64)> = (-rv..=rv)
        .flat_map(|dy| (-rv..=rv).map(move |dx| (dy, dx)))
        .filter(|&(dy, dx)| dy * dy + dx * dx <= rv * rv)
        .collect();
    let via_ok = |ly: usize, lx: usize| -> bool {
        let (y, x) = ((wy0 + ly) as i64, (wx0 + lx) as i64);
        if !g.no_via.is_empty() && g.no_via[(wy0 + ly) * nx + wx0 + lx] {
            return false;
        }
        for l in 0..2 {
            for &(dy, dx) in &disc {
                if !strict_at(l, y + dy, x + dx) {
                    return false;
                }
            }
        }
        true
    };

    // a via whose disc holds no fixed copper of another net: only free cells and removable copper
    let via_over_removable = |ly: usize, lx: usize| -> bool {
        let (y, x) = ((wy0 + ly) as i64, (wx0 + lx) as i64);
        if !g.no_via.is_empty() && g.no_via[(wy0 + ly) * nx + wx0 + lx] {
            return false;
        }
        disc.iter().all(|&(dy, dx)| {
            let (yy, xx) = (y + dy, x + dx);
            if yy < wy0 as i64 || yy >= wy1 as i64 || xx < wx0 as i64 || xx >= wx1 as i64 {
                return false;
            }
            let k = yy as usize * nx + xx as usize;
            (0..2).all(|l| lay[l].owner[k] == code || lay[l].owner[k] == 0)
        })
    };

    let mut g_cost = vec![0u32; 2 * plane]; // 0 = unseen, otherwise cost + 1
    let mut prev = vec![NONE; 2 * plane];
    let mut heap: BinaryHeap<Reverse<u64>> = BinaryHeap::new();
    for (l, cells) in rq.src.iter().enumerate() {
        for &k in cells {
            if let Some(i) = local(k) {
                let idx = l * plane + i;
                if g_cost[idx] == 0 {
                    g_cost[idx] = 1;
                    heap.push(Reverse((u64::from(h[i]) << 32) | idx as u64));
                }
            }
        }
    }
    let nb: [(i64, i64, u32); 8] = [
        (0, 1, STRAIGHT),
        (0, -1, STRAIGHT),
        (1, 0, STRAIGHT),
        (-1, 0, STRAIGHT),
        (1, 1, DIAG),
        (1, -1, DIAG),
        (-1, 1, DIAG),
        (-1, -1, DIAG),
    ];
    let mut n: u64 = 0;
    while let Some(Reverse(key)) = heap.pop() {
        let idx = (key & 0xffff_ffff) as usize;
        let f = (key >> 32) as u32;
        let (l, i) = (idx / plane, idx % plane);
        let gc = g_cost[idx] - 1;
        if f != gc + h[i] {
            continue; // stale entry
        }
        if tgt[idx] {
            let mut path = vec![(l, wy0 + i / ww, wx0 + i % ww)];
            let mut cur = idx;
            while prev[cur] != NONE {
                cur = prev[cur] as usize;
                let (cl, ci) = (cur / plane, cur % plane);
                path.push((cl, wy0 + ci / ww, wx0 + ci % ww));
            }
            path.reverse();
            let mut crossed: Vec<i32> = Vec::new();
            if rip {
                for &(pl, py, px) in &path {
                    let ro = lay[pl].ripown[py * nx + px];
                    if ro > 0 && ro != code && !crossed.contains(&ro) {
                        crossed.push(ro);
                    }
                }
            }
            return Ok(Found {
                path,
                crossed,
                expansions: n,
            });
        }
        n += 1;
        if n > p.expand_cap {
            return Err(Failed { expansions: n });
        }
        let (iy, ix) = (i / ww, i % ww);
        for &(dy, dx, c) in &nb {
            let (yy, xx) = (iy as i64 + dy, ix as i64 + dx);
            if yy < 0 || yy >= wh as i64 || xx < 0 || xx >= ww as i64 {
                continue;
            }
            let ni = yy as usize * ww + xx as usize;
            let (_, ok, extra) = cell_state(l, ni);
            if !ok {
                continue;
            }
            if dy != 0 && dx != 0 {
                // no diagonal squeeze between two blocked cells
                if !cell_state(l, iy * ww + xx as usize).1
                    || !cell_state(l, yy as usize * ww + ix).1
                {
                    continue;
                }
            }
            let ng = gc + c + extra + if l == 1 { p.bcu_extra } else { 0 };
            let nidx = l * plane + ni;
            if g_cost[nidx] == 0 || ng + 1 < g_cost[nidx] {
                g_cost[nidx] = ng + 1;
                prev[nidx] = idx as u32;
                heap.push(Reverse((u64::from(ng + h[ni]) << 32) | nidx as u64));
            }
        }
        let ol = 1 - l;
        let (_, other_ok, other_extra) = cell_state(ol, i);
        if other_ok {
            // negotiated mode may drop a via onto removable copper (which is then ripped up), at a price
            let mut via_extra = None;
            if via_ok(iy, ix) {
                via_extra = Some(other_extra);
            } else if rip && rq.hist.is_some() && via_over_removable(iy, ix) {
                via_extra = Some(other_extra + p.rip_cost * 6);
            }
            let ng = gc + p.via_cost + via_extra.unwrap_or(0);
            let nidx = ol * plane + i;
            if via_extra.is_some() && (g_cost[nidx] == 0 || ng + 1 < g_cost[nidx]) {
                g_cost[nidx] = ng + 1;
                prev[nidx] = idx as u32;
                heap.push(Reverse((u64::from(ng + h[i]) << 32) | nidx as u64));
            }
        }
    }
    Err(Failed { expansions: n })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Grid;

    fn open_grid() -> Grid {
        let mut g = Grid::new([0.0, 0.0, 20.0, 10.0], 0.1, 0.33);
        let outline = vec![[0.0, 0.0], [20.0, 0.0], [20.0, 10.0], [0.0, 10.0]];
        g.build(&[], &[], &outline, 0.8);
        g
    }

    fn params() -> AParams {
        AParams {
            via_cost: 120,
            bcu_extra: 0,
            rip_cost: 180,
            expand_cap: 1_000_000,
            via_disc: 3,
        }
    }

    fn cells(g: &Grid, l: usize, x: f64, y: f64) -> [Vec<u32>; 2] {
        let mut v: [Vec<u32>; 2] = [vec![], vec![]];
        v[l].push((g.cy(y) as usize * g.nx + g.cx(x) as usize) as u32);
        v
    }

    #[test]
    fn straight_line_on_one_layer() {
        let g = open_grid();
        let (s, d) = (cells(&g, 0, 3.0, 5.0), cells(&g, 0, 9.0, 5.0));
        let r = route(
            &g,
            &params(),
            &Req {
                code: 1,
                src: &s,
                dst: &d,
                margin_cells: 50,
                rip: false,
                hist: None,
            },
        )
        .unwrap();
        assert_eq!(r.path.len(), 61);
        assert!(
            r.path
                .iter()
                .all(|&(l, y, _)| l == 0 && y == g.cy(5.0) as usize)
        );
    }

    #[test]
    fn diagonal_is_used() {
        let g = open_grid();
        let (s, d) = (cells(&g, 0, 3.0, 3.0), cells(&g, 0, 7.0, 7.0));
        let r = route(
            &g,
            &params(),
            &Req {
                code: 1,
                src: &s,
                dst: &d,
                margin_cells: 50,
                rip: false,
                hist: None,
            },
        )
        .unwrap();
        assert_eq!(r.path.len(), 41);
    }

    #[test]
    fn layer_change_needs_a_via_and_costs_it() {
        let g = open_grid();
        let (s, d) = (cells(&g, 0, 3.0, 5.0), cells(&g, 1, 9.0, 5.0));
        let r = route(
            &g,
            &params(),
            &Req {
                code: 1,
                src: &s,
                dst: &d,
                margin_cells: 50,
                rip: false,
                hist: None,
            },
        )
        .unwrap();
        let changes = r.path.windows(2).filter(|w| w[0].0 != w[1].0).count();
        assert_eq!(changes, 1);
    }

    #[test]
    fn blocked_when_window_is_too_small_or_wall() {
        let mut g = open_grid();
        // a wall of another net across both layers
        for l in 0..2 {
            for y in 0..g.ny {
                for x in 95..105 {
                    g.layers[l].owner[y * g.nx + x] = 9;
                }
            }
        }
        let (s, d) = (cells(&g, 0, 3.0, 5.0), cells(&g, 0, 17.0, 5.0));
        assert!(
            route(
                &g,
                &params(),
                &Req {
                    code: 1,
                    src: &s,
                    dst: &d,
                    margin_cells: 50,
                    rip: false,
                    hist: None
                }
            )
            .is_err()
        );
    }

    #[test]
    fn detour_through_gap() {
        let mut g = open_grid();
        for l in 0..2 {
            for y in 0..g.ny {
                if (45..55).contains(&y) {
                    continue; // gap at y = 4.5 .. 5.5 mm
                }
                for x in 95..105 {
                    g.layers[l].owner[y * g.nx + x] = 9;
                }
            }
        }
        let (s, d) = (cells(&g, 0, 3.0, 2.0), cells(&g, 0, 17.0, 2.0));
        let r = route(
            &g,
            &params(),
            &Req {
                code: 1,
                src: &s,
                dst: &d,
                margin_cells: 80,
                rip: false,
                hist: None,
            },
        )
        .unwrap();
        assert!(
            r.path
                .iter()
                .any(|&(_, y, x)| (95..105).contains(&x) && (45..55).contains(&y))
        );
    }

    #[test]
    fn rip_mode_crosses_removable_copper_and_reports_the_net() {
        let mut g = open_grid();
        // removable copper of net 5 forms a wall on both layers
        for l in 0..2 {
            for y in 0..g.ny {
                for x in 99..101 {
                    g.layers[l].ripown[y * g.nx + x] = 5;
                    g.layers[l].rm_copper[y * g.nx + x] = 5;
                }
            }
        }
        let (s, d) = (cells(&g, 0, 3.0, 5.0), cells(&g, 0, 17.0, 5.0));
        assert!(
            route(
                &g,
                &params(),
                &Req {
                    code: 1,
                    src: &s,
                    dst: &d,
                    margin_cells: 50,
                    rip: false,
                    hist: None
                }
            )
            .is_err()
        );
        let r = route(
            &g,
            &params(),
            &Req {
                code: 1,
                src: &s,
                dst: &d,
                margin_cells: 50,
                rip: true,
                hist: None,
            },
        )
        .unwrap();
        assert_eq!(r.crossed, vec![5]);
    }

    #[test]
    fn expand_cap_gives_up() {
        let g = open_grid();
        let (s, d) = (cells(&g, 0, 3.0, 5.0), cells(&g, 0, 17.0, 5.0));
        let mut p = params();
        p.expand_cap = 5;
        assert!(
            route(
                &g,
                &p,
                &Req {
                    code: 1,
                    src: &s,
                    dst: &d,
                    margin_cells: 50,
                    rip: false,
                    hist: None
                }
            )
            .is_err()
        );
    }
}
