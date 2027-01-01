//! Turns an evaluated design into meshes.
//!
//! This is the only place that knows the boolean library (`manifold-rust`),
//! so that it can be replaced.

pub mod drawing;
pub mod skin;
pub mod stl;
pub mod tess;
pub mod text;

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

pub use manifold_rust::cancel::CancelToken;
use manifold_rust::cross_section::CrossSection;
use manifold_rust::linalg::{Mat3x4, Vec2, Vec3};
pub use manifold_rust::manifold::Manifold;
use manifold_rust::types::{Error, MeshGL64, OpType};

use crate::scad::node::*;
use crate::scad::{ErrorKind, Level, Message, ScadError};
use stl::Welder;

pub type Color = [f32; 4];

/// A solid of the design with the colour the script gives it.
#[derive(Clone)]
struct Part {
    solid: Manifold,
    color: Option<Color>,
}

#[derive(Clone)]
enum Shape {
    Empty,
    Flat(CrossSection),
    /// Their union is the shape. They are kept apart until a union is
    /// needed: the preview draws them as they are, which is much faster.
    Solid(Vec<Part>),
}

impl Shape {
    fn is_empty(&self) -> bool {
        match self {
            Shape::Empty => true,
            Shape::Flat(c) => c.is_empty(),
            Shape::Solid(p) => p.is_empty(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Normal,
    /// Marked with `#`: also part of the design.
    Highlight,
    /// Marked with `%`: only drawn.
    Background,
}

#[derive(Debug, Clone)]
pub struct MeshPart {
    pub mesh: TriMesh,
    pub color: Option<Color>,
    pub role: Role,
}

/// What the viewport draws.
#[derive(Debug, Clone, Default)]
pub struct Model {
    pub parts: Vec<MeshPart>,
    /// The design is 2D; it is drawn 1 mm thick and cannot be exported as a
    /// solid.
    pub flat: bool,
    /// Lowest and highest corner of the design, without `%` parts.
    pub bounds: Option<([f64; 3], [f64; 3])>,
}

impl Model {
    pub fn triangles(&self) -> usize {
        self.parts.iter().map(|p| p.mesh.tris.len()).sum()
    }
}

/// Builds geometry and remembers the parts it built, so that moving one
/// slider only rebuilds what depends on it.
#[derive(Default)]
pub struct Builder {
    cache: HashMap<u64, (Shape, u64)>,
    run: u64,
    cancel: Option<CancelToken>,
    pub messages: Vec<Message>,
}

/// Results unused for this many runs are forgotten.
const KEEP_RUNS: u64 = 12;

type R<T> = Result<T, ScadError>;

/// A node with the hash of everything in it.
struct Hashed<'a> {
    node: &'a Node,
    hash: u64,
    children: Vec<Hashed<'a>>,
}

impl<'a> Hashed<'a> {
    fn new(node: &'a Node) -> Self {
        let children: Vec<_> = node.children.iter().map(Hashed::new).collect();
        let mut h = DefaultHasher::new();
        hash_kind(&node.kind, &mut h);
        node.modifiers.background.hash(&mut h);
        children.len().hash(&mut h);
        children.iter().for_each(|c| c.hash.hash(&mut h));
        Hashed { node, hash: h.finish(), children }
    }
    /// The children that count: `%` ones do not.
    fn operands(&self) -> impl Iterator<Item = &Hashed<'a>> {
        self.children.iter().filter(|c| !c.node.modifiers.background)
    }
}

fn hash_kind(k: &Kind, h: &mut DefaultHasher) {
    fn f(h: &mut DefaultHasher, v: impl IntoIterator<Item = f64>) {
        v.into_iter().for_each(|v| v.to_bits().hash(h));
    }
    let frag = |h: &mut DefaultHasher, g: &Frag| f(h, [g.n, g.fa, g.fs]);
    std::mem::discriminant(k).hash(h);
    match k {
        Kind::Group | Kind::Union | Kind::Difference | Kind::Intersection | Kind::Hull | Kind::Minkowski => {}
        Kind::Cube { size, center } => {
            f(h, size.iter().map(|n| n.v));
            center.hash(h);
        }
        Kind::Sphere { r, frag: g } => {
            f(h, [r.v]);
            frag(h, g);
        }
        Kind::Cylinder { h: height, r1, r2, center, frag: g } => {
            f(h, [height.v, r1.v, r2.v]);
            center.hash(h);
            frag(h, g);
        }
        Kind::Polyhedron { points, faces } => {
            f(h, points.iter().flatten().copied());
            faces.hash(h);
        }
        Kind::Mesh(m) => {
            f(h, m.verts.iter().flatten().copied());
            m.tris.hash(h);
        }
        Kind::Square { size, center } => {
            f(h, *size);
            center.hash(h);
        }
        Kind::Circle { r, frag: g } => {
            f(h, [*r]);
            frag(h, g);
        }
        Kind::Polygon { points, paths } => {
            f(h, points.iter().flatten().copied());
            paths.hash(h);
        }
        Kind::Text(t) => {
            (&t.text, &t.font, &t.halign, &t.valign, &t.direction, &t.language, &t.script).hash(h);
            f(h, [t.size, t.spacing]);
            frag(h, &t.frag);
        }
        Kind::Translate(v) | Kind::Rotate(v) | Kind::Scale(v) => f(h, v.iter().map(|n| n.v)),
        Kind::Matrix(m) => f(h, m.iter().flatten().copied()),
        Kind::Color(c) => f(h, c.iter().map(|v| f64::from(*v))),
        Kind::Resize { size, auto } => {
            f(h, *size);
            auto.hash(h);
        }
        Kind::LinearExtrude { height, center, twist, scale, slices, frag: g } => {
            f(h, [*height, *twist, scale[0], scale[1]]);
            (center, slices).hash(h);
            frag(h, g);
        }
        Kind::RotateExtrude { angle, frag: g } => {
            f(h, [*angle]);
            frag(h, g);
        }
        Kind::Offset { delta, join, frag: g } => {
            f(h, [*delta]);
            (*join as u8).hash(h);
            frag(h, g);
        }
        Kind::Projection { cut } => cut.hash(h),
    }
}

/// The unit normal of a triangle, zero when it has no area.
pub fn normal(p: [[f64; 3]; 3]) -> [f64; 3] {
    let d = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let (u, v) = (d(p[1], p[0]), d(p[2], p[0]));
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let len = n.iter().map(|c| c * c).sum::<f64>().sqrt();
    if len > 0.0 { n.map(|c| c / len) } else { [0.0; 3] }
}

fn mesh_gl(m: &TriMesh) -> MeshGL64 {
    MeshGL64 {
        num_prop: 3,
        vert_properties: m.verts.iter().flatten().copied().collect(),
        tri_verts: m.tris.iter().flatten().map(|i| u64::from(*i)).collect(),
        ..Default::default()
    }
}

/// The triangles of a solid.
pub fn mesh_of(m: &Manifold) -> TriMesh {
    let g = m.get_mesh_gl64(-1);
    let n = g.num_prop as usize;
    // Corners the library keeps apart for their properties are one place.
    let mut same: Vec<u32> = (0..g.num_vert() as u32).collect();
    for (from, to) in g.merge_from_vert.iter().zip(&g.merge_to_vert) {
        same[*from as usize] = *to as u32;
    }
    TriMesh {
        verts: g.vert_properties.chunks_exact(n).map(|v| [v[0], v[1], v[2]]).collect(),
        tris: g.tri_verts.as_chunks::<3>().0.iter().map(|t| t.map(|i| same[i as usize])).collect(),
    }
}

fn mat(m: &Affine) -> Mat3x4 {
    let col = |j: usize| Vec3::new(m[0][j], m[1][j], m[2][j]);
    Mat3x4::from_cols(col(0), col(1), col(2), col(3))
}

fn transform(shape: Shape, m: &Affine) -> Shape {
    match shape {
        Shape::Empty => Shape::Empty,
        Shape::Flat(c) => {
            // 2D shapes take the xy part of a transform.
            let mut polys = c.to_polygons();
            for p in polys.iter_mut().flatten() {
                *p = Vec2::new(m[0][0] * p.x + m[0][1] * p.y + m[0][3], m[1][0] * p.x + m[1][1] * p.y + m[1][3]);
            }
            if m[0][0] * m[1][1] - m[0][1] * m[1][0] < 0.0 {
                polys.iter_mut().for_each(|p| p.reverse());
            }
            Shape::Flat(CrossSection::new(polys))
        }
        Shape::Solid(mut parts) => {
            for p in &mut parts {
                p.solid = p.solid.transform(&mat(m));
            }
            parts.retain(|p| !p.solid.is_empty());
            Shape::Solid(parts)
        }
    }
}

fn apart(a: &Manifold, b: &Manifold) -> bool {
    let (a, b) = (a.bounding_box(), b.bounding_box());
    let gap = 1e-6;
    a.max.x + gap < b.min.x
        || b.max.x + gap < a.min.x
        || a.max.y + gap < b.min.y
        || b.max.y + gap < a.min.y
        || a.max.z + gap < b.min.z
        || b.max.z + gap < a.min.z
}

/// Whether every corner lies on the inner side of every face.
fn is_convex(m: &TriMesh) -> bool {
    if m.tris.len() > 600 {
        return false;
    }
    m.tris.iter().all(|t| {
        let p = t.map(|i| m.verts[i as usize]);
        let n = normal(p);
        let d = |q: &[f64; 3]| (0..3).map(|i| n[i] * (q[i] - p[0][i])).sum::<f64>();
        m.verts.iter().all(|q| d(q) < 1e-7)
    })
}

impl Builder {
    /// Everything built so far stays; `cancel` stops the next build.
    pub fn set_cancel(&mut self, cancel: Option<CancelToken>) {
        self.cancel = cancel;
    }

