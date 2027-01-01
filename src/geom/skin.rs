//! The model's surfaces as a person sees them, which one a ray meets, and
//! which of them are somewhere else in another version of the model.

use std::collections::{HashMap, HashSet};

use super::{Model, Role, normal};

type V3 = [f64; 3];

/// Neighbours that meet at a smaller angle can be one round surface.
const SMOOTH: f64 = 0.94; // cosine of 20 degrees
/// Pieces of one round surface are about equally wide. A flat side that runs
/// into a rounding is much wider than the rounding's pieces.
const ALIKE: f64 = 2.5;

#[derive(Debug, Default)]
pub struct Skin {
    tris: Vec<[V3; 3]>,
    normals: Vec<V3>,
    /// The surface of each triangle.
    of: Vec<u32>,
    count: u32,
    /// The length across.
    size: f64,
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn len(a: V3) -> f64 {
    dot(a, a).sqrt()
}
fn area(t: &[V3; 3]) -> f64 {
    len(cross(sub(t[1], t[0]), sub(t[2], t[0]))) / 2.0
}

/// Things that belong together.
struct Sets(Vec<usize>);

impl Sets {
    fn find(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }
    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a.max(b)] = a.min(b);
    }
}

impl Skin {
    /// Without `%` parts, which are not part of the design.
    pub fn of(model: &Model) -> Skin {
        let mut out = Skin::default();
        for part in &model.parts {
            if part.role == Role::Background || part.color.is_some_and(|c| c[3] <= 0.0) {
                continue;
            }
            let m = &part.mesh;
            let tris: Vec<[V3; 3]> = m.tris.iter().map(|t| t.map(|i| m.verts[i as usize])).collect();
            let normals: Vec<V3> = tris.iter().map(|t| normal(*t)).collect();
            let mut pairs = Vec::new();
            let mut open: HashMap<(u32, u32), usize> = HashMap::with_capacity(tris.len() * 2);
            for (f, t) in m.tris.iter().enumerate() {
                for k in 0..3 {
                    let (a, b) = (t[k], t[(k + 1) % 3]);
                    if let Some(g) = open.remove(&(b, a)) {
                        pairs.push((f, g, sub(m.verts[a as usize], m.verts[b as usize])));
                    } else {
                        open.insert((a, b), f);
                    }
                }
            }
            // First what is flat, then what is round.
            let mut sets = Sets((0..tris.len()).collect());
            for (f, g, _) in &pairs {
                if dot(normals[*f], normals[*g]) > 1.0 - 1e-9 {
                    sets.join(*f, *g);
                }
            }
            let mut corners: HashMap<usize, Vec<V3>> = HashMap::new();
            for (f, t) in tris.iter().enumerate() {
                corners.entry(sets.find(f)).or_default().extend(t);
            }
            // How far a flat piece goes back from an edge.
            let depth = |piece: usize, f: usize, edge: V3| {
                let back = cross(normals[f], edge);
                let all = &corners[&piece];
                let (mut lo, mut hi) = (f64::MAX, f64::MIN);
                for v in all.iter().step_by(all.len().div_ceil(96)) {
                    let d = dot(*v, back);
                    (lo, hi) = (lo.min(d), hi.max(d));
                }
                hi - lo
            };
            let mut round = Vec::new();
            for (f, g, edge) in pairs {
                let along = dot(normals[f], normals[g]);
                let (a, b) = (sets.find(f), sets.find(g));
                if a != b && along > SMOOTH {
                    let (a, b) = (depth(a, f, edge), depth(b, g, edge));
                    if a.max(b) < a.min(b) * ALIKE {
                        round.push((f, g));
                    }
                }
            }
            round.into_iter().for_each(|(f, g)| sets.join(f, g));
            let mut names: HashMap<usize, u32> = HashMap::new();
            for f in 0..tris.len() {
                let count = &mut out.count;
                out.of.push(*names.entry(sets.find(f)).or_insert_with(|| {
                    *count += 1;
                    *count - 1
                }));
            }
            out.tris.extend(tris);
            out.normals.extend(normals);
        }
        let end = |pick: fn(f64, f64) -> f64| {
            out.tris.iter().flatten().copied().reduce(|a, b| [0, 1, 2].map(|i| pick(a[i], b[i]))).unwrap_or_default()
        };
        out.size = len(sub(end(f64::max), end(f64::min)));
        out
    }

