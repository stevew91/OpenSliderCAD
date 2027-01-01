//! Parameter names and formulas as MitCad reads them.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::params::rewrite::number_text;
use crate::scad::value::Sym;

/// Unit names, as written.
const UNITS: [&str; 17] = [
    "um", "micron", "µm", "μm", "mm", "cm", "m", "km", "in", "inch", "ft", "foot", "yd", "mi", "mil", "rad", "deg",
];
/// Functions, constants and kept words, in any case.
const WORDS: [&str; 58] = [
    "grad", "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sinh", "cosh", "tanh", "asinh", "acosh", "atanh",
    "sqrt", "abs", "sign", "exp", "ln", "log", "floor", "ceil", "round", "min", "max", "pow", "if", "and", "or",
    "not", "ceiling", "roundup", "rounddown", "mround", "trunc", "int", "mod", "quotient", "even", "odd", "sum",
    "average", "product", "median", "clamp", "ifs", "switch", "choose", "iferror", "radians", "degrees", "let",
    "value", "pi", "random", "gravity", "speedoflight", "e",
];

fn reserved(name: &str) -> bool {
    UNITS.contains(&name) || (name != "e" && WORDS.iter().any(|w| w.eq_ignore_ascii_case(name)))
}

/// Gives each parameter a name MitCad takes, and dimensions names of their
/// own (`d1`, `d2`, …).
#[derive(Default)]
pub struct Names {
    used: HashSet<String>,
    of: HashMap<(Arc<str>, Option<u8>), String>,
    next: u32,
    /// Formulas are for Fusion instead.
    pub fusion: bool,
}

/// The names of a vector's elements.
pub const AXES: [&str; 4] = ["x", "y", "z", "w"];

impl Names {
    pub fn new(fusion: bool) -> Self {
        Names { fusion, ..Default::default() }
    }

    /// The name for a script's variable, or for one element of it.
    pub fn parameter(&mut self, name: &str, element: Option<u8>) -> String {
        let key = (Arc::from(name), element);
        if let Some(n) = self.of.get(&key) {
            return n.clone();
        }
        let mut base = match name.strip_prefix('$') {
            Some(n) => format!("{n}_"),
            None => name.to_owned(),
        };
        if let Some(i) = element {
            base = format!("{base}_{}", AXES[usize::from(i.min(3))]);
        }
        // OpenSCAD's names may start with a digit.
        if base.starts_with(|c: char| c.is_ascii_digit()) {
            base.insert(0, '_');
        }
        let mut out = base.clone();
        let mut n = 0;
        while reserved(&out) || self.used.contains(&out) {
            n += 1;
            out = format!("{base}_{n}");
        }
        self.used.insert(out.clone());
        self.of.insert(key, out.clone());
        out
    }

    pub fn dimension(&mut self) -> String {
        loop {
            self.next += 1;
            let n = format!("d{}", self.next);
            if self.used.insert(n.clone()) {
                return n;
            }
        }
    }

    /// A formula in MitCad's language.
    pub fn formula(&mut self, s: &Sym) -> String {
        self.write(s, 0)
    }

    /// `level`: how tightly the surroundings bind.
    fn write(&mut self, s: &Sym, level: u8) -> String {
        let (text, own) = match s {
            Sym::Param(n, i) => (self.parameter(n, *i), 9),
            Sym::Const(v) => (number_text(*v, None), if *v < 0.0 { 3 } else { 9 }),
            Sym::Neg(a) => (format!("-{}", self.write(a, 4)), 3),
            Sym::Bin(op, a, b) => {
                let l = match op {
                    '+' | '-' => 1,
                    '*' | '/' => 2,
                    _ => 5,
                };
                // a - (b - c) and a / (b / c) need their parentheses, and
                // both sides of a power.
                let left = self.write(a, if l == 5 { 6 } else { l });
                let right = self.write(b, l + 1);
                (format!("{left} {op} {right}"), l)
            }
            Sym::Call(f, args) if self.fusion => (self.fusion_call(f, args), 9),
            Sym::Call(f, args) => {
                let args: Vec<String> = args.iter().map(|a| self.write(a, 0)).collect();
                (format!("{f}({})", args.join("; ")), 9)
            }
        };
        if own < level { format!("({text})") } else { text }
    }

    /// Fusion takes angles with a unit, two values for min and max, and its
    /// sign() knows no minus.
    fn fusion_call(&mut self, f: &str, args: &[Arc<Sym>]) -> String {
        let args: Vec<String> = args.iter().map(|a| self.write(a, 0)).collect();
        match (f, &args[..]) {
            ("sin" | "cos" | "tan", [a]) => format!("{f}(({a}) * 1 deg)"),
            ("sign", [a]) => format!("if({a} > 0; 1; if({a} < 0; 0 - 1; 0))"),
            ("min" | "max", [first, rest @ ..]) => {
                rest.iter().fold(first.clone(), |all, a| format!("{f}({all}; {a})"))
            }
            _ => format!("{f}({})", args.join("; ")),
        }
    }
}
