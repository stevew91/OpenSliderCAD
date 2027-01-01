//! Volumes and sizes that can be worked out by hand.

use std::path::Path;

use open_slider_cad::geom::{Builder, Model, Role};
use open_slider_cad::scad::eval::{Options, evaluate};
use open_slider_cad::scad::{DiskLoader, ScadError};

fn design(text: &str) -> open_slider_cad::scad::node::Node {
    evaluate(text, Path::new("tests/m.scad"), &Options::default(), &DiskLoader).unwrap_or_else(|e| panic!("{e}")).root
}

fn volume(text: &str) -> f64 {
    Builder::default().solid(&design(text)).unwrap_or_else(|e| panic!("{text}: {e}")).volume()
}

fn model(text: &str) -> Model {
    Builder::default().model(&design(text)).unwrap()
}

fn fails(text: &str) -> ScadError {
    Builder::default().solid(&design(text)).err().unwrap()
}

/// The area of OpenSCAD's circle: a polygon with `n` corners on it.
fn disc(r: f64, n: f64) -> f64 {
    n / 2.0 * r * r * (std::f64::consts::TAU / n).sin()
}

#[test]
fn volumes() {
    let cases: &[(&str, f64)] = &[
        ("cube(10);", 1000.0),
        ("cube([1,2,3], center=true);", 6.0),
        ("cylinder(h=10, r=5, $fn=6);", disc(5.0, 6.0) * 10.0),
        ("cylinder(h=10, d=10, $fn=50);", disc(5.0, 50.0) * 10.0),
        // $fa and $fs: 360/12 = 30, 2 pi 5 / 2 = 15.7, so 16 pieces.
        ("cylinder(h=1, r=5);", disc(5.0, 16.0)),
        ("cylinder(h=9, r1=6, r2=0, $fn=4);", disc(6.0, 4.0) * 3.0),
        ("cylinder(h=9, r1=0, r2=6, $fn=4);", disc(6.0, 4.0) * 3.0),
        ("cylinder(h=6, r1=4, r2=2, $fn=8);", (disc(4.0, 8.0) + disc(2.0, 8.0) + (disc(4.0, 8.0) * disc(2.0, 8.0)).sqrt()) * 2.0),
        ("translate([5,0,0]) cube(10); cube(10);", 1500.0),
        ("cube(10); translate([10,0,0]) cube(10);", 2000.0),
        ("cube(10); translate([50,0,0]) cube(10);", 2000.0),
        ("difference() { cube(10); translate([2,2,-1]) cube([6,6,12]); }", 640.0),
        // Flush faces leave no skin.
        ("difference() { cube(10); cube([5,10,10]); }", 500.0),
        ("intersection() { cube(10); translate([5,5,5]) cube(10); }", 125.0),
        ("intersection_for(x = [0, 2, 4]) translate([x,0,0]) cube(10);", 600.0),
        ("scale([2,1,0.5]) cube(10);", 1000.0),
        ("mirror([1,1,0]) cube([1,2,3]);", 6.0),
        ("rotate([10,20,30]) cube(10);", 1000.0),
        ("multmatrix([[1,0.5,0,0],[0,1,0,0],[0,0,1,0]]) cube(10);", 1000.0),
        ("resize([20,0,0], auto=true) cube(10);", 8000.0),
        ("resize([20,10,5]) cube(1);", 1000.0),
        ("hull() { cube(1); translate([9,0,0]) cube(1); }", 10.0),
        ("minkowski() { cube(10); cube(2); }", 1728.0),
        ("linear_extrude(5) square([2,3]);", 30.0),
        ("linear_extrude(height=5, center=true, scale=2) square(2, center=true);", 5.0 / 3.0 * (4.0 + 16.0 + 8.0)),
        ("linear_extrude(6, scale=0) square(4, center=true);", 32.0),
        ("linear_extrude(3) difference() { square(10); translate([2,2]) square(3); }", 273.0),
        ("linear_extrude(1) polygon([[0,0],[10,0],[10,10],[0,10],[2,2],[4,2],[4,4],[2,4]], [[0,1,2,3],[4,5,6,7]]);", 96.0),
        ("linear_extrude(1) offset(delta=1) square(4);", 36.0),
        ("linear_extrude(1) offset(delta=-1) square(4);", 4.0),
        ("linear_extrude(1) offset(r=1, $fn=4) square(4);", 16.0 + 16.0 + 2.0),
        ("linear_extrude(1) projection() rotate([0,0,0]) cube([2,3,9]);", 6.0),
        ("linear_extrude(1) projection(cut=true) translate([0,0,-2]) cylinder(h=4, r1=4, r2=0, $fn=4);", disc(2.0, 4.0)),
        ("linear_extrude(1) minkowski() { square(4); square(1); }", 25.0),
        ("linear_extrude(1) minkowski() { difference() { square(9); translate([3,3]) square(3); } square(1); }", 100.0 - 4.0),
        ("linear_extrude(1) minkowski() { square(1); union() { square(1); translate([9,0]) square(1); } }", 8.0),
        ("linear_extrude(1) hull() { square(1); translate([3,0]) square(1); }", 4.0),
        ("rotate_extrude($fn=4) translate([2,0]) square([1,5]);", (disc(3.0, 4.0) - disc(2.0, 4.0)) * 5.0),
        ("rotate_extrude($fn=36) square([3,5]);", disc(3.0, 36.0) * 5.0),
        ("rotate_extrude(angle=90, $fn=4) translate([2,0]) square([1,5]);", (disc(3.0, 4.0) - disc(2.0, 4.0)) * 5.0 / 4.0),
        ("rotate_extrude(angle=-90, $fn=4) translate([2,0]) square([1,5]);", (disc(3.0, 4.0) - disc(2.0, 4.0)) * 5.0 / 4.0),
        ("rotate_extrude($fn=4) translate([-3,0]) square([1,5]);", (disc(3.0, 4.0) - disc(2.0, 4.0)) * 5.0),
        ("polyhedron([[0,0,0],[1,0,0],[0,1,0],[0,0,1]], [[0,1,2],[0,3,1],[0,2,3],[1,3,2]]);", 1.0 / 6.0),
        // The faces turned the wrong way.
        ("polyhedron([[0,0,0],[1,0,0],[0,1,0],[0,0,1]], [[2,1,0],[1,3,0],[3,2,0],[2,3,1]]);", 1.0 / 6.0),
        // % and * take no part, ! stands alone.
        ("cube(1); %cube(9); *cube(9);", 1.0),
        ("cube(5); !cube(2); cube(7);", 8.0),
        ("difference() { cube(10); %cube(5); }", 1000.0),
    ];
    for (text, want) in cases {
        let got = volume(text);
        assert!((got - want).abs() < 1e-6 * want.max(1.0), "{text}\n  got {got}, not {want}");
    }
}