    /// The meshes to draw.
    pub fn model(&mut self, root: &Node) -> R<Model> {
        self.start();
        let root = root.marked_root().unwrap_or(root);
        let hashed = Hashed::new(root);
        let shape = self.eval(&hashed)?;
        let mut model = Model { flat: matches!(shape, Shape::Flat(_)), ..Default::default() };
        self.draw(shape, Role::Normal, &mut model.parts)?;
        for v in model.parts.iter().flat_map(|p| &p.mesh.verts) {
            let (lo, hi) = model.bounds.get_or_insert((*v, *v));
            for i in 0..3 {
                lo[i] = lo[i].min(v[i]);
                hi[i] = hi[i].max(v[i]);
            }
        }
        if model.flat
            && let Some((lo, hi)) = &mut model.bounds
        {
            (lo[2], hi[2]) = (0.0, 0.0);
        }
        self.marked(&hashed, &IDENTITY, &mut model.parts)?;
        self.finish();
        Ok(model)
    }

    /// The whole design as one solid.
    pub fn solid(&mut self, root: &Node) -> R<Manifold> {
        self.start();
        let hashed = Hashed::new(root.marked_root().unwrap_or(root));
        let r = match self.eval(&hashed)? {
            Shape::Solid(parts) if !parts.is_empty() => self.union(parts, root.line),
            Shape::Flat(c) if !c.is_empty() => {
                fail(root.line, "the design is flat (2D): give it a height with linear_extrude() first".into())
            }
            _ => fail(root.line, "the design is empty".into()),
        };
        self.finish();
        r
    }

