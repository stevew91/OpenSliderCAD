//! Which surfaces a parameter moves, on models where that is plain to see.

use std::collections::BTreeMap;
use std::path::Path;

use open_slider_cad::geom::skin::Skin;
use open_slider_cad::geom::{Builder, CancelToken};
use open_slider_cad::links::{Key, find};
use open_slider_cad::scad::DiskLoader;
use open_slider_cad::scad::eval::{Options, evaluate};

struct Case {
    skin: Skin,
    links: BTreeMap<Key, Vec<u32>>,
}

fn case(text: &str) -> Case {
    let path = Path::new("a.scad");
    let options = Options { preview: true, ..Default::default() };
    let d = evaluate(text, path, &options, &DiskLoader).unwrap();
    let skin = Skin::of(&Builder::default().model(&d.root).unwrap());
    let mut links = BTreeMap::new();
    find(text, path, &[], &skin, &CancelToken::new(), |k, v| links.insert(k, v.expect("a result")).is_none());
    Case { skin, links }
}

impl Case {
    /// The surface seen from `from` when looking along `along`.
    fn at(&self, from: [f64; 3], along: [f64; 3]) -> u32 {
        self.skin.pick(from, along).expect("a surface")
    }

    /// What moves a surface.
    fn by(&self, s: u32) -> Vec<String> {
        let name = |k: &Key| k.part.map_or(k.name.clone(), |i| format!("{}.{}", k.name, ["x", "y", "z"][i]));
        self.links.iter().filter(|(_, v)| v.contains(&s)).map(|(k, _)| name(k)).collect()
    }

    fn count(&self, name: &str) -> usize {
        self.links[&Key::new(name, None)].len()
    }
}

const DOWN: [f64; 3] = [0.0, 0.0, -1.0];
const LEFT: [f64; 3] = [-1.0, 0.0, 0.0];
const BACK: [f64; 3] = [0.0, 1.0, 0.0];

#[test]
fn a_plate_with_a_hole() {
    let c = case(
        "w = 60; d = 40; t = 10; r = 6; x = 20; difference() { cube([w, d, t]); translate([x, 20, -1]) cylinder(r = r, h = t + 2, $fn = 64); }",
    );
    // Six sides and one round wall.
    assert_eq!(c.skin.surfaces(), 7);
    let (top, end, front) =
        (c.at([50.0, 5.0, 99.0], DOWN), c.at([99.0, 5.0, 5.0], LEFT), c.at([50.0, -9.0, 5.0], BACK));
    let wall = c.at([20.0, 20.0, 5.0], [1.0, 0.1, 0.0]);
    assert_eq!(c.by(top), ["t"]);
    assert_eq!(c.by(end), ["w"]);
    assert!(c.by(front).is_empty());
    assert_eq!(c.by(wall), ["r", "x"]);
    assert_eq!((c.count("w"), c.count("d"), c.count("t"), c.count("r"), c.count("x")), (1, 1, 1, 1, 1));
}

#[test]
fn a_post_that_moves_goes_whole() {
    let c = case("x = 30; h = 9; cube([90, 40, 5]); translate([x, 10, 4]) cube([10, 10, h]);");
    // All of the post but its hidden underside is seen; that one moves too.
    assert_eq!((c.count("x"), c.count("h")), (6, 1));
    assert_eq!(c.by(c.at([35.0, 15.0, 99.0], DOWN)), ["h", "x"]);
    assert!(c.by(c.at([5.0, 5.0, 99.0], DOWN)).is_empty());
}

#[test]
fn growth_from_the_middle_moves_the_ends() {
    let c = case("w = 30; cube([w, 20, 10], center = true);");
    assert_eq!(c.count("w"), 2);
    assert!(c.by(c.at([0.0, 0.0, 99.0], DOWN)).is_empty());
}

#[test]
fn vectors_switches_and_choices() {
    let c = case(
        "size = [10, 20, 30]; on = true; kind = \"a\"; // [a, b]\ncube(size); if (on) translate([50, 0, 0]) cube(5); translate([80, 0, 0]) cube(kind == \"a\" ? 5 : 9); n = 3;",
    );
    for i in 0..3 {
        assert_eq!(c.links[&Key::new("size", Some(i))].len(), 1);
    }
    assert_eq!((c.count("on"), c.count("kind"), c.count("n")), (6, 3, 0));
    assert_eq!(c.by(c.at([99.0, 5.0, 5.0], LEFT)).len(), 1);
    assert_eq!(c.by(c.at([5.0, 5.0, 99.0], DOWN)), ["size.z"]);
}

#[test]
fn round_shapes_are_one_surface() {
    let c = case("r = 10; h = 20; cylinder(r = r, h = h, $fn = 48); translate([50, 0, 0]) sphere(r, $fn = 48);");
    assert_eq!((c.count("r"), c.count("h")), (2, 1));
    // A flat side is not the same surface as the rounding it runs into.
    let c = case("w = 40; r = 5; linear_extrude(8) hull() { translate([r, r]) circle(r, $fn = 64); translate([w - r, r]) circle(r, $fn = 64); }");
    assert_eq!(c.skin.surfaces(), 6);
    assert_eq!(c.count("w"), 1);
}

#[test]
fn loops_and_formulas_need_no_reading() {
    let c = case("n = 3; gap = 12; for (i = [0 : n - 1]) translate([i * gap, 0, 0]) cube(5);");
    // The first cube stays; the last one goes when there is one fewer.
    assert_eq!((c.count("gap"), c.count("n")), (12, 6));
}

#[test]
fn a_script_that_fails_on_one_side() {
    let c = case("t = 3; assert(t >= 3); cube([20, 20, t]);");
    assert_eq!(c.count("t"), 1);
}

#[test]
fn the_sample() {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/app/sample.scad")).unwrap();
    let c = case(&text);
    let hole = c.at([8.0, 8.0, 3.0], [1.0, 0.1, 0.0]);
    // The number of pieces changes all that is round.
    assert_eq!(c.by(hole), ["$fn", "hole_diameter", "hole_inset"]);
    assert_eq!(c.by(c.at([99.0, 5.0, 3.0], LEFT)), ["width"]);
    assert_eq!(c.by(c.at([8.0, 25.0, 99.0], DOWN)), ["thickness"]);
}

#[test]
fn what_cannot_be_worked_out_is_no_result() {
    let text = "t = 3; assert(t == 3); cube(t);";
    let mut all = Vec::new();
    find(text, Path::new("a.scad"), &[], &Skin::default(), &CancelToken::new(), |k, v| {
        all.push((k.name, v));
        true
    });
    assert_eq!(all, [("t".to_owned(), None)]);
}

#[test]
fn a_search_can_be_stopped() {
    let cancel = CancelToken::new();
    cancel.cancel();
    find("a = 1; cube(a);", Path::new("a.scad"), &[], &Skin::default(), &cancel, |_, _| panic!("stopped"));
}
