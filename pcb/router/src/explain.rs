//! `--explain NET`: why does a net stay open?
//!
//! Text only: the first island pair that cannot be joined, the straight-line
//! length, and for each island a flood fill over the cells it can reach with the normal obstacle rules (both layers,
//! vias where a via fits), with a tally of what blocks the boundary of the flood.

use crate::grid::Win;
use crate::items::Kind;
use crate::router::{Ref, Router};
use std::collections::{HashMap, VecDeque};

type Samples = (usize, Vec<(usize, usize, usize)>);

struct Flood {
    /// Reachable cells that are not the island's own copper.
    reached: usize,
    reaches_other: bool,
    /// (kind, code) -> (count, sample cells `(layer, row, col)`)
    blockers: HashMap<(u8, i32), Samples>,
}

const KIND_FIXED: u8 = 0;
const KIND_REMOVABLE: u8 = 1;
const KIND_SEVERAL: u8 = 2;
const KIND_EDGE: u8 = 3;
const KIND_HOLE_OR_UNNETTED: u8 = 4;
const KIND_PINCH: u8 = 5;
const KIND_KEEPOUT: u8 = 6;

impl Router {
    fn island_bbox(&self, group: &[Ref]) -> [f64; 4] {
        let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for &r in group {
            for (_, p) in self.prims_of(r) {
                let q = p.bbox();
                b = [
                    b[0].min(q[0]),
                    b[1].min(q[1]),
                    b[2].max(q[2]),
                    b[3].max(q[3]),
                ];
            }
        }
        b
    }

    fn island_label(&self, group: &[Ref]) -> String {
        let pads: Vec<String> = group
            .iter()
            .filter_map(|r| {
                if let Ref::Pad(i) = r {
                    Some(self.pads[*i].reference.clone())
                } else {
                    None
                }
            })
            .collect();
        let others = group.len() - pads.len();
        let shown: Vec<&str> = pads.iter().take(6).map(String::as_str).collect();
        format!(
            "{} pad(s) [{}{}] + {} track/via item(s)",
            pads.len(),
            shown.join(" "),
            if pads.len() > 6 { " ..." } else { "" },
            others
        )
    }

    fn passable(&self, code: i32, win: Win, l: usize, y: i64, x: i64) -> bool {
        if y < win[0] as i64 || y >= win[1] as i64 || x < win[2] as i64 || x >= win[3] as i64 {
            return false;
        }
        let k = y as usize * self.g.nx + x as usize;
        let (o, ro) = (self.g.layers[l].owner[k], self.g.layers[l].ripown[k]);
        (o == code || o == 0) && (ro == 0 || ro == code)
    }

    fn blocker_key(&self, code: i32, win: Win, l: usize, y: i64, x: i64) -> Option<(u8, i32)> {
        if y < win[0] as i64 || y >= win[1] as i64 || x < win[2] as i64 || x >= win[3] as i64 {
            return None;
        }
        let k = y as usize * self.g.nx + x as usize;
        let (o, ro) = (self.g.layers[l].owner[k], self.g.layers[l].ripown[k]);
        if o > 0 && o != code {
            Some((KIND_FIXED, o))
        } else if o == -1 {
            if !self.g.inner[k] {
                Some((KIND_EDGE, 0))
            } else if let Some(&id) = self.g.layers[l].keepout.get(k).filter(|&&id| id != 0) {
                Some((KIND_KEEPOUT, i32::from(id) - 1))
            } else if let Some(i) = self.hole_or_pad_index(y as usize, x as usize) {
                Some((KIND_HOLE_OR_UNNETTED, i as i32))
            } else {
                Some((KIND_PINCH, 0))
            }
        } else if ro > 0 && ro != code {
            Some((KIND_REMOVABLE, ro))
        } else if ro == -2 {
            Some((KIND_SEVERAL, 0))
        } else {
            None
        }
    }