    fn start(&mut self) {
        self.run += 1;
        self.messages.clear();
    }

    fn finish(&mut self) {
        let run = self.run;
        self.cache.retain(|_, (_, used)| *used + KEEP_RUNS > run);
    }

    fn warn(&mut self, line: u32, text: String) {
        let m = Message { level: Level::Warning, text, line, file: None };
        if !self.messages.contains(&m) {
            self.messages.push(m);
        }
    }

    fn check(&self) -> R<()> {
        if self.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            return Err(ScadError { kind: ErrorKind::Cancelled, text: "cancelled".into(), line: 0, file: None });
        }
        Ok(())
    }

    fn draw(&mut self, shape: Shape, role: Role, out: &mut Vec<MeshPart>) -> R<()> {
        match shape {
            Shape::Empty => {}
            Shape::Flat(c) => {
                let e = tess::Extrusion {
                    height: 1.0,
                    center: true,
                    twist: 0.0,
                    scale: [1.0; 2],
                    slices: None,
                    frag: Frag::default(),
                };
                let mesh = tess::linear_extrude(&c.to_polygons(), &e);
                if !mesh.tris.is_empty() {
                    out.push(MeshPart { mesh, color: None, role });
                }
            }
            Shape::Solid(parts) => {
                for p in parts {
                    out.push(MeshPart { mesh: mesh_of(&p.solid), color: p.color, role });
                }
            }
        }
        Ok(())
    }

