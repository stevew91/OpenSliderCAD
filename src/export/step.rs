//! Writes a design as a STEP file (ISO 10303-21, AP214), which nearly every
//! CAD program reads.
//!
//! Flat faces stay exact. Round walls of 24 or more pieces become true
//! cylinders and cones on request; other curved shapes stay as they are in
//! the preview, made of flat faces.

use std::collections::HashMap;
use std::fmt::Write;
use std::path::{Path, PathBuf};

use super::mitcad::brep::{Face, V3, dot, len, solids, sub};
use super::round::{self, Rounds};
use crate::geom::{Builder, CancelToken, mesh_of};
use crate::scad::eval::{Options, evaluate};
use crate::scad::node::TriMesh;
use crate::scad::{ErrorKind, FileLoader, ScadError};

#[derive(Debug, Clone, Default)]
pub struct Report {
    pub solids: usize,
    pub faces: usize,
    /// True cylinders and cones among the faces.
    pub round: usize,
    /// Parts meet along a mere edge.
    pub touching: bool,
}

pub struct Export {
    pub text: String,
    pub report: Report,
}

/// Exports the script `text`, which is at `path`.
pub fn export(
    text: &str,
    path: &Path,
    libraries: &[PathBuf],
    round: bool,
    loader: &(dyn FileLoader + Sync),
    cancel: Option<CancelToken>,
) -> Result<Export, ScadError> {
    let options = Options { cancel: cancel.clone(), libraries: libraries.to_vec(), ..Default::default() };
    let design = evaluate(text, path, &options, loader)?;
    let mut b = Builder::default();
    b.set_cancel(cancel);
    let solid = b.solid(design.root.marked_root().unwrap_or(&design.root))?;
    let solid = solid.simplify(solid.get_tolerance().max(1e-5));
    let name = path.file_stem().map_or("Design".into(), |s| s.to_string_lossy().into_owned());
    write(&mesh_of(&solid), &name, round).map_err(|e| ScadError {
        kind: ErrorKind::Runtime,
        text: format!("the design cannot be written as a solid: {e}"),
        line: 0,
        file: None,
    })
}

/// A number as STEP wants it: always with a point, `E` for the exponent.
fn real(v: f64) -> String {
    let s = format!("{:?}", v + 0.0);
    match s.split_once('e') {
        Some((m, e)) if m.contains('.') => format!("{m}E{e}"),
        Some((m, e)) => format!("{m}.E{e}"),
        None => s,
    }
}

/// A text in quotes, with other letters in the form the standard sets.
fn quoted(s: &str) -> String {
    let mut out = String::from("'");
    for c in s.chars() {
        match c {
            '\'' => out.push_str("''"),
            '\\' => out.push_str("\\\\"),
            ' '..='~' => out.push(c),
            c if u32::from(c) < 0x20 => out.push(' '),
            c => {
                let _ = write!(out, "\\X4\\{:08X}\\X0\\", u32::from(c));
            }
        }
    }
    out.push('\'');
    out
}

fn list(ids: &[usize]) -> String {
    ids.iter().map(|i| format!("#{i}")).collect::<Vec<_>>().join(",")
}

struct Writer<'a> {
    mesh: &'a TriMesh,
    out: String,
    last: usize,
    vertices: HashMap<u32, (usize, usize)>,
    edges: HashMap<(u32, u32), usize>,
}

