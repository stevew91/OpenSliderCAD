//! Recursive-descent parser for the OpenSCAD 2021.01 grammar.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::ast::*;
use super::lexer::{Tok, Token, lex};
use super::{ErrorKind, FileLoader, Level, Message, ScadError};

/// A parsed script with the files it included.
pub struct Program {
    pub root: Rc<Scope>,
    pub files: Vec<SourceFile>,
    pub warnings: Vec<Message>,
}

pub struct SourceFile {
    pub path: PathBuf,
    /// Byte offsets of the line starts.
    lines: Vec<u32>,
}

impl SourceFile {
    fn new(path: PathBuf, text: &str) -> Self {
        let mut lines = vec![0];
        lines.extend(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i as u32 + 1));
        Self { path, lines }
    }
    /// The 1-based line of a byte offset.
    pub fn line(&self, at: u32) -> u32 {
        self.lines.partition_point(|s| *s <= at) as u32
    }
}

impl Program {
    pub fn line(&self, span: Span) -> u32 {
        self.files.get(span.file as usize).map_or(0, |f| f.line(span.start))
    }
    /// The file of a span, `None` for the main script.
    pub fn file(&self, span: Span) -> Option<PathBuf> {
        (span.file > 0).then(|| self.files[span.file as usize].path.clone())
    }
}

/// Nesting beyond this is refused instead of overflowing the stack.
const MAX_DEPTH: u32 = 400;

struct Files<'a> {
    loader: &'a dyn FileLoader,
    libraries: Vec<PathBuf>,
    list: Vec<SourceFile>,
    warnings: Vec<Message>,
    open: Vec<PathBuf>,
}

/// Parses `text`, the script at `path` (used to find its includes).
pub fn parse(text: &str, path: &Path, libraries: &[PathBuf], loader: &dyn FileLoader) -> Result<Program, ScadError> {
    let mut files =
        Files { loader, libraries: libraries.to_vec(), list: Vec::new(), warnings: Vec::new(), open: Vec::new() };
    let mut root = Scope::default();
    parse_into(&mut files, text, path, &mut root)?;
    Ok(Program { root: Rc::new(root), files: files.list, warnings: files.warnings })
}

fn parse_into(files: &mut Files<'_>, text: &str, path: &Path, scope: &mut Scope) -> Result<(), ScadError> {
    let file = files.list.len() as u16;
    files.list.push(SourceFile::new(path.to_owned(), text));
    let fail = |files: &Files<'_>, text: String, at: u32| ScadError {
        kind: ErrorKind::Syntax,
        text,
        line: files.list[file as usize].line(at),
        file: (file > 0).then(|| path.to_owned()),
    };
    let tokens = lex(text, file).map_err(|(m, at)| fail(files, m, at))?;
    files.open.push(path.to_owned());
    let mut p = Parser { tokens, at: 0, depth: 0, files, dir: path.parent().unwrap_or(Path::new("")).to_owned(), file };
    while p.peek() != &Tok::Eof {
        p.statement(scope)?;
    }
    files.open.pop();
    Ok(())
}

struct Parser<'a, 'b> {
    tokens: Vec<Token>,
    at: usize,
    depth: u32,
    files: &'a mut Files<'b>,
    dir: PathBuf,
    file: u16,
}

type R<T> = Result<T, ScadError>;

