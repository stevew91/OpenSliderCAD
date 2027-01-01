//! The `.mitcad` export: its structure, and which parameters it lets drive.

use std::path::Path;

use open_slider_cad::export::mitcad::{Export, Mode, export};
use open_slider_cad::scad::DiskLoader;
use serde_json::Value;

fn run(text: &str, mode: Mode) -> (Value, Export) {
    let x = export(text, Path::new("part.scad"), &[], mode, &DiskLoader, None).unwrap_or_else(|e| panic!("{text}\n{e}"));
    (serde_json::from_str(&x.json).unwrap(), x)
}

fn hybrid(text: &str) -> (Value, Export) {
    let (j, x) = run(text, Mode::Hybrid);
    check(&j);
    (j, x)
}

fn param<'a>(j: &'a Value, name: &str) -> &'a Value {
    j["parameters"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap_or_else(|| panic!("no {name} in {j:#}"))
}

fn types(j: &Value) -> Vec<&str> {
    j["features"].as_array().unwrap().iter().map(|f| f["type"].as_str().unwrap()).collect()
}

/// What MitCad demands of every file: unique names, no dangling reference,
/// each body made once and used up once.
fn check(j: &Value) {
    assert_eq!((j["format"].as_str(), j["version"].as_u64()), (Some("mitcad"), Some(2)));
    assert_eq!(j["units"], serde_json::json!({"length": "mm", "angle": "deg"}));
    let params = j["parameters"].as_array().unwrap();
    let mut names: Vec<&str> = params.iter().map(|p| p["name"].as_str().unwrap()).collect();
    let count = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), count, "a parameter name twice");
    let features = j["features"].as_array().unwrap();
    let uids: Vec<&str> = features.iter().map(|f| f["uid"].as_str().unwrap()).collect();
    for p in params {
        if let Some(o) = p.get("owner") {
            assert!(uids.contains(&o.as_str().unwrap()), "{p}");
        }
    }
    let mut alive: Vec<String> = Vec::new();
    for f in features {
        let uid = f["uid"].as_str().unwrap();
        for key in ["length", "width", "height", "diameter", "radius", "top_radius"] {
            if let Some(d) = f.get(key) {
                assert!(names.contains(&d.as_str().unwrap()), "{f}");
            }
        }
        match f["type"].as_str().unwrap() {
            "combine" => {
                assert!(alive.iter().any(|b| b == f["target"].as_str().unwrap()), "{f}");
                for t in f["tools"].as_array().unwrap() {
                    let i = alive.iter().position(|b| b == t.as_str().unwrap()).unwrap_or_else(|| panic!("{f}"));
                    alive.remove(i);
                }
            }
            "move" | "scale" => {
                for b in f["bodies"].as_array().unwrap() {
                    assert!(alive.iter().any(|a| a == b.as_str().unwrap()), "{f}");
                }
            }
            _ => alive.push(format!("{uid}.b0")),
        }
    }
    let mut bodies: Vec<String> =
        j["bodies"].as_array().unwrap().iter().map(|b| b["uid"].as_str().unwrap().to_owned()).collect();
    bodies.sort();
    alive.sort();
    assert_eq!(bodies, alive);
}

#[test]
fn a_box_follows_its_parameters() {
    let (j, x) = hybrid("// How wide\nwidth = 20; // [5:5:100]\ndepth = 10;\ncube([width, depth, width / 2]);");
    let w = param(&j, "width");
    assert_eq!((w["expression"].as_str(), w["value"].as_f64()), (Some("20"), Some(20.0)));
    assert_eq!((w["min"].as_str(), w["max"].as_str(), w["step"].as_str()), (Some("5"), Some("100"), Some("5")));
    assert_eq!((w["widget"].as_str(), w["help"].as_str(), w["unit"].as_str()), (Some("slider"), Some("How wide"), Some("")));
    let b = &j["features"][0];
    assert_eq!(b["type"], "box");
    assert_eq!(param(&j, b["length"].as_str().unwrap())["expression"], "width");
    let h = param(&j, b["height"].as_str().unwrap());
    assert_eq!((h["expression"].as_str(), h["value"].as_f64(), h["unit"].as_str()), (Some("width / 2"), Some(10.0), Some("mm")));
    assert_eq!(x.report.driving, ["width", "depth"]);
    assert!(x.report.fixed.is_empty() && x.report.live == 1);
}

