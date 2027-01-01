//! STL files, binary and text.

use std::collections::HashMap;

use crate::scad::node::TriMesh;

/// Reads either kind. Corners at the same place become one.
pub fn read(bytes: &[u8]) -> Result<TriMesh, String> {
    let count = bytes.get(80..84).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let mut mesh = Welder::default();
    if let Some(n) = count
        && bytes.len() == 84 + n * 50
    {
        for t in bytes[84..].chunks_exact(50) {
            let f = |i: usize| f64::from(f32::from_le_bytes([t[i], t[i + 1], t[i + 2], t[i + 3]]));
            mesh.triangle([12, 24, 36].map(|c| [f(c), f(c + 4), f(c + 8)]));
        }
    } else {
        let text = String::from_utf8_lossy(bytes);
        let mut corners = Vec::with_capacity(3);
        for line in text.lines() {
            let mut words = line.split_whitespace();
            if words.next() != Some("vertex") {
                continue;
            }
            let v: Vec<f64> = words.filter_map(|w| w.parse().ok()).collect();
            let [x, y, z] = v[..] else {
                return Err("this STL file has a vertex without three numbers".into());
            };
            corners.push([x, y, z]);
            if let [a, b, c] = corners[..] {
                mesh.triangle([a, b, c]);
                corners.clear();
            }
        }
    }
    if mesh.0.tris.is_empty() {
        return Err("this is no STL file, or it has no triangles".into());
    }
    if mesh.0.verts.iter().flatten().any(|v| !v.is_finite()) {
        return Err("this STL file has coordinates that are no numbers".into());
    }
    Ok(mesh.0)
}

/// Builds a mesh from loose triangles, joining equal corners.
#[derive(Default)]
pub struct Welder(pub TriMesh, HashMap<[u64; 3], u32>);

impl Welder {
    pub fn vertex(&mut self, p: [f64; 3]) -> u32 {
        // + 0.0 makes -0.0 and 0.0 one place.
        let p = p.map(|v| v + 0.0);
        *self.1.entry(p.map(f64::to_bits)).or_insert_with(|| {
            self.0.verts.push(p);
            self.0.verts.len() as u32 - 1
        })
    }
    /// Adds a triangle unless two of its corners are one.
    pub fn triangle(&mut self, t: [[f64; 3]; 3]) {
        let t = t.map(|p| self.vertex(p));
        if t[0] != t[1] && t[1] != t[2] && t[0] != t[2] {
            self.0.tris.push(t);
        }
    }
}

/// A binary STL file.
pub fn write(mesh: &TriMesh) -> Vec<u8> {
    let mut out = Vec::with_capacity(84 + mesh.tris.len() * 50);
    let mut header = [0u8; 80];
    header[..13].copy_from_slice(b"OpenSliderCAD");
    out.extend(header);
    out.extend((mesh.tris.len() as u32).to_le_bytes());
    for t in &mesh.tris {
        let p = t.map(|i| mesh.verts[i as usize]);
        for v in [super::normal(p), p[0], p[1], p[2]].iter().flatten() {
            out.extend((*v as f32).to_le_bytes());
        }
        out.extend([0, 0]);
    }
    out
}
