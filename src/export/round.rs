//! Finds the round walls in a solid of flat faces: rings of at least 24
//! four-sided strips between two circles. They were cylinders and cones in
//! the script.

use std::collections::HashMap;

use super::mitcad::brep::{Face, V3, cross, dot, len, sub};
use crate::scad::node::TriMesh;

/// Fewer strips are taken for corners that are meant.
const STRIPS: usize = 24;

/// A circle that stands for a ring of short edges.
#[derive(Debug, Clone)]
pub struct Ring {
    pub center: V3,
    pub radius: f64,
    /// The ring's corners go counter-clockwise around it.
    pub axis: V3,
    /// The corner where the circle starts and ends.
    pub seam: u32,
}

/// A cylinder or a cone between two rings.
#[derive(Debug, Clone)]
pub struct Wall {
    pub low: usize,
    pub high: usize,
    /// From the low ring to the high one.
    pub axis: V3,
    /// Its outside is away from the axis; else it is the wall of a hole.
    pub outward: bool,
    pub strips: Vec<usize>,
}

/// What one shell has.
#[derive(Debug, Default)]
pub struct Rounds {
    pub rings: Vec<Ring>,
    pub walls: Vec<Wall>,
    /// The ring that stands for an outline: face and number of the outline.
    pub outlines: HashMap<(usize, usize), usize>,
}

struct Found {
    strips: Vec<usize>,
    /// Corner by corner above each other.
    ends: [Vec<u32>; 2],
    circles: [(V3, f64); 2],
    axis: V3,
    outward: bool,
}

/// The circle through three points.
fn circle(a: V3, b: V3, c: V3) -> Option<(V3, f64)> {
    let (u, v) = (sub(b, a), sub(c, a));
    let n = cross(u, v);
    let d = 2.0 * dot(n, n);
    if d < 1e-24 {
        return None;
    }
    let (uu, vv) = (dot(u, u), dot(v, v));
    let w = cross([0, 1, 2].map(|i| uu * v[i] - vv * u[i]), n);
    let r = w.map(|x| x / d);
    Some(([0, 1, 2].map(|i| a[i] + r[i]), len(r)))
}

fn close(a: f64, size: f64) -> bool {
    a.abs() <= 1e-6 * size.max(1.0)
}

impl Found {
    /// Checks that the strips make a cylinder or a cone.
    fn new(mesh: &TriMesh, faces: &[Face], strips: Vec<usize>, ends: [Vec<u32>; 2]) -> Option<Found> {
        let at = |i: u32| mesh.verts[i as usize];
        let n = strips.len();
        let mut circles = [([0.0; 3], 0.0); 2];
        for (c, ring) in circles.iter_mut().zip(&ends) {
            *c = circle(at(ring[0]), at(ring[n / 3]), at(ring[2 * n / 3]))?;
        }
        let up = sub(circles[1].0, circles[0].0);
        let h = len(up);
        if h < 1e-5 || circles.iter().any(|c| c.1 < 1e-5) {
            return None;
        }
        let axis = up.map(|c| c / h);
        for ((c, r), ring) in circles.iter().zip(&ends) {
            for (i, v) in ring.iter().enumerate() {
                let d = sub(at(*v), *c);
                let step = len(sub(at(ring[(i + 1) % n]), at(*v)));
                if !close(len(d) - r, *r) || !close(dot(d, axis), *r) || step > 0.3 * r {
                    return None;
                }
            }
        }
        // Each side runs straight along the wall, not around it.
        for (a, b) in ends[0].iter().zip(&ends[1]) {
            let (d, e) = (sub(at(*a), circles[0].0), sub(at(*b), circles[1].0));
            if !close(len(cross(d, e)) / circles[0].1.max(circles[1].1), circles[0].1.max(circles[1].1)) || dot(d, e) <= 0.0 {
                return None;
            }
        }
        let outward = dot(faces[strips[0]].normal, sub(at(ends[0][0]), circles[0].0)) > 0.0;
        Some(Found { strips, ends, circles, axis, outward })
    }
}

