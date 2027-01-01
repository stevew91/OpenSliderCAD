//! Evaluates a parsed script into a tree of shapes.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use manifold_rust::cancel::CancelToken;

use super::ast::*;
use super::builtins;
use super::node::*;
use super::parser::{Program, parse};
use super::value::*;
use super::{ErrorKind, FileLoader, Level, Message, ScadError, colors};

/// Variables of a block, inside the block around it.
pub struct Env {
    vars: RefCell<HashMap<Name, Value>>,
    parent: Option<Rc<Env>>,
    /// The block whose modules and functions are visible here.
    scope: Option<Rc<Scope>>,
}

impl Env {
    fn new(parent: Option<&Rc<Env>>, scope: Option<Rc<Scope>>) -> Rc<Env> {
        Rc::new(Env { vars: RefCell::default(), parent: parent.cloned(), scope })
    }
    fn set(&self, name: &Name, v: Value) {
        self.vars.borrow_mut().insert(name.clone(), v);
    }
    fn get(self: &Rc<Env>, name: &str) -> Option<Value> {
        let mut env = Some(self);
        while let Some(e) = env {
            if let Some(v) = e.vars.borrow().get(name) {
                return Some(v.clone());
            }
            env = e.parent.as_ref();
        }
        None
    }
}

/// The objects given to a module between its braces.
struct Children {
    scope: Rc<Scope>,
    env: Rc<Env>,
    outer: Option<Rc<Children>>,
}

#[derive(Default, Clone)]
pub struct Options {
    /// Keep the formulas of numbers, for parametric export.
    pub track_formulas: bool,
    /// The value of `$preview`.
    pub preview: bool,
    /// Set from another thread to stop.
    pub cancel: Option<CancelToken>,
    pub libraries: Vec<PathBuf>,
}

/// An evaluated script.
#[derive(Debug, Clone)]
pub struct Design {
    pub root: Node,
    pub messages: Vec<Message>,
    /// Parameters whose value shaped the design in a way a formula cannot
    /// follow: loop counts, conditions, polygon points. Only filled with
    /// [`Options::track_formulas`].
    pub fixed_params: BTreeSet<Arc<str>>,
}

/// Stack for deeply recursive scripts. Only the part used takes memory.
const STACK: usize = 1 << 30;
/// Nested user function and module calls before giving up.
const MAX_CALLS: u32 = 20_000;
const MAX_MESSAGES: usize = 500;

/// Parses and evaluates the script `text`, which is at `path`.
pub fn evaluate(
    text: &str,
    path: &Path,
    options: &Options,
    loader: &(dyn FileLoader + Sync),
) -> Result<Design, ScadError> {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .name("scad".into())
            .stack_size(STACK)
            .spawn_scoped(s, || {
                let program = parse(text, path, &options.libraries, loader)?;
                Evaluator::new(&program, path, options, loader).run()
            })
            .map_err(|e| runtime(format!("cannot start the evaluator: {e}")))?
            .join()
            .unwrap_or_else(|_| Err(runtime("the evaluator stopped unexpectedly".into())))
    })
}

fn runtime(text: String) -> ScadError {
    ScadError { kind: ErrorKind::Runtime, text, line: 0, file: None }
}

type R<T> = Result<T, ScadError>;

enum Flow {
    Done(Value),
    /// A call in tail position, run without growing the stack.
    Tail(Rc<FuncDef>, Rc<Env>, Vec<(Option<Name>, Value)>),
}

pub struct Evaluator<'a> {
    program: &'a Program,
    dir: PathBuf,
    options: &'a Options,
    loader: &'a dyn FileLoader,
    /// `$` variables: dynamic, the last one with a name counts.
    dynamic: Vec<(Name, Value)>,
    children: Option<Rc<Children>>,
    pub(super) modules: Vec<Name>,
    messages: Vec<Message>,
    fixed: BTreeSet<Arc<str>>,
    used_files: HashMap<*const Scope, Rc<Env>>,
    /// Environments held by function values, emptied at the end so that the
    /// reference cycles they make are freed.
    captured: Vec<Rc<Env>>,
    calls: u32,
    steps: u32,
    pub(super) random: u64,
    span: Span,
}

impl Drop for Evaluator<'_> {
    fn drop(&mut self) {
        for env in &self.captured {
            env.vars.borrow_mut().clear();
        }
    }
}

/// The arguments of a built-in module by name.
struct Args(HashMap<Name, Value>);

impl Args {
    fn get(&self, name: &str) -> &Value {
        self.0.get(name).unwrap_or(&Value::Undef)
    }
}

impl<'a> Evaluator<'a> {
    fn new(program: &'a Program, path: &Path, options: &'a Options, loader: &'a dyn FileLoader) -> Self {
        let vars: [(&str, Value); 10] = [
            ("$fn", 0.0.into()),
            ("$fa", 12.0.into()),
            ("$fs", 2.0.into()),
            ("$t", 0.0.into()),
            ("$preview", options.preview.into()),
            ("$children", 0.0.into()),
            ("$vpr", vec![55.0.into(), 0.0.into(), 25.0.into()].into()),
            ("$vpt", vec![0.0.into(), 0.0.into(), 0.0.into()].into()),
            ("$vpd", 140.0.into()),
            ("$parent_modules", 0.0.into()),
        ];
        Evaluator {
            program,
            dir: path.parent().unwrap_or(Path::new("")).to_owned(),
            options,
            loader,
            dynamic: vars.into_iter().map(|(n, v)| (n.into(), v)).collect(),
            children: None,
            modules: Vec::new(),
            messages: program.warnings.clone(),
            fixed: BTreeSet::new(),
            used_files: HashMap::new(),
            captured: Vec::new(),
            calls: 0,
            steps: 0,
            random: 0x9E37_79B9_7F4A_7C15,
            span: Span::default(),
        }
    }

    fn run(mut self) -> R<Design> {
        let scope = self.program.root.clone();
        let env = Env::new(None, Some(scope.clone()));
        self.assigns(&scope, &env, true)?;
        let children = self.objects(&scope, &env)?;
        Ok(Design {
            root: Node::new(Kind::Group, children, 0),
            messages: std::mem::take(&mut self.messages),
            fixed_params: std::mem::take(&mut self.fixed),
        })
    }

    // ---- messages ----