    /// The parts marked with `#` and `%`, where they stand.
    fn marked(&mut self, h: &Hashed<'_>, at: &Affine, out: &mut Vec<MeshPart>) -> R<()> {
        let m = h.node.modifiers;
        if m.highlight || m.background {
            let shape = self.eval(h)?;
            let role = if m.background { Role::Background } else { Role::Highlight };
            self.draw(transform(shape, at), role, out)?;
            if m.background {
                return Ok(());
            }
        }
        let inner = h.node.matrix().map_or(*at, |m| compose(at, &m));
        h.children.iter().try_for_each(|c| self.marked(c, &inner, out))
    }

    fn eval(&mut self, h: &Hashed<'_>) -> R<Shape> {
        self.check()?;
        if let Some((s, used)) = self.cache.get_mut(&h.hash) {
            *used = self.run;
            return Ok(s.clone());
        }
        let s = self.build(h)?;
        let s = if s.is_empty() { Shape::Empty } else { s };
        self.cache.insert(h.hash, (s.clone(), self.run));
        Ok(s)
    }

    /// The operands' shapes. The first that is not empty decides whether
    /// the rest must be 2D or 3D.
    fn operands(&mut self, h: &Hashed<'_>) -> R<Vec<Shape>> {
        let mut flat = None;
        let mut out = Vec::new();
        for c in h.operands() {
            let s = self.eval(c)?;
            let this = match &s {
                Shape::Empty => None,
                Shape::Flat(_) => Some(true),
                Shape::Solid(_) => Some(false),
            };
            if this.is_some() && flat.is_some() && this != flat {
                self.warn(c.node.line, "2D and 3D objects cannot be combined; this one is left out".into());
                continue;
            }
            flat = flat.or(this);
            out.push(s);
        }
        Ok(out)
    }

    /// All operands together.
    fn group(&mut self, h: &Hashed<'_>) -> R<Shape> {
        let shapes = self.operands(h)?;
        Ok(join(shapes))
    }

    fn manifold(&mut self, m: &TriMesh, line: u32, what: &str) -> R<Shape> {
        if m.tris.is_empty() {
            return Ok(Shape::Empty);
        }
        let gl = mesh_gl(m);
        let mut solid = Manifold::from_mesh_gl64(&gl);
        if solid.status() == Error::NotManifold {
            solid = Manifold::from_mesh_gl64_robust(&gl);
        }
        match solid.status() {
            Error::NoError => {}
            Error::NotManifold | Error::NotClosed => {
                return fail(line, format!("{what} is not a closed solid: it has gaps or faces that point the wrong way"));
            }
            e => return fail(line, format!("{what} cannot be used: {}", e.to_str())),
        }
        if solid.volume() < 0.0 {
            self.warn(line, format!("{what} is inside out; its faces are turned around"));
            let turned = TriMesh { verts: m.verts.clone(), tris: m.tris.iter().map(|t| [t[0], t[2], t[1]]).collect() };
            return self.manifold(&turned, line, what);
        }
        Ok(Shape::Solid(vec![Part { solid, color: None }]))
    }

    fn boolean(&mut self, a: &Manifold, b: &Manifold, op: OpType, line: u32) -> R<Manifold> {
        self.check()?;
        let r = a.boolean_with_token(b, op, self.cancel.as_ref());
        match r.status() {
            Error::NoError => Ok(r),
            Error::Cancelled => {
                self.check()?;
                fail(line, "cancelled".into())
            }
            e => fail(line, format!("this combination of solids failed: {}", e.to_str())),
        }
    }

