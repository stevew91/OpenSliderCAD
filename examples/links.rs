//! Development only: how long the search for linked surfaces takes.
use std::time::Instant;
use open_slider_cad::geom::skin::Skin;
use open_slider_cad::geom::{Builder, CancelToken};
use open_slider_cad::links::find;
use open_slider_cad::scad::DiskLoader;
use open_slider_cad::scad::eval::{Options, evaluate};

fn main() {
    for f in std::env::args().skip(1) {
        let path = std::path::PathBuf::from(&f);
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let options = Options { preview: true, ..Default::default() };
        let start = Instant::now();
        let Ok(d) = evaluate(&text, &path, &options, &DiskLoader) else { continue };
        let Ok(m) = Builder::default().model(&d.root) else { continue };
        let once = start.elapsed();
        let start = Instant::now();
        let skin = Skin::of(&m);
        let skinned = start.elapsed();
        let start = Instant::now();
        let mut keys = Vec::new();
        find(&text, &path, &[], &skin, &CancelToken::new(), |k, v| {
            keys.push(format!("{}{}:{}", k.name, k.part.map_or(String::new(), |p| format!(".{p}")), v.map_or(-1, |v| v.len() as i64)));
            true
        });
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        println!("{name:18} model {:4} ms, surfaces {:3} ms, search {:5} ms, {} of {} triangles; {}", once.as_millis(), skinned.as_millis(), start.elapsed().as_millis(), skin.surfaces(), skin.triangles(), keys.join(" "));
    }
}
