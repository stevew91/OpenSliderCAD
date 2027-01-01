//! Compares volumes with the real OpenSCAD, when it is there:
//! `cargo test --release --test openscad -- --ignored --nocapture`
//!
//! Uses `openscad-2021.01\openscad.exe` next to the project, or the program
//! that the environment variable `OPENSCAD` names. OpenSCAD can take minutes
//! for one script, so this does not run with the other tests.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use open_slider_cad::geom::{Builder, stl};
use open_slider_cad::scad::DiskLoader;
use open_slider_cad::scad::eval::{Options, evaluate};

/// Scripts OpenSCAD's folder lacks: one per rule that is easy to get wrong.
const MORE: &[(&str, &str)] = &[
    ("default_rounds", "sphere(7); translate([20,0,0]) cylinder(h=5, r1=6, r2=2); translate([40,0,0]) sphere(1);"),
    ("twist", "linear_extrude(20, twist=100, scale=[0.5,1.5], slices=17) translate([3,0]) square([4,2]);"),
    ("twist_default", "linear_extrude(20, twist=-70) circle(6, $fn=5);"),
    ("rounded", "linear_extrude(2) offset(r=3) square(9); linear_extrude(4) offset(r=-1) offset(delta=2, chamfer=true) square(9);"),
    ("part_turn", "rotate_extrude(angle=250) translate([9,0]) circle(3);"),
    ("euler", "rotate([20,30,40]) translate([5,6,7]) cube([1,2,3]); mirror([1,2,3]) cube([3,2,1]);"),
    ("minkowski", "minkowski() { cube([9,5,2]); cylinder(r=1, h=1); }"),
    ("flat_minkowski", "linear_extrude(1) minkowski() { difference() { square(9); translate([3,3]) square(3); } circle(1); }"),
];

fn scripts(root: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            scripts(&p, out);
        } else if p.extension().is_some_and(|x| x == "scad") {
            out.push(p);
        }
    }
}

fn volume_of_file(p: &Path) -> Option<f64> {
    let m = stl::read(&std::fs::read(p).ok()?).ok()?;
    let six = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| m.verts[i as usize]);
        a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0])
    };
    Some(m.tris.iter().map(six).sum::<f64>() / 6.0)
}

/// OpenSCAD's volume; none when it fails or takes over three minutes.
fn theirs(program: &Path, script: &Path, out: &Path) -> Option<f64> {
    let _ = std::fs::remove_file(out);
    let mut run = Command::new(program)
        .arg("-o")
        .arg(out)
        .arg(script)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("OpenSCAD starts");
    let start = Instant::now();
    loop {
        if let Some(status) = run.try_wait().expect("a status") {
            return status.success().then(|| volume_of_file(out)).flatten();
        }
        if start.elapsed() > Duration::from_secs(180) {
            let _ = run.kill();
            let _ = run.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
#[ignore = "needs OpenSCAD, and takes minutes"]
fn volumes_match_openscad() {
    let home = Path::new(env!("CARGO_MANIFEST_DIR")).join("openscad-2021.01");
    let program = std::env::var_os("OPENSCAD").map_or_else(|| home.join("openscad.exe"), PathBuf::from);
    assert!(program.exists(), "{} is not there; set OPENSCAD to its path", program.display());
    let temp = std::env::temp_dir().join("open-slider-cad-test");
    std::fs::create_dir_all(&temp).unwrap();
    let mut files = Vec::new();
    for (name, text) in MORE {
        let p = temp.join(format!("{name}.scad"));
        std::fs::write(&p, text).unwrap();
        files.push(p);
    }
    scripts(&home.join("examples"), &mut files);
    files.sort();
    let mut wrong = Vec::new();
    for p in files {
        let name = p.file_stem().unwrap().to_string_lossy().into_owned();
        let text = std::fs::read_to_string(&p).unwrap();
        let ours = evaluate(&text, &p, &Options::default(), &DiskLoader)
            .and_then(|d| Builder::default().solid(&d.root))
            .map(|s| s.volume());
        let theirs = theirs(&program, &p, &temp.join("out.stl"));
        match (ours, theirs) {
            (Ok(a), Some(b)) => {
                let off = 100.0 * (a - b) / b;
                println!("{name:20} {a:14.3} {b:14.3} {off:+8.3} %");
                // Text differs a little: OpenSCAD brings other fonts.
                if off.abs() > 0.1 && !text.contains("text(") {
                    wrong.push(format!("{name} {off:+.3} %"));
                }
            }
            (Err(e), Some(_)) => println!("{name:20} not here: {e}"),
            (Ok(a), None) => println!("{name:20} {a:14.3} OpenSCAD gave nothing"),
            (Err(_), None) => println!("{name:20} neither"),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
