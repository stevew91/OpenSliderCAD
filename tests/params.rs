//! The Customizer rules of OpenSCAD 2021.01 and the source rewriter.

use open_slider_cad::params::presets::Presets;
use open_slider_cad::params::rewrite::{apply, number_text, set, set_range, snap};
use open_slider_cad::params::*;

fn one(text: &str) -> Parameter {
    extract(text).unwrap().into_iter().next().unwrap_or_else(|| panic!("no parameter in {text}"))
}

fn slider(p: &Parameter) -> (Range, RangeSource) {
    match &p.control {
        Control::Slider { ranges, source } => (ranges[0], *source),
        c => panic!("{} has {c:?}", p.name),
    }
}

fn range(min: f64, step: f64, max: f64) -> Range {
    Range { min, max, step }
}

#[test]
fn annotated_sliders() {
    for (text, want) in [
        ("a = 5; // [0:10]", range(0.0, 1.0, 10.0)),
        ("a = 5; // [20]", range(0.0, 1.0, 20.0)),
        ("a = 5; // [0:0.5:10]", range(0.0, 0.5, 10.0)),
        ("a=-5;//[-10:-1]", range(-10.0, 1.0, -1.0)),
        // The end is cut to whole steps.
        ("a = 5; // [0:3:10]", range(0.0, 3.0, 9.0)),
        // 0.3 / 0.1 is a hair below 3 in binary.
        ("a = 0; // [0:0.1:0.3]", range(0.0, 0.1, 0.3)),
        ("a = 5; // [ 1 : 2 : 9 ]\r\n", range(1.0, 2.0, 9.0)),
    ] {
        assert_eq!(slider(&one(text)), (want, RangeSource::Annotated), "{text}");
    }
}

#[test]
fn comments_that_are_no_annotation() {
    for text in ["a = 5; // [0:10] wide", "a = 5; // the width", "a = 5; b = 6; // [0:10]", "a = 5; // [0:10", "a = 5;"] {
        assert_eq!(slider(&one(text)).1, RangeSource::Guessed, "{text}");
    }
}

#[test]
fn a_step_alone_keeps_the_guessed_range() {
    let (r, source) = slider(&one("a = 60; // 0.5"));
    assert_eq!((r, source), (range(0.0, 0.5, 200.0), RangeSource::Guessed));
}

#[test]
fn dropdowns() {
    let choices = |text: &str| match one(text).control {
        Control::Dropdown(c) => c.into_iter().map(|c| (c.value, c.label)).collect::<Vec<_>>(),
        c => panic!("{text}: {c:?}"),
    };
    let (n, s) = (ParamValue::Num, |t: &str| ParamValue::Str(t.into()));
    assert_eq!(choices("a = 2; // [1, 2, 3]").len(), 3);
    assert_eq!(
        choices("a = 50; // [70:large,50:medium size,30:small]"),
        [(n(70.0), "large".into()), (n(50.0), "medium size".into()), (n(30.0), "small".into())]
    );
    assert_eq!(choices("a = \"x\"; // [x, y:Why not]"), [(s("x"), "x".into()), (s("y"), "Why not".into())]);
    assert_eq!(choices("a = \"x\"; // [x, \"a, b\":Both]")[1], (s("a, b"), "Both".into()));
    // Numbers for a text stay texts.
    assert_eq!(choices("a = \"1\"; // [1, 2]")[0].0, s("1"));
}

#[test]
fn other_controls() {
    assert_eq!(one("a = true; // [1:5]").control, Control::Checkbox);
    assert_eq!(one("a = \"hi\";").control, Control::Text { max_len: None });
    assert_eq!(one("a = \"hi\"; // 8").control, Control::Text { max_len: Some(8) });
    assert_eq!(one("a = \"hi\"; // [8]").control, Control::Text { max_len: Some(8) });
    assert_eq!(one("a = [1, 2, 3, 4, 5];").control, Control::Text { max_len: None });
    assert_eq!(one("a = [1, \"x\"];").value, ParamValue::Other("[1, \"x\"]".into()));
    let p = one("a = [10, 0.5]; // [0:0.5:20]");
    assert_eq!(p.value, ParamValue::Vector(vec![10.0, 0.5]));
    assert_eq!(p.control, Control::Slider { ranges: vec![range(0.0, 0.5, 20.0); 2], source: RangeSource::Annotated });
}

#[test]
fn which_assignments_are_parameters() {
    let text = "a = 1;\nb = a / 2;\nc = -3;\ns = \"{\"; /* { */ // {\nd = undef;\nmodule m() {\n  inner = 5;\n}\ne = 7;\nm();";
    let got: Vec<_> = extract(text).unwrap().into_iter().map(|p| (p.name, p.place)).collect();
    let want = [("a", Place::Normal), ("c", Place::Normal), ("s", Place::Normal), ("e", Place::More)];
    assert_eq!(got, want.map(|(n, p)| (n.to_owned(), p)));
}

#[test]
fn groups_and_descriptions() {
    let text = "first = 1;\n/* [ Size ] */\n// Width of the box (mm)\nwidth = 10;\n\n/* a note */\n  // indented is no description\ndepth = 5;\n/* [A] [B] */\nx = 1;\n/* [Hidden] */\nh = 1;\n/* several\n[Lines] */\ni = 2;";
    let p = extract(text).unwrap();
    let by = |n: &str| p.iter().find(|p| p.name == n).unwrap();
    assert_eq!(by("first").group, DEFAULT_GROUP);
    assert_eq!((by("width").group.as_str(), by("depth").group.as_str()), ("Size", "Size"));
    assert_eq!(by("width").description.as_deref(), Some("Width of the box (mm)"));
    assert_eq!(by("width").unit.as_deref(), Some("mm"));
    assert_eq!(by("depth").description, None);
    assert_eq!(by("x").group, "A-B");
    assert_eq!((by("h").place, by("i").place), (Place::Hidden, Place::Hidden));
}

