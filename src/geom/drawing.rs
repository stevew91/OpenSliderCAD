//! A model as the graphics card takes it: triangles with flat normals, and
//! the edges that make a shape readable.

use std::collections::HashMap;

use super::{Model, Role, normal};

/// Bytes of one triangle corner: three `f32`, a normal in four `i8`, a colour
/// in four `u8`.
pub const VERTEX: usize = 20;

/// Edges between faces that meet at a sharper angle than this are drawn.
const SHARP: f64 = 0.94; // cosine of 20 degrees

#[derive(Debug, Clone, Default)]
pub struct Drawing {
    /// Corners of solid parts, [`VERTEX`] bytes each.
    pub solid: Vec<u8>,
    /// Corners of parts one can look through.
    pub clear: Vec<u8>,
    /// Ends of edges, three `f32` each.
    pub edges: Vec<u8>,
}

/// One triangle as the graphics card takes it.
pub fn corner_bytes(into: &mut Vec<u8>, corners: &[[f64; 3]; 3], normal: [f64; 3], color: [u8; 4]) {
    let n = normal.map(|v| (v * 127.0).round() as i8 as u8);
    for c in corners {
        c.iter().for_each(|v| into.extend((*v as f32).to_le_bytes()));
        into.extend([n[0], n[1], n[2], 0]);
        into.extend(color);
    }
}

impl Drawing {
    pub fn of(model: &Model) -> Drawing {
        let mut out = Drawing::default();
        for part in &model.parts {
            // A colour with no opacity stands for the theme's own colour.
            let color = match (part.role, part.color) {
                (Role::Highlight, _) => [255, 81, 81, 128],
                (Role::Background, _) => [140, 140, 150, 70],
                (_, Some(c)) => {
                    let c = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                    // Nothing to see, as in OpenSCAD.
                    if c[3] == 0 {
                        continue;
                    }
                    c
                }
                (_, None) => [0; 4],
            };
            let into = if color[3] == 0 || color[3] == 255 { &mut out.solid } else { &mut out.clear };
            let mesh = &part.mesh;
            let at = |i: u32| mesh.verts[i as usize];
            let normals: Vec<[f64; 3]> = mesh.tris.iter().map(|t| normal(t.map(at))).collect();
            into.reserve(mesh.tris.len() * 3 * VERTEX);
            for (t, n) in mesh.tris.iter().zip(&normals) {
                corner_bytes(into, &t.map(at), *n, color);
            }
            if part.role == Role::Background {
                continue;
            }
            let mut other: HashMap<(u32, u32), usize> = HashMap::with_capacity(mesh.tris.len() * 2);
            for (f, t) in mesh.tris.iter().enumerate() {
                for k in 0..3 {
                    let (a, b) = (t[k], t[(k + 1) % 3]);
                    let Some(g) = other.remove(&(b, a)) else {
                        other.insert((a, b), f);
                        continue;
                    };
                    let (n, m) = (normals[f], normals[g]);
                    if n[0] * m[0] + n[1] * m[1] + n[2] * m[2] < SHARP {
                        for i in [a, b] {
                            at(i).iter().for_each(|v| out.edges.extend((*v as f32).to_le_bytes()));
                        }
                    }
                }
            }
        }
        out
    }
}