#[test]
fn limits_admit_the_value() {
    let (j, _) = hybrid("a = 7; // [0:5:20]\nb = 30; // [0:10]\nc = 0.5; // [0:0.1:1]\ncube([a, b, c]);");
    // MitCad would move 7 to 5: the step goes.
    assert!(param(&j, "a").get("step").is_none());
    // And 30 to 10: the limit moves.
    assert_eq!(param(&j, "b")["max"], "30");
    assert_eq!(param(&j, "c")["step"], "0.1");
    // A guessed range is ours, not the script's.
    let (j, _) = hybrid("a = 7;\ncube(a);");
    assert!(param(&j, "a").get("min").is_none());
}

#[test]
fn names_mitcad_keeps_for_itself() {
    let (j, _) = hybrid("mm = 3; d1 = 4; PI2 = 5; 2x = 6; pi = 2; translate([2x, 0, 0]) cube([mm, d1, PI2 + pi]);");
    let b = &j["features"][0];
    assert_eq!(param(&j, b["length"].as_str().unwrap())["expression"], "mm_1");
    assert_eq!(param(&j, b["width"].as_str().unwrap())["expression"], "d1");
    assert_eq!(param(&j, b["height"].as_str().unwrap())["expression"], "PI2 + pi_1");
    assert_eq!(param(&j, "mm_1")["label"], "mm");
    param(&j, "_2x");
}

#[test]
fn every_kind_of_parameter() {
    let (j, x) = hybrid(
        "on = true;\nname = \"it's\";\nsize = [10, 20, 5];\nkind = \"b\"; // [a:First, b:Second]\nn = 2; // [1, 2, 3]\nmesh = [[1, 2], [3, 4]];\n/* [Hidden] */\nk = 1;\ncube(size * k); if (on) cube(n);",
    );
    assert_eq!((param(&j, "on")["type"].as_str(), param(&j, "on")["expression"].as_str()), (Some("boolean"), Some("1")));
    assert_eq!((param(&j, "name")["expression"].as_str(), param(&j, "name")["unit"].as_str()), (Some("'it''s'"), Some("Text")));
    assert_eq!(param(&j, "size_y")["expression"], "20");
    assert_eq!(param(&j, "kind")["values"], serde_json::json!(["'a'", "'b'"]));
    assert_eq!(param(&j, "kind")["value_labels"]["'b'"], "Second");
    assert_eq!(param(&j, "n")["values"], serde_json::json!(["1", "2", "3"]));
    assert!(param(&j, "k").get("published").is_none() && param(&j, "n")["published"] == true);
    // The switch decided what is there; MitCad cannot follow that.
    assert!(!x.report.driving.contains(&"on".to_owned()));
    assert!(x.report.driving.contains(&"size".to_owned()));
    assert!(x.report.notes.iter().any(|n| n.contains("mesh")));
}

#[test]
fn cuts_and_common_parts() {
    let (j, _) = hybrid("difference() { cube(20); cylinder(h=50, r=3, center=true); translate([9,9,9]) sphere(5); }");
    assert_eq!(types(&j), ["box", "cylinder", "sphere", "combine"]);
    assert_eq!(j["features"][3]["operation"], "cut");
    // MitCad joins several tools before it intersects: one at a time.
    let (j, _) = hybrid("intersection() { cube(20); sphere(15); cylinder(h=99, r=9); }");
    assert_eq!(types(&j), ["box", "sphere", "cylinder", "combine", "combine"]);
    let one = |i: usize| j["features"][i]["tools"].as_array().unwrap().len();
    assert_eq!((one(3), one(4)), (1, 1));
    // Two halves are no single body.
    let (j, x) = hybrid("difference() { cube([20,5,5]); translate([8,-1,-1]) cube([4,9,9]); }");
    assert_eq!((types(&j), x.report.fixed.len()), (vec!["base"], 1));
}

