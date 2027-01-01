//! Splits a script into tokens, each with its byte range in the source.

use super::ast::Span;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Id(String),
    Num(f64),
    Str(String),
    Include(String),
    Use(String),
    /// Punctuation and operators, e.g. `"<="`.
    P(&'static str),
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

/// A lexing failure: the message and the byte it happened at.
pub type LexError = (String, u32);

const PUNCT: [&str; 31] = [
    "<=", ">=", "==", "!=", "&&", "||", "(", ")", "[", "]", "{", "}", ";", ",", ":", ".", "?", "=", "<", ">",
    "+", "-", "*", "/", "%", "^", "!", "#", "&", "|", "~",
];

pub fn lex(src: &str, file: u16) -> Result<Vec<Token>, LexError> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    // A byte order mark from a Windows editor.
    if src.starts_with('\u{feff}') {
        i = 3;
    }
    let span = |s: usize, e: usize| Span { file, start: s as u32, end: e as u32 };
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if src[i..].starts_with("//") {
            i += src[i..].find('\n').unwrap_or(b.len() - i);
            continue;
        }
        if src[i..].starts_with("/*") {
            match src[i + 2..].find("*/") {
                Some(n) => i += n + 4,
                None => return Err(("this comment is never closed with */".into(), i as u32)),
            }
            continue;
        }
        let start = i;
        if c == b'"' {
            let (text, end) = string(src, i)?;
            i = end;
            out.push(Token { tok: Tok::Str(text), span: span(start, i) });
            continue;
        }
        if let Some(end) = number(b, i) {
            // `10mm` is one name in OpenSCAD: the longer match wins.
            let word = word_end(b, i);
            if word <= end {
                let v: f64 = src[i..end].parse().map_err(|_| ("bad number".to_owned(), i as u32))?;
                i = end;
                out.push(Token { tok: Tok::Num(v), span: span(start, i) });
                continue;
            }
        }
        if c == b'$' || c == b'_' || c.is_ascii_alphanumeric() {
            let end = word_end(b, i);
            let word = &src[i..end];
            if (word == "include" || word == "use")
                && let Some((path, after)) = angle_path(src, end)
            {
                i = after;
                let tok = if word == "use" { Tok::Use(path) } else { Tok::Include(path) };
                out.push(Token { tok, span: span(start, i) });
                continue;
            }
            i = end;
            out.push(Token { tok: Tok::Id(word.to_owned()), span: span(start, i) });
            continue;
        }
        match PUNCT.iter().find(|p| src[i..].starts_with(**p)) {
            Some(p) => {
                i += p.len();
                out.push(Token { tok: Tok::P(p), span: span(start, i) });
            }
            None => {
                let ch = src[i..].chars().next().unwrap_or('?');
                return Err((format!("unexpected character “{ch}”"), i as u32));
            }
        }
    }
    out.push(Token { tok: Tok::Eof, span: span(b.len(), b.len()) });
    Ok(out)
}

fn word_end(b: &[u8], mut i: usize) -> usize {
    if b.get(i) == Some(&b'$') {
        i += 1;
    }
    while i < b.len() && (b[i] == b'_' || b[i].is_ascii_alphanumeric()) {
        i += 1;
    }
    i
}

/// The end of the number at `i`, if one starts there: `1`, `.5`, `2.`, `1e-3`.
fn number(b: &[u8], i: usize) -> Option<usize> {
    let digits = |mut k: usize| {
        while k < b.len() && b[k].is_ascii_digit() {
            k += 1;
        }
        k
    };
    let whole = digits(i);
    let mut end = whole;
    if b.get(whole) == Some(&b'.') {
        let frac = digits(whole + 1);
        if frac > whole + 1 || whole > i {
            end = frac;
        }
    }
    if end == i {
        return None;
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let mut k = end + 1;
        if matches!(b.get(k), Some(b'+' | b'-')) {
            k += 1;
        }
        if digits(k) > k {
            end = digits(k);
        }
    }
    Some(end)
}

fn angle_path(src: &str, mut i: usize) -> Option<(String, usize)> {
    let b = src.as_bytes();
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    if b.get(i) != Some(&b'<') {
        return None;
    }
    let end = src[i..].find('>')? + i;
    Some((src[i + 1..end].to_owned(), end + 1))
}

fn string(src: &str, start: usize) -> Result<(String, usize), LexError> {
    let mut out = String::new();
    let mut chars = src[start + 1..].char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Ok((out, start + 1 + at + 1)),
            '\\' => {
                let mut hex = |n: usize| -> Option<u32> {
                    let rest = &src[start + 1 + at + 2..];
                    let digits = rest.get(..n)?;
                    let v = u32::from_str_radix(digits, 16).ok()?;
                    for _ in 0..n {
                        chars.next();
                    }
                    Some(v)
                };
                match src[start + 1 + at + 1..].chars().next() {
                    Some('n') => { chars.next(); out.push('\n') }
                    Some('t') => { chars.next(); out.push('\t') }
                    Some('r') => { chars.next(); out.push('\r') }
                    Some('\\') => { chars.next(); out.push('\\') }
                    Some('"') => { chars.next(); out.push('"') }
                    Some(k @ ('x' | 'u' | 'U')) => {
                        let n = match k { 'x' => 2, 'u' => 4, _ => 6 };
                        if let Some(v) = hex(n) {
                            chars.next();
                            // \x00 is a space in OpenSCAD.
                            out.push(if v == 0 { ' ' } else { char::from_u32(v).unwrap_or('\u{fffd}') });
                        }
                    }
                    _ => {}
                }
            }
            // OpenSCAD drops line breaks inside strings.
            '\n' | '\r' => {}
            c => out.push(c),
        }
    }
    Err(("this text is never closed with \"".into(), start as u32))
}
