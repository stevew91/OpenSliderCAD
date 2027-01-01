//! The language, against results worked out by hand from OpenSCAD's rules.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use open_slider_cad::scad::eval::{Design, Options, evaluate};
use open_slider_cad::scad::{ErrorKind, FileLoader, Level};

#[derive(Default)]
struct Files(HashMap<PathBuf, String>);

impl FileLoader for Files {
    fn read(&self, p: &Path) -> std::io::Result<Vec<u8>> {
        self.0.get(p).map(|s| s.clone().into_bytes()).ok_or(std::io::ErrorKind::NotFound.into())
    }
    fn exists(&self, p: &Path) -> bool {
        self.0.contains_key(p)
    }
}

fn run_with(text: &str, files: &[(&str, &str)]) -> Design {
    let files = Files(files.iter().map(|(p, t)| (PathBuf::from(p), (*t).to_owned())).collect());
    evaluate(text, Path::new("main.scad"), &Options::default(), &files).unwrap_or_else(|e| panic!("{text}\n{e}"))
}

fn echoes(d: &Design) -> Vec<String> {
    d.messages.iter().filter(|m| m.level == Level::Echo).map(|m| m.text.clone()).collect()
}

/// What `echo(expr)` prints.
fn e(expr: &str) -> String {
    echoes(&run_with(&format!("echo({expr});"), &[])).remove(0)
}

fn warnings(d: &Design) -> usize {
    d.messages.iter().filter(|m| m.level == Level::Warning).count()
}

fn check(cases: &[(&str, &str)]) {
    for (expr, want) in cases {
        assert_eq!(e(expr), *want, "{expr}");
    }
}

#[test]
fn numbers_print_as_in_openscad() {
    check(&[
        ("1/3", "0.333333"),
        ("100000", "100000"),
        ("1000000", "1e+6"),
        ("1234567", "1.23457e+6"),
        ("0.00001", "0.00001"),
        ("0.000001", "1e-6"),
        ("-0", "0"),
        ("1/0", "inf"),
        ("-1/0", "-inf"),
        ("0/0", "nan"),
        ("1e3", "1000"),
        (".5", "0.5"),
        ("2.", "2"),
        ("0.1+0.2", "0.3"),
    ]);
}

#[test]
fn operators() {
    check(&[
        ("-2^2", "-4"),
        ("2^3^2", "512"),
        ("2^-1", "0.5"),
        ("7 % 4 + 1", "4"),
        ("-7 % 4", "-3"),
        ("1 + 2 * 3", "7"),
        ("[1,2] + [3,4,5]", "[4, 6]"),
        ("[1,2] * 3", "[3, 6]"),
        ("[1,2,3] * [4,5,6]", "32"),
        ("[[1,2],[3,4]] * [5,6]", "[17, 39]"),
        ("[5,6] * [[1,2],[3,4]]", "[23, 34]"),
        ("[[1,2],[3,4]] * [[0,1],[1,0]]", "[[2, 1], [4, 3]]"),
        ("-[1,2]", "[-1, -2]"),
        ("1 + \"a\"", "undef"),
        ("[1,2] + 1", "undef"),
        ("\"b\" > \"a\"", "true"),
        ("1 == \"1\"", "false"),
        ("undef == undef", "true"),
        ("[1,[2]] == [1,[2]]", "true"),
        ("true ? 1 : 2", "1"),
        ("!\"\" && ![] && !0", "true"),
        ("false || 5", "true"),
    ]);
}

#[test]
fn vectors_ranges_and_texts() {
    check(&[
        ("[1,2,3][1]", "2"),
        ("[1,2,3][5]", "undef"),
        ("[1,2,3].z", "3"),
        ("\"héllo\"[1]", "\"é\""),
        ("len(\"héllo\")", "5"),
        ("[for (i = [0:0.1:0.3]) i]", "[0, 0.1, 0.2, 0.3]"),
        ("[for (i = [5:-2:0]) i]", "[5, 3, 1]"),
        ("[for (i = [3:1]) i]", "[1, 2, 3]"),
        ("[for (i = [1:2], j = [i:2]) [i,j]]", "[[1, 1], [1, 2], [2, 2]]"),
        ("[for (i = 0, s = 1; i < 4; i = i + 1, s = s * i) s]", "[1, 1, 2, 6]"),
        ("[for (c = \"ab\") c]", "[\"a\", \"b\"]"),
        ("[each [1,2], each [3:5]]", "[1, 2, 3, 4, 5]"),
        ("[for (i = [1:4]) if (i % 2 == 0) i else -i]", "[-1, 2, -3, 4]"),
        ("[for (i = [1:2]) let (j = i * 2) j]", "[2, 4]"),
        ("[0:2:10]", "[0 : 2 : 10]"),
        ("str(\"a\", 1, [\"b\"], true)", "\"a1[\\\"b\\\"]true\"".replace("\\\"", "\"").as_str()),
    ]);
}

