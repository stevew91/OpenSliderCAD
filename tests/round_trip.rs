//! Moves every parameter of OpenSCAD's own examples and checks that the
//! rest of each script stays as it was. Needs the `openscad-2021.01` folder
//! next to the project; without it these tests pass without a check.

use std::path::{Path, PathBuf};

use open_slider_cad::params::{ParamValue, extract, rewrite};

fn scripts() -> Vec<(PathBuf, String)> {
    let root = std::env::var_os("OPENSCAD_EXAMPLES")
        .map_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("openscad-2021.01/examples"), PathBuf::from);
    let mut open = vec![root];
    let mut out = Vec::new();
    while let Some(dir) = open.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                open.push(p);
            } else if p.extension().is_some_and(|x| x == "scad")
                && let Ok(t) = std::fs::read_to_string(&p)
            {
                out.push((p, t));
            }
        }
    }
    if out.is_empty() {
        eprintln!("no example scripts found: nothing checked");
    }
    out
}

fn changed(v: &ParamValue) -> ParamValue {
    match v {
        ParamValue::Num(n) => ParamValue::Num(n + 1.25),
        ParamValue::Bool(b) => ParamValue::Bool(!b),
        ParamValue::Str(s) => ParamValue::Str(format!("{s} \"é\\\n")),
        ParamValue::Vector(v) => ParamValue::Vector(v.iter().map(|n| n - 0.5).collect()),
        ParamValue::Other(s) => ParamValue::Other(s.clone()),
    }
}

#[test]
fn only_the_value_changes() {
    let mut count = 0;
    for (path, text) in scripts() {
        let params = extract(&text).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        for (i, p) in params.iter().enumerate() {
            let new = changed(&p.value);
            let edits = rewrite::set(p, &new);
            let out = rewrite::apply(&text, &edits);
            // Taking the edits back out gives the script byte for byte.
            let mut rest = String::new();
            let (mut old, mut now) = (0, 0);
            for e in &edits {
                let same = &text[old..e.at.start];
                assert_eq!(&out[now..now + same.len()], same);
                rest.push_str(same);
                rest.push_str(&text[e.at.start..e.at.end]);
                now += same.len() + e.text.len();
                old = e.at.end;
            }
            rest.push_str(&out[now..]);
            assert_eq!(rest, text, "{path:?} {}", p.name);
            let again = extract(&out).unwrap_or_else(|e| panic!("{path:?} {}: {e}", p.name));
            assert_eq!(again.len(), params.len());
            for (k, (a, b)) in again.iter().zip(&params).enumerate() {
                assert_eq!((&a.name, &a.group, &a.description), (&b.name, &b.group, &b.description));
                assert_eq!(a.value, if k == i { new.clone() } else { b.value.clone() }, "{path:?} {}", a.name);
            }
            // And back again.
            let back = rewrite::apply(&out, &rewrite::set(&again[i], &p.value));
            assert_eq!(extract(&back).unwrap()[i].value, p.value);
            count += 1;
        }
    }
    eprintln!("{count} parameters moved");
}