    fn say(&mut self, level: Level, text: String) {
        let m = Message { level, text, line: self.program.line(self.span), file: self.program.file(self.span) };
        if self.messages.len() < MAX_MESSAGES && (level == Level::Echo || !self.messages.contains(&m)) {
            self.messages.push(m);
        }
    }
    pub(super) fn warn(&mut self, text: String) {
        self.say(Level::Warning, text);
    }
    fn fail<T>(&self, kind: ErrorKind, text: String) -> R<T> {
        Err(ScadError { kind, text, line: self.program.line(self.span), file: self.program.file(self.span) })
    }
    fn unsupported<T>(&self, what: &str) -> R<T> {
        self.fail(ErrorKind::Unsupported, format!("{what} is not supported by Open Slider CAD yet"))
    }
    fn tick(&mut self) -> R<()> {
        self.steps = self.steps.wrapping_add(1);
        if self.steps.is_multiple_of(1024) && self.options.cancel.as_ref().is_some_and(CancelToken::is_cancelled) {
            return self.fail(ErrorKind::Cancelled, "cancelled".into());
        }
        Ok(())
    }

    // ---- numbers whose formula ends here ----

    /// Notes that a parameter's value was used in a way no formula follows.
    fn fix(&mut self, n: &Num) {
        if let Some(s) = &n.s {
            s.params(&mut self.fixed);
        }
    }
    fn plain(&mut self, v: &Value) -> Option<f64> {
        let n = v.num()?;
        self.fix(n);
        Some(n.v)
    }
    fn plain_all(&mut self, v: &Value) {
        match v {
            Value::Num(n) => self.fix(n),
            Value::Vec(items) if self.options.track_formulas => items.iter().for_each(|i| self.plain_all(i)),
            _ => {}
        }
    }

    /// Notes the parameters of `from` that no formula in `to` has.
    pub(super) fn note_lost(&mut self, from: &[Value], to: &Value) {
        fn collect(v: &Value, out: &mut BTreeSet<Arc<str>>) {
            match v {
                Value::Num(Num { s: Some(s), .. }) => s.params(out),
                Value::Vec(items) => items.iter().for_each(|i| collect(i, out)),
                _ => {}
            }
        }
        if !self.options.track_formulas {
            return;
        }
        let (mut before, mut after) = (BTreeSet::new(), BTreeSet::new());
        from.iter().for_each(|v| collect(v, &mut before));
        if !before.is_empty() {
            collect(to, &mut after);
            self.fixed.extend(before.difference(&after).cloned());
        }
    }

    // ---- variables ----

    fn dynamic(&self, name: &str) -> Value {
        self.dynamic.iter().rev().find(|(n, _)| &**n == name).map_or(Value::Undef, |(_, v)| v.clone())
    }

    fn set(&mut self, env: &Env, name: &Name, v: Value) {
        if name.starts_with('$') {
            self.dynamic.push((name.clone(), v));
        } else {
            env.set(name, v);
        }
    }

    /// Runs the assignments of a block. In the main script, the parameters
    /// become the starting points of formulas.
    fn assigns(&mut self, scope: &Rc<Scope>, env: &Rc<Env>, top: bool) -> R<()> {
        for a in &scope.assigns {
            self.span = a.value.span;
            let mut v = self.eval(&a.value, env)?;
            if top && self.options.track_formulas && a.span.file == 0 && a.value.is_literal() && !a.name.starts_with('$')
            {
                let name: Arc<str> = (&*a.name).into();
                let mark = |v: &Value, i| match v {
                    Value::Num(n) => {
                        Value::Num(Num { v: n.v, s: Some(Arc::new(Sym::Param(name.clone(), i))) })
                    }
                    v => v.clone(),
                };
                v = match &v {
                    Value::Vec(items) if items.len() <= 4 => {
                        items.iter().enumerate().map(|(i, x)| mark(x, Some(i as u8))).collect::<Vec<_>>().into()
                    }
                    v => mark(v, None),
                };
            }
            self.set(env, &a.name, v);
        }
        Ok(())
    }

    /// The environment of a file brought in by `use`.
    fn used_env(&mut self, scope: &Rc<Scope>) -> R<Rc<Env>> {
        if let Some(env) = self.used_files.get(&Rc::as_ptr(scope)) {
            return Ok(env.clone());
        }
        let env = Env::new(None, Some(scope.clone()));
        self.used_files.insert(Rc::as_ptr(scope), env.clone());
        let mark = self.dynamic.len();
        self.assigns(scope, &env, false)?;
        self.dynamic.truncate(mark);
        Ok(env)
    }

    fn find<T: ?Sized>(
        &mut self,
        env: &Rc<Env>,
        pick: impl Fn(&Scope) -> Option<Rc<T>>,
    ) -> R<Option<(Rc<T>, Rc<Env>)>> {
        let mut at = Some(env.clone());
        while let Some(e) = at {
            if let Some(scope) = &e.scope {
                if let Some(d) = pick(scope) {
                    return Ok(Some((d, e.clone())));
                }
                for used in scope.uses.iter().rev() {
                    if let Some(d) = pick(used) {
                        let env = self.used_env(used)?;
                        return Ok(Some((d, env)));
                    }
                }
            }
            at = e.parent.clone();
        }
        Ok(None)
    }

    // ---- expressions ----

    fn eval(&mut self, e: &Expr, env: &Rc<Env>) -> R<Value> {
        Ok(match &e.kind {
            ExprKind::Undef => Value::Undef,
            ExprKind::Bool(b) => Value::Bool(*b),
            ExprKind::Num(v) => (*v).into(),
            ExprKind::Str(s) => Value::Str(s.clone()),
            ExprKind::Var(name) => self.variable(name, env, e.span),
            ExprKind::Range(a, s, b) => self.range(a, s.as_deref(), b, env)?,
            ExprKind::Vector(items) => {
                let mut out = Vec::with_capacity(items.len());
                for i in items {
                    self.element(i, env, &mut out)?;
                }
                out.into()
            }
            ExprKind::Neg(x) => match self.eval(x, env)? {
                Value::Num(n) => Value::Num(n.neg()),
                v @ Value::Vec(_) => multiply(&v, &(-1.0).into()),
                _ => Value::Undef,
            },
            ExprKind::Not(x) => {
                let v = self.eval(x, env)?;
                self.plain_all(&v);
                (!v.truthy()).into()
            }
            ExprKind::Binary(op, a, b) => self.binary(*op, a, b, env)?,
            ExprKind::Index(a, i) => {
                let (a, i) = (self.eval(a, env)?, self.eval(i, env)?);
                let i = self.plain(&i);
                index(&a, i)
            }
            ExprKind::Member(a, name) => {
                let a = self.eval(a, env)?;
                let i = ["x", "y", "z"].iter().position(|n| *n == &**name);
                match (&a, i, &**name) {
                    (Value::Vec(_), Some(i), _) => index(&a, Some(i as f64)),
                    (Value::Range { begin, .. }, _, "begin") => (*begin).into(),
                    (Value::Range { step, .. }, _, "step") => (*step).into(),
                    (Value::Range { end, .. }, _, "end") => (*end).into(),
                    _ => Value::Undef,
                }
            }
            ExprKind::Function(def) => {
                self.captured.push(env.clone());
                Value::Func(def.clone(), env.clone())
            }
            ExprKind::LcFor(..) | ExprKind::LcForC(..) | ExprKind::LcIf(..) | ExprKind::LcEach(..)
            | ExprKind::LcLet(..) => {
                let mut out = Vec::new();
                self.element(e, env, &mut out)?;
                out.into()
            }
            ExprKind::Ternary(..) | ExprKind::Let(..) | ExprKind::Assert(..) | ExprKind::Echo(..)
            | ExprKind::Call(..) => {
                let mark = self.dynamic.len();
                let flow = self.tail(e, env)?;
                let v = match flow {
                    Flow::Done(v) => v,
                    Flow::Tail(def, home, args) => self.call(def, home, args)?,
                };
                self.dynamic.truncate(mark);
                v
            }
        })
    }