    /// One solid from parts that may overlap.
    fn union(&mut self, parts: Vec<Part>, line: u32) -> R<Manifold> {
        let mut solids: Vec<Manifold> = parts.into_iter().map(|p| p.solid).collect();
        while solids.len() > 1 {
            // Parts that lie apart need no boolean, only to be put together.
            let mut sets: Vec<Vec<Manifold>> = Vec::new();
            for s in solids {
                match sets.iter_mut().take(64).find(|set| set.iter().all(|o| apart(o, &s))) {
                    Some(set) => set.push(s),
                    None => sets.push(vec![s]),
                }
            }
            solids = sets.into_iter().map(|s| if s.len() == 1 { s[0].clone() } else { Manifold::compose(&s) }).collect();
            if solids.len() == 1 {
                break;
            }
            let mut next = Vec::with_capacity(solids.len().div_ceil(2));
            for pair in solids.chunks(2) {
                next.push(match pair {
                    [a, b] => self.boolean(a, b, OpType::Add, line)?,
                    _ => pair[0].clone(),
                });
            }
            solids = next;
        }
        Ok(solids.pop().unwrap_or_else(Manifold::empty))
    }

    fn build(&mut self, h: &Hashed<'_>) -> R<Shape> {
        let line = h.node.line;
        let good = |v: &[f64]| v.iter().all(|v| *v > 0.0 && v.is_finite());
        Ok(match &h.node.kind {
            Kind::Group | Kind::Union => self.group(h)?,
            Kind::Color(c) => {
                let mut s = self.group(h)?;
                if let Shape::Solid(parts) = &mut s {
                    parts.iter_mut().for_each(|p| p.color = Some(*c));
                }
                s
            }
            Kind::Translate(_) | Kind::Rotate(_) | Kind::Scale(_) | Kind::Matrix(_) => {
                let s = self.group(h)?;
                match h.node.matrix() {
                    Some(m) if m.iter().flatten().all(|v| v.is_finite()) => transform(s, &m),
                    _ => {
                        self.warn(line, "a transform with a value that is no number is left out".into());
                        s
                    }
                }
            }
            Kind::Difference => {
                let mut shapes = self.operands(h)?.into_iter();
                let first = shapes.next().unwrap_or(Shape::Empty);
                let rest = join(shapes.collect());
                match (first, rest) {
                    (Shape::Flat(a), Shape::Flat(b)) => Shape::Flat(a.difference(&b)),
                    (Shape::Solid(a), Shape::Solid(b)) => {
                        let mut out = Vec::new();
                        for part in a {
                            // Only the cutters that reach this part.
                            let near: Vec<Part> = b.iter().filter(|c| !apart(&part.solid, &c.solid)).cloned().collect();
                            if near.is_empty() {
                                out.push(part);
                                continue;
                            }
                            let cutter = self.union(near, line)?;
                            let solid = self.boolean(&part.solid, &cutter, OpType::Subtract, line)?;
                            if !solid.is_empty() {
                                out.push(Part { solid, color: part.color });
                            }
                        }
                        Shape::Solid(out)
                    }
                    (first, _) => first,
                }
            }
            Kind::Intersection => {
                let mut shapes = self.operands(h)?.into_iter();
                let mut all = shapes.next().unwrap_or(Shape::Empty);
                for s in shapes {
                    all = match (all, s) {
                        (Shape::Flat(a), Shape::Flat(b)) => Shape::Flat(a.intersection(&b)),
                        (Shape::Solid(a), Shape::Solid(b)) => {
                            let b = self.union(b, line)?;
                            let mut out = Vec::new();
                            for part in a {
                                if apart(&part.solid, &b) {
                                    continue;
                                }
                                let solid = self.boolean(&part.solid, &b, OpType::Intersect, line)?;
                                if !solid.is_empty() {
                                    out.push(Part { solid, color: part.color });
                                }
                            }
                            Shape::Solid(out)
                        }
                        _ => Shape::Empty,
                    };
                }
                all
            }
            Kind::Hull => match self.group(h)? {
                Shape::Empty => Shape::Empty,
                Shape::Flat(c) => {
                    let points: Vec<Vec2> = c.to_polygons().into_iter().flatten().collect();
                    Shape::Flat(CrossSection::hull_points(&points))
                }
                Shape::Solid(parts) => {
                    let color = parts.first().and_then(|p| p.color);
                    let points: Vec<Vec3> = parts
                        .iter()
                        .flat_map(|p| mesh_of(&p.solid).verts)
                        .map(|v| Vec3::new(v[0], v[1], v[2]))
                        .collect();
                    Shape::Solid(vec![Part { solid: Manifold::hull(&points), color }])
                }
            },
            Kind::Minkowski => {
                let shapes = self.operands(h)?;
                if shapes.iter().any(Shape::is_empty) {
                    return Ok(Shape::Empty);
                }
                let mut shapes = shapes.into_iter();
                let mut sum = shapes.next().unwrap_or(Shape::Empty);
                for s in shapes {
                    sum = match (sum, s) {
                        (Shape::Flat(a), Shape::Flat(b)) => {
                            Shape::Flat(flat_minkowski(&a, &b))
                        }
                        (Shape::Solid(a), Shape::Solid(b)) => {
                            let color = a.first().and_then(|p| p.color);
                            let (a, b) = (self.union(a, line)?, self.union(b, line)?);
                            Shape::Solid(vec![Part { solid: self.minkowski(&a, &b, line)?, color }])
                        }
                        _ => Shape::Empty,
                    };
                }
                sum
            }
            Kind::Cube { size, center } => {
                let size = [size[0].v, size[1].v, size[2].v];
                if !good(&size) {
                    self.warn(line, "a cube() without a size above zero is left out".into());
                    return Ok(Shape::Empty);
                }
                self.manifold(&tess::cube(size, *center), line, "cube()")?
            }
            Kind::Sphere { r, frag } => {
                if !good(&[r.v]) {
                    self.warn(line, "a sphere() without a radius above zero is left out".into());
                    return Ok(Shape::Empty);
                }
                self.manifold(&tess::sphere(r.v, frag.count(r.v)), line, "sphere()")?
            }
            Kind::Cylinder { h: height, r1, r2, center, frag } => {
                if !good(&[height.v, r1.v.max(r2.v)]) || r1.v < 0.0 || r2.v < 0.0 {
                    self.warn(line, "a cylinder() without a height and radius above zero is left out".into());
                    return Ok(Shape::Empty);
                }
                let n = frag.count(r1.v.max(r2.v));
                self.manifold(&tess::cylinder(height.v, r1.v, r2.v, *center, n), line, "cylinder()")?
            }
            Kind::Polyhedron { points, faces } => {
                let mesh = polyhedron(points, faces);
                self.manifold(&mesh, line, "polyhedron()")?
            }
            Kind::Mesh(m) => self.manifold(m, line, "the imported file")?,
            Kind::Square { size, center } => {
                if !good(size) {
                    return Ok(Shape::Empty);
                }
                Shape::Flat(CrossSection::square_vec2(Vec2::new(size[0], size[1]), *center))
            }
            Kind::Circle { r, frag } => {
                if !good(&[*r]) {
                    return Ok(Shape::Empty);
                }
                Shape::Flat(CrossSection::new(vec![tess::circle(*r, frag.count(*r))]))
            }
            Kind::Polygon { points, paths } => {
                // Outlines inside one another take turns: solid, hole, solid.
                let mut all = CrossSection::default();
                for path in paths.iter().filter(|p| p.len() > 2) {
                    let p = path.iter().map(|i| points[*i as usize]).map(|[x, y]| Vec2::new(x, y)).collect();
                    let one = CrossSection::from_polygon_with_fill_rule(p, 0);
                    all = if all.is_empty() { one } else { all.union(&one).difference(&all.intersection(&one)) };
                }
                Shape::Flat(all)
            }
            Kind::Text(t) => {
                let (c, warning) = text::outline(t);
                if let Some(w) = warning {
                    self.warn(line, w);
                }
                Shape::Flat(c)
            }
            Kind::Resize { size, auto } => {
                let s = self.group(h)?;
                let Some((lo, hi)) = bounds(&s) else {
                    return Ok(s);
                };
                let now = [0, 1, 2].map(|i| hi[i] - lo[i]);
                let largest = (0..3).max_by(|a, b| size[*a].total_cmp(&size[*b])).unwrap_or(0);
                let follow = if now[largest] > 0.0 && size[largest] > 0.0 { size[largest] / now[largest] } else { 1.0 };
                let mut m = IDENTITY;
                for i in 0..3 {
                    m[i][i] = if size[i] > 0.0 && now[i] > 0.0 {
                        size[i] / now[i]
                    } else if auto[i] {
                        follow
                    } else {
                        1.0
                    };
                }
                transform(s, &m)
            }
            Kind::Offset { delta, join, frag } => match self.group(h)? {
                Shape::Flat(c) => {
                    let (kind, n) = match join {
                        Join::Round => (1, frag.count(delta.abs()) as i32),
                        Join::Miter => (2, 0),
                        Join::Chamfer => (0, 0),
                    };
                    // Round corners come with pairs of points 1e-8 apart.
                    Shape::Flat(c.offset_with_params(*delta, kind, 1e6, n).simplify(1e-6))
                }
                Shape::Solid(_) => {
                    self.warn(line, "offset() works on 2D objects only".into());
                    Shape::Empty
                }
                Shape::Empty => Shape::Empty,
            },
            Kind::LinearExtrude { height, center, twist, scale, slices, frag } => {
                let Some(polys) = self.outlines(h)? else {
                    return Ok(Shape::Empty);
                };
                if !good(&[*height]) {
                    return Ok(Shape::Empty);
                }
                let e = tess::Extrusion {
                    height: *height,
                    center: *center,
                    twist: *twist,
                    scale: *scale,
                    slices: *slices,
                    frag: *frag,
                };
                self.manifold(&tess::linear_extrude(&polys, &e), line, "linear_extrude()")?
            }
            Kind::RotateExtrude { angle, frag } => {
                let Some(polys) = self.outlines(h)? else {
                    return Ok(Shape::Empty);
                };
                let xs = || polys.iter().flatten().map(|p| p.x);
                if xs().any(|x| x < -1e-9) && xs().any(|x| x > 1e-9) {
                    return fail(line, "rotate_extrude() needs a shape on one side of the y axis".into());
                }
                if *angle == 0.0 {
                    return Ok(Shape::Empty);
                }
                // Corners a hair off the axis are on it.
                let polys: Vec<Vec<Vec2>> = polys
                    .into_iter()
                    .map(|p| p.into_iter().map(|v| Vec2::new(if v.x.abs() < 1e-9 { 0.0 } else { v.x }, v.y)).collect())
                    .collect();
                self.manifold(&tess::rotate_extrude(&polys, *angle, frag), line, "rotate_extrude()")?
            }
            Kind::Projection { cut } => match self.group(h)? {
                Shape::Solid(parts) => {
                    if *cut {
                        Shape::Flat(self.union(parts, line)?.slice(0.0))
                    } else {
                        let flat: Vec<CrossSection> = parts.iter().map(|p| p.solid.project()).collect();
                        Shape::Flat(CrossSection::batch_boolean(&flat, OpType::Add))
                    }
                }
                _ => Shape::Empty,
            },
        })
    }

