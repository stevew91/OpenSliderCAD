//! Writes a mesh as an exact solid of flat faces, in the text form of Open
//! CASCADE's B-rep format ("CASCADE Topology V1"), which MitCad reads.
//!
//! Triangles in one plane become one face, holes included. Shells inside
//! others become cavities.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;

use crate::geom::normal;
use crate::scad::node::TriMesh;

pub(in crate::export) type V3 = [f64; 3];

pub(in crate::export) fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(in crate::export) fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub(in crate::export) fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub(in crate::export) fn len(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// A flat face: its unit normal and its outlines, outer one first,
/// counter-clockwise from outside; holes the other way.
pub(in crate::export) struct Face {
    pub normal: V3,
    pub loops: Vec<Vec<u32>>,
}

pub struct Solid {
    pub text: String,
    pub faces: usize,
    /// Parts of it meet along a mere edge. Open CASCADE can call such a solid
    /// invalid.
    pub touching: bool,
}

/// The solid of a closed mesh.
pub fn write(mesh: &TriMesh) -> Result<Solid, String> {
    let (mesh, solids, touching) = solids(mesh)?;
    let count = solids.iter().flatten().map(Vec::len).sum();
    Ok(Solid { text: Writer::new(&mesh).write(&solids), faces: count, touching })
}

/// A mesh as solids of flat faces, whose corners are numbers of the mesh that
/// is returned. True: parts of it meet along a mere edge.
pub(in crate::export) fn solids(mesh: &TriMesh) -> Result<(TriMesh, Solids, bool), String> {
    let joined = without_short_edges(mesh);
    let (mesh, faces, touching) = match flat_faces(&joined) {
        Ok(f) => (joined, f, false),
        // Joining corners made parts meet that are a hair apart.
        Err(_) => (mesh.clone(), flat_faces(mesh)?, true),
    };
    let solids = arrange(&mesh, faces)?;
    Ok((mesh, solids, touching))
}

/// Joins the ends of edges shorter than 1e-6 mm, which Open CASCADE takes for
/// one point (its tolerance is 1e-7 mm).
fn without_short_edges(mesh: &TriMesh) -> TriMesh {
    let mut same: Vec<u32> = (0..mesh.verts.len() as u32).collect();
    let root = |same: &[u32], mut i: u32| {
        while same[i as usize] != i {
            i = same[i as usize];
        }
        i
    };
    for t in &mesh.tris {
        for k in 0..3 {
            let (a, b) = (root(&same, t[k]), root(&same, t[(k + 1) % 3]));
            if a != b && len(sub(mesh.verts[a as usize], mesh.verts[b as usize])) < 1e-6 {
                same[a.max(b) as usize] = a.min(b);
            }
        }
    }
    let tris = mesh
        .tris
        .iter()
        .map(|t| t.map(|i| root(&same, i)))
        .filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2])
        .collect();
    TriMesh { verts: mesh.verts.clone(), tris }
}

/// How far a corner may lie off its face's plane.
fn tolerance(mesh: &TriMesh) -> f64 {
    let size = mesh.verts.iter().flatten().fold(0.0f64, |m, v| m.max(v.abs()));
    (size * 1e-9).max(1e-7)
}