    fn flood(&self, code: i32, start: &[Vec<u32>; 2], other: &[Vec<u32>; 2], win: Win) -> Flood {
        let nx = self.g.nx;
        let (wh, ww) = (win[1] - win[0], win[3] - win[2]);
        let idx = |l: usize, y: usize, x: usize| l * wh * ww + (y - win[0]) * ww + (x - win[2]);
        let inside = |y: usize, x: usize| y >= win[0] && y < win[1] && x >= win[2] && x < win[3];
        let mut seen = vec![false; 2 * wh * ww];
        let mut own = vec![false; 2 * wh * ww];
        let mut target = vec![false; 2 * wh * ww];
        let mut q: VecDeque<(usize, usize, usize)> = VecDeque::new();
        for (l, cells) in start.iter().enumerate() {
            for &k in cells {
                let (y, x) = (k as usize / nx, k as usize % nx);
                if inside(y, x) && !seen[idx(l, y, x)] {
                    seen[idx(l, y, x)] = true;
                    own[idx(l, y, x)] = true;
                    q.push_back((l, y, x));
                }
            }
        }
        for (l, cells) in other.iter().enumerate() {
            for &k in cells {
                let (y, x) = (k as usize / nx, k as usize % nx);
                if inside(y, x) {
                    target[idx(l, y, x)] = true;
                }
            }
        }
        let rv = self.ap.via_disc;
        let disc: Vec<(i64, i64)> = (-rv..=rv)
            .flat_map(|dy| (-rv..=rv).map(move |dx| (dy, dx)))
            .filter(|&(dy, dx)| dy * dy + dx * dx <= rv * rv)
            .collect();
        let mut fl = Flood {
            reached: 0,
            reaches_other: false,
            blockers: HashMap::new(),
        };
        while let Some((l, y, x)) = q.pop_front() {
            if !own[idx(l, y, x)] {
                fl.reached += 1;
            }
            if target[idx(l, y, x)] {
                fl.reaches_other = true;
            }
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    if dy == 0 && dx == 0 {
                        continue;
                    }
                    let (yy, xx) = (y as i64 + dy, x as i64 + dx);
                    if !self.passable(code, win, l, yy, xx) {
                        if let Some(key) = self.blocker_key(code, win, l, yy, xx) {
                            let e = fl.blockers.entry(key).or_insert((0, Vec::new()));
                            e.0 += 1;
                            if e.1.len() < 30 && e.0 % 7 == 1 {
                                e.1.push((l, yy as usize, xx as usize));
                            }
                        }
                        continue;
                    }
                    if dy != 0
                        && dx != 0
                        && (!self.passable(code, win, l, y as i64, xx)
                            || !self.passable(code, win, l, yy, x as i64))
                    {
                        continue;
                    }
                    let i = idx(l, yy as usize, xx as usize);
                    if !seen[i] {
                        seen[i] = true;
                        q.push_back((l, yy as usize, xx as usize));
                    }
                }
            }
            let ol = 1 - l;
            let i = idx(ol, y, x);
            if !seen[i] && self.passable(code, win, ol, y as i64, x as i64) {
                let fits = (self.g.no_via.is_empty() || !self.g.no_via[y * nx + x])
                    && (0..2).all(|ll| {
                        disc.iter().all(|&(dy, dx)| {
                            self.passable(code, win, ll, y as i64 + dy, x as i64 + dx)
                        })
                    });
                if fits {
                    seen[i] = true;
                    q.push_back((ol, y, x));
                }
            }
        }
        fl
    }

    /// An owner -1 cell inside the board: next to a drilled hole or an unconnected pad (as opposed to two halos
    /// that pinch a gap shut)?
    fn hole_or_pad_index(&self, y: usize, x: usize) -> Option<usize> {
        let (px, py) = (self.g.px(x), self.g.py(y));
        self.pads.iter().position(|p| {
            if let Some((hx, hy, d)) = p.hole
                && (px - hx).hypot(py - hy) <= d / 2.0 + self.g.hole_margin + 1e-6
            {
                return true;
            }
            p.net == 0
                && px >= p.bbox[0] - self.g.halo
                && px <= p.bbox[2] + self.g.halo
                && py >= p.bbox[1] - self.g.halo
                && py <= p.bbox[3] + self.g.halo
        })
    }

    /// The item of net `code` (pad, track or via) nearest to the point, as text.
    fn nearest_item(&self, code: i32, px: f64, py: f64) -> String {
        let mut best = (f64::MAX, String::from("?"));
        for &i in self.net_pads.get(&code).map_or(&[][..], Vec::as_slice) {
            let p = &self.pads[i];
            let dx = (p.bbox[0] - px).max(px - p.bbox[2]).max(0.0);
            let dy = (p.bbox[1] - py).max(py - p.bbox[3]).max(0.0);
            let d = dx.hypot(dy);
            if d < best.0 {
                best = (d, format!("pad {}", p.reference));
            }
        }
        for &i in self.net_items.get(&code).map_or(&[][..], Vec::as_slice) {
            let it = &self.items[i];
            if !it.alive {
                continue;
            }
            let state = if it.locked { "locked" } else { "unlocked" };
            let (d, label) = match &it.kind {
                Kind::Track { layer, a, b, w } => (
                    crate::geom::point_seg_dist([px, py], *a, *b) - w / 2.0,
                    format!(
                        "{state} track {} ({:.2},{:.2})-({:.2},{:.2})",
                        crate::items::layer_name(*layer),
                        a[0],
                        a[1],
                        b[0],
                        b[1]
                    ),
                ),
                Kind::Via { pos, d, .. } => (
                    (px - pos[0]).hypot(py - pos[1]) - d / 2.0,
                    format!("{state} via ({:.2},{:.2})", pos[0], pos[1]),
                ),
            };
            if d < best.0 {
                best = (d, label);
            }
        }
        best.1
    }

    fn describe_blockers(&self, fl: &Flood) -> Vec<String> {
        let mut rows: Vec<(&(u8, i32), &Samples)> = fl.blockers.iter().collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.1.0));
        let mut out = Vec::new();
        for ((kind, code), (count, samples)) in rows.into_iter().take(6) {
            let what = match *kind {
                KIND_FIXED | KIND_REMOVABLE => {
                    let mut tally: HashMap<String, usize> = HashMap::new();
                    for &(_, y, x) in samples {
                        *tally
                            .entry(self.nearest_item(*code, self.g.px(x), self.g.py(y)))
                            .or_default() += 1;
                    }
                    let mut t: Vec<_> = tally.into_iter().collect();
                    t.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                    let near: Vec<String> = t.into_iter().take(3).map(|(s, _)| s).collect();
                    format!(
                        "{} copper/clearance of net {} (nearest: {})",
                        if *kind == KIND_FIXED {
                            "fixed"
                        } else {
                            "REMOVABLE (unlocked)"
                        },
                        self.name(*code),
                        near.join("; ")
                    )
                }
                KIND_SEVERAL => "removable copper of several nets overlapping".to_string(),
                KIND_EDGE => "board edge band / outside the outline".to_string(),
                KIND_KEEPOUT => {
                    let ko = &self.keepouts[*code as usize];
                    format!(
                        "part keep-out of {} ({}: between and around its pads, closed to nets other than {} - no trespassing, see check_trespass.py)",
                        ko.reference,
                        crate::items::layer_name(ko.layer),
                        ko.nets
                            .iter()
                            .map(|&n| self.name(n))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
                KIND_HOLE_OR_UNNETTED => {
                    let p = &self.pads[*code as usize];
                    match p.hole {
                        Some((_, _, d)) if p.net == 0 => {
                            format!(
                                "hole keep-out of {} (drill {d:.2} mm, no net: closed to every net)",
                                p.reference
                            )
                        }
                        Some((_, _, d)) => format!(
                            "hole keep-out of {} (drill {d:.2} mm, net {}: closed to the other nets)",
                            p.reference,
                            self.name(p.net)
                        ),
                        None => format!("pad {} without a net", p.reference),
                    }
                }
                _ => "two clearance zones of different nets pinching the gap shut".to_string(),
            };
            let at = samples.first().map_or(String::new(), |&(l, y, x)| {
                format!(
                    " e.g. at ({:.2},{:.2}) {}",
                    self.g.px(x),
                    self.g.py(y),
                    crate::items::layer_name(l)
                )
            });
            out.push(format!("      {count:>6} boundary cells: {what}{at}"));
        }
        out
    }

    /// Why the net stays open: text lines.
    pub fn explain(&self, name: &str) -> Vec<String> {
        let mut out = vec![format!("explain {name}")];
        let Some((&code, _)) = self.names.iter().find(|(_, n)| n.as_str() == name) else {
            out.push("  no such net".into());
            return out;
        };
        let gs = self.islands(code);
        if gs.len() <= 1 {
            out.push(format!("  {} island(s): the net is connected", gs.len()));
            return out;
        }
        let cells: Vec<[Vec<u32>; 2]> = gs.iter().map(|g| self.island_cells(g, code)).collect();
        let pairs = self.pairs(&cells);
        out.push(format!(
            "  {} islands; trying the {} nearest pairs",
            gs.len(),
            pairs.len()
        ));
        let mut chosen = None;
        for &(i, j) in &pairs {
            let (found, _) = self.plain_route(code, &cells[i], &cells[j]);
            if found.as_ref().is_none_or(|f| f.path.len() < 2) {
                chosen = Some((i, j, false));
                break;
            }
        }
        let (i, j, none_failed) = chosen.unwrap_or((pairs[0].0, pairs[0].1, true));
        if none_failed {
            out.push("  every tried pair can be routed in this state (the join limit or a zero-length pair stopped the net)".into());
        }
        for margin in self.s.margins {
            let (found, n) = self.search(code, &cells[i], &cells[j], margin, false);
            let verdict = if found.is_some() {
                "a path exists".to_string()
            } else if n > self.s.expand_cap {
                format!("gave up: expansion cap {} reached", self.s.expand_cap)
            } else {
                format!("no path (search space exhausted after {n} expansions)")
            };
            out.push(format!("  A* with a {margin} mm window: {verdict}"));
        }
        let (bi, bj) = (self.island_bbox(&gs[i]), self.island_bbox(&gs[j]));
        let (ci, cj) = (self.centre(&cells[i]), self.centre(&cells[j]));
        let len = (ci.0 - cj.0).hypot(ci.1 - cj.1) * self.s.cell;
        let bb = |b: [f64; 4]| format!("({:.2},{:.2})-({:.2},{:.2}) mm", b[0], b[1], b[2], b[3]);
        out.push(format!(
            "  source island: {}\n    bbox {}",
            self.island_label(&gs[i]),
            bb(bi)
        ));
        out.push(format!(
            "  target island: {}\n    bbox {}",
            self.island_label(&gs[j]),
            bb(bj)
        ));
        out.push(format!(
            "  straight line between the island centres: {len:.2} mm"
        ));
        let mg = (self.s.margins[1] / self.s.cell).round() as usize;
        let nx = self.g.nx;
        let (mut y0, mut y1, mut x0, mut x1) = (usize::MAX, 0, usize::MAX, 0);
        for c in [&cells[i], &cells[j]] {
            for &k in c.iter().flatten() {
                let (y, x) = (k as usize / nx, k as usize % nx);
                y0 = y0.min(y);
                y1 = y1.max(y);
                x0 = x0.min(x);
                x1 = x1.max(x);
            }
        }
        let win: Win = [
            y0.saturating_sub(mg),
            (y1 + mg).min(self.g.ny),
            x0.saturating_sub(mg),
            (x1 + mg).min(nx),
        ];
        for (label, from, to) in [
            ("source", &cells[i], &cells[j]),
            ("target", &cells[j], &cells[i]),
        ] {
            let fl = self.flood(code, from, to, win);
            out.push(format!(
                "  {label}: flood fill (window = islands + {} mm) reaches {} free cells ({:.1} mm2) beyond its own copper; reaches the other island: {}",
                self.s.margins[1],
                fl.reached,
                fl.reached as f64 * self.s.cell * self.s.cell,
                if fl.reaches_other { "yes" } else { "NO" }
            ));
            if !fl.reaches_other && fl.reached < 20_000 {
                out.push(format!(
                    "    -> {label} is WALLED IN: it only reaches a closed pocket of {:.1} mm2",
                    fl.reached as f64 * self.s.cell * self.s.cell
                ));
            }
            out.push("    what blocks the boundary of the flood:".into());
            out.extend(self.describe_blockers(&fl));
        }
        out
    }
}