    /// The 2D children of an extrusion.
    fn outlines(&mut self, h: &Hashed<'_>) -> R<Option<Vec<Vec<Vec2>>>> {
        match self.group(h)? {
            Shape::Flat(c) => Ok(Some(c.to_polygons())),
            Shape::Solid(_) => {
                self.warn(h.node.line, format!("{} works on 2D objects only", h.node.name()));
                Ok(None)
            }
            Shape::Empty => Ok(None),
        }
    }

    fn minkowski(&mut self, a: &Manifold, b: &Manifold, line: u32) -> R<Manifold> {
        let (ma, mb) = (mesh_of(a), mesh_of(b));
        // Two convex solids: the hull of all sums of their corners.
        if ma.verts.len() * mb.verts.len() < 200_000 && is_convex(&ma) && is_convex(&mb) {
            let sums: Vec<Vec3> = ma
                .verts
                .iter()
                .flat_map(|p| mb.verts.iter().map(move |q| Vec3::new(p[0] + q[0], p[1] + q[1], p[2] + q[2])))
                .collect();
            return Ok(Manifold::hull(&sums));
        }
        let r = a.minkowski_sum_with_progress(b, self.cancel.as_ref(), None);
        match r.status() {
            Error::NoError => Ok(r),
            Error::Cancelled => {
                self.check()?;
                fail(line, "cancelled".into())
            }
            e => fail(line, format!("minkowski() failed: {}", e.to_str())),
        }
    }
}

