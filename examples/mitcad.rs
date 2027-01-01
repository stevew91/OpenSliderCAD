//! `cargo run --release --example mitcad -- [--faceted] out-folder file.scad...`
//! Development only.

use std::path::Path;

use open_slider_cad::export::mitcad::{Mode, export};
use open_slider_cad::geom::Builder;
use open_slider_cad::scad::{DiskLoader, eval};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = if args.iter().any(|a| a == "--faceted") { Mode::Faceted } else { Mode::Hybrid };
    let mut args = args.into_iter().filter(|a| !a.starts_with("--"));
    let out = args.next().expect("an output folder");
    for file in args {
        let path = Path::new(&file);
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(path).expect("a script");
        match export(&text, path, &[], mode, &DiskLoader, None) {
            Err(e) => println!("SKIP {name}: {e}"),
            Ok(x) => {
                std::fs::write(Path::new(&out).join(format!("{name}.mitcad")), &x.json).expect("written");
                let options = eval::Options::default();
                let design = eval::evaluate(&text, path, &options, &DiskLoader).expect("evaluated");
                let volume = Builder::default().solid(&design.root).expect("a solid").volume();
                let f = open_slider_cad::export::fusion::export(&text, path, &[], &DiskLoader, None).expect("fusion");
                open_slider_cad::export::fusion::save(&f, Path::new(&out), &name).expect("written");
                for (round, end) in [(true, "step"), (false, "flat.step")] {
                    let s = open_slider_cad::export::step::export(&text, path, &[], round, &DiskLoader, None).expect("step");
                    std::fs::write(Path::new(&out).join(format!("{name}.{end}")), s.text).expect("written");
                    println!("       {end}: {:?}", s.report);
                }
                std::fs::write(Path::new(&out).join(format!("{name}.volume")), volume.to_string()).expect("written");
                let r = &x.report;
                println!(
                    "OK   {name:20} live {:3}, fixed {:2}, faces {:5}, {} KB, driving {:?}, partly {:?}, reference {:?}",
                    r.live, r.fixed.len(), r.faces, x.json.len() / 1024, r.driving, r.partly, r.reference
                );
                for f in &r.fixed {
                    println!("       line {}: {}: {}", f.line, f.what, f.why);
                }
                r.notes.iter().for_each(|n| println!("       {n}"));
            }
        }
    }
}