#[test]
fn the_last_assignment_counts() {
    let p = extract("a = 1; // [0:5]\nb = 2;\na = 3; // [0:9]\n").unwrap();
    assert_eq!(p.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    assert_eq!((p[0].value.clone(), p[0].line, slider(&p[0]).0.max), (ParamValue::Num(3.0), 3, 9.0));
}

#[test]
fn guessed_ranges() {
    for (text, want) in [
        ("width = 60;", range(0.0, 1.0, 200.0)),
        ("r = 7;", range(0.0, 1.0, 25.0)),
        ("t = 2.5;", range(0.0, 0.1, 8.0)),
        ("t = 0.25;", range(0.0, 0.01, 0.8)),
        ("z = 0;", range(-50.0, 1.0, 50.0)),
        ("z = -4;", range(-15.0, 1.0, 15.0)),
        ("$fn = 50;", range(0.0, 1.0, 200.0)),
        ("$fa = 3;", range(1.0, 1.0, 45.0)),
        ("$fs = 0.5;", range(0.1, 0.1, 5.0)),
        ("angle = 30;", range(0.0, 1.0, 360.0)),
        ("tilt = -5;", range(-180.0, 1.0, 180.0)),
        ("hole_count = 2;", range(0.0, 1.0, 10.0)),
        ("n_teeth = 24;", range(0.0, 1.0, 80.0)),
        ("ratio = 0.4;", range(0.0, 0.01, 1.0)),
        // The value is always on its slider.
        ("$fn = 300;", range(0.0, 1.0, 300.0)),
    ] {
        assert_eq!(slider(&one(text)), (want, RangeSource::Guessed), "{text}");
    }
}

#[test]
fn numbers_are_written_short() {
    for (v, step, want) in [
        (12.5, Some(0.5), "12.5"),
        (0.1 + 0.2, Some(0.1), "0.3"),
        (0.1 + 0.2, None, "0.3"),
        (40.0, Some(0.5), "40"),
        (100.0, Some(1.0), "100"),
        (-0.0, None, "0"),
        (-0.04, Some(0.1), "0"),
        (12.3456, None, "12.3456"),
    ] {
        assert_eq!(number_text(v, step), want);
    }
}

#[test]
fn sliders_stand_on_steps() {
    let r = range(1.0, 0.25, 3.0);
    assert_eq!((snap(1.6, &r), snap(9.0, &r), snap(-1.0, &r)), (1.5, 3.0, 1.0));
    assert_eq!(snap(0.7000001, &range(0.0, 0.1, 1.0)), 0.7);
}

#[test]
fn only_the_value_changes() {
    let text = "// Größe\r\nwidth  =  60 ;  // [20:0.5:120]\r\nsize = [ 1,  2.0 , 3 ]; // sizes\r\nname=\"a;b\"; /* keep */ on = true;\r\n";
    let p = extract(text).unwrap();
    let write = |i: usize, v: ParamValue| apply(text, &set(&p[i], &v));
    assert_eq!(write(0, ParamValue::Num(72.5)), text.replace("60", "72.5"));
    // Typed between the steps: kept as typed.
    assert_eq!(write(0, ParamValue::Num(72.123)), text.replace("60", "72.123"));
    assert_eq!(write(1, ParamValue::Vector(vec![1.0, 5.0, 3.0])), text.replace("2.0", "5"));
    assert_eq!(write(2, ParamValue::Str("x \"y\" \\".into())), text.replace("\"a;b\"", r#""x \"y\" \\""#));
    assert_eq!(write(3, ParamValue::Bool(false)), text.replace("true", "false"));
    assert_eq!(write(0, ParamValue::Num(60.0)), text);
}

#[test]
fn a_range_is_written_as_a_comment() {
    let go = |text: &str, r: Range| apply(text, &set_range(text, &one(text), &r));
    assert_eq!(go("a = 5;\nb = 1;", range(0.0, 1.0, 9.0)), "a = 5; // [0:9]\nb = 1;");
    assert_eq!(go("a = 5; // [1:2]\r\n", range(0.0, 0.5, 9.0)), "a = 5; // [0:0.5:9]\r\n");
    let moved = go("a = 5; // wall width\n", range(0.0, 1.0, 9.0));
    assert_eq!(moved, "// wall width\na = 5; // [0:9]\n");
    assert_eq!(one(&moved).description.as_deref(), Some("wall width"));
    assert_eq!(slider(&one(&moved)), (range(0.0, 1.0, 9.0), RangeSource::Annotated));
}

#[test]
fn presets_round_trip() {
    let text = "w = 5;\nname = \"a\";\nv = [1, 2];\nok = true;\n";
    let p = extract(text).unwrap();
    let mut presets = Presets::default();
    presets.save("one", &p);
    let read = Presets::read(&presets.write()).unwrap();
    assert_eq!(read.names(), ["one"]);
    let changed = "w = 9;\nname = \"b\";\nv = [7, 2];\nok = false;\n";
    assert_eq!(apply(changed, &read.apply("one", &extract(changed).unwrap())), text);
    // A value of another kind is left out.
    let odd = Presets::read(r#"{"parameterSets":{"x":{"w":"wide","v":"[1,2,3]","ok":"false"}}}"#).unwrap();
    assert_eq!(apply(text, &odd.apply("x", &p)), text.replace("true", "false"));
}
