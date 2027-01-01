//! `mitcad-check <file.mitcad>...`: opens each file with MitCad 0.98.0's own
//! loader, rebuilds its features with MitCad's mock geometry kernel, and
//! reports what MitCad says about it.

use std::path::Path;

use mitcad_model::Document;
use mitcad_model_testkit::MockKernel;

fn main() {
    let mut bad = 0;
    for file in std::env::args().skip(1) {
        match Document::load_design(Path::new(&file), MockKernel::default()) {
            Err(e) => {
                bad += 1;
                println!("REFUSED {file}: {e}");
            }
            Ok(mut doc) => {
                let stats = doc.recompute();
                println!("OPENED  {file}: {} bodies", doc.bodies().len());
                for w in doc.load_warnings() {
                    println!("        warning: {w}");
                }
                if let Some(e) = &stats.error {
                    // The mock kernel has no real geometry, so it cannot read
                    // an embedded solid. Everything before it was rebuilt.
                    let text = format!("{e:?}");
                    if text.contains("not mock data") {
                        println!("        (has fixed solids, which this check cannot rebuild)");
                    } else {
                        bad += 1;
                        println!("        rebuild failed: {text}");
                    }
                }
            }
        }
    }
    std::process::exit(i32::from(bad > 0));
}
