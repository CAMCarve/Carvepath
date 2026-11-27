//! Flat-area clearing: where the depth cap stops a V-bit from reaching the
//! edges, a flat end mill pockets the floor and the V-bit traces the floor's
//! edge at the capped depth.

use cavalier_contours::polyline::{seg_arc_radius_and_center, PlineSource, PlineSourceMut, Polyline};
use cavalier_contours::shape_algorithms::{Shape, ShapeOffsetOptions};

use crate::P2;

fn signed_area(l: &[P2]) -> f64 {
    let n = l.len();
    (0..n).map(|i| {
        let (a, b) = (l[i], l[(i + 1) % n]);
        a[0] * b[1] - b[0] * a[1]
    }).sum::<f64>() / 2.0
}

fn pline(l: &[P2], ccw: bool) -> Polyline<f64> {
    let mut pts: Vec<P2> = l.to_vec();
    if (signed_area(&pts) > 0.0) != ccw {
        pts.reverse();
    }
    let mut p = Polyline::new_closed();
    for q in pts {
        p.add(q[0], q[1], 0.0);
    }
    // Repeated and collinear points make the offset's slice stitching trip over
    // zero-length pieces; drop them first.
    p.remove_redundant(1e-7).unwrap_or(p)
}

/// Flatten a closed polyline with arc segments (bulges) to points.
fn flatten_pline<P: PlineSource<Num = f64>>(p: &P, step: f64) -> Vec<P2> {
    let n = p.vertex_count();
    let mut out = Vec::new();
    for i in 0..n {
        let a = p.at(i);
        let b = p.at((i + 1) % n);
        out.push([a.x, a.y]);
        if a.bulge.abs() > 1e-9 {
            // Arc from a to b; included angle = 4 atan(bulge), signed (+ = CCW).
            let theta = 4.0 * a.bulge.atan();
            let (r, c) = seg_arc_radius_and_center(a, b);
            let (cx, cy) = (c.x, c.y);
            let a0 = (a.y - cy).atan2(a.x - cx);
            let segs = ((r * theta.abs()) / step).ceil().max(2.0) as usize;
            for k in 1..segs {
                let t = a0 + theta * k as f64 / segs as f64;
                out.push([cx + r * t.cos(), cy + r * t.sin()]);
            }
        }
    }
    out
}

/// A region as filled loops (outer + holes), offset inward by `d` (negative: outward).
/// Returns the offset loops (outer boundaries and holes alike), flattened.
pub fn inset(outer: &[P2], holes: &[Vec<P2>], d: f64, step: f64) -> Vec<Vec<P2>> {
    let mut plines = vec![pline(outer, true)];
    plines.extend(holes.iter().map(|h| pline(h, false)));
    let shape = Shape::from_plines(plines);
    let off = if d.abs() < 1e-12 { shape } else { shape.parallel_offset(d, &ShapeOffsetOptions::default()) };
    off.ccw_plines
        .iter()
        .chain(off.cw_plines.iter())
        .map(|ip| flatten_pline(&ip.polyline, step))
        .filter(|l| l.len() >= 3)
        .collect()
}

/// Concentric pocketing loops for a flat end mill of radius `r`, starting at
/// `start` inside the region (the floor's edge) and stepping `stepover` inward
/// until nothing is left. Innermost loops come first (cut from the middle out).
pub fn pocket(outer: &[P2], holes: &[Vec<P2>], start: f64, r: f64, stepover: f64, step: f64) -> Vec<Vec<P2>> {
    let mut rings: Vec<Vec<Vec<P2>>> = Vec::new();
    let mut d = start + r;
    for _ in 0..10_000 {
        let loops = inset(outer, holes, d, step);
        if loops.is_empty() {
            break;
        }
        rings.push(loops);
        d += stepover;
    }
    rings.into_iter().rev().flatten().collect()
}