impl Writer<'_> {
    fn add(&mut self, text: &str) -> usize {
        self.last += 1;
        let _ = writeln!(self.out, "#{}={text};", self.last);
        self.last
    }

    fn point(&mut self, p: V3) -> usize {
        let [x, y, z] = p.map(real);
        self.add(&format!("CARTESIAN_POINT('',({x},{y},{z}))"))
    }

    fn direction(&mut self, d: V3) -> usize {
        let [x, y, z] = d.map(real);
        self.add(&format!("DIRECTION('',({x},{y},{z}))"))
    }

    /// A place with its z axis along `z` and its x axis near `x`.
    fn place(&mut self, at: V3, z: V3, x: V3) -> usize {
        let along = dot(x, z);
        let x: V3 = [0, 1, 2].map(|i| x[i] - along * z[i]);
        let x = x.map(|c| c / len(x));
        let (p, z, x) = (self.point(at), self.direction(z), self.direction(x));
        self.add(&format!("AXIS2_PLACEMENT_3D('',#{p},#{z},#{x})"))
    }

    fn vertex(&mut self, v: u32) -> (usize, usize) {
        if let Some(n) = self.vertices.get(&v) {
            return *n;
        }
        let p = self.point(self.mesh.verts[v as usize]);
        let n = self.add(&format!("VERTEX_POINT('',#{p})"));
        self.vertices.insert(v, (n, p));
        (n, p)
    }

    /// A straight edge, used in the direction from `a` to `b`.
    fn edge(&mut self, a: u32, b: u32) -> usize {
        let (lo, hi) = (a.min(b), a.max(b));
        let e = match self.edges.get(&(lo, hi)) {
            Some(e) => *e,
            None => {
                let ((p, at), (q, _)) = (self.vertex(lo), self.vertex(hi));
                let d = sub(self.mesh.verts[hi as usize], self.mesh.verts[lo as usize]);
                let l = len(d);
                let dir = self.direction(d.map(|c| c / l));
                let v = self.add(&format!("VECTOR('',#{dir},1.)"));
                let line = self.add(&format!("LINE('',#{at},#{v})"));
                let e = self.add(&format!("EDGE_CURVE('',#{p},#{q},#{line},.T.)"));
                self.edges.insert((lo, hi), e);
                e
            }
        };
        self.oriented(e, a == lo)
    }

    fn oriented(&mut self, edge: usize, same: bool) -> usize {
        self.add(&format!("ORIENTED_EDGE('',*,*,#{edge},{})", if same { ".T." } else { ".F." }))
    }

    fn bound(&mut self, edges: &[usize], outer: bool) -> usize {
        let l = self.add(&format!("EDGE_LOOP('',({}))", list(edges)));
        self.add(&format!("{}('',#{l},.T.)", if outer { "FACE_OUTER_BOUND" } else { "FACE_BOUND" }))
    }

    fn face(&mut self, bounds: &[usize], surface: usize, same: bool) -> usize {
        let same = if same { ".T." } else { ".F." };
        self.add(&format!("ADVANCED_FACE('',({}),#{surface},{same})", list(bounds)))
    }

    /// The numbers of a shell's faces.
    fn faces(&mut self, faces: &[Face], rounds: &Rounds) -> Vec<usize> {
        let at = |m: &TriMesh, v: u32| m.verts[v as usize];
        // Each ring is one edge that ends where it starts.
        let circles: Vec<usize> = rounds
            .rings
            .iter()
            .map(|r| {
                let x = sub(at(self.mesh, r.seam), r.center);
                let place = self.place(r.center, r.axis, x);
                let c = self.add(&format!("CIRCLE('',#{place},{})", real(r.radius)));
                let (v, _) = self.vertex(r.seam);
                self.add(&format!("EDGE_CURVE('',#{v},#{v},#{c},.T.)"))
            })
            .collect();
        let mut strips = vec![false; faces.len()];
        rounds.walls.iter().for_each(|w| w.strips.iter().for_each(|s| strips[*s] = true));
        let mut out = Vec::new();
        for (f, face) in faces.iter().enumerate().filter(|(f, _)| !strips[*f]) {
            let mut bounds = Vec::new();
            for (l, outline) in face.loops.iter().enumerate() {
                let edges = if let Some(r) = rounds.outlines.get(&(f, l)) {
                    // Outer outlines go counter-clockwise around the normal.
                    let along = dot(face.normal, rounds.rings[*r].axis) > 0.0;
                    vec![self.oriented(circles[*r], along == (l == 0))]
                } else {
                    (0..outline.len()).map(|i| self.edge(outline[i], outline[(i + 1) % outline.len()])).collect()
                };
                bounds.push(self.bound(&edges, l == 0));
            }
            let l = &face.loops[0];
            let (o, x) = (at(self.mesh, l[0]), sub(at(self.mesh, l[1]), at(self.mesh, l[0])));
            let place = self.place(o, face.normal, x);
            let plane = self.add(&format!("PLANE('',#{place})"));
            out.push(self.face(&bounds, plane, true));
        }
        for w in &rounds.walls {
            let (low, high) = (&rounds.rings[w.low], &rounds.rings[w.high]);
            let x = sub(at(self.mesh, low.seam), low.center);
            let h = len(sub(high.center, low.center));
            let surface = if (low.radius - high.radius).abs() <= 1e-9 * low.radius.max(1.0) {
                let place = self.place(low.center, w.axis, x);
                self.add(&format!("CYLINDRICAL_SURFACE('',#{place},{})", real(low.radius)))
            } else {
                // A cone's axis points to where it is wider.
                let (small, axis) = if low.radius < high.radius { (low, w.axis) } else { (high, w.axis.map(|c| -c)) };
                let place = self.place(small.center, axis, x);
                let angle = ((high.radius - low.radius).abs() / h).atan();
                self.add(&format!("CONICAL_SURFACE('',#{place},{},{})", real(small.radius), real(angle)))
            };
            let up = |axis: V3| dot(axis, w.axis) > 0.0;
            // Around the bottom, up the seam, back around the top, down.
            // A hole's wall is seen from the other side.
            let o = w.outward;
            let edges = [
                self.oriented(circles[w.low], up(low.axis) == o),
                self.edge(low.seam, high.seam),
                self.oriented(circles[w.high], up(high.axis) != o),
                self.edge(high.seam, low.seam),
            ];
            let bound = self.bound(&edges, true);
            out.push(self.face(&[bound], surface, o));
        }
        out
    }
}

