//! Triangles for the basic shapes, with the corners OpenSCAD gives them.

use manifold_rust::linalg::Vec2;
use manifold_rust::polygon::triangulate;

use super::stl::Welder;
use crate::scad::builtins::{cos_deg, sin_deg};
use crate::scad::node::{Frag, TriMesh};

/// Signed: positive counter-clockwise.
pub fn area(p: &[Vec2]) -> f64 {
    p.iter().zip(p.iter().cycle().skip(1)).map(|(a, b)| a.x * b.y - b.x * a.y).sum::<f64>() / 2.0
}

pub fn circle(r: f64, n: usize) -> Vec<Vec2> {
    (0..n)
        .map(|i| {
            let a = 360.0 * i as f64 / n as f64;
            Vec2::new(r * cos_deg(a), r * sin_deg(a))
        })
        .collect()
}

pub fn cube(size: [f64; 3], center: bool) -> TriMesh {
    let lo = if center { size.map(|s| -s / 2.0) } else { [0.0; 3] };
    let hi = if center { size.map(|s| s / 2.0) } else { size };
    let verts =
        (0..8).map(|i| [0, 1, 2].map(|k| if i >> k & 1 == 1 { hi[k] } else { lo[k] })).collect();
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let tris = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
    TriMesh { verts, tris }
}

/// OpenSCAD's sphere: rings half a step off the poles, flat at both ends.
pub fn sphere(r: f64, n: usize) -> TriMesh {
    let rings = n.div_ceil(2);
    let mut m = TriMesh::default();
    for i in (0..rings).rev() {
        let phi = 180.0 * (i as f64 + 0.5) / rings as f64;
        m.verts.extend(circle(r * sin_deg(phi), n).iter().map(|p| [p.x, p.y, r * cos_deg(phi)]));
    }
    stack(&mut m, n, rings);
    m
}

/// Joins `rings` rings of `n` corners, lowest first, and closes both ends.
fn stack(m: &mut TriMesh, n: usize, rings: usize) {
    let at = |ring: usize, k: usize| (ring * n + k % n) as u32;
    for k in 1..n - 1 {
        m.tris.push([at(0, 0), at(0, k + 1), at(0, k)]);
        m.tris.push([at(rings - 1, 0), at(rings - 1, k), at(rings - 1, k + 1)]);
    }
    for ring in 0..rings - 1 {
        for k in 0..n {
            m.tris.push([at(ring, k), at(ring, k + 1), at(ring + 1, k + 1)]);
            m.tris.push([at(ring, k), at(ring + 1, k + 1), at(ring + 1, k)]);
        }
    }
}

pub fn cylinder(h: f64, r1: f64, r2: f64, center: bool, n: usize) -> TriMesh {
    let (z1, z2) = if center { (-h / 2.0, h / 2.0) } else { (0.0, h) };
    let mut m = TriMesh::default();
    let ring = |r: f64, z: f64| circle(r, n).into_iter().map(move |p| [p.x, p.y, z]);
    if r1 > 0.0 && r2 > 0.0 {
        m.verts.extend(ring(r1, z1));
        m.verts.extend(ring(r2, z2));
        stack(&mut m, n, 2);
        return m;
    }
    // A cone: one ring and its tip.
    let up = r1 > 0.0;
    m.verts.extend(ring(if up { r1 } else { r2 }, if up { z1 } else { z2 }));
    m.verts.push([0.0, 0.0, if up { z2 } else { z1 }]);
    let n = n as u32;
    let flip = |t: [u32; 3]| if up { t } else { [t[0], t[2], t[1]] };
    for k in 0..n {
        m.tris.push(flip([k, (k + 1) % n, n]));
        if k > 0 && k < n - 1 {
            m.tris.push(flip([0, k + 1, k]));
        }
    }
    m
}

pub struct Extrusion {
    pub height: f64,
    pub center: bool,
    pub twist: f64,
    pub scale: [f64; 2],
    pub slices: Option<u32>,
    pub frag: Frag,
}

/// How many layers a twisted or scaled extrusion is cut into.
fn slices(polys: &[Vec<Vec2>], e: &Extrusion) -> u32 {
    if let Some(n) = e.slices {
        return n.max(1);
    }
    let f = &e.frag;
    let r = polys.iter().flatten().map(|p| p.x * p.x + p.y * p.y).fold(0.0, f64::max).sqrt();
    let count = |v: f64| v.ceil().clamp(1.0, 100_000.0) as u32;
    if e.twist != 0.0 {
        let twist = e.twist.abs();
        let least = count(twist / 120.0);
        if r < 1e-9 {
            return least;
        }
        if f.n > 0.0 {
            return count(twist / 360.0 * f.n).max(least);
        }
        let rad = twist.to_radians();
        let path = if e.scale[0] == e.scale[1] && e.scale[0] != 1.0 {
            // A corner runs along a piece of a spiral on a cone.
            let s = e.scale[0];
            let end = if s > 1.0 { rad * s / (s - 1.0) } else { rad / (1.0 - s) };
            let a = r / end;
            let len = |t: f64| 0.5 * a * (t * (1.0 + t * t).sqrt() + t.asinh());
            (len(end) - len(end - rad)).hypot(e.height)
        } else {
            (rad * r).hypot(e.height)
        };
        return count(twist / f.fa).min(count(path / f.fs)).max(least);
    }
    if e.scale[0] != e.scale[1] {
        let d = polys
            .iter()
            .flatten()
            .map(|p| (p.x * (1.0 - e.scale[0])).hypot(p.y * (1.0 - e.scale[1])))
            .fold(0.0, f64::max);
        if d < 1e-9 {
            return 1;
        }
        return if f.n > 0.0 { count(f.n.floor()) } else { count(d.hypot(e.height) / f.fs) };
    }
    1
}

