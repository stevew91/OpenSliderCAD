//! `cargo run --release --example render -- file.scad...`: evaluates scripts
//! and prints what came out. Development only.

use std::path::Path;
use std::time::Instant;

use open_slider_cad::geom::Builder;
use open_slider_cad::scad::{DiskLoader, Level, eval};

fn main() {
    let quiet = std::env::args().any(|a| a == "-q");
    for file in std::env::args().skip(1).filter(|a| a != "-q") {
        let name = Path::new(&file).file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let text = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) => {
                println!("{name}: {e}");
                continue;
            }
        };
        let start = Instant::now();
        let options = eval::Options { preview: true, ..Default::default() };
        let design = match eval::evaluate(&text, Path::new(&file), &options, &DiskLoader) {
            Ok(d) => d,
            Err(e) => {
                println!("{name:22} {:?}: {e}", e.kind);
                continue;
            }
        };
        let parsed = start.elapsed();
        let mut b = Builder::default();
        match b.model(&design.root) {
            Err(e) => println!("{name:22} {:?}: {e}", e.kind),
            Ok(m) => {
                let shown = start.elapsed();
                let volume = if m.flat || m.parts.is_empty() {
                    if m.flat { "2D".into() } else { "empty".into() }
                } else {
                    match b.solid(&design.root) {
                        Ok(s) => format!("volume {:.3}", s.volume()),
                        Err(e) => format!("no solid: {e}"),
                    }
                };
                let size = m.bounds.map_or(String::new(), |(a, b)| {
                    format!("{:.3} x {:.3} x {:.3}", b[0] - a[0], b[1] - a[1], b[2] - a[2])
                });
                println!(
                    "{name:22} {:3} parts {:6} tris  {size:28} {volume}  [eval {:.0?}, shown {:.0?}, union {:.0?}]",
                    m.parts.len(),
                    m.triangles(),
                    parsed,
                    shown,
                    start.elapsed()
                );
            }
        }
        for m in design.messages.iter().chain(&b.messages).filter(|m| !quiet && m.level != Level::Echo) {
            println!("    line {}: {}", m.line, m.text);
        }
    }
}