#[test]
fn functions() {
    check(&[
        ("sin(30)", "0.5"),
        ("cos(90)", "0"),
        ("sin(180)", "0"),
        ("tan(45)", "1"),
        ("asin(1)", "90"),
        ("atan2(1, -1)", "135"),
        ("round(-2.5)", "-3"),
        ("max([3, 9, 2])", "9"),
        ("min(3, 9, 2)", "2"),
        ("norm([3,4])", "5"),
        ("cross([1,0,0],[0,1,0])", "[0, 0, 1]"),
        ("cross([1,2],[3,4])", "-2"),
        ("concat([1],[2,3],4)", "[1, 2, 3, 4]"),
        ("lookup(1.5, [[1,10],[2,20]])", "15"),
        ("lookup(9, [[1,10],[2,20]])", "20"),
        ("search(\"b\", \"abcb\")", "[1]"),
        ("search(\"b\", \"abcb\", 0)", "[[1, 3]]"),
        ("search(2, [1,2,3,2], 0)", "[1, 3]"),
        ("search([\"c\"], [[\"a\",1],[\"c\",2]])", "[1]"),
        ("chr(65, 66)", "\"AB\""),
        ("ord(\"A\")", "65"),
        ("log(100)", "2"),
        ("is_undef(nothing)", "true"),
        ("is_num(1) && is_string(\"\") && is_list([]) && is_bool(true)", "true"),
        ("version_num()", "2.02101e+7"),
        ("(function(x) x * 2)(4)", "8"),
        ("let (a = 2, b = a + 1) a * b", "6"),
    ]);
}

#[test]
fn scopes() {
    let d = run_with(
        "a = 1; function f(x, y = a) = x + y; echo(f(10)); module m() { a = 5; echo(a, f(1)); } m(); a = 2; \
         module n() { function g() = 7; echo(g()); } n(); { b = 3; } echo(b); echo(f(y = 1, x = 2));",
        &[],
    );
    // The last value of `a` counts everywhere.
    assert_eq!(echoes(&d), ["12", "5, 3", "7", "3", "3"]);
}

#[test]
fn special_variables_are_dynamic() {
    let d = run_with(
        "$q = 1; function f() = $q; module m() { echo($q, f(), $children); children(); } \
         m($q = 5) echo($q); module o() { $q = 9; children(0); } o() { echo($q); echo(\"never\"); }",
        &[],
    );
    assert_eq!(echoes(&d), ["5, 5, 1", "5", "9"]);
}

#[test]
fn children_of_children() {
    let d = run_with(
        "module inner() { echo(\"i\", $children); children(); } module outer() { inner() { children(); } } outer() { echo(\"leaf\"); }",
        &[],
    );
    assert_eq!(echoes(&d), ["\"i\", 1", "\"leaf\""]);
}

#[test]
fn recursion() {
    let d = run_with("function sum(n, s = 0) = n == 0 ? s : sum(n - 1, s + n); echo(sum(300000));", &[]);
    assert_eq!(echoes(&d), ["4.50002e+10"]);
    let deep = run_with("function d(n) = n == 0 ? 0 : 1 + d(n - 1); echo(d(5000));", &[]);
    assert_eq!(echoes(&deep), ["5000"]);
    for text in ["function f(n) = 1 + f(n); echo(f(1));", "module m() { m(); } m();"] {
        let e = evaluate(text, Path::new("m.scad"), &Options::default(), &Files::default()).unwrap_err();
        assert!(e.text.contains("without end"), "{e}");
    }
}

#[test]
fn files() {
    let files = [
        ("lib/a.scad", "x = 5; module box() { echo(\"box\", x); } function dbl(n) = n * 2; echo(\"loaded\");"),
        ("b.scad", "y = 7;\nz = y + 1;"),
    ];
    let d = run_with("use <lib/a.scad>\ninclude <b.scad>\nbox(); echo(dbl(4), z, x);", &files);
    // `use` brings modules and functions, not variables or objects.
    assert_eq!(echoes(&d), ["\"box\", 5", "8, 8, undef"]);
    assert_eq!(warnings(&run_with("use <gone.scad>", &[])), 1);
}

#[test]
fn errors_say_where() {
    for (text, line, kind) in [
        ("a = 1;\nb = ;", 2, ErrorKind::Syntax),
        ("cube(1)\nsphere(2);\n}", 3, ErrorKind::Syntax),
        ("module m() {\n cube(1);", 2, ErrorKind::Syntax),
        ("x = \"open", 1, ErrorKind::Syntax),
        ("\n\nassert(1 > 2, \"no\");", 3, ErrorKind::Runtime),
        ("cube(1);\nsurface(\"a.png\");", 2, ErrorKind::Unsupported),
        ("import(\"a.dxf\");", 1, ErrorKind::Unsupported),
    ] {
        let e = evaluate(text, Path::new("m.scad"), &Options::default(), &Files::default()).unwrap_err();
        assert_eq!((e.line, e.kind), (line, kind), "{text}: {e}");
    }
}

#[test]
fn unknown_names_warn_and_go_on() {
    let d = run_with("echo(nothing); widget(5); echo(nofunc(1)); cube(1);", &[]);
    assert_eq!(warnings(&d), 3);
    assert_eq!(d.root.children.len(), 1);
}

#[test]
fn damaged_scripts_never_crash() {
    let text = "module m(a=[1,2]) { for (i=[0:2]) translate([i,0,0]) cube(a); } m(); x = \"é\\u00e9\"; echo(x[0]);";
    for (i, _) in text.char_indices() {
        for cut in [&text[..i], &text[i..]] {
            let _ = evaluate(cut, Path::new("m.scad"), &Options::default(), &Files::default());
        }
    }
    let nested = "(".repeat(100_000);
    let e = evaluate(&format!("a = {nested}"), Path::new("m.scad"), &Options::default(), &Files::default());
    assert_eq!(e.unwrap_err().kind, ErrorKind::Syntax);
}
