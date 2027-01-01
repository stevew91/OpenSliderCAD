//! Longer work outside the window's thread: exports and OpenSCAD itself.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use eframe::egui;

use crate::export::mitcad::{Export, Mode, export};
use crate::export::{fusion, step};
use crate::geom::drawing::Drawing;
use crate::geom::{Builder, CancelToken, MeshPart, Model, Role, mesh_of, stl};
use crate::scad::eval::{Options, evaluate};
use crate::scad::{DiskLoader, ScadError};

/// Work that gives one result. Dropping it stops it.
pub struct Job<T> {
    result: Receiver<T>,
    cancel: CancelToken,
}

impl<T: Send + 'static> Job<T> {
    pub fn start(ctx: &egui::Context, work: impl FnOnce(CancelToken) -> T + Send + 'static) -> Self {
        let (send, result) = channel();
        let cancel = CancelToken::new();
        let (token, ctx) = (cancel.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = send.send(work(token));
            ctx.request_repaint();
        });
        Job { result, cancel }
    }

    pub fn poll(&self) -> Option<T> {
        self.result.try_recv().ok()
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Clone)]
pub struct Script {
    pub text: String,
    pub path: PathBuf,
    pub libraries: Vec<PathBuf>,
}

pub fn mitcad(s: &Script, mode: Mode, cancel: CancelToken) -> Result<Export, ScadError> {
    export(&s.text, &s.path, &s.libraries, mode, &DiskLoader, Some(cancel))
}

pub fn step(s: &Script, round: bool, cancel: CancelToken) -> Result<step::Export, ScadError> {
    step::export(&s.text, &s.path, &s.libraries, round, &DiskLoader, Some(cancel))
}

pub fn fusion(s: &Script, cancel: CancelToken) -> Result<fusion::Export, ScadError> {
    fusion::export(&s.text, &s.path, &s.libraries, &DiskLoader, Some(cancel))
}

/// The design as a binary STL file.
pub fn stl_bytes(s: &Script, cancel: CancelToken) -> Result<Vec<u8>, ScadError> {
    let options = Options { cancel: Some(cancel.clone()), libraries: s.libraries.clone(), ..Default::default() };
    let design = evaluate(&s.text, &s.path, &options, &DiskLoader)?;
    let mut b = Builder::default();
    b.set_cancel(Some(cancel));
    let root = design.root.marked_root().unwrap_or(&design.root);
    Ok(stl::write(&mesh_of(&b.solid(root)?)))
}

/// Files that are deleted again.
struct Gone(Vec<PathBuf>);

impl Drop for Gone {
    fn drop(&mut self) {
        self.0.iter().for_each(|p| drop(std::fs::remove_file(p)));
    }
}

/// Lets a local OpenSCAD calculate the script.
pub fn openscad(program: &Path, s: &Script, cancel: &CancelToken) -> Result<(Model, Drawing), String> {
    let mark = format!("osc-{}", std::process::id());
    // Beside the script, because imports are looked up from there.
    let folder = s.path.parent().filter(|p| p.is_dir()).map_or_else(std::env::temp_dir, Path::to_owned);
    let script = folder.join(format!("~{mark}.scad"));
    let out = std::env::temp_dir().join(format!("{mark}.stl"));
    let _gone = Gone(vec![script.clone(), out.clone()]);
    std::fs::write(&script, &s.text).map_err(|e| format!("{} cannot be written: {e}", script.display()))?;
    let mut run = Command::new(program);
    run.arg("-o").arg(&out).arg(&script).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if !s.libraries.is_empty()
        && let Ok(all) = std::env::join_paths(&s.libraries)
    {
        run.env("OPENSCADPATH", all);
    }
    let mut child = run.spawn().map_err(|e| format!("OpenSCAD does not start: {e}"))?;
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cancelled".into());
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    if !status.success() {
        return Err("OpenSCAD could not calculate this script either".into());
    }
    let bytes = std::fs::read(&out).map_err(|e| format!("OpenSCAD's result cannot be read: {e}"))?;
    let mesh = stl::read(&bytes)?;
    let corner = |pick: fn(f64, f64) -> f64| {
        mesh.verts.iter().copied().reduce(|a, b| [pick(a[0], b[0]), pick(a[1], b[1]), pick(a[2], b[2])])
    };
    let bounds = corner(f64::min).zip(corner(f64::max));
    let model = Model { parts: vec![MeshPart { mesh, color: None, role: Role::Normal }], flat: false, bounds };
    let drawing = Drawing::of(&model);
    Ok((model, drawing))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn another_program_calculates_and_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("osc-jobs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("stand-in");
        let s = Script { text: "cube([2,3,4]);".into(), path: dir.join("a.scad"), libraries: Vec::new() };
        let made = dir.join("made.stl");
        std::fs::write(&made, stl_bytes(&s, CancelToken::new()).unwrap()).unwrap();
        // Called as: -o out.stl script.scad
        let text = format!("#!/bin/sh\ngrep -q 'cube(\\[2,3,4\\])' \"$3\" && cp '{}' \"$2\"\n", made.display());
        std::fs::write(&program, text).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (m, d) = openscad(&program, &s, &CancelToken::new()).unwrap();
        assert_eq!(m.bounds, Some(([0.0; 3], [2.0, 3.0, 4.0])));
        assert!(!d.solid.is_empty() && d.edges.len() == 12 * 24);
        let other = Script { text: "sphere(1);".into(), ..s.clone() };
        assert!(openscad(&program, &other, &CancelToken::new()).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
