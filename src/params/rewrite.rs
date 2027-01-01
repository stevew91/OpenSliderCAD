//! Writes new values into a script. Only the bytes of the value change.

use super::range::{decimals_of, tidy};
use super::{ByteRange, Control, ParamValue, Parameter, Range, comment_start};

/// One replacement in the script.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub at: ByteRange,
    pub text: String,
}

/// A number as a person would write it: at the precision of `step`, or as
/// short as it can be without one.
pub fn number_text(v: f64, step: Option<f64>) -> String {
    if !v.is_finite() {
        return "0".to_owned();
    }
    let s = match step {
        Some(s) => format!("{v:.*}", decimals_of(s) as usize),
        None => tidy(v).to_string(),
    };
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s };
    if s == "-0" { "0".to_owned() } else { s }
}

pub fn string_text(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A value as OpenSCAD source.
pub fn value_text(v: &ParamValue) -> String {
    match v {
        ParamValue::Num(v) => number_text(*v, None),
        ParamValue::Bool(b) => b.to_string(),
        ParamValue::Str(s) => string_text(s),
        ParamValue::Vector(v) => {
            format!("[{}]", v.iter().map(|v| number_text(*v, None)).collect::<Vec<_>>().join(", "))
        }
        ParamValue::Other(s) => s.clone(),
    }
}

/// The edits that give `p` the value `new`; none when it has it already.
///
/// A value on the slider's steps is written at the step's precision; one
/// typed between them as it was typed.
pub fn set(p: &Parameter, new: &ParamValue) -> Vec<Edit> {
    if *new == p.value {
        return Vec::new();
    }
    let step = |i: usize, v: f64| match &p.control {
        Control::Slider { ranges, .. } => ranges.get(i).filter(|r| on_step(v, r)).map(|r| r.step),
        _ => None,
    };
    match (new, &p.value) {
        (ParamValue::Num(v), _) => vec![Edit { at: p.span.clone(), text: number_text(*v, step(0, *v)) }],
        // Only the numbers that changed, so that spacing inside stays.
        (ParamValue::Vector(new), ParamValue::Vector(old)) if new.len() == old.len() => new
            .iter()
            .zip(old)
            .enumerate()
            .filter(|(_, (n, o))| n != o)
            .map(|(i, (n, _))| Edit { at: p.elements[i].clone(), text: number_text(*n, step(i, *n)) })
            .collect(),
        _ => vec![Edit { at: p.span.clone(), text: value_text(new) }],
    }
}

/// Whether `v` can be written at the precision of the range's step without
/// changing it.
fn on_step(v: f64, r: &Range) -> bool {
    let p = 10f64.powi(decimals_of(r.step) as i32);
    ((v * p).round() / p - v).abs() < 1e-9 * v.abs().max(1.0)
}

/// The nearest value a slider can stand on.
pub fn snap(v: f64, r: &Range) -> f64 {
    if r.step <= 0.0 {
        return v.clamp(r.min, r.max.max(r.min));
    }
    let steps = ((v - r.min) / r.step).round();
    tidy(r.min + steps * r.step).clamp(r.min, r.max.max(r.min))
}

/// Applies edits, which may be in any order but must not overlap.
pub fn apply(text: &str, edits: &[Edit]) -> String {
    let mut sorted: Vec<&Edit> = edits.iter().collect();
    sorted.sort_by_key(|e| e.at.start);
    let mut out = String::with_capacity(text.len() + 16);
    let mut from = 0;
    for e in sorted {
        out.push_str(&text[from..e.at.start]);
        out.push_str(&e.text);
        from = e.at.end;
    }
    out.push_str(&text[from..]);
    out
}

/// Writes a range as the annotation of a parameter: `// [min:step:max]`. A
/// comment that was no annotation moves to the line above.
pub fn set_range(text: &str, p: &Parameter, r: &Range) -> Vec<Edit> {
    let n = |v: f64| number_text(v, None);
    let note = if r.step == 1.0 {
        format!("// [{}:{}]", n(r.min), n(r.max))
    } else {
        format!("// [{}:{}:{}]", n(r.min), n(r.step), n(r.max))
    };
    let start = text[..p.span.start].rfind('\n').map_or(0, |i| i + 1);
    let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    let end = if text[start..end].ends_with('\r') { end - 1 } else { end };
    let line = &text[start..end];
    let Some(at) = comment_start(line) else {
        let trimmed = start + line.trim_end().len();
        return vec![Edit { at: trimmed..end, text: format!(" {note}") }];
    };
    let old = line[at + 2..].trim();
    let mut edits = vec![Edit { at: start + at..end, text: note }];
    let is_words = !matches!(
        super::annotation::parse(old),
        Some(super::annotation::Annotation::Range { .. } | super::annotation::Annotation::List(_) | super::annotation::Annotation::Number(_))
    );
    if is_words && !old.is_empty() {
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        edits.push(Edit { at: start..start, text: format!("// {old}{newline}") });
    }
    edits
}
