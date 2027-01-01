//! The adjustable parameters of a script, found as OpenSCAD 2021.01's
//! Customizer finds them, with a control for each.

pub mod annotation;
pub mod presets;
pub mod range;
pub mod rewrite;

use std::path::Path;

use annotation::{Annotation, Item};
pub use range::Range;

use crate::scad::ast::{Expr, ExprKind};
use crate::scad::{FileLoader, ScadError, parser};

#[derive(Debug, Clone, PartialEq)]
pub enum ParamValue {
    Num(f64),
    Bool(bool),
    Str(String),
    /// One to four numbers.
    Vector(Vec<f64>),
    /// Any other literal, as written.
    Other(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RangeSource {
    /// Written in the script: `// [0:10]`.
    Annotated,
    /// Worked out here from the value and the name.
    Guessed,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Control {
    /// For numbers and, one slider per number, for vectors.
    Slider { ranges: Vec<Range>, source: RangeSource },
    Dropdown(Vec<Choice>),
    Checkbox,
    Text { max_len: Option<usize> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub value: ParamValue,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Shown by OpenSCAD's Customizer too.
    Normal,
    /// After the first `{`, where the Customizer does not look.
    More,
    /// In the group `[Hidden]`.
    Hidden,
}

pub type ByteRange = std::ops::Range<usize>;

#[derive(Debug, Clone, PartialEq)]
pub struct Parameter {
    pub name: String,
    pub value: ParamValue,
    pub control: Control,
    pub description: Option<String>,
    /// From the description; for display only.
    pub unit: Option<String>,
    pub group: String,
    pub place: Place,
    /// 1-based.
    pub line: u32,
    /// Where the value is in the script.
    pub span: ByteRange,
    /// Where each number of a vector is.
    pub elements: Vec<ByteRange>,
}

impl Parameter {
    /// The name as people read it: `wall_thickness` is `wall thickness`.
    pub fn label(&self) -> String {
        self.name.split('_').filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
    }
}

pub const DEFAULT_GROUP: &str = "Parameters";
pub const MORE_GROUP: &str = "More parameters";
/// Its parameters are shown with every group.
pub const GLOBAL_GROUP: &str = "Global";

/// Includes play no part: only the main script has parameters.
struct NoFiles;
impl FileLoader for NoFiles {
    fn read(&self, _: &Path) -> std::io::Result<Vec<u8>> {
        Err(std::io::ErrorKind::NotFound.into())
    }
    fn exists(&self, _: &Path) -> bool {
        false
    }
}

/// The parameters of a script in the order of their first assignment.
pub fn extract(text: &str) -> Result<Vec<Parameter>, ScadError> {
    let program = parser::parse(text, Path::new(""), &[], &NoFiles)?;
    let layout = Layout::read(text);
    let mut out = Vec::new();
    for a in &program.root.assigns {
        if !a.value.is_literal() || matches!(a.value.kind, ExprKind::Undef) {
            continue;
        }
        let line = program.line(a.span);
        let place = if line >= layout.stop_line { Place::More } else { Place::Normal };
        let text_of = |e: &Expr| text[e.span.start as usize..e.span.end as usize].to_owned();
        let range_of = |e: &Expr| e.span.start as usize..e.span.end as usize;
        let value = match (&a.value.kind, a.value.literal_number()) {
            (_, Some(v)) => ParamValue::Num(v),
            (ExprKind::Bool(b), _) => ParamValue::Bool(*b),
            (ExprKind::Str(s), _) => ParamValue::Str(s.to_string()),
            (ExprKind::Vector(items), _) if (1..=4).contains(&items.len()) => {
                match items.iter().map(Expr::literal_number).collect() {
                    Some(v) => ParamValue::Vector(v),
                    None => ParamValue::Other(text_of(&a.value)),
                }
            }
            _ => ParamValue::Other(text_of(&a.value)),
        };
        let elements: Vec<ByteRange> = match (&value, &a.value.kind) {
            (ParamValue::Vector(_), ExprKind::Vector(items)) => items.iter().map(range_of).collect(),
            _ => Vec::new(),
        };
        let note = layout.comment(line).and_then(annotation::parse);
        let places = |r: &ByteRange| range::decimals_of_literal(&text[r.clone()]);
        let control = control(&a.name, &value, note.as_ref(), &match &value {
            ParamValue::Vector(_) => elements.iter().map(places).collect(),
            _ => vec![places(&range_of(&a.value))],
        });
        let description = layout.description(line);
        let group = layout.group(line);
        let hidden = place == Place::Normal && group.as_deref() == Some("Hidden");
        out.push(Parameter {
            name: a.name.to_string(),
            unit: description.as_deref().and_then(unit),
            description,
            value,
            control,
            group: match place {
                Place::More => MORE_GROUP.to_owned(),
                _ => group.unwrap_or_else(|| DEFAULT_GROUP.to_owned()),
            },
            place: if hidden { Place::Hidden } else { place },
            line,
            span: range_of(&a.value),
            elements,
        });
    }
    Ok(out)
}

/// The control for a value, by the rules of `SPEC.md` 4.1 and 4.3.
fn control(name: &str, value: &ParamValue, note: Option<&Annotation>, decimals: &[u32]) -> Control {
    let sliders = |values: &[f64]| {
        let one = |v: f64, d: u32| match note {
            Some(Annotation::Range { min, step, max }) => {
                let step = step.filter(|s| *s > 0.0).unwrap_or(1.0);
                // As in OpenSCAD, the end is cut to whole steps.
                let steps = ((max - min) / step).next_up().floor().max(0.0);
                Range { min: *min, max: range::tidy(min + steps * step), step }
            }
            Some(Annotation::List(l)) => match &l[..] {
                [(Item::Num(max), None)] => Range { min: 0.0, max: *max, step: 1.0 },
                _ => range::guess(name, v, d),
            },
            Some(Annotation::Number(step)) if *step > 0.0 => Range { step: *step, ..range::guess(name, v, d) },
            _ => range::guess(name, v, d),
        };
        let annotated = match note {
            Some(Annotation::Range { .. }) => true,
            Some(Annotation::List(l)) => matches!(&l[..], [(Item::Num(_), None)]),
            _ => false,
        };
        Control::Slider {
            ranges: values.iter().zip(decimals).map(|(v, d)| one(*v, *d)).collect(),
            source: if annotated { RangeSource::Annotated } else { RangeSource::Guessed },
        }
    };
    let single_number = |l: &[(Item, Option<Item>)]| matches!(l, [(Item::Num(_), None)]);
    match value {
        ParamValue::Bool(_) => Control::Checkbox,
        ParamValue::Vector(v) => sliders(v),
        ParamValue::Num(v) => match note {
            Some(Annotation::List(l)) if !single_number(l) => dropdown(l, true),
            _ => sliders(&[*v]),
        },
        ParamValue::Str(_) => match note {
            Some(Annotation::List(l)) if single_number(l) => {
                Control::Text { max_len: number(&l[0].0).filter(|n| *n >= 1.0).map(|n| n as usize) }
            }
            Some(Annotation::List(l)) => dropdown(l, false),
            Some(Annotation::Number(n)) if *n >= 1.0 => Control::Text { max_len: Some(*n as usize) },
            _ => Control::Text { max_len: None },
        },
        ParamValue::Other(_) => Control::Text { max_len: None },
    }
}

fn number(i: &Item) -> Option<f64> {
    match i {
        Item::Num(v) => Some(*v),
        Item::Word(_) => None,
    }
}

fn dropdown(items: &[(Item, Option<Item>)], numeric: bool) -> Control {
    Control::Dropdown(
        items
            .iter()
            .filter_map(|(v, label)| {
                let value = match (v, numeric) {
                    (Item::Num(n), true) => ParamValue::Num(*n),
                    // A word cannot be the value of a number.
                    (Item::Word(_), true) => return None,
                    (v, false) => ParamValue::Str(v.text()),
                };
                Some(Choice { value, label: label.as_ref().unwrap_or(v).text() })
            })
            .collect(),
    )
}

/// A unit named in a description: `(mm)`, `[deg]`, `in mm`.
fn unit(description: &str) -> Option<String> {
    const UNITS: [&str; 12] = ["mm", "cm", "m", "inch", "inches", "in", "ft", "deg", "degrees", "°", "%", "percent"];
    let known = |s: &str| UNITS.iter().find(|u| u.eq_ignore_ascii_case(s.trim())).map(|u| (*u).to_owned());
    for (open, close) in [('(', ')'), ('[', ']')] {
        for part in description.split(open).skip(1) {
            if let Some(u) = part.split(close).next().and_then(known) {
                return Some(u);
            }
        }
    }
    let words: Vec<&str> = description.split_whitespace().collect();
    words.windows(2).filter(|w| w[0].eq_ignore_ascii_case("in")).find_map(|w| known(w[1].trim_matches([',', '.', ';', ':'])))
}

/// What the comments of a script say, line by line.
struct Layout<'a> {
    lines: Vec<&'a str>,
    /// The line of the first `{`.
    stop_line: u32,
    /// Group headings with their lines.
    groups: Vec<(u32, String)>,
}

impl<'a> Layout<'a> {
    fn read(text: &'a str) -> Self {
        let mut stop_line = u32::MAX;
        let mut groups = Vec::new();
        let mut line = 1;
        let mut rest = text;
        let mut in_string = false;
        while let Some(c) = rest.chars().next() {
            if in_string {
                if rest.starts_with("\\\"") || rest.starts_with("\\\\") {
                    rest = &rest[2..];
                    continue;
                }
                in_string = c != '"';
            } else if c == '"' {
                in_string = true;
            } else if rest.starts_with("//") {
                rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
                continue;
            } else if rest.starts_with("/*") {
                let end = rest[2..].find("*/").map_or(rest.len(), |i| i + 2);
                let comment = &rest[2.min(end)..end];
                // Only a comment on one line, with names in brackets.
                if !comment.contains('\n') {
                    let names: Vec<&str> = comment
                        .split('[')
                        .skip(1)
                        .filter_map(|p| p.split_once(']'))
                        .map(|(n, _)| n.trim())
                        .filter(|n| !n.is_empty())
                        .collect();
                    if !names.is_empty() {
                        groups.push((line, names.join("-")));
                    }
                }
                line += comment.matches('\n').count() as u32;
                rest = &rest[(end + 2).min(rest.len())..];
                continue;
            } else if c == '{' {
                stop_line = stop_line.min(line);
            }
            if c == '\n' {
                line += 1;
            }
            rest = &rest[c.len_utf8()..];
        }
        Layout { lines: text.lines().collect(), stop_line, groups }
    }

    fn line(&self, n: u32) -> Option<&'a str> {
        self.lines.get((n as usize).checked_sub(1)?).copied()
    }

    /// The comment behind the first statement on a line.
    fn comment(&self, n: u32) -> Option<&'a str> {
        let line = self.line(n)?;
        comment_start(line).map(|at| &line[at + 2..])
    }

    /// The comment on the line above, when it starts the line.
    fn description(&self, n: u32) -> Option<String> {
        let above = self.line(n.checked_sub(1)?)?.strip_prefix("//")?;
        let text = above.replace("//", " ");
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_owned())
    }

    fn group(&self, n: u32) -> Option<String> {
        self.groups.iter().rev().find(|(l, _)| *l < n).map(|(_, g)| g.clone())
    }
}

/// Where the `//` of a line is, unless two statements come before it.
pub(crate) fn comment_start(line: &str) -> Option<usize> {
    let mut in_string = false;
    let mut statements = 0;
    let mut skip = false;
    for (i, c) in line.char_indices() {
        if std::mem::take(&mut skip) {
            continue;
        }
        match c {
            '\\' if in_string => skip = true,
            '"' => in_string = !in_string,
            '/' if !in_string && line[i..].starts_with("//") => return Some(i),
            ';' if !in_string => {
                statements += 1;
                if statements > 1 {
                    return None;
                }
            }
            _ => {}
        }
    }
    None
}
