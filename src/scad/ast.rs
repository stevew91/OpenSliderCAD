//! The parsed script. Every expression keeps its byte range, which is what
//! lets a slider replace one value without touching anything around it.

use std::collections::HashMap;
use std::rc::Rc;

/// A byte range in a source file; file 0 is the main script.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Span {
    pub file: u16,
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn to(self, other: Span) -> Span {
        Span { file: self.file, start: self.start, end: other.end }
    }
}

pub type Name = Rc<str>;

#[derive(Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add, Sub, Mul, Div, Mod, Pow,
    Lt, Le, Gt, Ge, Eq, Ne,
    And, Or,
}

#[derive(Debug)]
pub enum ExprKind {
    Undef,
    Bool(bool),
    Num(f64),
    Str(Rc<str>),
    Var(Name),
    /// begin, step, end
    Range(Box<Expr>, Option<Box<Expr>>, Box<Expr>),
    Vector(Vec<Expr>),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Call(Box<Expr>, Vec<Arg>),
    Index(Box<Expr>, Box<Expr>),
    Member(Box<Expr>, Name),
    Let(Vec<Arg>, Box<Expr>),
    Assert(Vec<Arg>, Option<Box<Expr>>),
    Echo(Vec<Arg>, Option<Box<Expr>>),
    Function(Rc<FuncDef>),
    // List comprehension elements, only inside a vector.
    LcFor(Vec<Arg>, Box<Expr>),
    LcForC(Vec<Arg>, Box<Expr>, Vec<Arg>, Box<Expr>),
    LcIf(Box<Expr>, Box<Expr>, Option<Box<Expr>>),
    LcEach(Box<Expr>),
    LcLet(Vec<Arg>, Box<Expr>),
}

impl Expr {
    /// OpenSCAD's rule for what the Customizer can edit: values without names,
    /// sums or calls (a sign is allowed).
    pub fn is_literal(&self) -> bool {
        match &self.kind {
            ExprKind::Undef | ExprKind::Bool(_) | ExprKind::Num(_) | ExprKind::Str(_) => true,
            ExprKind::Neg(e) | ExprKind::Not(e) => e.is_literal(),
            ExprKind::Vector(items) => items.iter().all(Expr::is_literal),
            ExprKind::Range(a, s, b) => {
                a.is_literal() && b.is_literal() && s.as_ref().is_none_or(|s| s.is_literal())
            }
            _ => false,
        }
    }

    /// The number of a literal such as `-2.5`.
    pub fn literal_number(&self) -> Option<f64> {
        match &self.kind {
            ExprKind::Num(v) => Some(*v),
            ExprKind::Neg(e) => e.literal_number().map(|v| -v),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Arg {
    pub name: Option<Name>,
    pub value: Expr,
}

#[derive(Debug)]
pub struct Param {
    pub name: Name,
    pub default: Option<Expr>,
}

#[derive(Debug)]
pub struct FuncDef {
    pub name: Name,
    pub params: Vec<Param>,
    pub body: Expr,
}

#[derive(Debug)]
pub struct ModuleDef {
    pub name: Name,
    pub params: Vec<Param>,
    pub body: Rc<Scope>,
}

#[derive(Debug)]
pub struct Assign {
    pub name: Name,
    pub value: Expr,
    /// Of the whole statement.
    pub span: Span,
}

/// `!`, `#`, `%` before an object. (`*` drops the object while parsing.)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub root: bool,
    pub highlight: bool,
    pub background: bool,
}

#[derive(Debug)]
pub struct Inst {
    pub name: Name,
    pub args: Vec<Arg>,
    pub children: Rc<Scope>,
    /// `if` only.
    pub otherwise: Option<Rc<Scope>>,
    pub modifiers: Modifiers,
    pub span: Span,
}

/// A block: its variables, definitions and objects. Definitions apply to the
/// whole block, whatever their order.
#[derive(Debug, Default)]
pub struct Scope {
    pub assigns: Vec<Assign>,
    pub modules: HashMap<Name, Rc<ModuleDef>>,
    pub functions: HashMap<Name, Rc<FuncDef>>,
    pub insts: Vec<Inst>,
    /// Definitions brought in by `use <file>`.
    pub uses: Vec<Rc<Scope>>,
}

impl Scope {
    pub fn is_empty(&self) -> bool {
        self.assigns.is_empty() && self.insts.is_empty()
    }
}