fn fail<T>(line: u32, text: String) -> R<T> {
    Err(ScadError { kind: ErrorKind::Runtime, text, line, file: None })
}

fn join(shapes: Vec<Shape>) -> Shape {
    let mut flat = Vec::new();
    let mut parts = Vec::new();
    for s in shapes {
        match s {
            Shape::Empty => {}
            Shape::Flat(c) => flat.push(c),
            Shape::Solid(p) => parts.extend(p),
        }
    }
    match (flat.len(), parts.len()) {
        (0, 0) => Shape::Empty,
        (1, _) => Shape::Flat(flat.remove(0)),
        (0, _) => Shape::Solid(parts),
        _ => Shape::Flat(CrossSection::batch_boolean(&flat, OpType::Add)),
    }
}

fn bounds(s: &Shape) -> Option<([f64; 3], [f64; 3])> {
    let mut out: Option<([f64; 3], [f64; 3])> = None;
    let mut add = |p: [f64; 3]| {
        let (lo, hi) = out.get_or_insert((p, p));
        for i in 0..3 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    };
    match s {
        Shape::Empty => {}
        Shape::Flat(c) => c.to_polygons().iter().flatten().for_each(|p| add([p.x, p.y, 0.0])),
        Shape::Solid(parts) => {
            for b in parts.iter().map(|p| p.solid.bounding_box()) {
                add([b.min.x, b.min.y, b.min.z]);
                add([b.max.x, b.max.y, b.max.z]);
            }
        }
    }
    out
}