#[test]
fn a_twist_keeps_nearly_its_volume() {
    let v = volume("linear_extrude(10, twist=90, slices=200) square(10, center=true);");
    assert!((v - 1000.0).abs() < 3.0, "{v}");
}

#[test]
fn spheres_have_openscads_corners() {
    // Eight pieces: four rings, the highest 22.5 degrees off the pole.
    let (lo, hi) = model("sphere(10, $fn=8);").bounds.unwrap();
    let top = 10.0 * 22.5f64.to_radians().cos();
    assert!((hi[2] - top).abs() < 1e-9 && (lo[2] + top).abs() < 1e-9, "{lo:?} {hi:?}");
    assert!((hi[0] - 10.0 * 67.5f64.to_radians().sin()).abs() < 1e-9);
}

#[test]
fn colours_and_marks() {
    let m = model("color(\"red\") { cube(1); color(\"blue\") translate([5,0,0]) cube(1); } color([0,1,0,0.5]) cube(9); %cube(2); #cube(3);");
    let of = |r: Role| m.parts.iter().filter(|p| p.role == r).count();
    assert_eq!((of(Role::Normal), of(Role::Background), of(Role::Highlight)), (4, 1, 1));
    // The outer colour counts.
    assert_eq!(m.parts[1].color, Some([1.0, 0.0, 0.0, 1.0]));
    assert_eq!(m.parts[2].color, Some([0.0, 1.0, 0.0, 0.5]));
}

#[test]
fn texts() {
    let width = |s: &str| {
        let (lo, hi) = model(s).bounds.unwrap();
        (lo, hi)
    };
    let (lo, hi) = width("text(\"HH\", size=10);");
    assert!(hi[1] - lo[1] > 9.0 && hi[1] - lo[1] < 11.0, "capitals are about as high as the size: {lo:?} {hi:?}");
    let (lo, hi) = width("text(\"HH\", halign=\"center\", valign=\"center\");");
    assert!((lo[0] + hi[0]).abs() < 0.5 && (lo[1] + hi[1]).abs() < 0.3, "{lo:?} {hi:?}");
    // Letters with holes, and one that is no letter of the font.
    assert!(volume("linear_extrude(1) text(\"B8 \u{1F600}\");") > 10.0);
}

#[test]
fn what_cannot_be_a_solid_says_so() {
    assert!(fails("square(5);").text.contains("2D"));
    assert!(fails("").text.contains("empty"));
    assert!(fails("cube(0);").text.contains("empty"));
    let open = fails("\npolyhedron([[0,0,0],[1,0,0],[0,1,0],[0,0,1]], [[0,1,2],[0,3,1],[0,2,3]]);");
    assert!(open.text.contains("not a closed solid") && open.line == 2, "{open}");
    assert!(fails("rotate_extrude() square(5, center=true);").text.contains("one side"));
}

#[test]
fn stl_round_trip() {
    use open_slider_cad::geom::{mesh_of, stl};
    let solid = Builder::default().solid(&design("difference() { cube(10); cylinder(r=3, h=30, center=true); }")).unwrap();
    let mesh = mesh_of(&solid);
    let read = stl::read(&stl::write(&mesh)).unwrap();
    assert_eq!((read.verts.len(), read.tris.len()), (mesh.verts.len(), mesh.tris.len()));
    assert!(stl::read(b"solid nothing").is_err());
    let text = "solid a\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1e0 0\nendloop\nendfacet\nendsolid";
    assert_eq!(stl::read(text.as_bytes()).unwrap().tris.len(), 1);
}

#[test]
fn a_second_build_reuses_the_first() {
    let mut b = Builder::default();
    let text = |x: u32| format!("translate([{x},0,0]) cube(1); difference() {{ sphere(20, $fn=150); cube(30); cylinder(r=5, h=90, center=true, $fn=150); }}");
    let start = std::time::Instant::now();
    b.model(&design(&text(1))).unwrap();
    let first = start.elapsed();
    let (d, start) = (design(&text(2)), std::time::Instant::now());
    b.model(&d).unwrap();
    assert!(start.elapsed() < first / 2, "{first:?}, then {:?}", start.elapsed());
}
