//! Writes a script that rebuilds the design in Autodesk Fusion, with its
//! parameters, and saves it there as an `.f3d` file.
//!
//! The `.f3d` format is Autodesk's own and only Fusion writes it, so Fusion
//! does that part itself, through its documented API.

use std::path::{Path, PathBuf};

use super::mitcad::{Mode, Report, features};
use crate::geom::CancelToken;
use crate::scad::{ErrorKind, FileLoader, ScadError};

const SCRIPT: &str = include_str!("fusion.py");

pub struct Export {
    pub script: String,
    pub manifest: String,
    pub report: Report,
}

/// Exports the script `text`, which is at `path`.
pub fn export(
    text: &str,
    path: &Path,
    libraries: &[PathBuf],
    loader: &(dyn FileLoader + Sync),
    cancel: Option<CancelToken>,
) -> Result<Export, ScadError> {
    let (file, report) = features(text, path, libraries, Mode::Hybrid, loader, cancel, true)?;
    let fail = |e: serde_json::Error| ScadError { kind: ErrorKind::Runtime, text: e.to_string(), line: 0, file: None };
    // Twice: the design as JSON, and that as a text of the script. JSON's
    // way of writing a text is also Python's, once it is all ASCII.
    let json = serde_json::to_string(&file).map_err(fail)?;
    let literal = ascii(&serde_json::to_string(&json).map_err(fail)?);
    let manifest = serde_json::json!({
        "autodeskProduct": "Fusion",
        "type": "script",
        "id": "",
        "author": "Open Slider CAD",
        "description": { "": "Builds a design made with Open Slider CAD and saves it as .f3d" },
        "supportedOS": "windows|mac",
        "editEnabled": true
    });
    Ok(Export { script: SCRIPT.replace("\"@DESIGN@\"", &literal), manifest: format!("{manifest:#}\n"), report })
}

fn ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut units = [0; 2];
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            c.encode_utf16(&mut units).iter().for_each(|u| out.push_str(&format!("\\u{u:04x}")));
        }
    }
    out
}

/// A name that Fusion takes for a script, from a file's name.
pub fn name(file: &str) -> String {
    let stem = Path::new(file).file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned());
    let plain: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    if plain.chars().any(|c| c.is_ascii_alphanumeric()) { plain } else { "design".into() }
}

/// Fusion wants a folder with a script and a manifest of the same name.
/// Writes it, and returns the script's path.
pub fn save(x: &Export, folder: &Path, name: &str) -> std::io::Result<PathBuf> {
    let folder = folder.join(name);
    std::fs::create_dir_all(&folder)?;
    let script = folder.join(format!("{name}.py"));
    std::fs::write(&script, &x.script)?;
    std::fs::write(folder.join(format!("{name}.manifest")), &x.manifest)?;
    Ok(script)
}
