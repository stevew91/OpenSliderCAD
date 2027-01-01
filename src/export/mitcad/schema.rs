//! The parts of MitCad 0.98.0's design file, version 2, that are written
//! here. MitCad refuses fields it does not know, so nothing else may appear.

use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct File {
    pub format: &'static str,
    pub version: u32,
    pub units: Units,
    pub parameters: Vec<Parameter>,
    pub features: Vec<Feature>,
    pub bodies: Vec<Body>,
}

#[derive(Debug, Serialize)]
pub struct Units {
    pub length: &'static str,
    pub angle: &'static str,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct Parameter {
    pub name: String,
    pub expression: String,
    /// `mm`, `deg`, `Text`, or empty for a plain number.
    pub unit: &'static str,
    /// In mm or radians. MitCad works it out again from the expression.
    pub value: f64,
    pub comment: String,
    /// The feature whose dimension it is; none for a user's parameter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub published: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub group: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub value_type: Option<&'static str>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub help: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub widget: Option<&'static str>,
    #[serde(skip_serializing_if = "serde_json::Map::is_empty")]
    pub value_labels: serde_json::Map<String, serde_json::Value>,
}

#[derive(Debug, Serialize)]
pub struct Feature {
    pub uid: String,
    pub name: String,
    #[serde(flatten)]
    pub def: Def,
}

/// A coordinate: a number, or the name of a parameter.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum Coord {
    Number(f64),
    Parameter(String),
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Plane {
    Named(&'static str),
    Fixed { origin: [f64; 3], normal: [f64; 3], x_axis: [f64; 3] },
}

/// Dimensions are parameter names.
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Def {
    Box {
        plane: Plane,
        corner: [Coord; 2],
        length: String,
        width: String,
        height: String,
        #[serde(skip_serializing_if = "is_false")]
        symmetric: bool,
        operation: &'static str,
    },
    Cylinder {
        plane: Plane,
        center: [Coord; 2],
        diameter: String,
        height: String,
        #[serde(skip_serializing_if = "is_false")]
        symmetric: bool,
        operation: &'static str,
    },
    Cone {
        plane: Plane,
        center: [Coord; 2],
        radius: String,
        top_radius: String,
        height: String,
        #[serde(skip_serializing_if = "is_false")]
        symmetric: bool,
        operation: &'static str,
    },
    Sphere {
        plane: Plane,
        center: [Coord; 2],
        diameter: String,
        operation: &'static str,
    },
    Move {
        bodies: Vec<String>,
        transform: Transform,
    },
    Scale {
        bodies: Vec<String>,
        point: &'static str,
        scale: Scaling,
    },
    Combine {
        target: String,
        tools: Vec<String>,
        operation: &'static str,
        #[serde(skip_serializing_if = "is_false")]
        one_body: bool,
    },
    Base {
        source: String,
        bodies: Vec<BaseBody>,
    },
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Transform {
    TranslateXyz { x: String, y: String, z: String },
    /// About X, then Y, then Z, through the origin.
    FreeValues {
        x: String,
        y: String,
        z: String,
        x_angle: String,
        y_angle: String,
        z_angle: String,
        pivot: [f64; 3],
        pivot_kind: &'static str,
    },
    Free { matrix: [[f64; 4]; 3] },
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Scaling {
    Uniform { factor: String },
}

#[derive(Debug, Serialize)]
pub struct BaseBody {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<[f64; 3]>,
    pub brep: Brep,
}

#[derive(Debug, Serialize)]
pub struct Brep {
    pub format: &'static str,
    pub compression: &'static str,
    /// Of the data before it was compressed.
    pub size: usize,
    pub data: String,
}

impl Brep {
    pub fn new(text: &str) -> Self {
        Brep {
            format: "occt",
            compression: "zlib",
            size: text.len(),
            data: base64(&miniz_oxide::deflate::compress_to_vec_zlib(text.as_bytes(), 6)),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Body {
    pub uid: String,
    pub name: String,
}

fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = u32::from(c[0]) << 16 | u32::from(*c.get(1).unwrap_or(&0)) << 8 | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= c.len() { ABC[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_as_rfc_4648() {
        for (a, b) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(super::base64(a.as_bytes()), b);
        }
    }
}
