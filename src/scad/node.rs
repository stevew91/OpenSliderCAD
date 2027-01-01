//! The evaluated design: a tree of shapes and operations with every loop,
//! module and variable worked out. It is plain data and may cross threads.

use std::sync::Arc;

pub use super::ast::Modifiers;
use super::builtins::{cos_deg, sin_deg};
use super::value::Num;

/// Rows of a 3 x 4 matrix.
pub type Affine = [[f64; 4]; 3];

pub const IDENTITY: Affine = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];

/// First `b`, then `a`.
pub fn compose(a: &Affine, b: &Affine) -> Affine {
    let mut m = [[0.0; 4]; 3];
    for (i, row) in m.iter_mut().enumerate() {
        for (j, c) in row.iter_mut().enumerate() {
            *c = (0..3).map(|k| a[i][k] * b[k][j]).sum::<f64>() + if j == 3 { a[i][3] } else { 0.0 };
        }
    }
    m
}

/// OpenSCAD's three settings for how fine curves are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frag {
    pub n: f64,
    pub fa: f64,
    pub fs: f64,
}

impl Default for Frag {
    fn default() -> Self {
        Frag { n: 0.0, fa: 12.0, fs: 2.0 }
    }
}

impl Frag {
    /// How many straight pieces make a full circle of this radius.
    pub fn count(&self, r: f64) -> usize {
        if r < 1e-9 || !self.n.is_finite() {
            return 3;
        }
        if self.n > 0.0 {
            return self.n.max(3.0) as usize;
        }
        (360.0 / self.fa).min(r * std::f64::consts::TAU / self.fs).max(5.0).ceil() as usize
    }
}

/// Triangles with shared corners, counter-clockwise from outside.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TriMesh {
    pub verts: Vec<[f64; 3]>,
    pub tris: Vec<[u32; 3]>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Text {
    pub text: String,
    pub size: f64,
    pub font: String,
    pub halign: String,
    pub valign: String,
    pub spacing: f64,
    pub direction: String,
    pub language: String,
    pub script: String,
    pub frag: Frag,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// Objects side by side; as an operand they are their union.
    Group,
    Cube { size: [Num; 3], center: bool },
    Sphere { r: Num, frag: Frag },
    Cylinder { h: Num, r1: Num, r2: Num, center: bool, frag: Frag },
    /// Faces clockwise from outside, as OpenSCAD writes them.
    Polyhedron { points: Vec<[f64; 3]>, faces: Vec<Vec<u32>> },
    Mesh(Arc<TriMesh>),
    Square { size: [f64; 2], center: bool },
    Circle { r: f64, frag: Frag },
    Polygon { points: Vec<[f64; 2]>, paths: Vec<Vec<u32>> },
    Text(Box<Text>),
    Translate([Num; 3]),
    /// Degrees about X, then Y, then Z.
    Rotate([Num; 3]),
    Scale([Num; 3]),
    /// Rows of an affine matrix.
    Matrix([[f64; 4]; 3]),
    /// A colour name or RGB with an alpha; none keeps the inner colour.
    Color([f32; 4]),
    Union,
    Difference,
    Intersection,
    Hull,
    Minkowski,
    Resize { size: [f64; 3], auto: [bool; 3] },
    LinearExtrude { height: f64, center: bool, twist: f64, scale: [f64; 2], slices: Option<u32>, frag: Frag },
    RotateExtrude { angle: f64, frag: Frag },
    Offset { delta: f64, join: Join, frag: Frag },
    Projection { cut: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Join {
    Round,
    Miter,
    Chamfer,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub kind: Kind,
    pub children: Vec<Node>,
    pub modifiers: Modifiers,
    /// Line in the main script (or the included file), for messages.
    pub line: u32,
}

impl Node {
    pub fn new(kind: Kind, children: Vec<Node>, line: u32) -> Self {
        Node { kind, children, modifiers: Modifiers::default(), line }
    }

    /// The part marked with `!`, which then stands for the whole design.
    pub fn marked_root(&self) -> Option<&Node> {
        if self.modifiers.root {
            return Some(self);
        }
        self.children.iter().find_map(Node::marked_root)
    }

    /// The matrix of a transform node.
    pub fn matrix(&self) -> Option<Affine> {
        let v = |n: &[Num; 3]| [n[0].v, n[1].v, n[2].v];
        Some(match &self.kind {
            Kind::Translate(t) => {
                let t = v(t);
                [[1.0, 0.0, 0.0, t[0]], [0.0, 1.0, 0.0, t[1]], [0.0, 0.0, 1.0, t[2]]]
            }
            Kind::Scale(s) => {
                let s = v(s);
                [[s[0], 0.0, 0.0, 0.0], [0.0, s[1], 0.0, 0.0], [0.0, 0.0, s[2], 0.0]]
            }
            Kind::Rotate(a) => {
                let a = v(a);
                let ([sx, sy, sz], [cx, cy, cz]) = (a.map(sin_deg), a.map(cos_deg));
                [
                    [cy * cz, cz * sx * sy - cx * sz, cx * cz * sy + sx * sz, 0.0],
                    [cy * sz, cx * cz + sx * sy * sz, cx * sy * sz - cz * sx, 0.0],
                    [-sy, cy * sx, cx * cy, 0.0],
                ]
            }
            Kind::Matrix(m) => *m,
            _ => return None,
        })
    }

    /// What a user would call it, for messages.
    pub fn name(&self) -> &'static str {
        match self.kind {
            Kind::Group => "group",
            Kind::Cube { .. } => "cube()",
            Kind::Sphere { .. } => "sphere()",
            Kind::Cylinder { .. } => "cylinder()",
            Kind::Polyhedron { .. } => "polyhedron()",
            Kind::Mesh(_) => "import()",
            Kind::Square { .. } => "square()",
            Kind::Circle { .. } => "circle()",
            Kind::Polygon { .. } => "polygon()",
            Kind::Text(_) => "text()",
            Kind::Translate(_) => "translate()",
            Kind::Rotate(_) => "rotate()",
            Kind::Scale(_) => "scale()",
            Kind::Matrix(_) => "a transform",
            Kind::Color(_) => "color()",
            Kind::Union => "union()",
            Kind::Difference => "difference()",
            Kind::Intersection => "intersection()",
            Kind::Hull => "hull()",
            Kind::Minkowski => "minkowski()",
            Kind::Resize { .. } => "resize()",
            Kind::LinearExtrude { .. } => "linear_extrude()",
            Kind::RotateExtrude { .. } => "rotate_extrude()",
            Kind::Offset { .. } => "offset()",
            Kind::Projection { .. } => "projection()",
        }
    }
}
