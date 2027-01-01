//! The comment behind a parameter: `// [0:0.5:20]`, `// [S, M, L]`, …
//!
//! The grammar is that of OpenSCAD 2021.01's Customizer. A comment that does
//! not fit it is an ordinary comment.

use crate::scad::value::format_number;

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Num(f64),
    Word(String),
}

impl Item {
    pub fn text(&self) -> String {
        match self {
            Item::Num(v) => format_number(*v),
            Item::Word(w) => w.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Annotation {
    /// `[min:max]` or `[min:step:max]`
    Range { min: f64, step: Option<f64>, max: f64 },
    /// `[a, b:Label]`: each value with its label.
    List(Vec<(Item, Option<Item>)>),
    /// `0.5`
    Number(f64),
    Word(String),
}

#[derive(Debug, Clone, PartialEq)]
enum T {
    Num(f64),
    Word(String),
    P(char),
}

fn tokens(s: &str) -> Vec<T> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if c == '"' {
            let mut word = String::new();
            let mut end = rest.len();
            let mut chars = rest[1..].char_indices();
            while let Some((i, c)) = chars.next() {
                match c {
                    '"' => {
                        end = i + 2;
                        break;
                    }
                    '\\' => match chars.next() {
                        Some((_, 'n')) => word.push('\n'),
                        Some((_, 't')) => word.push('\t'),
                        Some((_, 'r')) => word.push('\r'),
                        Some((_, c)) => word.push(c),
                        None => {}
                    },
                    c => word.push(c),
                }
            }
            out.push(T::Word(word));
            rest = &rest[end..];
            continue;
        }
        if matches!(c, '[' | ']' | ',' | ':') {
            out.push(T::P(c));
            rest = &rest[1..];
            continue;
        }
        if c.is_whitespace() || matches!(c, '(' | ')') {
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let end = rest.find(|c: char| c.is_whitespace() || "([],\":)".contains(c)).unwrap_or(rest.len());
        let word = &rest[..end];
        out.push(match number(word) {
            Some(v) => T::Num(v),
            None => T::Word(word.to_owned()),
        });
        rest = &rest[end..];
    }
    out
}

/// A plain decimal number, without the `inf` and `nan` that Rust reads too.
fn number(word: &str) -> Option<f64> {
    let digits = word.bytes().any(|b| b.is_ascii_digit());
    let plain = word.bytes().all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b));
    if digits && plain { word.parse().ok() } else { None }
}

struct P(Vec<T>, usize);

impl P {
    fn eat(&mut self, c: char) -> bool {
        let yes = self.0.get(self.1) == Some(&T::P(c));
        self.1 += usize::from(yes);
        yes
    }
    /// A number, or words (with numbers among them) joined by spaces.
    fn item(&mut self) -> Option<Item> {
        let mut parts = Vec::new();
        while let Some(t @ (T::Num(_) | T::Word(_))) = self.0.get(self.1) {
            parts.push(t.clone());
            self.1 += 1;
        }
        match &parts[..] {
            [] => None,
            [T::Num(v)] => Some(Item::Num(*v)),
            // Numbers side by side are no value.
            p if p.iter().all(|t| matches!(t, T::Num(_))) => None,
            p => {
                let words: Vec<String> = p
                    .iter()
                    .map(|t| match t {
                        T::Num(v) => format_number(*v),
                        T::Word(w) => w.clone(),
                        T::P(c) => c.to_string(),
                    })
                    .collect();
                Some(Item::Word(words.join(" ")))
            }
        }
    }
}

/// Reads the text after `//`.
pub fn parse(comment: &str) -> Option<Annotation> {
    let mut p = P(tokens(comment), 0);
    let out = if p.eat('[') {
        // Values with up to two colons between commas.
        let mut groups: Vec<Vec<Item>> = Vec::new();
        loop {
            let mut group = vec![p.item()?];
            while p.eat(':') {
                group.push(p.item()?);
            }
            groups.push(group);
            if p.eat(']') {
                break;
            }
            if !p.eat(',') {
                return None;
            }
        }
        match &groups[..] {
            [g] => match &g[..] {
                [Item::Num(min), Item::Num(max)] => Annotation::Range { min: *min, step: None, max: *max },
                [Item::Num(min), Item::Num(step), Item::Num(max)] => {
                    Annotation::Range { min: *min, step: Some(*step), max: *max }
                }
                _ => list(&groups)?,
            },
            _ => list(&groups)?,
        }
    } else {
        match p.item()? {
            Item::Num(v) => Annotation::Number(v),
            Item::Word(w) => Annotation::Word(w),
        }
    };
    (p.1 == p.0.len()).then_some(out)
}

fn list(groups: &[Vec<Item>]) -> Option<Annotation> {
    groups
        .iter()
        .map(|g| match &g[..] {
            [v] => Some((v.clone(), None)),
            [v, l] => Some((v.clone(), Some(l.clone()))),
            _ => None,
        })
        .collect::<Option<_>>()
        .map(Annotation::List)
}