impl Parser<'_, '_> {
    fn peek(&self) -> &Tok {
        &self.tokens[self.at].tok
    }
    fn peek2(&self) -> &Tok {
        &self.tokens[(self.at + 1).min(self.tokens.len() - 1)].tok
    }
    fn span(&self) -> Span {
        self.tokens[self.at].span
    }
    fn last(&self) -> Span {
        self.tokens[self.at.saturating_sub(1)].span
    }
    fn next(&mut self) -> Tok {
        let t = self.tokens[self.at].tok.clone();
        if self.at + 1 < self.tokens.len() {
            self.at += 1;
        }
        t
    }
    fn is(&self, p: &str) -> bool {
        matches!(self.peek(), Tok::P(q) if *q == p)
    }
    fn is_word(&self, w: &str) -> bool {
        matches!(self.peek(), Tok::Id(q) if q == w)
    }
    fn eat(&mut self, p: &str) -> bool {
        let yes = self.is(p);
        if yes {
            self.next();
        }
        yes
    }
    fn eat_word(&mut self, w: &str) -> bool {
        let yes = self.is_word(w);
        if yes {
            self.next();
        }
        yes
    }
    fn error<T>(&self, text: String) -> R<T> {
        // Point at the end of the line before when something is missing.
        let at = self.span().start;
        Err(ScadError {
            kind: ErrorKind::Syntax,
            text,
            line: self.files.list[self.file as usize].line(at),
            file: (self.file > 0).then(|| self.files.list[self.file as usize].path.clone()),
        })
    }
    fn found(&self) -> String {
        match self.peek() {
            Tok::Eof => "the end of the file".into(),
            Tok::P(p) => format!("“{p}”"),
            Tok::Id(w) => format!("“{w}”"),
            Tok::Num(n) => format!("“{n}”"),
            Tok::Str(_) => "a text".into(),
            Tok::Include(_) | Tok::Use(_) => "an include".into(),
        }
    }
    fn expect(&mut self, p: &'static str) -> R<()> {
        if self.eat(p) { Ok(()) } else { self.error(format!("expected “{p}”, found {}", self.found())) }
    }
    fn ident(&mut self) -> R<Name> {
        match self.peek() {
            Tok::Id(w) if !is_keyword(w) => {
                let n = Name::from(w.as_str());
                self.next();
                Ok(n)
            }
            _ => self.error(format!("expected a name, found {}", self.found())),
        }
    }
    fn deeper(&mut self) -> R<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH { self.error("this is nested too deeply".into()) } else { Ok(()) }
    }

    // ---- statements ----

    fn statement(&mut self, scope: &mut Scope) -> R<()> {
        self.deeper()?;
        let r = self.statement_inner(scope);
        self.depth -= 1;
        r
    }

    fn statement_inner(&mut self, scope: &mut Scope) -> R<()> {
        if self.eat(";") {
            return Ok(());
        }
        if self.eat("{") {
            while !self.is("}") {
                if self.peek() == &Tok::Eof {
                    return self.error("expected “}”, found the end of the file".into());
                }
                self.statement(scope)?;
            }
            self.next();
            return Ok(());
        }
        match self.peek().clone() {
            Tok::Include(path) => {
                self.next();
                self.eat(";");
                return self.include(&path, scope);
            }
            Tok::Use(path) => {
                self.next();
                self.eat(";");
                return self.use_file(&path, scope);
            }
            Tok::Id(w) if w == "module" => {
                self.next();
                let name = self.ident()?;
                self.expect("(")?;
                let params = self.params()?;
                let mut body = Scope::default();
                self.statement(&mut body)?;
                let def = ModuleDef { name: name.clone(), params, body: Rc::new(body) };
                scope.modules.insert(name, Rc::new(def));
                return Ok(());
            }
            Tok::Id(w) if w == "function" && matches!(self.peek2(), Tok::Id(_)) => {
                self.next();
                let name = self.ident()?;
                self.expect("(")?;
                let params = self.params()?;
                self.expect("=")?;
                let body = self.expr()?;
                self.expect(";")?;
                scope.functions.insert(name.clone(), Rc::new(FuncDef { name, params, body }));
                return Ok(());
            }
            Tok::Id(w) if !is_keyword(&w) && self.peek2() == &Tok::P("=") => {
                let start = self.span();
                let name = self.ident()?;
                self.next();
                let value = self.expr()?;
                self.expect(";")?;
                let new = Assign { name, value, span: start.to(self.last()) };
                // A later assignment replaces the value but keeps the place.
                match scope.assigns.iter_mut().find(|a| a.name == new.name) {
                    Some(old) => *old = new,
                    None => scope.assigns.push(new),
                }
                return Ok(());
            }
            _ => {}
        }
        if let Some(inst) = self.instantiation()? {
            scope.insts.push(inst);
        }
        Ok(())
    }

    /// An object with its modifiers and children; `None` when `*` disables it.
    fn instantiation(&mut self) -> R<Option<Inst>> {
        let mut modifiers = Modifiers::default();
        let mut disabled = false;
        loop {
            if self.eat("!") {
                modifiers.root = true;
            } else if self.eat("#") {
                modifiers.highlight = true;
            } else if self.eat("%") {
                modifiers.background = true;
            } else if self.eat("*") {
                disabled = true;
            } else {
                break;
            }
        }
        let start = self.span();
        let name = match self.peek().clone() {
            Tok::Id(w) if w == "if" => {
                self.next();
                self.expect("(")?;
                let cond = self.expr()?;
                self.expect(")")?;
                let mut then = Scope::default();
                self.statement(&mut then)?;
                let otherwise = if self.eat_word("else") {
                    let mut s = Scope::default();
                    self.statement(&mut s)?;
                    Some(Rc::new(s))
                } else {
                    None
                };
                let inst = Inst {
                    name: "if".into(),
                    args: vec![Arg { name: None, value: cond }],
                    children: Rc::new(then),
                    otherwise,
                    modifiers,
                    span: start,
                };
                return Ok((!disabled).then_some(inst));
            }
            Tok::Id(w) if !is_keyword(&w) || ["for", "let", "assert", "echo", "each"].contains(&w.as_str()) => {
                self.next();
                Name::from(w.as_str())
            }
            _ => return self.error(format!("expected a statement, found {}", self.found())),
        };
        if !self.is("(") {
            return self.error(format!("expected “(” or “=” after “{name}”, found {}", self.found()));
        }
        self.next();
        let args = self.args()?;
        let mut children = Scope::default();
        self.statement(&mut children)?;
        let inst = Inst { name, args, children: Rc::new(children), otherwise: None, modifiers, span: start };
        Ok((!disabled).then_some(inst))
    }

    fn find(&self, path: &str) -> Option<PathBuf> {
        let relative = Path::new(path);
        std::iter::once(&self.dir)
            .chain(&self.files.libraries)
            .map(|d| d.join(relative))
            .find(|p| self.files.loader.exists(p))
    }

    fn missing(&mut self, path: &str) {
        let line = self.files.list[self.file as usize].line(self.last().start);
        self.files.warnings.push(Message {
            level: Level::Warning,
            text: format!("cannot find the file “{path}”"),
            line,
            file: (self.file > 0).then(|| self.files.list[self.file as usize].path.clone()),
        });
    }

    fn load(&mut self, path: &str) -> R<Option<(PathBuf, String)>> {
        let Some(full) = self.find(path) else {
            self.missing(path);
            return Ok(None);
        };
        // A file that includes itself: OpenSCAD skips it too.
        if self.files.open.contains(&full) || self.files.list.len() > 5000 {
            return Ok(None);
        }
        match self.files.loader.read(&full) {
            Ok(bytes) => Ok(Some((full, String::from_utf8_lossy(&bytes).into_owned()))),
            Err(e) => self.error(format!("cannot read “{path}”: {e}")),
        }
    }

    fn include(&mut self, path: &str, scope: &mut Scope) -> R<()> {
        if let Some((full, text)) = self.load(path)? {
            parse_into(self.files, &text, &full, scope)?;
        }
        Ok(())
    }

    fn use_file(&mut self, path: &str, scope: &mut Scope) -> R<()> {
        if let Some((full, text)) = self.load(path)? {
            let mut used = Scope::default();
            parse_into(self.files, &text, &full, &mut used)?;
            scope.uses.push(Rc::new(used));
        }
        Ok(())
    }

    // ---- arguments ----

    fn params(&mut self) -> R<Vec<Param>> {
        let mut out = Vec::new();
        loop {
            while self.eat(",") {}
            if self.eat(")") {
                return Ok(out);
            }
            let name = self.ident()?;
            let default = if self.eat("=") { Some(self.expr()?) } else { None };
            out.push(Param { name, default });
            if !self.is(",") && !self.is(")") {
                return self.error(format!("expected “,” or “)”, found {}", self.found()));
            }
        }
    }

    /// Arguments up to and including the closing parenthesis.
    fn args(&mut self) -> R<Vec<Arg>> {
        let out = self.args_until(&[")"])?;
        self.next();
        Ok(out)
    }

    fn args_until(&mut self, ends: &[&'static str]) -> R<Vec<Arg>> {
        let mut out = Vec::new();
        loop {
            while self.eat(",") {}
            if ends.iter().any(|e| self.is(e)) {
                return Ok(out);
            }
            let name = match self.peek().clone() {
                Tok::Id(w) if !is_keyword(&w) && self.peek2() == &Tok::P("=") => {
                    self.next();
                    self.next();
                    Some(Name::from(w.as_str()))
                }
                _ => None,
            };
            out.push(Arg { name, value: self.expr()? });
            if !self.is(",") && !ends.iter().any(|e| self.is(e)) {
                return self.error(format!("expected “,” or “{}”, found {}", ends[0], self.found()));
            }
        }
    }

    // ---- expressions ----

    fn expr(&mut self) -> R<Expr> {
        self.deeper()?;
        let r = self.expr_inner();
        self.depth -= 1;
        r
    }

    fn done(&self, start: Span, kind: ExprKind) -> Expr {
        Expr { kind, span: start.to(self.last()) }
    }

    fn expr_inner(&mut self) -> R<Expr> {
        let start = self.span();
        if self.is_word("function") {
            self.next();
            self.expect("(")?;
            let params = self.params()?;
            let body = self.expr()?;
            let def = FuncDef { name: "function".into(), params, body };
            return Ok(self.done(start, ExprKind::Function(Rc::new(def))));
        }
        if self.is_word("let") {
            self.next();
            self.expect("(")?;
            let args = self.args()?;
            let body = self.expr()?;
            return Ok(self.done(start, ExprKind::Let(args, Box::new(body))));
        }
        for (word, make) in [
            ("assert", ExprKind::Assert as fn(Vec<Arg>, Option<Box<Expr>>) -> ExprKind),
            ("echo", ExprKind::Echo),
        ] {
            if self.is_word(word) {
                self.next();
                self.expect("(")?;
                let args = self.args()?;
                let body = if self.expr_starts() { Some(Box::new(self.expr()?)) } else { None };
                return Ok(self.done(start, make(args, body)));
            }
        }
        let cond = self.binary(0)?;
        if self.eat("?") {
            let a = self.expr()?;
            self.expect(":")?;
            let b = self.expr()?;
            return Ok(self.done(start, ExprKind::Ternary(Box::new(cond), Box::new(a), Box::new(b))));
        }
        Ok(cond)
    }

    fn expr_starts(&self) -> bool {
        match self.peek() {
            Tok::Num(_) | Tok::Str(_) => true,
            Tok::Id(w) => !["else", "for", "each", "if"].contains(&w.as_str()),
            Tok::P(p) => ["(", "[", "-", "+", "!"].contains(p),
            _ => false,
        }
    }

    fn binary(&mut self, level: usize) -> R<Expr> {
        const LEVELS: [&[(&str, BinOp)]; 6] = [
            &[("||", BinOp::Or)],
            &[("&&", BinOp::And)],
            &[("==", BinOp::Eq), ("!=", BinOp::Ne)],
            &[(">=", BinOp::Ge), ("<=", BinOp::Le), (">", BinOp::Gt), ("<", BinOp::Lt)],
            &[("+", BinOp::Add), ("-", BinOp::Sub)],
            &[("*", BinOp::Mul), ("/", BinOp::Div), ("%", BinOp::Mod)],
        ];
        let Some(ops) = LEVELS.get(level) else {
            return self.unary();
        };
        let start = self.span();
        let mut left = self.binary(level + 1)?;
        while let Some((_, op)) = ops.iter().find(|(p, _)| self.is(p)) {
            self.next();
            let right = self.binary(level + 1)?;
            left = self.done(start, ExprKind::Binary(*op, Box::new(left), Box::new(right)));
        }
        Ok(left)
    }

    fn unary(&mut self) -> R<Expr> {
        self.deeper()?;
        let start = self.span();
        let r = if self.eat("+") {
            self.unary()
        } else if self.eat("-") {
            let e = self.unary()?;
            Ok(self.done(start, ExprKind::Neg(Box::new(e))))
        } else if self.eat("!") {
            let e = self.unary()?;
            Ok(self.done(start, ExprKind::Not(Box::new(e))))
        } else {
            let base = self.postfix()?;
            if self.eat("^") {
                let e = self.unary()?;
                Ok(self.done(start, ExprKind::Binary(BinOp::Pow, Box::new(base), Box::new(e))))
            } else {
                Ok(base)
            }
        };
        self.depth -= 1;
        r
    }

    fn postfix(&mut self) -> R<Expr> {
        let start = self.span();
        let mut e = self.primary()?;
        loop {
            if self.eat("(") {
                let args = self.args()?;
                e = self.done(start, ExprKind::Call(Box::new(e), args));
            } else if self.eat("[") {
                let i = self.expr()?;
                self.expect("]")?;
                e = self.done(start, ExprKind::Index(Box::new(e), Box::new(i)));
            } else if self.eat(".") {
                let n = self.ident()?;
                e = self.done(start, ExprKind::Member(Box::new(e), n));
            } else {
                return Ok(e);
            }
        }
    }

    fn primary(&mut self) -> R<Expr> {
        let start = self.span();
        let kind = match self.peek().clone() {
            Tok::Num(v) => { self.next(); ExprKind::Num(v) }
            Tok::Str(s) => { self.next(); ExprKind::Str(s.as_str().into()) }
            Tok::Id(w) if w == "true" => { self.next(); ExprKind::Bool(true) }
            Tok::Id(w) if w == "false" => { self.next(); ExprKind::Bool(false) }
            Tok::Id(w) if w == "undef" => { self.next(); ExprKind::Undef }
            Tok::Id(_) => ExprKind::Var(self.ident()?),
            Tok::P("(") => {
                self.next();
                let e = self.expr()?;
                self.expect(")")?;
                return Ok(Expr { kind: e.kind, span: start.to(self.last()) });
            }
            Tok::P("[") => {
                self.next();
                return self.bracket(start);
            }
            _ => return self.error(format!("expected a value, found {}", self.found())),
        };
        Ok(self.done(start, kind))
    }

    /// After `[`: a range, or a vector with its list comprehensions.
    fn bracket(&mut self, start: Span) -> R<Expr> {
        let mut items = Vec::new();
        while self.eat(",") {}
        if self.eat("]") {
            return Ok(self.done(start, ExprKind::Vector(items)));
        }
        let first = self.element()?;
        if self.eat(":") {
            let second = self.expr()?;
            let kind = if self.eat(":") {
                let third = self.expr()?;
                ExprKind::Range(Box::new(first), Some(Box::new(second)), Box::new(third))
            } else {
                ExprKind::Range(Box::new(first), None, Box::new(second))
            };
            self.expect("]")?;
            return Ok(self.done(start, kind));
        }
        items.push(first);
        loop {
            if self.eat("]") {
                return Ok(self.done(start, ExprKind::Vector(items)));
            }
            if !self.is(",") {
                return self.error(format!("expected “,” or “]”, found {}", self.found()));
            }
            while self.eat(",") {}
            if !self.is("]") {
                items.push(self.element()?);
            }
        }
    }

    /// A vector element: an expression or a list comprehension.
    fn element(&mut self) -> R<Expr> {
        self.deeper()?;
        let r = self.element_inner();
        self.depth -= 1;
        r
    }

    fn element_inner(&mut self) -> R<Expr> {
        let start = self.span();
        // `(for (…) …)`: a comprehension may stand in parentheses.
        if self.is("(") && matches!(self.peek2(), Tok::Id(w) if ["for", "each", "if"].contains(&w.as_str())) {
            self.next();
            let e = self.element()?;
            self.expect(")")?;
            return Ok(e);
        }
        if self.eat_word("each") {
            let e = self.element()?;
            return Ok(self.done(start, ExprKind::LcEach(Box::new(e))));
        }
        if self.eat_word("if") {
            self.expect("(")?;
            let c = self.expr()?;
            self.expect(")")?;
            let a = self.element()?;
            let b = if self.eat_word("else") { Some(Box::new(self.element()?)) } else { None };
            return Ok(self.done(start, ExprKind::LcIf(Box::new(c), Box::new(a), b)));
        }
        if self.eat_word("for") {
            self.expect("(")?;
            let init = self.args_until(&[")", ";"])?;
            if self.eat(";") {
                let cond = self.expr()?;
                self.expect(";")?;
                let step = self.args()?;
                let body = self.element()?;
                return Ok(self.done(start, ExprKind::LcForC(init, Box::new(cond), step, Box::new(body))));
            }
            self.next();
            let body = self.element()?;
            return Ok(self.done(start, ExprKind::LcFor(init, Box::new(body))));
        }
        if self.is_word("let") {
            self.next();
            self.expect("(")?;
            let args = self.args()?;
            let body = self.element()?;
            return Ok(self.done(start, ExprKind::LcLet(args, Box::new(body))));
        }
        self.expr()
    }
}

fn is_keyword(w: &str) -> bool {
    ["module", "function", "if", "else", "for", "let", "assert", "echo", "each", "true", "false", "undef"].contains(&w)
}