/// Joins neighbouring triangles in one plane and finds their outlines.
fn flat_faces(mesh: &TriMesh) -> Result<Vec<Face>, String> {
    let at = |i: u32| mesh.verts[i as usize];
    let mut across: HashMap<(u32, u32), u32> = HashMap::with_capacity(mesh.tris.len() * 3);
    for (i, t) in mesh.tris.iter().enumerate() {
        for k in 0..3 {
            if across.insert((t[k], t[(k + 1) % 3]), i as u32).is_some() {
                return Err("the solid touches itself along an edge".into());
            }
        }
    }
    if mesh.tris.iter().any(|t| (0..3).any(|k| !across.contains_key(&(t[(k + 1) % 3], t[k])))) {
        return Err("the solid is not closed".into());
    }
    let area = |t: &[u32; 3]| len(cross(sub(at(t[1]), at(t[0])), sub(at(t[2]), at(t[0]))));
    let mut order: Vec<usize> = (0..mesh.tris.len()).collect();
    let areas: Vec<f64> = mesh.tris.iter().map(area).collect();
    // Large triangles first: their normals are the exact ones.
    order.sort_by(|a, b| areas[*b].total_cmp(&areas[*a]).then(a.cmp(b)));
    let tol = tolerance(mesh);
    let mut face_of = vec![u32::MAX; mesh.tris.len()];
    let mut normals = Vec::new();
    for seed in order {
        if face_of[seed] != u32::MAX {
            continue;
        }
        let id = normals.len() as u32;
        let n = normal(mesh.tris[seed].map(at));
        let origin = at(mesh.tris[seed][0]);
        normals.push(n);
        face_of[seed] = id;
        let mut open = vec![seed];
        while let Some(i) = open.pop() {
            let t = mesh.tris[i];
            for k in 0..3 {
                let j = across[&(t[(k + 1) % 3], t[k])] as usize;
                if face_of[j] != u32::MAX {
                    continue;
                }
                let u = mesh.tris[j];
                let flat = u.iter().all(|v| dot(n, sub(at(*v), origin)).abs() <= tol);
                // A sliver's own normal says nothing; its corners decide.
                let same_way = dot(n, normal(u.map(at))) > 0.999_999 || areas[j] < tol * tol.max(1e-6);
                if flat && same_way {
                    face_of[j] = id;
                    open.push(j);
                }
            }
        }
    }
    // The outlines: edges whose other side is another face.
    let mut next: Vec<BTreeMap<u32, Vec<u32>>> = vec![BTreeMap::new(); normals.len()];
    let mut around: HashMap<u32, HashSet<u32>> = HashMap::new();
    for (i, t) in mesh.tris.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            if face_of[across[&(b, a)] as usize] != face_of[i] {
                next[face_of[i] as usize].entry(a).or_default().push(b);
                around.entry(a).or_default().insert(b);
                around.entry(b).or_default().insert(a);
            }
        }
    }
    // A corner in the middle of a straight edge between the same two faces
    // is no corner.
    let straight = |v: u32| -> bool {
        let Some(n) = around.get(&v).filter(|n| n.len() == 2) else {
            return false;
        };
        let n: Vec<V3> = n.iter().map(|i| sub(at(*i), at(v))).collect();
        let (a, b) = (len(n[0]), len(n[1]));
        dot(n[0], n[1]) < 0.0 && len(cross(n[0], n[1])) <= 1e-10 * a * b
    };
    let mut out = Vec::with_capacity(normals.len());
    for (n, mut edges) in normals.into_iter().zip(next) {
        let mut loops = Vec::new();
        while let Some((&start, _)) = edges.first_key_value() {
            let mut outline = vec![start];
            let mut from = start;
            loop {
                let Some(choices) = edges.get_mut(&from) else {
                    return Err("a face's outline is not closed".into());
                };
                // Where outlines touch at a corner, the sharpest right turn
                // keeps them apart.
                let pick = if choices.len() == 1 || outline.len() < 2 {
                    0
                } else {
                    let came = sub(at(from), at(outline[outline.len() - 2]));
                    let turn = |to: u32| {
                        let go = sub(at(to), at(from));
                        dot(cross(came, go), n).atan2(dot(came, go))
                    };
                    (0..choices.len()).min_by(|a, b| turn(choices[*a]).total_cmp(&turn(choices[*b]))).unwrap_or(0)
                };
                let to = choices.swap_remove(pick);
                if choices.is_empty() {
                    edges.remove(&from);
                }
                if to == start {
                    break;
                }
                outline.push(to);
                from = to;
            }
            // Outlines that pass a corner twice are cut there.
            loops.extend(simple(outline));
        }
        for l in &mut loops {
            l.retain(|v| !straight(*v));
        }
        loops.retain(|l| l.len() > 2);
        out.extend(split_face(mesh, n, loops));
    }
    Ok(out)
}

/// Cuts an outline that visits a corner more than once into simple ones.
fn simple(outline: Vec<u32>) -> Vec<Vec<u32>> {
    let mut out = Vec::new();
    let mut stack: Vec<u32> = Vec::new();
    for v in outline {
        if let Some(i) = stack.iter().position(|w| *w == v) {
            out.push(stack.split_off(i));
        }
        stack.push(v);
    }
    out.push(stack);
    out
}

