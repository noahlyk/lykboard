//! Exact geometry for connectivity (islands): capsules (a segment with a radius; a circle is a zero-length one) and
//! polygons, with a touch test that is true when the shapes are closer than `eps`.

pub type P = [f64; 2];

/// One conductor shape on one layer.
#[derive(Debug, Clone)]
pub enum Prim {
    Cap { a: P, b: P, r: f64 },
    Poly(Vec<P>),
}

impl Prim {
    pub fn rect(b: [f64; 4]) -> Prim {
        Prim::Poly(vec![[b[0], b[1]], [b[2], b[1]], [b[2], b[3]], [b[0], b[3]]])
    }

    /// `[xmin, ymin, xmax, ymax]`
    pub fn bbox(&self) -> [f64; 4] {
        match self {
            Prim::Cap { a, b, r } => [
                a[0].min(b[0]) - r,
                a[1].min(b[1]) - r,
                a[0].max(b[0]) + r,
                a[1].max(b[1]) + r,
            ],
            Prim::Poly(p) => {
                let mut bb = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
                for q in p {
                    bb[0] = bb[0].min(q[0]);
                    bb[1] = bb[1].min(q[1]);
                    bb[2] = bb[2].max(q[0]);
                    bb[3] = bb[3].max(q[1]);
                }
                bb
            }
        }
    }
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn cross(a: P, b: P) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

/// Distance from point `p` to segment `a`-`b`.
pub fn point_seg_dist(p: P, a: P, b: P) -> f64 {
    let ab = sub(b, a);
    let l2 = dot(ab, ab);
    let t = if l2 > 0.0 {
        (dot(sub(p, a), ab) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let q = [a[0] + t * ab[0], a[1] + t * ab[1]];
    let d = sub(p, q);
    dot(d, d).sqrt()
}

fn segs_intersect(a: P, b: P, c: P, d: P) -> bool {
    let d1 = cross(sub(b, a), sub(c, a));
    let d2 = cross(sub(b, a), sub(d, a));
    let d3 = cross(sub(d, c), sub(a, c));
    let d4 = cross(sub(d, c), sub(b, c));
    d1 * d2 < 0.0 && d3 * d4 < 0.0
}

/// Distance between two segments.
pub fn seg_seg_dist(a: P, b: P, c: P, d: P) -> f64 {
    if segs_intersect(a, b, c, d) {
        return 0.0;
    }
    point_seg_dist(a, c, d)
        .min(point_seg_dist(b, c, d))
        .min(point_seg_dist(c, a, b))
        .min(point_seg_dist(d, a, b))
}

/// Even-odd point in polygon.
pub fn point_in_poly(p: P, poly: &[P]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Distance from `p` to a convex polygon (0 inside or on it; a 1- or 2-point "polygon" is a point or a segment).
pub fn dist_to_convex(p: P, poly: &[P]) -> f64 {
    match poly.len() {
        0 => f64::INFINITY,
        1 => (p[0] - poly[0][0]).hypot(p[1] - poly[0][1]),
        2 => point_seg_dist(p, poly[0], poly[1]),
        _ => {
            let side = |a: P, b: P| cross(sub(b, a), sub(p, a));
            let n = poly.len();
            let (mut pos, mut neg) = (false, false);
            for i in 0..n {
                let c = side(poly[i], poly[(i + 1) % n]);
                pos |= c > 1e-12;
                neg |= c < -1e-12;
            }
            if !(pos && neg) {
                return 0.0;
            }
            edges(poly)
                .map(|(a, b)| point_seg_dist(p, a, b))
                .fold(f64::INFINITY, f64::min)
        }
    }
}

fn edges(poly: &[P]) -> impl Iterator<Item = (P, P)> + '_ {
    let n = poly.len();
    (0..n).map(move |i| (poly[i], poly[(i + 1) % n]))
}

/// True when the point lies in the shape or within `tol` of it.
pub fn contains(prim: &Prim, p: P, tol: f64) -> bool {
    match prim {
        Prim::Cap { a, b, r } => point_seg_dist(p, *a, *b) <= r + tol,
        Prim::Poly(poly) => {
            point_in_poly(p, poly) || edges(poly).any(|(a, b)| point_seg_dist(p, a, b) <= tol)
        }
    }
}

/// True when the two shapes overlap or are closer than `eps`.
pub fn touch(a: &Prim, b: &Prim, eps: f64) -> bool {
    let (ba, bb) = (a.bbox(), b.bbox());
    if ba[0] > bb[2] + eps || bb[0] > ba[2] + eps || ba[1] > bb[3] + eps || bb[1] > ba[3] + eps {
        return false;
    }
    match (a, b) {
        (
            Prim::Cap {
                a: a1,
                b: b1,
                r: r1,
            },
            Prim::Cap {
                a: a2,
                b: b2,
                r: r2,
            },
        ) => seg_seg_dist(*a1, *b1, *a2, *b2) <= r1 + r2 + eps,
        (Prim::Cap { a, b, r }, Prim::Poly(p)) | (Prim::Poly(p), Prim::Cap { a, b, r }) => {
            if point_in_poly(*a, p) || point_in_poly(*b, p) {
                return true;
            }
            edges(p).any(|(c, d)| seg_seg_dist(*a, *b, c, d) <= r + eps)
        }
        (Prim::Poly(p), Prim::Poly(q)) => {
            if p.is_empty() || q.is_empty() {
                return false;
            }
            if point_in_poly(p[0], q) || point_in_poly(q[0], p) {
                return true;
            }
            edges(p).any(|(a, b)| edges(q).any(|(c, d)| seg_seg_dist(a, b, c, d) <= eps))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cap(a: P, b: P, r: f64) -> Prim {
        Prim::Cap { a, b, r }
    }

    #[test]
    fn capsules_touch_and_miss() {
        let t1 = cap([0.0, 0.0], [10.0, 0.0], 0.1);
        assert!(touch(&t1, &cap([10.0, 0.0], [10.0, 5.0], 0.1), 1e-6));
        assert!(touch(&t1, &cap([5.0, 0.15], [5.0, 3.0], 0.1), 1e-6)); // overlapping widths
        assert!(!touch(&t1, &cap([5.0, 0.3], [5.0, 3.0], 0.1), 1e-6)); // 0.1 gap
        assert!(touch(&t1, &cap([5.0, -2.0], [5.0, 2.0], 0.1), 1e-6)); // crossing
    }

    #[test]
    fn capsule_and_polygon() {
        let pad = Prim::rect([0.0, 0.0, 1.0, 1.0]);
        assert!(touch(&pad, &cap([0.5, 0.5], [3.0, 0.5], 0.1), 1e-6)); // starts inside
        assert!(touch(&pad, &cap([1.05, 0.5], [3.0, 0.5], 0.1), 1e-6)); // radius reaches the edge
        assert!(!touch(&pad, &cap([1.2, 0.5], [3.0, 0.5], 0.1), 1e-6));
        let big = Prim::rect([-5.0, -5.0, 5.0, 5.0]);
        assert!(touch(&big, &pad, 1e-6)); // containment without edge contact
    }

    #[test]
    fn distance_to_a_convex_polygon_in_either_winding() {
        let sq = [[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [0.0, 1.0]];
        let rev: Vec<P> = sq.iter().rev().copied().collect();
        for poly in [sq.to_vec(), rev] {
            assert_eq!(dist_to_convex([1.0, 0.5], &poly), 0.0); // inside
            assert_eq!(dist_to_convex([2.0, 1.0], &poly), 0.0); // corner
            assert!((dist_to_convex([3.0, 0.5], &poly) - 1.0).abs() < 1e-12); // beside
            assert!((dist_to_convex([3.0, 2.0], &poly) - 2.0_f64.sqrt()).abs() < 1e-12); // diagonal to a corner
        }
        assert!((dist_to_convex([1.0, 3.0], &[[0.0, 0.0], [2.0, 0.0]]) - 3.0).abs() < 1e-12);
        assert!((dist_to_convex([3.0, 4.0], &[[0.0, 0.0]]) - 5.0).abs() < 1e-12);
        assert!(dist_to_convex([0.0, 0.0], &[]).is_infinite());
    }
}