    fn variable(&mut self, name: &Name, env: &Rc<Env>, span: Span) -> Value {
        if name.starts_with('$') {
            return self.dynamic(name);
        }
        match env.get(name) {
            Some(v) => v,
            None if &**name == "PI" => std::f64::consts::PI.into(),
            None => {
                self.span = span;
                self.warn(format!("unknown variable “{name}”"));
                Value::Undef
            }
        }
    }

    fn range(&mut self, a: &Expr, s: Option<&Expr>, b: &Expr, env: &Rc<Env>) -> R<Value> {
        let a = self.eval(a, env)?;
        let s = s.map(|s| self.eval(s, env)).transpose()?;
        let b = self.eval(b, env)?;
        let (Some(mut begin), Some(mut end)) = (self.plain(&a), self.plain(&b)) else {
            return Ok(Value::Undef);
        };
        let step = match s {
            Some(s) => match self.plain(&s) {
                Some(s) => s,
                None => return Ok(Value::Undef),
            },
            None => {
                // `[5:0]` counts up from 0 in OpenSCAD 2021.01.
                if end < begin {
                    std::mem::swap(&mut begin, &mut end);
                    self.warn("a range [begin:end] with begin greater than end is deprecated".into());
                }
                1.0
            }
        };
        Ok(Value::Range { begin, step, end })
    }