/// Outer outlines counter-clockwise, holes clockwise.
pub fn linear_extrude(polys: &[Vec<Vec2>], e: &Extrusion) -> TriMesh {
    let n = slices(polys, e);
    let z0 = if e.center { -e.height / 2.0 } else { 0.0 };
    let place = |p: Vec2, layer: u32| -> [f64; 3] {
        let f = f64::from(layer) / f64::from(n);
        let (s, c) = (sin_deg(-e.twist * f), cos_deg(-e.twist * f));
        let [sx, sy] = e.scale.map(|s| 1.0 - (1.0 - s) * f);
        [(p.x * c - p.y * s) * sx, (p.x * s + p.y * c) * sy, z0 + e.height * f]
    };
    let mut m = Welder::default();
    let flat: Vec<Vec2> = polys.iter().flatten().copied().collect();
    for t in triangulate(&polys.to_vec(), -1.0, true) {
        let [a, b, c] = [t.x, t.y, t.z].map(|i| flat[i as usize]);
        m.triangle([a, c, b].map(|p| place(p, 0)));
        if e.scale[0] > 0.0 && e.scale[1] > 0.0 {
            m.triangle([a, b, c].map(|p| place(p, n)));
        }
    }
    let far = |a: [f64; 3], b: [f64; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>();
    for poly in polys {
        for (i, p) in poly.iter().enumerate() {
            let q = poly[(i + 1) % poly.len()];
            for layer in 0..n {
                let (a, b) = (place(*p, layer), place(q, layer));
                let (c, d) = (place(q, layer + 1), place(*p, layer + 1));
                // The shorter diagonal, as OpenSCAD cuts it.
                if far(a, c) <= far(b, d) * (1.0 + 1e-12) {
                    m.triangle([a, b, c]);
                    m.triangle([a, c, d]);
                } else {
                    m.triangle([a, b, d]);
                    m.triangle([b, c, d]);
                }
            }
        }
    }
    m.0
}

/// Turns outlines about their y axis, which becomes z. The outlines are all
/// on one side of the axis.
pub fn rotate_extrude(polys: &[Vec<Vec2>], angle: f64, frag: &Frag) -> TriMesh {
    let xs = || polys.iter().flatten().map(|p| p.x);
    let (lo, hi) = (xs().fold(0.0, f64::min), xs().fold(0.0, f64::max));
    let full = angle == 360.0;
    let n = ((frag.count(hi - lo) as f64 * angle.abs() / 360.0) as usize).max(1);
    // A full turn needs three steps to enclose anything.
    let n = if full { n.max(3) } else { n };
    let place = |p: Vec2, k: usize| -> [f64; 3] {
        // A full turn starts on the -x axis, as OpenSCAD's always did.
        let a = if full { 180.0 + 360.0 * (k % n) as f64 / n as f64 } else { angle * k as f64 / n as f64 };
        [p.x * cos_deg(a), p.x * sin_deg(a), p.y]
    };
    // Left of the axis or backwards, the triangles face the other way.
    let flip = (lo < 0.0) != (angle < 0.0);
    let mut m = Welder::default();
    let mut add = |t: [[f64; 3]; 3]| m.triangle(if flip { [t[0], t[2], t[1]] } else { t });
    if !full {
        let flat: Vec<Vec2> = polys.iter().flatten().copied().collect();
        for t in triangulate(&polys.to_vec(), -1.0, true) {
            let [a, b, c] = [t.x, t.y, t.z].map(|i| flat[i as usize]);
            add([a, b, c].map(|p| place(p, 0)));
            add([a, c, b].map(|p| place(p, n)));
        }
    }
    for poly in polys {
        for (i, p) in poly.iter().enumerate() {
            let q = poly[(i + 1) % poly.len()];
            for k in 0..n {
                let (a, b) = (place(*p, k), place(*p, k + 1));
                let (c, d) = (place(q, k + 1), place(q, k));
                add([a, b, c]);
                add([a, c, d]);
            }
        }
    }
    m.0
}
