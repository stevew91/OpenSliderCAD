//! Writes a design as a MitCad 0.98.0 design file (`.mitcad`, version 2).
//!
//! In [`Mode::Hybrid`] the parts MitCad has features for become features
//! whose dimensions are formulas of the script's parameters; every other
//! part becomes a fixed solid of flat faces. `SPEC.md` section 6 has the
//! format and the mapping.

pub mod brep;
mod names;
pub mod schema;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use crate::geom::{Builder, CancelToken, Manifold, mesh_of};
use crate::params::rewrite::number_text;
use crate::params::{Control, ParamValue, Parameter, Place, RangeSource, extract};
use crate::scad::eval::{Options, evaluate};
use crate::scad::node::*;
use crate::scad::value::{Num, Sym};
use crate::scad::{ErrorKind, FileLoader, ScadError};
use names::{AXES, Names};
use schema::{Coord, Def, Feature, Plane, Scaling, Transform};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Features where the script maps cleanly, fixed solids elsewhere.
    Hybrid,
    /// One fixed solid.
    Faceted,
}

/// A part written as a fixed solid, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixed {
    pub line: u32,
    pub what: String,
    pub why: String,
}

/// What the export dialog tells.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Basic shapes written as features.
    pub live: usize,
    pub fixed: Vec<Fixed>,
    /// Parameters that change the model in MitCad.
    pub driving: Vec<String>,
    /// Parameters that also shape something fixed, so that changing them in
    /// MitCad gives another model than OpenSCAD would.
    pub partly: Vec<String>,
    /// Parameters written for reference only.
    pub reference: Vec<String>,
    /// Flat faces in the fixed solids.
    pub faces: usize,
    pub notes: Vec<String>,
}

/// Above this many faces MitCad gets slow, and the dialog says so.
pub const MANY_FACES: usize = 20_000;
/// A single part with more basic shapes than this becomes a fixed solid.
const MAX_SHAPES: usize = 400;

pub struct Export {
    pub json: String,
    pub report: Report,
}

/// Exports the script `text`, which is at `path`.
pub fn export(
    text: &str,
    path: &Path,
    libraries: &[std::path::PathBuf],
    mode: Mode,
    loader: &(dyn FileLoader + Sync),
    cancel: Option<CancelToken>,
) -> Result<Export, ScadError> {
    let (file, report) = features(text, path, libraries, mode, loader, cancel, false)?;
    let json = serde_json::to_string_pretty(&file)
        .map_err(|e| ScadError { kind: ErrorKind::Runtime, text: e.to_string(), line: 0, file: None })?;
    Ok(Export { json: json + "\n", report })
}

/// The design as features. `fusion`: with formulas and fixed solids as
/// Fusion takes them.
pub(super) fn features(
    text: &str,
    path: &Path,
    libraries: &[std::path::PathBuf],
    mode: Mode,
    loader: &(dyn FileLoader + Sync),
    cancel: Option<CancelToken>,
    fusion: bool,
) -> Result<(schema::File, Report), ScadError> {
    let options =
        Options { track_formulas: true, preview: false, cancel: cancel.clone(), libraries: libraries.to_vec() };
    let design = evaluate(text, path, &options, loader)?;
    let params = extract(text)?;
    let stem = path.file_stem().map_or("Design".into(), |s| s.to_string_lossy().into_owned());
    let mut builder = Builder::default();
    builder.set_cancel(cancel);
    let mut w = Writer {
        names: Names::new(fusion),
        dims: Vec::new(),
        features: Vec::new(),
        builder,
        report: Report::default(),
        driving: BTreeSet::new(),
        shaped: design.fixed_params.clone(),
        source: path.file_name().map_or("design.scad".into(), |s| s.to_string_lossy().into_owned()),
        color: None,
    };
    // The script's own names first, so that they are changed least.
    for p in &params {
        if !matches!(p.value, ParamValue::Vector(_)) {
            w.names.parameter(&p.name, None);
        }
    }
    let root = design.root.marked_root().unwrap_or(&design.root);
    // Also says what is wrong with an empty or a flat design.
    w.builder.solid(root)?;
    let bodies = match mode {
        Mode::Faceted => vec![w.bake(root, &[], "the whole design", "everything is written as one solid")?],
        Mode::Hybrid => w.design(root)?,
    };
    let one = bodies.len() == 1;
    let bodies = bodies
        .into_iter()
        .enumerate()
        .map(|(i, uid)| schema::Body { uid, name: if one { stem.clone() } else { format!("{stem} {}", i + 1) } })
        .collect();
    let mut parameters = w.user_parameters(&params);
    parameters.append(&mut w.dims);
    let file = schema::File {
        format: "mitcad",
        version: 2,
        units: schema::Units { length: "mm", angle: "deg" },
        parameters,
        features: w.features,
        bodies,
    };
    Ok((file, w.report))
}