    fn binary(&mut self, op: BinOp, a: &Expr, b: &Expr, env: &Rc<Env>) -> R<Value> {
        let a = self.eval(a, env)?;
        if matches!(op, BinOp::And | BinOp::Or) {
            self.plain_all(&a);
            if a.truthy() == (op == BinOp::Or) {
                return Ok((op == BinOp::Or).into());
            }
            let b = self.eval(b, env)?;
            self.plain_all(&b);
            return Ok(b.truthy().into());
        }
        let b = self.eval(b, env)?;
        let v = self.operate(op, &a, &b);
        // A formula that grew too long is dropped.
        if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Pow) {
            self.note_lost(&[a, b], &v);
        }
        Ok(v)
    }

    fn operate(&mut self, op: BinOp, a: &Value, b: &Value) -> Value {
        match op {
            BinOp::Add => add(a, b, '+'),
            BinOp::Sub => add(a, b, '-'),
            BinOp::Mul => multiply(a, b),
            BinOp::Div => divide(a, b),
            BinOp::Mod => match (a, b) {
                (Value::Num(x), Value::Num(y)) => {
                    let v = x.v % y.v;
                    self.plain_all(a);
                    self.plain_all(b);
                    v.into()
                }
                _ => Value::Undef,
            },
            BinOp::Pow => match (a, b) {
                (Value::Num(x), Value::Num(y)) => Value::Num(Num::bin('^', x.v.powf(y.v), x, y)),
                _ => Value::Undef,
            },
            BinOp::Eq | BinOp::Ne => {
                self.plain_all(a);
                self.plain_all(b);
                (a.same(b) == (op == BinOp::Eq)).into()
            }
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                self.plain_all(a);
                self.plain_all(b);
                let o = match (a, b) {
                    (Value::Num(x), Value::Num(y)) => x.v.partial_cmp(&y.v),
                    (Value::Str(x), Value::Str(y)) => Some(x.cmp(y)),
                    (Value::Bool(x), Value::Bool(y)) => Some(x.cmp(y)),
                    _ => return Value::Undef,
                };
                o.is_some_and(|o| match op {
                    BinOp::Lt => o.is_lt(),
                    BinOp::Le => o.is_le(),
                    BinOp::Gt => o.is_gt(),
                    _ => o.is_ge(),
                })
                .into()
            }
            BinOp::And | BinOp::Or => unreachable!("handled above"),
        }
    }

    /// Evaluates `e`; a user function called last is returned, not called.
    fn tail(&mut self, e: &Expr, env: &Rc<Env>) -> R<Flow> {
        self.tick()?;
        match &e.kind {
            ExprKind::Ternary(c, a, b) => {
                let c = self.eval(c, env)?;
                self.plain_all(&c);
                self.tail(if c.truthy() { a } else { b }, env)
            }
            ExprKind::Let(args, body) => {
                let env = self.let_env(args, env)?;
                self.tail(body, &env)
            }
            ExprKind::Assert(args, body) => {
                self.span = e.span;
                self.assert(args, env)?;
                body.as_ref().map_or(Ok(Flow::Done(Value::Undef)), |b| self.tail(b, env))
            }
            ExprKind::Echo(args, body) => {
                self.span = e.span;
                self.echo(args, env)?;
                body.as_ref().map_or(Ok(Flow::Done(Value::Undef)), |b| self.tail(b, env))
            }
            ExprKind::Call(f, args) => {
                let target = match &f.kind {
                    ExprKind::Var(name) if !matches!(env.get(name), Some(Value::Func(..))) && !name.starts_with('$') => {
                        match self.find(env, |s| s.functions.get(name).cloned())? {
                            Some(t) => t,
                            None => {
                                let mut values = Vec::with_capacity(args.len());
                                for a in args {
                                    // is_undef(x) must not warn about x.
                                    if &**name == "is_undef"
                                        && let ExprKind::Var(n) = &a.value.kind
                                        && !n.starts_with('$')
                                    {
                                        values.push(env.get(n).unwrap_or(Value::Undef));
                                        continue;
                                    }
                                    values.push(self.eval(&a.value, env)?);
                                }
                                self.span = e.span;
                                return Ok(Flow::Done(match builtins::call(self, name, &values) {
                                    Some(v) => v,
                                    None => {
                                        self.warn(format!("unknown function “{name}”"));
                                        Value::Undef
                                    }
                                }));
                            }
                        }
                    }
                    _ => match self.eval(f, env)? {
                        Value::Func(def, home) => (def, home),
                        v => {
                            self.span = e.span;
                            self.warn(format!("cannot call {}: it is no function", v.echo()));
                            return Ok(Flow::Done(Value::Undef));
                        }
                    },
                };
                let args = self.values(args, env)?;
                self.span = e.span;
                Ok(Flow::Tail(target.0, target.1, args))
            }
            _ => self.eval(e, env).map(Flow::Done),
        }
    }

    fn values(&mut self, args: &[Arg], env: &Rc<Env>) -> R<Vec<(Option<Name>, Value)>> {
        args.iter().map(|a| Ok((a.name.clone(), self.eval(&a.value, env)?))).collect()
    }

    fn call(&mut self, mut def: Rc<FuncDef>, mut home: Rc<Env>, mut args: Vec<(Option<Name>, Value)>) -> R<Value> {
        self.enter(&def.name)?;
        let mark = self.dynamic.len();
        let result = loop {
            self.dynamic.truncate(mark);
            let env = Env::new(Some(&home), None);
            self.bind(&def.params, args, &home, &env)?;
            match self.tail(&def.body, &env)? {
                Flow::Done(v) => break v,
                Flow::Tail(d, h, a) => (def, home, args) = (d, h, a),
            }
        };
        self.dynamic.truncate(mark);
        self.calls -= 1;
        Ok(result)
    }

    fn enter(&mut self, name: &str) -> R<()> {
        self.calls += 1;
        if self.calls > MAX_CALLS {
            return self.fail(ErrorKind::Runtime, format!("“{name}” calls itself without end"));
        }
        Ok(())
    }

    /// Gives a function or module its arguments.
    fn bind(&mut self, params: &[Param], args: Vec<(Option<Name>, Value)>, home: &Rc<Env>, env: &Rc<Env>) -> R<()> {
        let mut at = 0;
        for (name, v) in args {
            match name {
                Some(n) => {
                    if !n.starts_with('$') && !params.iter().any(|p| p.name == n) {
                        self.warn(format!("“{n}” is not one of the parameters"));
                    }
                    self.set(env, &n, v);
                }
                None => {
                    if let Some(p) = params.get(at) {
                        self.set(env, &p.name, v);
                    }
                    at += 1;
                }
            }
        }
        if at > params.len() {
            self.warn("too many arguments".into());
        }
        for p in params {
            let given = env.vars.borrow().contains_key(&p.name)
                || (p.name.starts_with('$') && self.dynamic.iter().rev().take(8).any(|(n, _)| *n == p.name));
            if !given {
                let v = match &p.default {
                    Some(d) => self.eval(d, home)?,
                    None => Value::Undef,
                };
                self.set(env, &p.name, v);
            }
        }
        Ok(())
    }

    fn let_env(&mut self, args: &[Arg], env: &Rc<Env>) -> R<Rc<Env>> {
        let inner = Env::new(Some(env), None);
        for a in args {
            let v = self.eval(&a.value, &inner)?;
            if let Some(n) = &a.name {
                self.set(&inner, n, v);
            }
        }
        Ok(inner)
    }

    /// What an assert() or an echo() looks at does not shape the design.
    fn assert(&mut self, args: &[Arg], env: &Rc<Env>) -> R<()> {
        let before = self.fixed.clone();
        self.check(args, env)?;
        self.fixed = before;
        Ok(())
    }

    fn check(&mut self, args: &[Arg], env: &Rc<Env>) -> R<()> {
        let mut cond = Value::Undef;
        let mut message = None;
        for (i, a) in args.iter().enumerate() {
            let v = self.eval(&a.value, env)?;
            match (a.name.as_deref(), i) {
                (Some("condition"), _) | (None, 0) => cond = v,
                (Some("message"), _) | (None, 1) => message = Some(v.text()),
                _ => {}
            }
        }
        if cond.truthy() {
            return Ok(());
        }
        let text = message.map_or("an assertion failed".to_owned(), |m| format!("an assertion failed: {m}"));
        self.fail(ErrorKind::Runtime, text)
    }

    fn echo(&mut self, args: &[Arg], env: &Rc<Env>) -> R<()> {
        let before = self.fixed.clone();
        self.print(args, env)?;
        self.fixed = before;
        Ok(())
    }

    fn print(&mut self, args: &[Arg], env: &Rc<Env>) -> R<()> {
        let mut parts = Vec::new();
        for a in args {
            let v = self.eval(&a.value, env)?.echo();
            parts.push(a.name.as_ref().map_or(v.clone(), |n| format!("{n} = {v}")));
        }
        self.say(Level::Echo, parts.join(", "));
        Ok(())
    }

    /// The values a loop runs over.
    fn items(&mut self, v: &Value) -> R<Vec<Value>> {
        Ok(match v {
            Value::Undef => Vec::new(),
            Value::Range { begin, step, end } => {
                let n = range_len(*begin, *step, *end);
                if n >= MAX_RANGE {
                    self.warn("a range has too many steps and is skipped".into());
                    return Ok(Vec::new());
                }
                (0..n).map(|i| (begin + f64::from(i) * step).into()).collect()
            }
            Value::Vec(items) => items.to_vec(),
            Value::Str(s) => s.chars().map(|c| Value::Str(c.to_string().into())).collect(),
            v => vec![v.clone()],
        })
    }

    fn element(&mut self, e: &Expr, env: &Rc<Env>, out: &mut Vec<Value>) -> R<()> {
        match &e.kind {
            ExprKind::LcFor(args, body) => self.lc_for(args, body, env, out)?,
            ExprKind::LcForC(init, cond, step, body) => {
                let mut inner = self.let_env(init, env)?;
                let mut n = 0;
                loop {
                    let c = self.eval(cond, &inner)?;
                    self.plain_all(&c);
                    if !c.truthy() {
                        break;
                    }
                    self.element(body, &inner, out)?;
                    n += 1;
                    if n > 1_000_000 {
                        self.span = e.span;
                        return self.fail(ErrorKind::Runtime, "a for loop does not end".into());
                    }
                    let next = Env::new(Some(env), None);
                    *next.vars.borrow_mut() = inner.vars.borrow().clone();
                    for a in step {
                        let v = self.eval(&a.value, &next)?;
                        if let Some(name) = &a.name {
                            self.set(&next, name, v);
                        }
                    }
                    inner = next;
                }
            }
            ExprKind::LcIf(c, a, b) => {
                let c = self.eval(c, env)?;
                self.plain_all(&c);
                if c.truthy() {
                    self.element(a, env, out)?;
                } else if let Some(b) = b {
                    self.element(b, env, out)?;
                }
            }
            ExprKind::LcEach(x) => {
                let mut inner = Vec::new();
                self.element(x, env, &mut inner)?;
                for v in inner {
                    match v {
                        Value::Vec(_) | Value::Range { .. } | Value::Str(_) => out.extend(self.items(&v)?),
                        Value::Undef => {}
                        v => out.push(v),
                    }
                }
            }
            ExprKind::LcLet(args, body) => {
                let mark = self.dynamic.len();
                let inner = self.let_env(args, env)?;
                self.element(body, &inner, out)?;
                self.dynamic.truncate(mark);
            }
            _ => out.push(self.eval(e, env)?),
        }
        Ok(())
    }

    fn lc_for(&mut self, args: &[Arg], body: &Expr, env: &Rc<Env>, out: &mut Vec<Value>) -> R<()> {
        let Some((first, rest)) = args.split_first() else {
            return self.element(body, env, out);
        };
        let over = self.eval(&first.value, env)?;
        for v in self.items(&over)? {
            self.tick()?;
            let inner = Env::new(Some(env), None);
            if let Some(n) = &first.name {
                self.set(&inner, n, v);
            }
            self.lc_for(rest, body, &inner, out)?;
        }
        Ok(())
    }

    // ---- objects ----

    /// A block's own variables, then its objects.
    fn block(&mut self, scope: &Rc<Scope>, env: &Rc<Env>) -> R<Vec<Node>> {
        if scope.is_empty() {
            return Ok(Vec::new());
        }
        let mark = self.dynamic.len();
        let inner = Env::new(Some(env), Some(scope.clone()));
        self.assigns(scope, &inner, false)?;
        let nodes = self.objects(scope, &inner);
        self.dynamic.truncate(mark);
        nodes
    }

    fn objects(&mut self, scope: &Rc<Scope>, env: &Rc<Env>) -> R<Vec<Node>> {
        let mut out = Vec::new();
        for i in &scope.insts {
            if let Some(n) = self.object(i, env)? {
                out.push(n);
            }
        }
        Ok(out)
    }

    fn object(&mut self, i: &Inst, env: &Rc<Env>) -> R<Option<Node>> {
        self.tick()?;
        self.span = i.span;
        let mark = self.dynamic.len();
        let node = match self.find(env, |s| s.modules.get(&i.name).cloned())? {
            Some((def, home)) => self.user_module(i, &def, &home, env),
            None => self.builtin_module(i, env),
        };
        self.dynamic.truncate(mark);
        let mut node = node?;
        if let Some(n) = &mut node {
            let m = i.modifiers;
            n.modifiers.root |= m.root;
            n.modifiers.highlight |= m.highlight;
            n.modifiers.background |= m.background;
        }
        Ok(node)
    }

    fn user_module(&mut self, i: &Inst, def: &Rc<ModuleDef>, home: &Rc<Env>, env: &Rc<Env>) -> R<Option<Node>> {
        self.enter(&def.name)?;
        let args = self.values(&i.args, env)?;
        self.span = i.span;
        let given = Rc::new(Children { scope: i.children.clone(), env: env.clone(), outer: self.children.clone() });
        self.modules.push(def.name.clone());
        self.dynamic.push(("$children".into(), (i.children.insts.len() as f64).into()));
        self.dynamic.push(("$parent_modules".into(), (self.modules.len() as f64).into()));
        let inner = Env::new(Some(home), Some(def.body.clone()));
        self.bind(&def.params, args, home, &inner)?;
        let before = self.children.replace(given);
        self.assigns(&def.body, &inner, false)?;
        let nodes = self.objects(&def.body, &inner)?;
        self.children = before;
        self.modules.pop();
        self.calls -= 1;
        Ok(Some(Node::new(Kind::Group, nodes, self.program.line(i.span))))
    }

    /// The `n`th object given to the module being run.
    fn child(&mut self, n: f64) -> R<Option<Node>> {
        let Some(c) = self.children.clone() else {
            return Ok(None);
        };
        let count = c.scope.insts.len();
        if !(n >= 0.0 && (n as usize) < count) {
            self.warn(format!("children({}) does not exist: there are {count}", format_number(n)));
            return Ok(None);
        }
        let mark = self.dynamic.len();
        let env = Env::new(Some(&c.env), Some(c.scope.clone()));
        let before = std::mem::replace(&mut self.children, c.outer.clone());
        self.assigns(&c.scope, &env, false)?;
        let node = self.object(&c.scope.insts[n as usize], &env);
        self.children = before;
        self.dynamic.truncate(mark);
        node
    }

    fn args(&mut self, i: &Inst, env: &Rc<Env>, names: &[&str]) -> R<Args> {
        let mut out = HashMap::new();
        let mut at = 0;
        for (name, v) in self.values(&i.args, env)? {
            match name {
                Some(n) if n.starts_with('$') => self.dynamic.push((n, v)),
                Some(n) => {
                    out.insert(n, v);
                }
                None => {
                    if let Some(n) = names.get(at) {
                        out.insert((*n).into(), v);
                    }
                    at += 1;
                }
            }
        }
        self.span = i.span;
        Ok(Args(out))
    }

    fn frag(&mut self) -> Frag {
        let mut read = |name: &str, default: f64| {
            let v = self.dynamic(name);
            self.plain(&v).unwrap_or(default)
        };
        let n = read("$fn", 0.0);
        let (fa, fs) = (read("$fa", 12.0), read("$fs", 2.0));
        Frag { n, fa: fa.max(0.01), fs: fs.max(0.01) }
    }

    /// Three numbers from a vector; a two-vector takes `third`.
    fn triple(v: &Value, third: f64) -> Option<[Num; 3]> {
        let items = v.list()?;
        let get = |i: usize| items.get(i).and_then(Value::num).cloned();
        match items.len() {
            2 => Some([get(0)?, get(1)?, third.into()]),
            3 => Some([get(0)?, get(1)?, get(2)?]),
            _ => None,
        }
    }

    fn for_loop(&mut self, args: &[Arg], body: &Rc<Scope>, env: &Rc<Env>, out: &mut Vec<Node>) -> R<()> {
        let Some((first, rest)) = args.split_first() else {
            out.extend(self.block(body, env)?);
            return Ok(());
        };
        let over = self.eval(&first.value, env)?;
        for v in self.items(&over)? {
            let mark = self.dynamic.len();
            let inner = Env::new(Some(env), None);
            if let Some(n) = &first.name {
                self.set(&inner, n, v);
            }
            self.for_loop(rest, body, &inner, out)?;
            self.dynamic.truncate(mark);
        }
        Ok(())
    }

    fn builtin_module(&mut self, i: &Inst, env: &Rc<Env>) -> R<Option<Node>> {
        let line = self.program.line(i.span);
        let leaf = |k: Kind| Ok(Some(Node::new(k, Vec::new(), line)));
        let is_true = |v: &Value| matches!(v, Value::Bool(true));
        let one = || Num::from(1.0);
        let kind = match &*i.name {
            // ---- control ----
            "for" | "intersection_for" => {
                let mut nodes = Vec::new();
                if !i.args.is_empty() {
                    self.for_loop(&i.args, &i.children, env, &mut nodes)?;
                }
                let kind = if &*i.name == "for" { Kind::Group } else { Kind::Intersection };
                return Ok(Some(Node::new(kind, nodes, line)));
            }
            "if" => {
                let c = self.eval(&i.args[0].value, env)?;
                self.plain_all(&c);
                let branch = if c.truthy() { Some(&i.children) } else { i.otherwise.as_ref() };
                return match branch {
                    Some(b) => Ok(Some(Node::new(Kind::Group, self.block(b, env)?, line))),
                    None => Ok(None),
                };
            }
            "let" | "assign" => {
                let inner = self.let_env(&i.args, env)?;
                return Ok(Some(Node::new(Kind::Group, self.block(&i.children, &inner)?, line)));
            }
            "echo" | "assert" => {
                if &*i.name == "echo" { self.echo(&i.args, env)? } else { self.assert(&i.args, env)? }
                let nodes = self.block(&i.children, env)?;
                return Ok((!nodes.is_empty()).then(|| Node::new(Kind::Group, nodes, line)));
            }
            "children" | "child" => {
                let which = match i.args.first() {
                    Some(a) => self.eval(&a.value, env)?,
                    None if &*i.name == "child" => 0.0.into(),
                    None => {
                        let n = self.children.as_ref().map_or(0, |c| c.scope.insts.len());
                        let mut nodes = Vec::new();
                        for k in 0..n {
                            nodes.extend(self.child(k as f64)?);
                        }
                        return Ok(Some(Node::new(Kind::Group, nodes, line)));
                    }
                };
                self.span = i.span;
                if let Some(n) = self.plain(&which) {
                    return self.child(n.trunc());
                }
                let mut nodes = Vec::new();
                for v in self.items(&which)? {
                    if let Some(n) = self.plain(&v) {
                        nodes.extend(self.child(n.trunc())?);
                    }
                }
                return Ok(Some(Node::new(Kind::Group, nodes, line)));
            }
            // ---- 3D shapes ----
            "cube" => {
                let a = self.args(i, env, &["size", "center"])?;
                let size = match a.get("size") {
                    Value::Num(n) => [n.clone(), n.clone(), n.clone()],
                    Value::Undef => [one(), one(), one()],
                    v => Self::triple(v, 1.0).filter(|_| v.list().is_some_and(|l| l.len() == 3)).unwrap_or_else(|| {
                        self.warn(format!("cube(size = {}) is not a number or three numbers", v.echo()));
                        [one(), one(), one()]
                    }),
                };
                return leaf(Kind::Cube { size, center: is_true(a.get("center")) });
            }
            "sphere" => {
                let a = self.args(i, env, &["r"])?;
                let r = radius(&a, "d", "r").unwrap_or_else(one);
                let frag = self.frag();
                return leaf(Kind::Sphere { r, frag });
            }
            "cylinder" => {
                let a = self.args(i, env, &["h", "r1", "r2", "center"])?;
                let both = radius(&a, "d", "r");
                let r1 = radius(&a, "d1", "r1").or(both.clone()).unwrap_or_else(one);
                let r2 = radius(&a, "d2", "r2").or(both).unwrap_or_else(one);
                let h = a.get("h").num().cloned().unwrap_or_else(one);
                let frag = self.frag();
                return leaf(Kind::Cylinder { h, r1, r2, center: is_true(a.get("center")), frag });
            }
            "polyhedron" => {
                let a = self.args(i, env, &["points", "faces", "convexity"])?;
                self.plain_all(a.get("points"));
                let points = a.get("points").list().unwrap_or(&[]);
                let points: Option<Vec<[f64; 3]>> =
                    points.iter().map(|p| Self::triple(p, 0.0).map(|t| t.map(|n| n.v))).collect();
                let Some(points) = points.filter(|p| p.iter().flatten().all(|v| v.is_finite())) else {
                    return self.fail(ErrorKind::Runtime, "a point of polyhedron() is not three numbers".into());
                };
                let faces = match a.get("faces") {
                    Value::Undef => a.get("triangles"),
                    f => f,
                };
                let faces = self.paths(faces, points.len());
                return leaf(Kind::Polyhedron { points, faces });
            }
            "import" | "import_stl" => {
                let a = self.args(i, env, &["file", "layer", "convexity", "origin", "scale"])?;
                return self.import(&a, line).map(Some);
            }
            "surface" => return self.unsupported("surface()"),
            "import_dxf" | "import_off" | "dxf_linear_extrude" | "dxf_rotate_extrude" => {
                return self.unsupported(&format!("{}()", i.name));
            }
            // ---- 2D shapes ----
            "square" => {
                let a = self.args(i, env, &["size", "center"])?;
                self.plain_all(a.get("size"));
                let size = match a.get("size") {
                    Value::Num(n) => [n.v; 2],
                    v => match v.list().map(|l| (l.first().and_then(Value::num), l.get(1).and_then(Value::num))) {
                        Some((Some(x), Some(y))) => [x.v, y.v],
                        _ => [1.0; 2],
                    },
                };
                return leaf(Kind::Square { size, center: is_true(a.get("center")) });
            }
            "circle" => {
                let a = self.args(i, env, &["r"])?;
                let r = radius(&a, "d", "r").unwrap_or_else(one);
                self.fix(&r);
                let frag = self.frag();
                return leaf(Kind::Circle { r: r.v, frag });
            }
            "polygon" => {
                let a = self.args(i, env, &["points", "paths", "convexity"])?;
                self.plain_all(a.get("points"));
                let points: Option<Vec<[f64; 2]>> = a
                    .get("points")
                    .list()
                    .unwrap_or(&[])
                    .iter()
                    .map(|p| match p.list()? {
                        [x, y, ..] => Some([x.num()?.v, y.num()?.v]).filter(|p| p.iter().all(|v| v.is_finite())),
                        _ => None,
                    })
                    .collect();
                let Some(points) = points else {
                    return self.fail(ErrorKind::Runtime, "a point of polygon() is not two numbers".into());
                };
                let mut paths = self.paths(a.get("paths"), points.len());
                if paths.is_empty() {
                    paths.push((0..points.len() as u32).collect());
                }
                return leaf(Kind::Polygon { points, paths });
            }
            "text" => {
                let a = self.args(i, env, &["text", "size", "font"])?;
                let word = |n: &str, d: &str| match a.get(n) {
                    Value::Str(s) => s.to_string(),
                    _ => d.to_owned(),
                };
                let size = self.plain(a.get("size")).unwrap_or(10.0);
                let spacing = self.plain(a.get("spacing")).unwrap_or(1.0);
                let frag = self.frag();
                return leaf(Kind::Text(Box::new(Text {
                    text: word("text", ""),
                    size,
                    font: word("font", ""),
                    halign: word("halign", "left"),
                    valign: word("valign", "baseline"),
                    spacing,
                    direction: word("direction", ""),
                    language: word("language", "en"),
                    script: word("script", ""),
                    frag,
                })));
            }
            // ---- transforms ----
            "translate" => {
                let a = self.args(i, env, &["v"])?;
                Kind::Translate(Self::triple(a.get("v"), 0.0).unwrap_or_else(|| {
                    self.warn(format!("translate({}) is not a vector of numbers", a.get("v").echo()));
                    [0.0.into(), 0.0.into(), 0.0.into()]
                }))
            }
            "scale" => {
                let a = self.args(i, env, &["v"])?;
                Kind::Scale(match a.get("v") {
                    Value::Num(n) => [n.clone(), n.clone(), n.clone()],
                    v => Self::triple(v, 1.0).unwrap_or_else(|| {
                        self.warn(format!("scale({}) is not a number or a vector", v.echo()));
                        [one(), one(), one()]
                    }),
                })
            }
            "rotate" => {
                let a = self.args(i, env, &["a", "v"])?;
                match a.get("a") {
                    Value::Vec(items) => {
                        let get = |k: usize| items.get(k).and_then(Value::num).cloned().unwrap_or(0.0.into());
                        Kind::Rotate([get(0), get(1), get(2)])
                    }
                    v => {
                        let angle = v.num().cloned().filter(|n| n.v.is_finite()).unwrap_or(0.0.into());
                        match Self::triple(a.get("v"), 0.0) {
                            None => Kind::Rotate([0.0.into(), 0.0.into(), angle]),
                            Some(axis) => {
                                axis.iter().for_each(|n| self.fix(n));
                                let v = axis.map(|n| n.v);
                                let along: Vec<usize> = (0..3).filter(|i| v[*i] != 0.0).collect();
                                // About x, y or z the angle stays a formula.
                                if let [k] = along[..] {
                                    let mut turn = [0.0.into(), 0.0.into(), 0.0.into()];
                                    turn[k] = if v[k] < 0.0 { angle.neg() } else { angle };
                                    Kind::Rotate(turn)
                                } else {
                                    self.fix(&angle);
                                    Kind::Matrix(axis_rotation(angle.v, v))
                                }
                            }
                        }
                    }
                }
            }
            "mirror" => {
                let a = self.args(i, env, &["v"])?;
                let v = Self::triple(a.get("v"), 0.0).unwrap_or([one(), 0.0.into(), 0.0.into()]);
                v.iter().for_each(|n| self.fix(n));
                Kind::Matrix(mirror(v.map(|n| n.v)))
            }
            "multmatrix" => {
                let a = self.args(i, env, &["m"])?;
                self.plain_all(a.get("m"));
                let mut m = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
                for (row, r) in a.get("m").list().unwrap_or(&[]).iter().zip(&mut m) {
                    for (v, c) in row.list().unwrap_or(&[]).iter().zip(r) {
                        if let Some(n) = v.num() {
                            *c = n.v;
                        }
                    }
                }
                Kind::Matrix(m)
            }
            "color" => {
                let a = self.args(i, env, &["c", "alpha"])?;
                self.plain_all(a.get("c"));
                let mut c = match a.get("c") {
                    Value::Str(s) => colors::parse(s).unwrap_or_else(|| {
                        self.warn(format!("unknown color “{s}”"));
                        [-1.0; 4]
                    }),
                    Value::Vec(v) => {
                        let get = |k: usize| v.get(k).and_then(Value::num).map_or(1.0, |n| n.v as f32);
                        [get(0), get(1), get(2), get(3)]
                    }
                    _ => [-1.0; 4],
                };
                if let Some(alpha) = self.plain(a.get("alpha")) {
                    c[3] = alpha as f32;
                }
                if c[0] < 0.0 { Kind::Group } else { Kind::Color(c) }
            }
            "resize" => {
                let a = self.args(i, env, &["newsize", "auto", "convexity"])?;
                self.plain_all(a.get("newsize"));
                let size = a.get("newsize").list().unwrap_or(&[]);
                let auto = match a.get("auto") {
                    Value::Vec(v) => [0, 1, 2].map(|k| v.get(k).is_some_and(Value::truthy)),
                    v => [is_true(v); 3],
                };
                Kind::Resize { size: [0, 1, 2].map(|k| size.get(k).and_then(Value::num).map_or(0.0, |n| n.v)), auto }
            }
            // ---- operations ----
            "union" => { self.args(i, env, &[])?; Kind::Union }
            "difference" => { self.args(i, env, &[])?; Kind::Difference }
            "intersection" => { self.args(i, env, &[])?; Kind::Intersection }
            "hull" => { self.args(i, env, &[])?; Kind::Hull }
            "minkowski" => { self.args(i, env, &["convexity"])?; Kind::Minkowski }
            "render" | "group" => { self.args(i, env, &["convexity"])?; Kind::Group }
            "projection" => {
                let a = self.args(i, env, &["cut"])?;
                Kind::Projection { cut: is_true(a.get("cut")) }
            }
            "offset" => {
                let a = self.args(i, env, &["r"])?;
                let (delta, join) = match (self.plain(a.get("r")), self.plain(a.get("delta"))) {
                    (Some(r), _) => (r, Join::Round),
                    (None, Some(d)) if is_true(a.get("chamfer")) => (d, Join::Chamfer),
                    (None, Some(d)) => (d, Join::Miter),
                    (None, None) => (1.0, Join::Round),
                };
                Kind::Offset { delta, join, frag: self.frag() }
            }
            "linear_extrude" => {
                let a = self.args(
                    i,
                    env,
                    &["height", "layer", "origin", "scale", "center", "twist", "slices"],
                )?;
                if !matches!(a.get("file"), Value::Undef) {
                    return self.unsupported("linear_extrude(file = …)");
                }
                let height = self.plain(a.get("height")).filter(|h| h.is_finite()).unwrap_or(100.0);
                self.plain_all(a.get("scale"));
                let scale = match a.get("scale") {
                    Value::Num(n) => [n.v; 2],
                    v => match v.list().map(|l| (l.first().and_then(Value::num), l.get(1).and_then(Value::num))) {
                        Some((Some(x), Some(y))) => [x.v, y.v],
                        _ => [1.0; 2],
                    },
                }
                .map(|s| if s.is_finite() { s.max(0.0) } else { 1.0 });
                Kind::LinearExtrude {
                    height: height.max(0.0),
                    center: is_true(a.get("center")),
                    twist: self.plain(a.get("twist")).filter(|t| t.is_finite()).unwrap_or(0.0),
                    scale,
                    slices: self.plain(a.get("slices")).filter(|s| *s >= 1.0).map(|s| s as u32),
                    frag: self.frag(),
                }
            }
            "rotate_extrude" => {
                let a = self.args(i, env, &["file", "layer", "origin", "scale"])?;
                if matches!(a.get("file"), Value::Str(_)) {
                    return self.unsupported("rotate_extrude(file = …)");
                }
                let angle = self.plain(a.get("angle")).filter(|t| t.is_finite()).unwrap_or(360.0);
                let angle = if angle <= -360.0 || angle > 360.0 { 360.0 } else { angle };
                Kind::RotateExtrude { angle, frag: self.frag() }
            }
            name => {
                let text = format!("unknown module “{name}”");
                self.warn(text);
                return Ok(None);
            }
        };
        let children = self.block(&i.children, env)?;
        Ok(Some(Node::new(kind, children, line)))
    }

    /// Lists of point numbers; numbers without a point are left out.
    fn paths(&mut self, v: &Value, points: usize) -> Vec<Vec<u32>> {
        let mut bad = false;
        let mut one = |p: &Value| -> Vec<u32> {
            p.list()
                .unwrap_or(&[])
                .iter()
                .filter_map(|n| {
                    let n = n.num()?.v;
                    let ok = n >= 0.0 && (n as usize) < points;
                    bad |= !ok;
                    ok.then_some(n as u32)
                })
                .collect()
        };
        let list = v.list().unwrap_or(&[]);
        let out = if list.first().is_some_and(|p| p.num().is_some()) { vec![one(v)] } else { list.iter().map(one).collect() };
        if bad {
            self.warn("a path or face uses a point that does not exist".into());
        }
        out
    }

    fn import(&mut self, a: &Args, line: u32) -> R<Node> {
        let name = match a.get("file") {
            Value::Str(s) => s.to_string(),
            _ => return self.fail(ErrorKind::Runtime, "import() needs a file name".into()),
        };
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".stl") {
            let ext = lower.rsplit('.').next().unwrap_or("").to_uppercase();
            return self.unsupported(&format!("importing {ext} files"));
        }
        let dir = match self.program.file(self.span) {
            Some(f) => f.parent().unwrap_or(Path::new("")).to_owned(),
            None => self.dir.clone(),
        };
        let bytes = match self.loader.read(&dir.join(&name)) {
            Ok(b) => b,
            Err(e) => return self.fail(ErrorKind::Runtime, format!("cannot read “{name}”: {e}")),
        };
        match crate::geom::stl::read(&bytes) {
            Ok(mesh) => Ok(Node::new(Kind::Mesh(Arc::new(mesh)), Vec::new(), line)),
            Err(e) => self.fail(ErrorKind::Runtime, format!("“{name}”: {e}")),
        }
    }
}

