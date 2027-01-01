//! Values, and the expressions behind numbers.
//!
//! When a design is evaluated for `.mitcad` export, every number that comes
//! from a parameter carries the formula it was worked out with ([`Sym`]), so
//! `cube(width / 2)` can be exported as `width / 2` and not only as `30`.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use super::ast::FuncDef;
use super::eval::Env;

/// A formula over the script's parameters.
#[derive(Debug, Clone, PartialEq)]
pub enum Sym {
    /// A parameter, or one element of a vector parameter.
    Param(Arc<str>, Option<u8>),
    Const(f64),
    Neg(Arc<Sym>),
    Bin(char, Arc<Sym>, Arc<Sym>),
    /// `sin`, `cos`, `tan`, `abs`, `min`, `max`, `floor`, `ceil`, `sqrt`.
    Call(&'static str, Vec<Arc<Sym>>),
}

impl Sym {
    /// The parameters it reads.
    pub fn params(&self, out: &mut BTreeSet<Arc<str>>) {
        match self {
            Sym::Param(n, _) => {
                out.insert(n.clone());
            }
            Sym::Const(_) => {}
            Sym::Neg(a) => a.params(out),
            Sym::Bin(_, a, b) => {
                a.params(out);
                b.params(out);
            }
            Sym::Call(_, args) => args.iter().for_each(|a| a.params(out)),
        }
    }

    fn size(&self) -> usize {
        match self {
            Sym::Param(..) | Sym::Const(_) => 1,
            Sym::Neg(a) => 1 + a.size(),
            Sym::Bin(_, a, b) => 1 + a.size() + b.size(),
            Sym::Call(_, args) => 1 + args.iter().map(|a| a.size()).sum::<usize>(),
        }
    }
}

/// A formula longer than this is no use to a reader and is dropped.
const MAX_SYM: usize = 60;

/// A number with its formula, when it has one.
#[derive(Debug, Clone, PartialEq)]
pub struct Num {
    pub v: f64,
    pub s: Option<Arc<Sym>>,
}

impl From<f64> for Num {
    fn from(v: f64) -> Self {
        Num { v, s: None }
    }
}

impl Num {
    pub fn sym(&self) -> Arc<Sym> {
        self.s.clone().unwrap_or_else(|| Arc::new(Sym::Const(self.v)))
    }
    /// `v`, worked out from `a` and `b` with the operator `op`.
    pub fn bin(op: char, v: f64, a: &Num, b: &Num) -> Num {
        if a.s.is_none() && b.s.is_none() {
            return v.into();
        }
        let s = Sym::Bin(op, a.sym(), b.sym());
        Num { v, s: (s.size() <= MAX_SYM).then(|| Arc::new(s)) }
    }
    pub fn call(name: &'static str, v: f64, args: &[Num]) -> Num {
        if args.iter().all(|a| a.s.is_none()) {
            return v.into();
        }
        let s = Sym::Call(name, args.iter().map(Num::sym).collect());
        Num { v, s: (s.size() <= MAX_SYM).then(|| Arc::new(s)) }
    }
    pub fn neg(&self) -> Num {
        Num { v: -self.v, s: self.s.as_ref().map(|s| Arc::new(Sym::Neg(s.clone()))) }
    }
}

#[derive(Clone)]
pub enum Value {
    Undef,
    Bool(bool),
    Num(Num),
    Str(Rc<str>),
    Vec(Rc<Vec<Value>>),
    Range { begin: f64, step: f64, end: f64 },
    Func(Rc<FuncDef>, Rc<Env>),
}

impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Num(v.into())
    }
}
impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}
impl From<Vec<Value>> for Value {
    fn from(v: Vec<Value>) -> Self {
        Value::Vec(Rc::new(v))
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::Str(v.into())
    }
}

/// OpenSCAD's limit on the steps of a loop.
pub const MAX_RANGE: u32 = 10_000_000;

pub fn range_len(begin: f64, step: f64, end: f64) -> u32 {
    if begin.is_nan() || step.is_nan() || end.is_nan() {
        return 0;
    }
    if (step < 0.0 && begin < end) || (step >= 0.0 && begin > end) {
        return 0;
    }
    if begin == end || step.is_infinite() {
        return 1;
    }
    if begin.is_infinite() || end.is_infinite() || step == 0.0 {
        return u32::MAX;
    }
    // next_up: 0.3 / 0.1 must count as 3 whole steps.
    let n = ((end - begin) / step).next_up();
    if n >= f64::from(u32::MAX - 1) { u32::MAX } else { n as u32 + 1 }
}

impl Value {
    pub fn truthy(&self) -> bool {
        match self {
            Value::Undef => false,
            Value::Bool(b) => *b,
            Value::Num(n) => n.v != 0.0,
            Value::Str(s) => !s.is_empty(),
            Value::Vec(v) => !v.is_empty(),
            Value::Range { .. } | Value::Func(..) => true,
        }
    }

    pub fn num(&self) -> Option<&Num> {
        match self {
            Value::Num(n) => Some(n),
            _ => None,
        }
    }

    pub fn list(&self) -> Option<&[Value]> {
        match self {
            Value::Vec(v) => Some(v),
            _ => None,
        }
    }

    /// Equality as `==` gives it: values of different kinds are not equal.
    pub fn same(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Undef, Value::Undef) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Num(a), Value::Num(b)) => a.v == b.v,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Vec(a), Value::Vec(b)) => a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.same(y)),
            (Value::Range { begin: a, step: b, end: c }, Value::Range { begin: x, step: y, end: z }) => {
                a == x && b == y && c == z
            }
            (Value::Func(a, _), Value::Func(b, _)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// As `str()` writes it: texts without quotes at the top level.
    pub fn text(&self) -> String {
        match self {
            Value::Str(s) => s.to_string(),
            v => v.echo(),
        }
    }

    /// As `echo()` writes it.
    pub fn echo(&self) -> String {
        match self {
            Value::Undef => "undef".into(),
            Value::Bool(b) => b.to_string(),
            Value::Num(n) => format_number(n.v),
            Value::Str(s) => format!("\"{s}\""),
            Value::Vec(v) => {
                format!("[{}]", v.iter().map(Value::echo).collect::<Vec<_>>().join(", "))
            }
            Value::Range { begin, step, end } => {
                format!("[{} : {} : {}]", format_number(*begin), format_number(*step), format_number(*end))
            }
            Value::Func(f, _) => {
                let names: Vec<&str> = f.params.iter().map(|p| &*p.name).collect();
                format!("function({})", names.join(", "))
            }
        }
    }
}

/// A number as OpenSCAD prints it: six significant digits, no trailing zeros.
pub fn format_number(v: f64) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf" } else { "-inf" }.into();
    }
    if v == 0.0 {
        return "0".into();
    }
    let sci = format!("{v:.5e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let trim = |s: &str| -> String {
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s.to_owned() }
    };
    if (-5..6).contains(&exp) {
        trim(&format!("{v:.*}", (5 - exp).max(0) as usize))
    } else {
        format!("{}e{}{}", trim(mantissa), if exp < 0 { "-" } else { "+" }, exp.abs())
    }
}
