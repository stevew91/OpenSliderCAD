//! The STEP and the Fusion export.

use std::path::Path;

use open_slider_cad::export::{fusion, step};
use open_slider_cad::scad::DiskLoader;

fn run(text: &str, round: bool) -> step::Export {
    step::export(text, Path::new("part.scad"), &[], round, &DiskLoader, None).unwrap_or_else(|e| panic!("{text}\n{e}"))
}

/// Every reference has its line, and each edge is used once each way.
fn check(text: &str) {
    let data = text.split("DATA;\n").nth(1).unwrap();
    let mut known = 0;
    let mut uses = std::collections::HashMap::new();
    for line in data.lines().take_while(|l| l.starts_with('#')) {
        let (id, rest) = line[1..].split_once('=').unwrap();
        known += 1;
        assert_eq!(id.parse::<usize>().unwrap(), known);
        for r in rest.split('#').skip(1) {
            let n: String = r.chars().take_while(char::is_ascii_digit).collect();
            assert!(n.parse::<usize>().unwrap() < known, "{line}");
        }
        if let Some(e) = rest.strip_prefix("ORIENTED_EDGE('',*,*,") {
            *uses.entry(e.trim_end_matches(");").to_owned()).or_insert(0) += 1;
        }
    }
    for (e, n) in &uses {
        let other = if e.contains(".T.") { e.replace(".T.", ".F.") } else { e.replace(".F.", ".T.") };
        assert_eq!((*n, uses.get(&other)), (1, Some(&1)), "{e}");
    }
}

#[test]
fn round_walls() {
    let count = |text: &str| {
        let x = run(text, true);
        check(&x.text);
        check(&run(text, false).text);
        (x.report.round, x.report.faces)
    };
    assert_eq!(count("cube(5);"), (0, 6));
    assert_eq!(count("cylinder(h=5, r=4, $fn=64);"), (1, 3));
    assert_eq!(count("cylinder(h=5, r1=4, r2=2, $fn=64);"), (1, 3));
    assert_eq!(count("difference() { cube(20); translate([10,10,-1]) cylinder(h=30, r=4, $fn=48); }"), (1, 7));
    // A post on a cone share a ring.
    assert_eq!(count("cylinder(h=5, r1=6, r2=4, $fn=48); translate([0,0,5]) cylinder(h=5, r=4, $fn=48);"), (2, 4));
    // Few pieces are meant as corners.
    assert_eq!(count("cylinder(h=5, r=4, $fn=6);"), (0, 8));
    // Cut lengthwise or at an angle, it stays as it is.
    assert_eq!(count("intersection() { cylinder(h=5, r=4, $fn=64); translate([-9,0,-1]) cube(18); }").0, 0);
    assert_eq!(count("difference() { cylinder(h=9, r=4, $fn=64); translate([0,0,17]) rotate([20,0,0]) cube(20, center=true); }").0, 0);
    // The true circle would reach beyond the edge of the plate.
    assert_eq!(count("difference() { cube(20); translate([10,4,-1]) rotate(7.5/2) cylinder(h=30, r=4.001, $fn=48); }").0, 0);
}

#[test]
fn hollows_and_several_solids() {
    let x = run("difference() { cube(20); translate([9,9,9]) sphere(5); } translate([50,0,0]) cube(2);", false);
    check(&x.text);
    assert_eq!(x.report.solids, 2);
    assert!(x.text.contains("BREP_WITH_VOIDS") && x.text.contains("MANIFOLD_SOLID_BREP"));
    assert!(x.text.starts_with("ISO-10303-21;") && x.text.ends_with("END-ISO-10303-21;\n") && x.text.contains("'part'"));
    assert!(step::export("square(5);", Path::new("a.scad"), &[], true, &DiskLoader, None).is_err());
}

#[test]
fn a_script_for_fusion() {
    let text = "w = 20; // Größe\na = 30;\ncube([w * sin(a), max(w, a, 5), sign(w)]); translate([40,0,0]) hull() { cube(1); sphere(2); }";
    let x = fusion::export(text, Path::new("part.scad"), &[], &DiskLoader, None).unwrap();
    assert!(x.script.is_ascii() && !x.script.contains("@DESIGN@"));
    assert!(x.script.contains("w * sin((a) * 1 deg)"));
    assert!(x.script.contains("max(max(w; a); 5)") && x.script.contains("if(w > 0; 1; if(w < 0; 0 - 1; 0))"));
    assert_eq!((x.report.live, x.report.fixed.len()), (1, 1));
    assert!(x.report.fixed[0].why.contains("Fusion"));
    assert!(x.manifest.contains("\"type\": \"script\""));
    assert_eq!(fusion::name("my part é.scad"), "my_part__");
    assert_eq!(fusion::name("é.scad"), "design");
}