/// One face per outer outline, each with the holes inside it.
fn split_face(mesh: &TriMesh, n: V3, loops: Vec<Vec<u32>>) -> Vec<Face> {
    // Flat coordinates in the plane.
    let axis = if n[0].abs() < 0.6 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let u = cross(axis, n);
    let u = u.map(|c| c / len(u));
    let v = cross(n, u);
    let flat = |l: &[u32]| -> Vec<[f64; 2]> {
        l.iter().map(|i| mesh.verts[*i as usize]).map(|p| [dot(p, u), dot(p, v)]).collect()
    };
    let area = |p: &[[f64; 2]]| {
        p.iter().zip(p.iter().cycle().skip(1)).map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f64>()
    };
    let (outer, holes): (Vec<_>, Vec<_>) =
        loops.into_iter().map(|l| (flat(&l), l)).partition(|(p, _)| area(p) > 0.0);
    let mut faces: Vec<(Vec<[f64; 2]>, f64, Face)> = outer
        .into_iter()
        .map(|(p, l)| {
            let a = area(&p);
            (p, a, Face { normal: n, loops: vec![l] })
        })
        .collect();
    for (p, hole) in holes {
        // The middle of the hole's edges is off its corners, which may touch
        // the outline.
        let inside = |poly: &[[f64; 2]]| {
            let hits = p
                .iter()
                .zip(p.iter().cycle().skip(1))
                .filter(|(a, b)| contains(poly, [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]))
                .count();
            hits * 2 > p.len()
        };
        let best = faces
            .iter()
            .enumerate()
            .filter(|(_, (poly, ..))| inside(poly))
            .min_by(|a, b| a.1.1.total_cmp(&b.1.1))
            .map(|(i, _)| i);
        if let Some(i) = best.or(if faces.len() == 1 { Some(0) } else { None }) {
            faces[i].2.loops.push(hole);
        }
    }
    faces.into_iter().map(|(_, _, f)| f).collect()
}

fn contains(poly: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut inside = false;
    for (a, b) in poly.iter().zip(poly.iter().cycle().skip(1)) {
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
    }
    inside
}

/// Solids, each a list of shells: the outer one, then its cavities.
pub(in crate::export) type Solids = Vec<Vec<Vec<Face>>>;

/// Groups faces into shells and shells into solids.
fn arrange(mesh: &TriMesh, faces: Vec<Face>) -> Result<Solids, String> {
    // Shells: triangles joined over their edges.
    let mut root: Vec<u32> = (0..mesh.verts.len() as u32).collect();
    fn find(root: &mut [u32], mut i: u32) -> u32 {
        while root[i as usize] != i {
            root[i as usize] = root[root[i as usize] as usize];
            i = root[i as usize];
        }
        i
    }
    for t in &mesh.tris {
        let a = find(&mut root, t[0]);
        for v in &t[1..] {
            let b = find(&mut root, *v);
            root[b as usize] = a;
        }
    }
    let mut shells: BTreeMap<u32, (Vec<[u32; 3]>, Vec<Face>)> = BTreeMap::new();
    for t in &mesh.tris {
        shells.entry(find(&mut root, t[0])).or_default().0.push(*t);
    }
    for f in faces {
        let id = find(&mut root, f.loops[0][0]);
        shells.entry(id).or_default().1.push(f);
    }
    let at = |i: u32| mesh.verts[i as usize];
    let volume = |tris: &[[u32; 3]]| tris.iter().map(|t| dot(at(t[0]), cross(at(t[1]), at(t[2])))).sum::<f64>() / 6.0;
    // How often a shell winds around a point: 1 inside, 0 outside.
    let winding = |tris: &[[u32; 3]], p: V3| {
        tris.iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| sub(at(i), p));
                let (la, lb, lc) = (len(a), len(b), len(c));
                let d = la * lb * lc + dot(a, b) * lc + dot(b, c) * la + dot(c, a) * lb;
                2.0 * dot(a, cross(b, c)).atan2(d)
            })
            .sum::<f64>()
            / (4.0 * std::f64::consts::PI)
    };
    let (outer, cavities): (Vec<_>, Vec<_>) = shells
        .into_values()
        .filter(|(_, f)| !f.is_empty())
        .map(|(tris, f)| (volume(&tris), tris, f))
        .partition(|(v, ..)| *v > 0.0);
    #[allow(clippy::type_complexity)] // volume, triangles, shells
    let mut out: Vec<(f64, Vec<[u32; 3]>, Vec<Vec<Face>>)> =
        outer.into_iter().map(|(v, tris, f)| (v, tris, vec![f])).collect();
    for (_, tris, f) in cavities {
        let p = at(tris[0][0]);
        let home = out
            .iter()
            .enumerate()
            .filter(|(_, (_, t, _))| winding(t, p) > 0.5)
            .min_by(|a, b| a.1.0.total_cmp(&b.1.0))
            .map(|(i, _)| i);
        match home {
            Some(i) => out[i].2.push(f),
            None => return Err("a cavity lies outside the solid".into()),
        }
    }
    if out.is_empty() {
        return Err("the solid has no volume".into());
    }
    Ok(out.into_iter().map(|(_, _, shells)| shells).collect())
}

struct Writer<'a> {
    mesh: &'a TriMesh,
    curves: Vec<String>,
    surfaces: Vec<String>,
    /// Each with the numbers of its parts, which are counted from the end of
    /// the file and so only known once all are written.
    shapes: Vec<(String, Vec<(char, usize)>)>,
    vertices: HashMap<u32, usize>,
    edges: HashMap<(u32, u32), usize>,
}