    pub fn surfaces(&self) -> u32 {
        self.count
    }

    pub fn triangles(&self) -> usize {
        self.tris.len()
    }

    /// The corners and the normal of every triangle of some surfaces.
    pub fn parts<'a>(&'a self, surfaces: &'a [u32]) -> impl Iterator<Item = (&'a [V3; 3], V3)> {
        let wanted: HashSet<u32> = surfaces.iter().copied().collect();
        (0..self.tris.len()).filter(move |f| wanted.contains(&self.of[*f])).map(|f| (&self.tris[f], self.normals[f]))
    }

    /// The first surface that a ray meets.
    pub fn pick(&self, from: V3, along: V3) -> Option<u32> {
        let mut best = (f64::INFINITY, None);
        for (f, [a, b, c]) in self.tris.iter().enumerate() {
            let (u, v) = (sub(*b, *a), sub(*c, *a));
            let p = cross(along, v);
            let det = dot(u, p);
            if det.abs() < 1e-300 {
                continue;
            }
            let s = sub(from, *a);
            let x = dot(s, p) / det;
            if !(0.0..=1.0).contains(&x) {
                continue;
            }
            let q = cross(s, u);
            let y = dot(along, q) / det;
            let t = dot(v, q) / det;
            if y >= 0.0 && x + y <= 1.0 && t > 0.0 && t < best.0 {
                best = (t, Some(self.of[f]));
            }
        }
        best.1
    }

    /// Too thin for its normal to mean much.
    fn sliver(&self, f: usize, size: f64) -> bool {
        let [a, b, c] = self.tris[f];
        let longest = len(sub(b, a)).max(len(sub(c, b))).max(len(sub(a, c)));
        2.0 * area(&self.tris[f]) <= longest * size * 2e-5
    }

    /// The surfaces that are elsewhere in the other versions: a parameter's
    /// next lower and next higher value.
    ///
    /// A surface has moved when a flat piece of it lies in a plane where the
    /// other version has nothing. One that slides within its own plane, like
    /// the top of a post that moves sideways, has moved when none of its
    /// corners stays and it uncovers something each time. So a plate that
    /// gets wider moves its end, not its top. And a surface has moved when
    /// nothing at all is left in its place.
    pub fn moved(&self, others: &[Skin]) -> Vec<u32> {
        let n = self.count as usize;
        let size = self.size.max(1e-3);
        let tolerance = (size * 1e-6).max(1e-7);
        let mut other_plane = vec![false; n];
        let mut slides = vec![!others.is_empty(); n];
        let mut of: Vec<Vec<usize>> = vec![Vec::new(); n];
        for (f, s) in self.of.iter().enumerate() {
            of[*s as usize].push(f);
        }
        for o in others {
            let index = Index::new(o, size, tolerance);
            for (s, tris) in of.iter().enumerate() {
                if other_plane[s] {
                    continue;
                }
                other_plane[s] =
                    tris.iter().any(|f| !self.sliver(*f, size) && !index.has_plane(&self.tris[*f], self.normals[*f]));
                if other_plane[s] {
                    continue;
                }
                if tris.iter().any(|f| self.tris[*f].iter().any(|v| index.has_corner(*v))) {
                    slides[s] = false;
                    continue;
                }
                // Points just inside its corners, and in the middle.
                let step = (tris.len() * 4).div_ceil(80) | 1;
                let points = tris.iter().flat_map(|f| {
                    let t = &self.tris[*f];
                    let mid = [0, 1, 2].map(|i| (t[0][i] + t[1][i] + t[2][i]) / 3.0);
                    let inside = move |v: V3| {
                        let d = sub(mid, v);
                        let k = (size * 2e-5 / len(d).max(1e-300)).min(1.0);
                        (*f, [0, 1, 2].map(|i| v[i] + k * d[i]))
                    };
                    [t[0], t[1], t[2], mid].map(inside)
                });
                let (mut kept, mut lost) = (false, false);
                for (f, p) in points.step_by(step) {
                    if index.covers(p, self.normals[f]) { kept = true } else { lost = true }
                    if kept && lost {
                        break;
                    }
                }
                other_plane[s] = !kept;
                slides[s] &= lost;
            }
        }
        (0..self.count).filter(|s| other_plane[*s as usize] || slides[*s as usize]).collect()
    }
}