/// A closed mesh as a STEP file.
pub fn write(mesh: &TriMesh, name: &str, round: bool) -> Result<Export, String> {
    let (mesh, solids, touching) = solids(mesh)?;
    let mut w = Writer { mesh: &mesh, out: String::new(), last: 0, vertices: HashMap::new(), edges: HashMap::new() };
    let mut report = Report { solids: solids.len(), touching, ..Default::default() };
    let name = quoted(name);
    let mut items = Vec::new();
    for shells in &solids {
        let mut ids = Vec::new();
        for (i, faces) in shells.iter().enumerate() {
            let rounds = if round { round::find(&mesh, faces) } else { Rounds::default() };
            let f = w.faces(faces, &rounds);
            report.faces += f.len();
            report.round += rounds.walls.len();
            let shell = w.add(&format!("CLOSED_SHELL('',({}))", list(&f)));
            // A cavity's faces look into it already.
            ids.push(if i == 0 { shell } else { w.add(&format!("ORIENTED_CLOSED_SHELL('',*,#{shell},.T.)")) });
        }
        items.push(match &ids[..] {
            [one] => w.add(&format!("MANIFOLD_SOLID_BREP({name},#{one})")),
            _ => w.add(&format!("BREP_WITH_VOIDS({name},#{},({}))", ids[0], list(&ids[1..]))),
        });
    }
    let mm = w.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
    let rad = w.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
    let sr = w.add("(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT())");
    let exact = w.add(&format!("UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-5),#{mm},'distance_accuracy_value','')"));
    let context = w.add(&format!("(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{exact}))GLOBAL_UNIT_ASSIGNED_CONTEXT((#{mm},#{rad},#{sr}))REPRESENTATION_CONTEXT('',''))"));
    let origin = w.place([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
    let shape = w.add(&format!("ADVANCED_BREP_SHAPE_REPRESENTATION({name},(#{origin},{}),#{context})", list(&items)));
    let app = w.add("APPLICATION_CONTEXT('core data for automotive mechanical design processes')");
    w.add(&format!("APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#{app})"));
    let pc = w.add(&format!("PRODUCT_CONTEXT('',#{app},'mechanical')"));
    let product = w.add(&format!("PRODUCT({name},{name},'',(#{pc}))"));
    w.add(&format!("PRODUCT_RELATED_PRODUCT_CATEGORY('part',$,(#{product}))"));
    let formation = w.add(&format!("PRODUCT_DEFINITION_FORMATION('','',#{product})"));
    let dc = w.add(&format!("PRODUCT_DEFINITION_CONTEXT('part definition',#{app},'design')"));
    let definition = w.add(&format!("PRODUCT_DEFINITION('design','',#{formation},#{dc})"));
    let ds = w.add(&format!("PRODUCT_DEFINITION_SHAPE('','',#{definition})"));
    w.add(&format!("SHAPE_DEFINITION_REPRESENTATION(#{ds},#{shape})"));
    let text = format!(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('Open Slider CAD design'),'2;1');\nFILE_NAME({name},'1970-01-01T00:00:00',(''),(''),'Open Slider CAD','Open Slider CAD','');\nFILE_SCHEMA(('AUTOMOTIVE_DESIGN {{ 1 0 10303 214 1 1 1 1 }}'));\nENDSEC;\nDATA;\n{}ENDSEC;\nEND-ISO-10303-21;\n",
        w.out
    );
    Ok(Export { text, report })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_texts() {
        for (v, s) in [(1.0, "1.0"), (-0.0, "0.0"), (1e-17, "1.E-17"), (1.5e-7, "1.5E-7"), (0.25, "0.25"), (1e20, "1.E20")] {
            assert_eq!(real(v), s);
        }
        assert_eq!(quoted("it's a\\b é"), "'it''s a\\\\b \\X4\\000000E9\\X0\\'");
    }
}