/// Ring by ring of strips, starting from every four-sided face.
fn search(mesh: &TriMesh, faces: &[Face]) -> Vec<Found> {
    let quad = |f: usize| (faces[f].loops.len() == 1 && faces[f].loops[0].len() == 4).then(|| &faces[f].loops[0]);
    let mut across: HashMap<(u32, u32), (usize, usize)> = HashMap::new();
    for f in 0..faces.len() {
        if let Some(l) = quad(f) {
            across.extend((0..4).map(|i| ((l[i], l[(i + 1) % 4]), (f, i))));
        }
    }
    let mut used = vec![false; faces.len()];
    let mut out = Vec::new();
    for start in 0..faces.len() {
        for k in 0..2 {
            if used[start] || quad(start).is_none() {
                continue;
            }
            let (mut f, mut i) = (start, k);
            let mut strips = Vec::new();
            let mut ends = [Vec::new(), Vec::new()];
            let closed = loop {
                let Some(l) = quad(f).filter(|_| !used[f]) else { break false };
                strips.push(f);
                ends[0].push(l[i]);
                ends[1].push(l[(i + 1) % 4]);
                // The far side, seen from the next strip.
                let Some(&(g, j)) = across.get(&(l[(i + 3) % 4], l[(i + 2) % 4])) else { break false };
                (f, i) = (g, j);
                if f == start {
                    break i == k;
                }
                if strips.len() > faces.len() {
                    break false;
                }
            };
            if closed
                && strips.len() >= STRIPS
                && let Some(w) = Found::new(mesh, faces, strips, ends)
            {
                w.strips.iter().for_each(|s| used[*s] = true);
                out.push(w);
            }
        }
    }
    out
}

/// Whether a circle in a face stays clear of the face's other outlines.
fn clear(mesh: &TriMesh, face: &Face, skip: usize, c: V3, r: f64, circles: &HashMap<usize, (V3, f64)>) -> bool {
    let at = |i: u32| mesh.verts[i as usize];
    let hole = skip != 0;
    face.loops.iter().enumerate().filter(|(l, _)| *l != skip).all(|(l, outline)| {
        if let Some((d, s)) = circles.get(&l) {
            let apart = len(sub(c, *d));
            return if !hole { apart + s < r - 1e-6 } else if l == 0 { apart + r < s - 1e-6 } else { apart > r + s + 1e-6 };
        }
        if !hole {
            return outline.iter().all(|v| len(sub(at(*v), c)) < r - 1e-6);
        }
        outline.iter().zip(outline.iter().cycle().skip(1)).all(|(a, b)| {
            let (a, d) = (at(*a), sub(at(*b), at(*a)));
            let t = (dot(sub(c, a), d) / dot(d, d)).clamp(0.0, 1.0);
            len(sub(c, [0, 1, 2].map(|i| a[i] + t * d[i]))) > r + 1e-6
        })
    })
}