/// Why a part has no feature.
type Why = String;

enum Mapped {
    /// The body's uid.
    Body(String),
    /// It has no volume.
    Nothing,
}

enum Stop {
    /// Write it as a fixed solid instead.
    Fix(Why),
    Fail(ScadError),
}

impl From<ScadError> for Stop {
    fn from(e: ScadError) -> Self {
        Stop::Fail(e)
    }
}

struct Writer {
    names: Names,
    dims: Vec<schema::Parameter>,
    features: Vec<Feature>,
    builder: Builder,
    report: Report,
    driving: BTreeSet<Arc<str>>,
    /// Parameters used in a way no formula follows.
    shaped: BTreeSet<Arc<str>>,
    source: String,
    color: Option<[f32; 4]>,
}

/// Where the writer was, to take back a part that turned out not to map.
struct Mark {
    dims: usize,
    features: usize,
    live: usize,
    fixed: usize,
    faces: usize,
}

fn has_formula(n: &[Num]) -> bool {
    n.iter().any(|n| n.s.is_some())
}

/// Whether a transform follows a parameter.
fn follows(n: &Node) -> bool {
    match &n.kind {
        Kind::Translate(v) | Kind::Rotate(v) | Kind::Scale(v) => has_formula(v),
        _ => false,
    }
}

fn column(m: &Affine, j: usize) -> [f64; 3] {
    [m[0][j], m[1][j], m[2][j]]
}

fn length(v: [f64; 3]) -> f64 {
    v.iter().map(|c| c * c).sum::<f64>().sqrt()
}

/// A matrix taken apart into scales along the axes, a mirror of x and a
/// placed frame. None for one that skews or flattens.
struct Placement {
    scale: [f64; 3],
    mirror: bool,
    origin: [f64; 3],
    x: [f64; 3],
    z: [f64; 3],
}

impl Placement {
    fn of(m: &Affine) -> Option<Placement> {
        let c = [column(m, 0), column(m, 1), column(m, 2)];
        let scale = c.map(length);
        if scale.iter().any(|s| !(1e-9..1e9).contains(s)) {
            return None;
        }
        let u = [0, 1, 2].map(|i| c[i].map(|v| v / scale[i]));
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        if dot(u[0], u[1]).abs().max(dot(u[1], u[2]).abs()).max(dot(u[0], u[2]).abs()) > 1e-9 {
            return None;
        }
        let cross = [
            u[0][1] * u[1][2] - u[0][2] * u[1][1],
            u[0][2] * u[1][0] - u[0][0] * u[1][2],
            u[0][0] * u[1][1] - u[0][1] * u[1][0],
        ];
        let mirror = dot(cross, u[2]) < 0.0;
        Some(Placement {
            scale,
            mirror,
            origin: column(m, 3),
            x: if mirror { u[0].map(|v| -v) } else { u[0] },
            z: u[2],
        })
    }

    fn rigid(&self) -> bool {
        !self.mirror && self.scale.iter().all(|s| (s - 1.0).abs() < 1e-9)
    }

    /// The plane a shape stands on whose foot is `lift` above its own.
    fn plane(&self, lift: f64) -> Plane {
        let clean = |v: f64| if v.abs() < 1e-12 { 0.0 } else { v };
        let origin = [0, 1, 2].map(|i| clean(self.origin[i] + lift * self.z[i]));
        let (z, x) = (self.z.map(clean), self.x.map(clean));
        if origin == [0.0; 3] && z == [0.0, 0.0, 1.0] && x == [1.0, 0.0, 0.0] {
            Plane::Named("xy")
        } else {
            Plane::Fixed { origin, normal: z, x_axis: x }
        }
    }
}

fn times(n: &Num, f: f64) -> Num {
    if f == 1.0 { n.clone() } else { Num::bin('*', n.v * f, n, &f.into()) }
}

/// A diameter: twice a radius, without `/ 2 * 2` when it was half of one.
fn twice(r: &Num) -> Num {
    if let Some(s) = &r.s
        && let Sym::Bin('/', a, b) = &**s
        && **b == Sym::Const(2.0)
    {
        return Num { v: r.v * 2.0, s: Some(a.clone()) };
    }
    Num::bin('*', r.v * 2.0, r, &2.0.into())
}