/// Cuts each face into triangles, turned to counter-clockwise from outside.
fn polyhedron(points: &[[f64; 3]], faces: &[Vec<u32>]) -> TriMesh {
    let mut m = Welder::default();
    for f in faces.iter().filter(|f| f.len() > 2) {
        let p: Vec<[f64; 3]> = f.iter().rev().map(|i| points[*i as usize]).collect();
        if p.len() == 3 {
            m.triangle([p[0], p[1], p[2]]);
            continue;
        }
        // Newell's normal; the face is cut in the plane it faces most.
        let mut n = [0.0; 3];
        for (a, b) in p.iter().zip(p.iter().cycle().skip(1)) {
            for i in 0..3 {
                let (j, k) = ((i + 1) % 3, (i + 2) % 3);
                n[i] += (a[j] - b[j]) * (a[k] + b[k]);
            }
        }
        let axis = (0..3).max_by(|a, b| n[*a].abs().total_cmp(&n[*b].abs())).unwrap_or(2);
        let (u, v) = if n[axis] >= 0.0 { ((axis + 1) % 3, (axis + 2) % 3) } else { ((axis + 2) % 3, (axis + 1) % 3) };
        let flat: Vec<Vec2> = p.iter().map(|q| Vec2::new(q[u], q[v])).collect();
        for t in manifold_rust::polygon::triangulate(&vec![flat], -1.0, true) {
            m.triangle([t.x, t.y, t.z].map(|i| p[i as usize]));
        }
    }
    m.0
}

/// The sum of two flat shapes. The library moves one outline along the other;
/// what lies inside is added here.
fn flat_minkowski(a: &CrossSection, b: &CrossSection) -> CrossSection {
    let outlines = |c: &CrossSection| -> Vec<CrossSection> {
        let turned = |mut p: Vec<Vec2>| {
            if tess::area(&p) < 0.0 {
                p.reverse();
            }
            CrossSection::new(vec![p])
        };
        c.to_polygons().into_iter().map(turned).collect()
    };
    let mut all = Vec::new();
    let others = outlines(b);
    for x in outlines(a) {
        for y in &others {
            let mut ring = x.minkowski_sum(y).to_polygons();
            if ring.iter().map(|p| tess::area(p)).sum::<f64>() < 0.0 {
                ring.iter_mut().for_each(|p| p.reverse());
            }
            all.push(CrossSection::new(ring));
        }
    }
    for (whole, parts) in [(a, b), (b, a)] {
        for part in parts.decompose() {
            if let Some(p) = part.to_polygons().first().and_then(|p| p.first()) {
                all.push(whole.translate(*p));
            }
        }
    }
    CrossSection::batch_boolean(&all, OpType::Add)
}