/// A version of the model, for looking things up.
struct Index<'a> {
    skin: &'a Skin,
    /// By direction, and then by distance from the origin.
    planes: HashMap<[i32; 3], Vec<(f64, u32)>>,
    corners: HashSet<[i64; 3]>,
    window: f64,
    tolerance: f64,
}

/// The cells of a grid that a value near a border can fall into.
fn cells(v: V3, cell: f64, slack: f64) -> impl Iterator<Item = [i64; 3]> {
    let pick = move |i: usize, up: bool| ((v[i] + if up { slack } else { -slack }) / cell).floor() as i64;
    (0..8).filter_map(move |k| {
        let c = [0, 1, 2].map(|i| pick(i, k >> i & 1 == 1));
        // Each cell once.
        (0..3).all(|i| k >> i & 1 == 0 || pick(i, false) != pick(i, true)).then_some(c)
    })
}

const TURN: f64 = 0.01;

impl<'a> Index<'a> {
    fn new(skin: &'a Skin, size: f64, tolerance: f64) -> Self {
        let mut planes: HashMap<[i32; 3], Vec<(f64, u32)>> = HashMap::new();
        for (f, n) in skin.normals.iter().enumerate() {
            if !skin.sliver(f, size) {
                let key = n.map(|c| (c / TURN).floor() as i32);
                planes.entry(key).or_default().push((dot(*n, skin.tris[f][0]), f as u32));
            }
        }
        planes.values_mut().for_each(|l| l.sort_by(|a, b| a.0.total_cmp(&b.0)));
        let corners = skin.tris.iter().flatten().map(|v| v.map(|c| (c / (4.0 * tolerance)).floor() as i64)).collect();
        Index { skin, planes, corners, window: size * 1e-3, tolerance }
    }

    /// Triangles in about the plane through `p`.
    fn near(&self, p: V3, n: V3) -> impl Iterator<Item = usize> {
        let d = dot(n, p);
        cells(n, TURN, 1e-4).filter_map(|c| self.planes.get(&c.map(|v| v as i32))).flat_map(move |l| {
            let from = l.partition_point(|x| x.0 < d - self.window);
            l[from..].iter().take_while(move |x| x.0 <= d + self.window).map(|x| x.1 as usize)
        })
    }

    fn has_plane(&self, t: &[V3; 3], n: V3) -> bool {
        self.near(t[0], n).any(|f| {
            let (m, o) = (self.skin.normals[f], self.skin.tris[f][0]);
            dot(m, n) > 0.999 && t.iter().all(|v| dot(sub(*v, o), m).abs() <= self.tolerance)
        })
    }

    fn has_corner(&self, v: V3) -> bool {
        cells(v, 4.0 * self.tolerance, self.tolerance).any(|c| self.corners.contains(&c))
    }

    fn covers(&self, p: V3, n: V3) -> bool {
        self.near(p, n).any(|f| {
            let (t, m) = (&self.skin.tris[f], self.skin.normals[f]);
            dot(sub(p, t[0]), m).abs() <= self.tolerance
                && (0..3).all(|k| {
                    let e = sub(t[(k + 1) % 3], t[k]);
                    dot(cross(e, sub(p, t[k])), m) >= -self.tolerance * len(e)
                })
        })
    }
}