#[test]
fn parts_that_touch_are_joined() {
    let (j, _) = hybrid("cube(5); translate([5,0,0]) cube(5); translate([50,0,0]) cube(5);");
    assert_eq!(types(&j), ["box", "box", "combine", "box"]);
    assert_eq!(j["bodies"].as_array().unwrap().len(), 2);
}

#[test]
fn what_has_no_feature_is_fixed_and_named() {
    let (j, x) = hybrid("w = 10;\ncube(w);\ntranslate([40,0,0]) color(\"red\") hull() { cube(w); translate([20,0,0]) cube(1); }");
    assert_eq!(types(&j), ["box", "base"]);
    assert_eq!((x.report.fixed[0].line, x.report.fixed[0].what.as_str()), (3, "hull()"));
    assert_eq!(x.report.partly, ["w"]);
    let b = &j["features"][1]["bodies"][0];
    assert_eq!(b["color"], serde_json::json!([1.0, 0.0, 0.0]));
    // Few corners are meant as corners.
    let (_, x) = hybrid("cylinder(h=5, r=5, $fn=6); translate([30,0,0]) cylinder(h=5, r=5, $fn=64);");
    assert_eq!((x.report.live, x.report.fixed.len()), (1, 1));
}

#[test]
fn a_parameter_never_claims_too_much() {
    // Each uses `w` in a way that no formula follows.
    for text in [
        "w = 10; if (w > 5) cube(w);",
        "w = 10; translate([w % 7, 0, 0]) cube(5); cube([1, w, 1]);",
        "w = 10; for (i = [0:w]) translate([i * 3, 0, 0]) cube([1, w, 1]);",
        "w = 10; cube([w, len(str(w)) * 1, w]); linear_extrude(w) square(3);",
        "w = 10; cube([w, atan2(w, 3), w]);",
        "w = 10; v = [w, 20]; cube([lookup(1, [[0, 1], [w, 2]]), w, 1]);",
        "w = 10; cube([w, 1, 1]); multmatrix([[1,0,0,w],[0,1,0,0],[0,0,1,0]]) cube(3);",
    ] {
        let (_, x) = hybrid(text);
        assert!(!x.report.driving.contains(&"w".to_owned()), "{text}: {:?}", x.report);
    }
    // Looking at it does not shape anything.
    let (_, x) = hybrid("w = 10; echo(str(w)); assert(w > 5, \"too thin\"); cube(w);");
    assert_eq!(x.report.driving, ["w"]);
}

#[test]
fn one_fixed_solid() {
    let text = "w = 10; difference() { cube(w); translate([2,2,-1]) cube([3,3,20]); }";
    let (j, x) = run(text, Mode::Faceted);
    check(&j);
    assert_eq!(types(&j), ["base"]);
    assert_eq!((x.report.live, x.report.faces, x.report.reference.len()), (0, 10, 1));
    let brep = &j["features"][0]["bodies"][0]["brep"];
    assert!(!brep["data"].as_str().unwrap().is_empty() && brep["size"].as_u64().unwrap() > 1000);
    // The same script gives the same file.
    assert_eq!(run(text, Mode::Faceted).1.json, x.json);
}

#[test]
fn nothing_to_export() {
    for text in ["", "square(5);", "cube(", "echo(1);"] {
        assert!(export(text, Path::new("a.scad"), &[], Mode::Hybrid, &DiskLoader, None).is_err(), "{text}");
    }
}