/// `m` times a move by `t`, without its own shift.
fn turned(m: &Affine, t: &[Num; 3]) -> [Num; 3] {
    [0, 1, 2].map(|i| {
        let mut sum = Num::from(0.0);
        for (j, t) in t.iter().enumerate() {
            let f = m[i][j];
            if f.abs() < 1e-12 || (t.v == 0.0 && t.s.is_none()) {
                continue;
            }
            let part = if f == -1.0 { t.neg() } else { times(t, f) };
            sum = if sum.v == 0.0 && sum.s.is_none() { part } else { Num::bin('+', sum.v + part.v, &sum, &part) };
        }
        sum
    })
}

/// Takes fixed scales and mirrors inwards past moves that follow a
/// parameter, down to the shape, which can take them in.
fn inwards(chain: &[&Node]) -> Vec<Node> {
    let mut out: Vec<Node> = chain.iter().map(|n| Node::new(n.kind.clone(), Vec::new(), n.line)).collect();
    for i in (0..out.len().saturating_sub(1)).rev() {
        let mut i = i;
        while i + 1 < out.len() && !follows(&out[i]) {
            let Some(m) = out[i].matrix().filter(|m| !Placement::of(m).is_some_and(|p| p.rigid())) else { break };
            let Kind::Translate(t) = &out[i + 1].kind else { break };
            if !has_formula(t) {
                break;
            }
            out[i + 1].kind = Kind::Translate(turned(&m, t));
            out.swap(i, i + 1);
            i += 1;
        }
    }
    out
}

fn half_back(n: &Num) -> Num {
    Num::bin('/', -n.v / 2.0, &n.neg(), &2.0.into())
}