/// The round walls of a shell.
pub fn find(mesh: &TriMesh, faces: &[Face]) -> Rounds {
    let mut found = search(mesh, faces);
    if found.is_empty() {
        return Rounds::default();
    }
    let mut side: HashMap<(u32, u32), (usize, usize)> = HashMap::new();
    for (f, face) in faces.iter().enumerate() {
        for (l, o) in face.loops.iter().enumerate() {
            side.extend((0..o.len()).map(|i| ((o[i], o[(i + 1) % o.len()]), (f, l))));
        }
    }
    let key = |ring: &[u32]| ring.iter().copied().min().unwrap_or(0);
    // Both ends of a wall must be a whole outline of a flat face or the end
    // of another wall. Dropping one can spoil its neighbours, so again until
    // all are well.
    loop {
        let mut wall_of: HashMap<usize, usize> = HashMap::new();
        found.iter().enumerate().for_each(|(w, x)| wall_of.extend(x.strips.iter().map(|s| (*s, w))));
        let mut outlines: HashMap<(usize, usize), (usize, usize)> = HashMap::new();
        let mut bad = vec![false; found.len()];
        for (w, x) in found.iter().enumerate() {
            for (e, ring) in x.ends.iter().enumerate() {
                let n = ring.len();
                let other = |i: usize| {
                    let (a, b) = (ring[i], ring[(i + 1) % n]);
                    // The strip has one direction, its neighbour the other.
                    [side.get(&(a, b)), side.get(&(b, a))].into_iter().flatten().find(|(f, _)| !x.strips.contains(f))
                };
                let Some(first) = other(0) else {
                    bad[w] = true;
                    continue;
                };
                let good = match wall_of.get(&first.0) {
                    None => faces[first.0].loops[first.1].len() == n && (0..n).all(|i| other(i) == Some(first)),
                    Some(v) => found[*v].ends.iter().any(|r| r.len() == n && key(r) == key(ring)) && *v != w,
                };
                if !good {
                    bad[w] = true;
                } else if !wall_of.contains_key(&first.0) {
                    outlines.insert(*first, (w, e));
                }
            }
        }
        // A circle is a little larger than the outline it stands for.
        let mut in_face: HashMap<usize, HashMap<usize, (V3, f64)>> = HashMap::new();
        for ((f, l), (w, e)) in &outlines {
            in_face.entry(*f).or_default().insert(*l, found[*w].circles[*e]);
        }
        for ((f, l), (w, e)) in &outlines {
            let (c, r) = found[*w].circles[*e];
            if !clear(mesh, &faces[*f], *l, c, r, &in_face[f]) {
                bad[*w] = true;
            }
        }
        // Rings that two walls share need one seam for both.
        let mut rings: Vec<Ring> = Vec::new();
        let mut by_key: HashMap<u32, usize> = HashMap::new();
        let mut walls: Vec<Option<(usize, usize)>> = vec![None; found.len()];
        for start in 0..found.len() {
            let mut open = vec![start];
            while let Some(w) = open.pop() {
                if walls[w].is_some() || bad[w] {
                    continue;
                }
                let x = &found[w];
                let known = [0, 1].map(|e| {
                    let r = *by_key.get(&key(&x.ends[e]))?;
                    x.ends[e].iter().position(|v| *v == rings[r].seam)
                });
                let i = known[0].or(known[1]).unwrap_or(0);
                if known.iter().flatten().any(|k| *k != i) {
                    bad[w] = true;
                    continue;
                }
                let ids = [0, 1].map(|e| {
                    *by_key.entry(key(&x.ends[e])).or_insert_with(|| {
                        let (center, radius) = x.circles[e];
                        rings.push(Ring { center, radius, axis: x.axis, seam: x.ends[e][i] });
                        rings.len() - 1
                    })
                });
                walls[w] = Some((ids[0], ids[1]));
                // Neighbours next, so that their seams follow this one.
                open.extend((0..found.len()).filter(|v| {
                    walls[*v].is_none() && found[*v].ends.iter().any(|r| x.ends.iter().any(|s| key(r) == key(s)))
                }));
            }
        }
        if bad.iter().any(|b| *b) {
            let mut keep = bad.iter().map(|b| !b);
            found.retain(|_| keep.next().unwrap_or(false));
            if found.is_empty() {
                return Rounds::default();
            }
            continue;
        }
        let outlines = outlines
            .into_iter()
            .filter_map(|(k, (w, e))| walls[w].map(|(low, high)| (k, if e == 0 { low } else { high })))
            .collect();
        let walls = found
            .into_iter()
            .zip(walls)
            .filter_map(|(x, ids)| {
                let (low, high) = ids?;
                Some(Wall { low, high, axis: x.axis, outward: x.outward, strips: x.strips })
            })
            .collect();
        return Rounds { rings, walls, outlines };
    }
}