fn line(v: &[f64]) -> String {
    v.iter().fold(String::new(), |mut s, v| {
        // {:?} writes 1e-17, where {} writes a row of zeros that Open
        // CASCADE cannot read.
        let _ = write!(s, "{:?} ", v + 0.0);
        s
    })
}

impl<'a> Writer<'a> {
    fn new(mesh: &'a TriMesh) -> Self {
        Writer {
            mesh,
            curves: Vec::new(),
            surfaces: Vec::new(),
            shapes: Vec::new(),
            vertices: HashMap::new(),
            edges: HashMap::new(),
        }
    }

    fn add(&mut self, text: String, parts: Vec<(char, usize)>) -> usize {
        self.shapes.push((text, parts));
        self.shapes.len()
    }

    fn vertex(&mut self, v: u32) -> usize {
        if let Some(n) = self.vertices.get(&v) {
            return *n;
        }
        let tol = tolerance(self.mesh) * 2.0;
        let n = self.add(format!("Ve\n{tol:?}\n{}\n0 0\n\n0101101\n", line(&self.mesh.verts[v as usize])), Vec::new());
        self.vertices.insert(v, n);
        n
    }

    fn edge(&mut self, a: u32, b: u32) -> (char, usize) {
        let key = (a.min(b), a.max(b));
        let sign = if a == key.0 { '+' } else { '-' };
        if let Some(n) = self.edges.get(&key) {
            return (sign, *n);
        }
        let (p, q) = (self.mesh.verts[key.0 as usize], self.mesh.verts[key.1 as usize]);
        let d = sub(q, p);
        let l = len(d);
        let d = d.map(|c| c / l);
        self.curves.push(format!("1 {}\n", line(&[p[0], p[1], p[2], d[0], d[1], d[2]])));
        let tol = tolerance(self.mesh) * 1.5;
        let ends = vec![('+', self.vertex(key.0)), ('-', self.vertex(key.1))];
        let n = self.add(format!("Ed\n {tol:?} 1 1 0\n1  {} 0 0 {l:?}\n0\n\n0101000\n", self.curves.len()), ends);
        self.edges.insert(key, n);
        (sign, n)
    }

    fn face(&mut self, f: &Face) -> usize {
        let l = &f.loops[0];
        let o = self.mesh.verts[l[0] as usize];
        let n = f.normal;
        let x = sub(self.mesh.verts[l[1] as usize], o);
        let along = dot(x, n);
        let x: V3 = [0, 1, 2].map(|i| x[i] - along * n[i]);
        let x = x.map(|c| c / len(x));
        let y = cross(n, x);
        self.surfaces.push(format!(
            "1 {}\n",
            line(&[o[0], o[1], o[2], n[0], n[1], n[2], x[0], x[1], x[2], y[0], y[1], y[2]])
        ));
        let surface = self.surfaces.len();
        let mut wires = Vec::new();
        for l in &f.loops {
            let edges = (0..l.len()).map(|i| self.edge(l[i], l[(i + 1) % l.len()])).collect();
            wires.push(('+', self.add("Wi\n\n0101100\n".into(), edges)));
        }
        self.add(format!("Fa\n0  {:?} {surface} 0\n\n0101000\n", tolerance(self.mesh)), wires)
    }

    fn write(mut self, solids: &Solids) -> String {
        let mut made = Vec::new();
        for shells in solids {
            let mut parts = Vec::new();
            for faces in shells {
                let faces = faces.iter().map(|f| ('+', self.face(f))).collect();
                parts.push(('+', self.add("Sh\n\n0101100\n".into(), faces)));
            }
            made.push(('+', self.add("So\n\n1100000\n".into(), parts)));
        }
        if made.len() > 1 {
            self.add("Co\n\n1100000\n".into(), made);
        }
        let total = self.shapes.len();
        let mut out = String::from("\nCASCADE Topology V1, (c) Matra-Datavision\nLocations 0\nCurve2ds 0\n");
        let _ = writeln!(out, "Curves {}", self.curves.len());
        self.curves.iter().for_each(|c| out.push_str(c));
        let _ = writeln!(out, "Polygon3D 0\nPolygonOnTriangulations 0\nSurfaces {}", self.surfaces.len());
        self.surfaces.iter().for_each(|c| out.push_str(c));
        let _ = writeln!(out, "Triangulations 0\n\nTShapes {total}");
        for (text, parts) in &self.shapes {
            out.push_str(text);
            for (sign, n) in parts {
                let _ = write!(out, "{sign}{} 0 ", total + 1 - n);
            }
            out.push_str("*\n");
        }
        out.push_str("\n+1 0 \n");
        out
    }
}