/// A radius from its diameter, which counts first, or itself.
fn radius(a: &Args, d: &str, r: &str) -> Option<Num> {
    match (a.get(d), a.get(r)) {
        (Value::Num(d), _) => Some(Num::bin('/', d.v / 2.0, d, &2.0.into())),
        (_, Value::Num(r)) => Some(r.clone()),
        _ => None,
    }
}

fn axis_rotation(deg: f64, v: [f64; 3]) -> [[f64; 4]; 3] {
    let len = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    if len == 0.0 {
        return [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
    }
    let [x, y, z] = v.map(|c| c / len);
    let (s, c) = (builtins::sin_deg(deg), builtins::cos_deg(deg));
    let t = 1.0 - c;
    [
        [t * x * x + c, t * x * y - s * z, t * x * z + s * y, 0.0],
        [t * x * y + s * z, t * y * y + c, t * y * z - s * x, 0.0],
        [t * x * z - s * y, t * y * z + s * x, t * z * z + c, 0.0],
    ]
}

fn mirror(v: [f64; 3]) -> [[f64; 4]; 3] {
    let len2 = v.iter().map(|x| x * x).sum::<f64>();
    let mut m = [[0.0; 4]; 3];
    for (i, row) in m.iter_mut().enumerate() {
        for j in 0..3 {
            row[j] = f64::from(u8::from(i == j)) - if len2 > 0.0 { 2.0 * v[i] * v[j] / len2 } else { 0.0 };
        }
    }
    m
}

fn index(a: &Value, i: Option<f64>) -> Value {
    let Some(i) = i.filter(|i| *i >= 0.0).map(|i| i as usize) else {
        return Value::Undef;
    };
    match a {
        Value::Vec(v) => v.get(i).cloned().unwrap_or(Value::Undef),
        Value::Str(s) => s.chars().nth(i).map_or(Value::Undef, |c| Value::Str(c.to_string().into())),
        Value::Range { begin, step, end } => [*begin, *step, *end].get(i).map_or(Value::Undef, |v| (*v).into()),
        _ => Value::Undef,
    }
}

fn add(a: &Value, b: &Value, op: char) -> Value {
    match (a, b) {
        (Value::Num(x), Value::Num(y)) => {
            Value::Num(Num::bin(op, if op == '+' { x.v + y.v } else { x.v - y.v }, x, y))
        }
        (Value::Vec(x), Value::Vec(y)) => x.iter().zip(y.iter()).map(|(x, y)| add(x, y, op)).collect::<Vec<_>>().into(),
        _ => Value::Undef,
    }
}

fn multiply(a: &Value, b: &Value) -> Value {
    match (a, b) {
        (Value::Num(x), Value::Num(y)) => Value::Num(Num::bin('*', x.v * y.v, x, y)),
        (Value::Num(_), Value::Vec(v)) => v.iter().map(|x| multiply(a, x)).collect::<Vec<_>>().into(),
        (Value::Vec(v), Value::Num(_)) => v.iter().map(|x| multiply(x, b)).collect::<Vec<_>>().into(),
        (Value::Vec(x), Value::Vec(y)) => match (x.first(), y.first()) {
            // A matrix on the left: row by row.
            (Some(Value::Vec(_)), Some(_)) => {
                let rows: Vec<Value> = x.iter().map(|row| multiply(row, b)).collect();
                if rows.iter().any(|r| matches!(r, Value::Undef)) { Value::Undef } else { rows.into() }
            }
            (Some(Value::Num(_)), Some(_)) if x.len() == y.len() => {
                x.iter().zip(y.iter()).map(|(x, y)| multiply(x, y)).reduce(|p, q| add(&p, &q, '+')).unwrap_or(Value::Undef)
            }
            _ => Value::Undef,
        },
        _ => Value::Undef,
    }
}

fn divide(a: &Value, b: &Value) -> Value {
    match (a, b) {
        (Value::Num(x), Value::Num(y)) => Value::Num(Num::bin('/', x.v / y.v, x, y)),
        (Value::Vec(v), Value::Num(_)) => v.iter().map(|x| divide(x, b)).collect::<Vec<_>>().into(),
        (Value::Num(_), Value::Vec(v)) => v.iter().map(|x| divide(a, x)).collect::<Vec<_>>().into(),
        _ => Value::Undef,
    }
}