impl Writer {
    fn target(&self) -> &'static str {
        if self.names.fusion { "Fusion" } else { "MitCad" }
    }

    fn mark(&self) -> Mark {
        Mark {
            dims: self.dims.len(),
            features: self.features.len(),
            live: self.report.live,
            fixed: self.report.fixed.len(),
            faces: self.report.faces,
        }
    }

    fn back_to(&mut self, m: &Mark) {
        self.dims.truncate(m.dims);
        self.features.truncate(m.features);
        self.report.live = m.live;
        self.report.fixed.truncate(m.fixed);
        self.report.faces = m.faces;
    }

    fn next_uid(&self) -> String {
        format!("F{}", self.features.len() + 1)
    }

    fn feature(&mut self, base: &str, def: Def) -> String {
        let uid = self.next_uid();
        let n = self.features.iter().filter(|f| f.name.starts_with(base)).count() + 1;
        self.features.push(Feature { uid: uid.clone(), name: format!("{base}{n}"), def });
        uid
    }

    /// A dimension of the feature that is written next.
    fn dim(&mut self, n: &Num, unit: &'static str, what: &str) -> String {
        let expression = match &n.s {
            Some(s) => {
                s.params(&mut self.driving);
                self.names.formula(s)
            }
            None => number_text(n.v, None),
        };
        let name = self.names.dimension();
        self.dims.push(schema::Parameter {
            name: name.clone(),
            expression,
            unit,
            value: if unit == "deg" { n.v.to_radians() } else { n.v },
            comment: what.to_owned(),
            owner: Some(self.next_uid()),
            ..Default::default()
        });
        name
    }

    fn coord(&mut self, n: &Num, what: &str) -> Coord {
        if n.s.is_none() { Coord::Number(n.v + 0.0) } else { Coord::Parameter(self.dim(n, "mm", what)) }
    }

    // ---- the design ----

    /// The top of the design: parts that lie apart become bodies of their
    /// own, parts that may touch are joined as OpenSCAD joins them.
    fn design(&mut self, root: &Node) -> Result<Vec<String>, ScadError> {
        let mut tops = Vec::new();
        flatten(root, &mut Vec::new(), &mut tops);
        #[allow(clippy::type_complexity)] // transforms, part, corners of its box
        let mut parts: Vec<(Vec<&Node>, &Node, [[f64; 3]; 2])> = Vec::new();
        for (chain, node) in tops {
            let whole = wrap(node, &chain);
            let model = self.builder.model(&whole)?;
            if model.flat {
                self.report.notes.push(format!("line {}: a flat (2D) object is left out", node.line));
            } else if let Some((lo, hi)) = model.bounds {
                parts.push((chain, node, [lo, hi]));
            }
        }
        // Groups of parts whose boxes meet.
        let mut group: Vec<usize> = (0..parts.len()).collect();
        for i in 0..parts.len() {
            for j in 0..i {
                let ([a, b], [c, d]) = (parts[i].2, parts[j].2);
                if (0..3).all(|k| a[k] <= d[k] + 1e-6 && c[k] <= b[k] + 1e-6) && group[i] != group[j] {
                    let (from, to) = (group[i], group[j]);
                    group.iter_mut().filter(|g| **g == from).for_each(|g| *g = to);
                }
            }
        }
        let mut out = Vec::new();
        let mut seen = Vec::new();
        for g in &group {
            if seen.contains(g) {
                continue;
            }
            seen.push(*g);
            let mut bodies = Vec::new();
            for (i, (chain, node, _)) in parts.iter().enumerate() {
                if group[i] == *g
                    && let Mapped::Body(b) = self.part(node, chain)?
                {
                    bodies.push(b);
                }
            }
            if let Some(b) = self.join(bodies) {
                out.push(b);
            }
        }
        Ok(out)
    }

    fn join(&mut self, mut bodies: Vec<String>) -> Option<String> {
        if bodies.is_empty() {
            return None;
        }
        let target = bodies.remove(0);
        if !bodies.is_empty() {
            let def = Def::Combine { target: target.clone(), tools: bodies, operation: "join", one_body: true };
            self.feature("Combine", def);
        }
        Some(target)
    }

    /// One part as features, or as a fixed solid when it has none.
    /// `chain`: the transforms around it, the innermost last.
    fn part(&mut self, node: &Node, chain: &[&Node]) -> Result<Mapped, ScadError> {
        if self.is_empty(node)? {
            return Ok(Mapped::Nothing);
        }
        let mark = self.mark();
        let color = self.color;
        let result = if shapes(node) > MAX_SHAPES {
            Err(Stop::Fix(format!("it has more than {MAX_SHAPES} shapes")))
        } else {
            self.map(node, chain)
        };
        self.color = color;
        match result {
            Ok(m) => Ok(m),
            Err(Stop::Fail(e)) => Err(e),
            Err(Stop::Fix(why)) => {
                self.back_to(&mark);
                self.bake(node, chain, node.name(), &why).map(Mapped::Body)
            }
        }
    }

    fn is_empty(&mut self, node: &Node) -> Result<bool, ScadError> {
        let m = self.builder.model(node)?;
        Ok(m.flat || m.parts.iter().all(|p| p.role == crate::geom::Role::Background))
    }

    fn map(&mut self, node: &Node, chain: &[&Node]) -> Result<Mapped, Stop> {
        let operands = || node.children.iter().filter(|c| !c.modifiers.background);
        match &node.kind {
            Kind::Cube { .. } | Kind::Sphere { .. } | Kind::Cylinder { .. } => self.shape(node, chain).map(Mapped::Body),
            Kind::Translate(_) | Kind::Rotate(_) | Kind::Scale(_) | Kind::Matrix(_) | Kind::Group | Kind::Union
            | Kind::Color(_) => {
                let mut chain = chain.to_vec();
                if node.matrix().is_some() {
                    chain.push(node);
                }
                if let Kind::Color(c) = &node.kind {
                    // The outermost colour counts.
                    self.color = self.color.or(Some(*c));
                }
                let mut bodies = Vec::new();
                for c in operands() {
                    if let Mapped::Body(b) = self.part(c, &chain)? {
                        bodies.push(b);
                    }
                }
                Ok(self.join(bodies).map_or(Mapped::Nothing, Mapped::Body))
            }
            Kind::Difference | Kind::Intersection => {
                let cut = matches!(node.kind, Kind::Difference);
                // A hollow inside counts as a piece too, with a negative volume.
                let pieces = |m: Manifold| m.decompose().iter().filter(|p| signed_volume(&mesh_of(p)) > 0.0).count();
                if cut && pieces(self.builder.solid(node)?) > 1 {
                    return Err(Stop::Fix("the cut leaves several pieces".into()));
                }
                // The result is moved as one where that is possible, which
                // reads better than moving every part of it.
                let whole = chain.iter().all(|t| {
                    t.matrix().and_then(|m| Placement::of(&m)).is_some_and(|p| p.rigid())
                        && !matches!(&t.kind, Kind::Scale(v) if has_formula(v))
                });
                let (inner, outer): (&[&Node], &[&Node]) = if whole { (&[], chain) } else { (chain, &[]) };
                let mut target = None;
                let mut tools = Vec::new();
                for (i, c) in operands().enumerate() {
                    match (i, self.part(c, inner)?) {
                        (0, Mapped::Body(b)) => target = Some(b),
                        (0, Mapped::Nothing) => return Ok(Mapped::Nothing),
                        (_, Mapped::Body(b)) => tools.push(b),
                        (_, Mapped::Nothing) if cut => {}
                        (_, Mapped::Nothing) => return Ok(Mapped::Nothing),
                    }
                }
                let Some(target) = target else {
                    return Ok(Mapped::Nothing);
                };
                let combine = |tools: Vec<String>, operation| Def::Combine {
                    target: target.clone(),
                    tools,
                    operation,
                    one_body: false,
                };
                if cut {
                    if !tools.is_empty() {
                        self.feature("Combine", combine(tools, "cut"));
                    }
                } else {
                    // Several tools at once would be taken as their union.
                    for t in tools {
                        self.feature("Combine", combine(vec![t], "intersect"));
                    }
                }
                self.place(&target, outer)?;
                Ok(Mapped::Body(target))
            }
            _ => Err(Stop::Fix(format!("{} has no counterpart in {}", node.name(), self.target()))),
        }
    }

    /// A cube, sphere or cylinder where its transforms put it.
    fn shape(&mut self, node: &Node, chain: &[&Node]) -> Result<String, Stop> {
        let chain = inwards(chain);
        let chain: Vec<&Node> = chain.iter().collect();
        let mut rest = &chain[..];
        // Moves right around the shape go into its position on its plane.
        // A height that follows a parameter has no place there.
        let zero = || Num::from(0.0);
        let mut t = [zero(), zero(), zero()];
        while let Some((last, before)) = rest.split_last() {
            let Kind::Translate(v) = &last.kind else { break };
            if v[2].s.is_some() {
                break;
            }
            for (t, v) in t.iter_mut().zip(v) {
                *t = if t.v == 0.0 && t.s.is_none() {
                    v.clone()
                } else if v.v == 0.0 && v.s.is_none() {
                    t.clone()
                } else {
                    Num::bin('+', t.v + v.v, t, v)
                };
            }
            rest = before;
        }
        // Then every transform that no parameter changes.
        let mut m = IDENTITY;
        if !has_formula(&t) {
            m = [[1.0, 0.0, 0.0, t[0].v], [0.0, 1.0, 0.0, t[1].v], [0.0, 0.0, 1.0, t[2].v]];
            t = [zero(), zero(), zero()];
        }
        while let Some((last, before)) = rest.split_last() {
            if follows(last) {
                break;
            }
            let Some(own) = last.matrix() else { break };
            m = compose(&own, &m);
            rest = before;
        }
        let Some(p) = Placement::of(&m) else {
            return Err(Stop::Fix("it is skewed".into()));
        };
        if has_formula(&t) && !p.rigid() {
            return Err(Stop::Fix("it is scaled after a move that follows a parameter".into()));
        }
        let new_body = "new_body";
        let round = |frag: &Frag| {
            if frag.n > 0.0 && frag.n < 24.0 {
                return Err(Stop::Fix(format!("$fn = {} makes it a shape with corners", frag.n)));
            }
            Ok(())
        };
        let even = |a: f64, b: f64| (a - b).abs() < 1e-9 * a.abs().max(1.0);
        let plane = p.plane(t[2].v);
        let uid = match &node.kind {
            Kind::Cube { size, center } => {
                let size = [0, 1, 2].map(|i| times(&size[i], p.scale[i]));
                let mut corner = if *center { [half_back(&size[0]), half_back(&size[1])] } else { [zero(), zero()] };
                if p.mirror && !*center {
                    corner[0] = size[0].neg();
                }
                let corner = [0, 1].map(|i| {
                    if t[i].v == 0.0 && t[i].s.is_none() {
                        corner[i].clone()
                    } else if corner[i].v == 0.0 && corner[i].s.is_none() {
                        t[i].clone()
                    } else {
                        Num::bin('+', t[i].v + corner[i].v, &t[i], &corner[i])
                    }
                });
                let corner = [self.coord(&corner[0], "Corner x"), self.coord(&corner[1], "Corner y")];
                let [l, w, h] = [(0, "Length"), (1, "Width"), (2, "Height")].map(|(i, n)| self.dim(&size[i], "mm", n));
                self.feature(
                    "Box",
                    Def::Box { plane, corner, length: l, width: w, height: h, symmetric: *center, operation: new_body },
                )
            }
            Kind::Sphere { r, frag } => {
                round(frag)?;
                if !(even(p.scale[0], p.scale[1]) && even(p.scale[1], p.scale[2])) {
                    return Err(Stop::Fix("it is a stretched sphere".into()));
                }
                let center = [self.coord(&t[0], "Center x"), self.coord(&t[1], "Center y")];
                let diameter = self.dim(&twice(&times(r, p.scale[0])), "mm", "Diameter");
                self.feature("Sphere", Def::Sphere { plane, center, diameter, operation: new_body })
            }
            Kind::Cylinder { h, r1, r2, center: symmetric, frag } => {
                round(frag)?;
                if !even(p.scale[0], p.scale[1]) {
                    return Err(Stop::Fix("it is a stretched cylinder".into()));
                }
                let center = [self.coord(&t[0], "Center x"), self.coord(&t[1], "Center y")];
                let (r1, r2) = (times(r1, p.scale[0]), times(r2, p.scale[0]));
                let height = times(h, p.scale[2]);
                if even(r1.v, r2.v) {
                    if r1.s != r2.s {
                        let text = format!(
                            "line {}: a cone with equal radii is written as a cylinder; its upper radius follows the lower",
                            node.line
                        );
                        self.report.notes.push(text);
                    }
                    let diameter = self.dim(&twice(&r1), "mm", "Diameter");
                    let height = self.dim(&height, "mm", "Height");
                    self.feature(
                        "Cylinder",
                        Def::Cylinder { plane, center, diameter, height, symmetric: *symmetric, operation: new_body },
                    )
                } else {
                    let radius = self.dim(&r1, "mm", "Radius");
                    let top_radius = self.dim(&r2, "mm", "Top radius");
                    let height = self.dim(&height, "mm", "Height");
                    self.feature(
                        "Cone",
                        Def::Cone { plane, center, radius, top_radius, height, symmetric: *symmetric, operation: new_body },
                    )
                }
            }
            _ => return Err(Stop::Fix("it is no basic shape".into())),
        };
        self.report.live += 1;
        let body = format!("{uid}.b0");
        self.place(&body, rest)?;
        Ok(body)
    }

    /// Moves a body by transforms, the last of them first.
    fn place(&mut self, body: &str, chain: &[&Node]) -> Result<(), Stop> {
        let mut rest = chain;
        while let Some((last, before)) = rest.split_last() {
            rest = before;
            let bodies = vec![body.to_owned()];
            if follows(last) {
                match &last.kind {
                    Kind::Translate(v) => {
                        let [x, y, z] = [(0, "X"), (1, "Y"), (2, "Z")].map(|(i, n)| self.dim(&v[i], "mm", n));
                        self.feature("Move", Def::Move { bodies, transform: Transform::TranslateXyz { x, y, z } });
                    }
                    Kind::Rotate(v) => {
                        let [x, y, z] = ["X", "Y", "Z"].map(|n| self.dim(&0.0.into(), "mm", n));
                        let [x_angle, y_angle, z_angle] = [(0, "X angle"), (1, "Y angle"), (2, "Z angle")]
                            .map(|(i, n)| self.dim(&v[i], "deg", n));
                        let transform = Transform::FreeValues {
                            x,
                            y,
                            z,
                            x_angle,
                            y_angle,
                            z_angle,
                            pivot: [0.0; 3],
                            pivot_kind: "component_origin",
                        };
                        self.feature("Move", Def::Move { bodies, transform });
                    }
                    Kind::Scale(v) if v[0] == v[1] && v[1] == v[2] && v[0].v > 0.0 => {
                        let factor = self.dim(&v[0], "", "Factor");
                        self.feature("Scale", Def::Scale { bodies, point: "origin", scale: Scaling::Uniform { factor } });
                    }
                    _ => return Err(Stop::Fix("it is stretched by a parameter".into())),
                }
                continue;
            }
            // Fixed transforms side by side are one move.
            let Some(mut m) = last.matrix() else { continue };
            while let Some((next, before)) = rest.split_last() {
                if follows(next) {
                    break;
                }
                let Some(own) = next.matrix() else { break };
                m = compose(&own, &m);
                rest = before;
            }
            if !Placement::of(&m).is_some_and(|p| p.rigid()) {
                return Err(Stop::Fix("it is scaled or mirrored after a change that follows a parameter".into()));
            }
            let still = (0..3).all(|i| (0..3).all(|j| (m[i][j] - IDENTITY[i][j]).abs() < 1e-12));
            let shift = column(&m, 3);
            if still && shift == [0.0; 3] {
                continue;
            }
            let transform = if still {
                let [x, y, z] = [(0, "X"), (1, "Y"), (2, "Z")].map(|(i, n)| self.dim(&shift[i].into(), "mm", n));
                Transform::TranslateXyz { x, y, z }
            } else {
                Transform::Free { matrix: m }
            };
            self.feature("Move", Def::Move { bodies, transform });
        }
        Ok(())
    }

    /// A part as a fixed solid. Moves that follow a parameter still do.
    fn bake(&mut self, node: &Node, chain: &[&Node], what: &str, why: &str) -> Result<String, ScadError> {
        let mark = self.mark();
        let owned = inwards(chain);
        let chain: &[&Node] = &owned.iter().collect::<Vec<_>>();
        // The transforms nearest to the part that never change go into it.
        let fixed = chain.iter().rev().take_while(|n| !follows(n)).count();
        let (rest, near) = chain.split_at(chain.len() - fixed);
        let body = self.solid(node, near, what)?;
        if self.place(&body, rest).is_err() {
            self.back_to(&mark);
            let body = self.solid(node, chain, what)?;
            for t in chain {
                self.note_formulas(t, false);
            }
            self.fixed(node, what, why);
            return Ok(body);
        }
        self.fixed(node, what, why);
        Ok(body)
    }

    fn fixed(&mut self, node: &Node, what: &str, why: &str) {
        self.note_formulas(node, true);
        self.report.fixed.push(Fixed { line: node.line, what: what.to_owned(), why: why.to_owned() });
    }

    /// Notes the parameters of a part that is now fixed.
    fn note_formulas(&mut self, node: &Node, deep: bool) {
        let numbers: Vec<&Num> = match &node.kind {
            Kind::Cube { size: v, .. } | Kind::Translate(v) | Kind::Rotate(v) | Kind::Scale(v) => v.iter().collect(),
            Kind::Sphere { r, .. } => vec![r],
            Kind::Cylinder { h, r1, r2, .. } => vec![h, r1, r2],
            _ => Vec::new(),
        };
        for s in numbers.iter().filter_map(|n| n.s.as_ref()) {
            s.params(&mut self.shaped);
        }
        if deep {
            node.children.iter().for_each(|c| self.note_formulas(c, true));
        }
    }

    fn solid(&mut self, node: &Node, chain: &[&Node], what: &str) -> Result<String, ScadError> {
        let solid = self.builder.solid(&wrap(node, chain))?;
        // Edges shorter than Open CASCADE's tolerance of 1e-7 mm make a solid
        // it calls invalid.
        let solid = solid.simplify(solid.get_tolerance().max(1e-5));
        let made = if self.names.fusion {
            super::step::write(&mesh_of(&solid), "Solid", true).map(|x| brep::Solid {
                text: x.text,
                faces: x.report.faces,
                touching: x.report.touching,
            })
        } else {
            brep::write(&mesh_of(&solid))
        };
        let made = made.map_err(|e| ScadError {
            kind: ErrorKind::Runtime,
            text: format!("{} cannot be written as a solid: {e}", node.name()),
            line: node.line,
            file: None,
        })?;
        self.report.faces += made.faces;
        if made.touching {
            let at = if node.line > 0 { format!("line {}: ", node.line) } else { String::new() };
            let text = format!(
                "{at}parts of {what} meet along a mere edge; {} may call that solid invalid. Let them overlap a little",
                self.target()
            );
            self.report.notes.push(text);
        }
        let color = self.color.map(|c| [c[0], c[1], c[2]].map(|v| (f64::from(v) * 1e4).round() / 1e4));
        let body = schema::BaseBody { name: "Solid".into(), color, brep: schema::Brep::new(&made.text) };
        let uid = self.feature("Base", Def::Base { source: self.source.clone(), bodies: vec![body] });
        Ok(format!("{uid}.b0"))
    }

    // ---- parameters ----

    fn user_parameters(&mut self, params: &[Parameter]) -> Vec<schema::Parameter> {
        let mut out = Vec::new();
        for p in params {
            let key: Arc<str> = p.name.as_str().into();
            let (drives, shaped) = (self.driving.contains(&key), self.shaped.contains(&key));
            let comment = match (drives, shaped) {
                (true, false) => "",
                (true, true) => "Also shapes parts that are fixed in this file",
                _ => "Reference only: changing it does not change this file's geometry",
            };
            let list = match (drives, shaped) {
                (true, false) => &mut self.report.driving,
                (true, true) => &mut self.report.partly,
                _ => &mut self.report.reference,
            };
            list.push(p.name.clone());
            let base = |w: &mut Self, element: Option<u8>| {
                let name = w.names.parameter(&p.name, element);
                let plain = p.name == name;
                schema::Parameter {
                    label: match (plain, element) {
                        (true, _) => String::new(),
                        (_, Some(i)) => format!("{} {}", p.label(), AXES[usize::from(i.min(3))]),
                        _ => p.name.clone(),
                    },
                    name,
                    comment: comment.to_owned(),
                    published: p.place == Place::Normal,
                    group: p.group.replace('/', "-"),
                    help: p.description.clone().unwrap_or_default(),
                    ..Default::default()
                }
            };
            let number = |w: &mut Self, element: Option<u8>, v: f64, i: usize| {
                let mut q = schema::Parameter { expression: number_text(v, None), value: v, ..base(w, element) };
                if let Control::Slider { ranges, source: RangeSource::Annotated } = &p.control
                    && let Some(r) = ranges.get(i)
                    && r.max > r.min
                {
                    // MitCad moves a value to its limits and steps, so they
                    // must admit the value as it is.
                    let (min, max) = (r.min.min(v), r.max.max(v));
                    let steps = (v - min) / r.step;
                    q.min = Some(number_text(min, None));
                    q.max = Some(number_text(max, None));
                    q.step = ((steps - steps.round()).abs() < 1e-9).then(|| number_text(r.step, None));
                    q.widget = Some("slider");
                }
                q
            };
            match &p.value {
                ParamValue::Num(v) => match &p.control {
                    Control::Dropdown(choices) => {
                        let mut q = number(self, None, *v, 0);
                        let mut values: Vec<String> = Vec::new();
                        for c in choices {
                            if let ParamValue::Num(n) = c.value {
                                let t = number_text(n, None);
                                if t != c.label {
                                    q.value_labels.insert(t.clone(), c.label.clone().into());
                                }
                                if !values.contains(&t) {
                                    values.push(t);
                                }
                            }
                        }
                        if !values.contains(&q.expression) {
                            values.push(q.expression.clone());
                        }
                        q.values = Some(values);
                        q.value_type = Some("choice");
                        out.push(q);
                    }
                    _ => out.push(number(self, None, *v, 0)),
                },
                ParamValue::Vector(v) => {
                    for (i, v) in v.iter().enumerate() {
                        out.push(number(self, Some(i as u8), *v, i));
                    }
                }
                ParamValue::Bool(b) => out.push(schema::Parameter {
                    expression: u8::from(*b).to_string(),
                    value: f64::from(u8::from(*b)),
                    value_type: Some("boolean"),
                    ..base(self, None)
                }),
                ParamValue::Str(s) => {
                    let quote = |s: &str| format!("'{}'", s.replace('\'', "''").replace(['\n', '\r', '\t'], " "));
                    let mut q = schema::Parameter { expression: quote(s), unit: "Text", ..base(self, None) };
                    if let Control::Dropdown(choices) = &p.control {
                        let mut values: Vec<String> = Vec::new();
                        for c in choices {
                            if let ParamValue::Str(v) = &c.value {
                                let t = quote(v);
                                if *v != c.label {
                                    q.value_labels.insert(t.clone(), c.label.clone().into());
                                }
                                if !values.contains(&t) {
                                    values.push(t);
                                }
                            }
                        }
                        if !values.contains(&q.expression) {
                            values.push(q.expression.clone());
                        }
                        q.values = Some(values);
                        q.value_type = Some("choice");
                    }
                    out.push(q);
                }
                ParamValue::Other(_) => {
                    let text = format!("“{}” is not written: {} has no parameter of its kind", p.name, self.target());
                    self.report.notes.push(text);
                    self.names.parameter(&p.name, None);
                }
            }
        }
        out
    }
}

fn signed_volume(m: &TriMesh) -> f64 {
    let six = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| m.verts[i as usize]);
        a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0])
    };
    m.tris.iter().map(six).sum::<f64>() / 6.0
}

/// How many basic shapes a part has.
fn shapes(n: &Node) -> usize {
    usize::from(n.children.is_empty()) + n.children.iter().map(shapes).sum::<usize>()
}

/// The parts that stand side by side at the top of the design, with the
/// transforms around them. Coloured groups stay whole.
fn flatten<'a>(n: &'a Node, chain: &mut Vec<&'a Node>, out: &mut Vec<(Vec<&'a Node>, &'a Node)>) {
    if n.modifiers.background {
        return;
    }
    let transform = n.matrix().is_some();
    if transform || matches!(n.kind, Kind::Group | Kind::Union) {
        if transform {
            chain.push(n);
        }
        n.children.iter().for_each(|c| flatten(c, chain, out));
        if transform {
            chain.pop();
        }
    } else {
        out.push((chain.clone(), n));
    }
}

/// The node inside its transforms again.
fn wrap(node: &Node, chain: &[&Node]) -> Node {
    chain.iter().rev().fold(node.clone(), |inner, t| Node::new(t.kind.clone(), vec![inner], t.line))
}
