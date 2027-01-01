//! The code pane: the script with colours and line numbers.

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, Align2, FontId, Sense, TextBuffer, pos2, vec2};

use super::theme::{self, Code};

const KEYWORDS: &[&str] = &[
    "module", "function", "if", "else", "for", "let", "assert", "echo", "each", "use", "include", "true", "false",
    "undef", "intersection_for", "return",
];
const BUILTINS: &[&str] = &[
    "cube", "sphere", "cylinder", "polyhedron", "square", "circle", "polygon", "text", "import", "surface",
    "linear_extrude", "rotate_extrude", "projection", "offset", "translate", "rotate", "scale", "resize", "mirror",
    "multmatrix", "color", "union", "difference", "intersection", "hull", "minkowski", "render", "children", "group",
    "abs", "sign", "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "floor", "round", "ceil", "ln", "log", "pow",
    "sqrt", "exp", "rands", "min", "max", "norm", "cross", "concat", "lookup", "str", "chr", "ord", "search", "len",
    "version", "version_num", "parent_module", "is_undef", "is_bool", "is_num", "is_string", "is_list", "is_function",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    Plain,
    Keyword,
    Builtin,
    Number,
    String,
    Special,
    Comment,
}

/// Cuts any text into coloured pieces, finished script or not.
fn tokens(text: &str) -> Vec<(Token, std::ops::Range<usize>)> {
    let bytes = text.as_bytes();
    let mut out: Vec<(Token, std::ops::Range<usize>)> = Vec::new();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b >= 128;
    let mut i = 0;
    while i < bytes.len() {
        let from = i;
        let end = |pat: &str, from: usize| text[from..].find(pat).map(|k| from + k);
        let kind = match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                i = end("\n", i).unwrap_or(bytes.len());
                Token::Comment
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i = end("*/", i + 2).map_or(bytes.len(), |k| k + 2);
                Token::Comment
            }
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(bytes.len());
                // Never in the middle of a letter.
                while !text.is_char_boundary(i) {
                    i += 1;
                }
                Token::String
            }
            b'0'..=b'9' | b'.' if bytes[i] != b'.' || bytes.get(i + 1).is_some_and(u8::is_ascii_digit) => {
                while i < bytes.len()
                    && (word(bytes[i])
                        || bytes[i] == b'.'
                        || matches!(bytes[i], b'+' | b'-') && matches!(bytes[i - 1], b'e' | b'E'))
                {
                    i += 1;
                }
                Token::Number
            }
            b if word(b) || b == b'$' => {
                i += 1;
                while i < bytes.len() && word(bytes[i]) {
                    i += 1;
                }
                match &text[from..i] {
                    w if w.starts_with('$') => Token::Special,
                    w if KEYWORDS.contains(&w) => Token::Keyword,
                    w if BUILTINS.contains(&w) => Token::Builtin,
                    _ => Token::Plain,
                }
            }
            _ => {
                i += 1;
                Token::Plain
            }
        };
        match out.last_mut() {
            Some((k, r)) if *k == kind => r.end = i,
            _ => out.push((kind, from..i)),
        }
    }
    out
}

fn job(text: &str, code: &Code, font: &FontId) -> LayoutJob {
    let mut job = LayoutJob { text: text.to_owned(), ..Default::default() };
    job.wrap.max_width = f32::INFINITY;
    job.sections = tokens(text)
        .into_iter()
        .map(|(kind, range)| {
            let color = match kind {
                Token::Plain => code.text,
                Token::Keyword => code.keyword,
                Token::Builtin => code.builtin,
                Token::Number => code.number,
                Token::String => code.string,
                Token::Special => code.special,
                Token::Comment => code.comment,
            };
            egui::text::LayoutSection {
                leading_space: 0.0,
                wrap_indent: Default::default(),
                byte_range: range.start.into()..range.end.into(),
                format: TextFormat { font_id: font.clone(), color, line_height: Some(font.size * 1.5), ..Default::default() },
            }
        })
        .collect();
    job
}

pub fn id() -> egui::Id {
    egui::Id::unique("code")
}

/// Shows the script. Returns the new text when it was changed.
///
/// `mark`: a line with a mistake. `go_to`: a line to show, once.
pub fn show(ui: &mut egui::Ui, text: &str, mark: Option<u32>, go_to: Option<u32>) -> Option<String> {
    let p = theme::of(ui);
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let mut buffer = text.to_owned();
    let mut changed = false;
    egui::Frame::new().fill(p.code.back).show(ui, |ui| {
        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            let digits = text.matches('\n').count().max(99).ilog10() + 1;
            let gutter = font.size * 0.62 * digits as f32 + 22.0;
            let full = ui.available_size();
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.allocate_exact_size(vec2(gutter, full.y), Sense::hover());
                let mut layouter = |ui: &egui::Ui, b: &dyn TextBuffer, _: f32| {
                    let j = job(b.as_str(), &p.code, &font);
                    ui.fonts_mut(|f| f.layout_job(j))
                };
                let out = egui::TextEdit::multiline(&mut buffer)
                    .id(id())
                    .code_editor()
                    .frame(egui::Frame::new())
                    .margin(egui::Margin::symmetric(4, 8))
                    .desired_width(f32::INFINITY)
                    .min_size(vec2((full.x - gutter).max(0.0), full.y))
                    .layouter(&mut layouter)
                    .show(ui);
                changed = out.response.changed();
                let clip = ui.clip_rect();
                let painter = ui.painter();
                // The numbers stay in place when the text moves sideways.
                let right = clip.left() + gutter;
                if out.galley_pos.x < right {
                    let r = egui::Rect::from_min_max(clip.min, pos2(right - 4.0, clip.bottom()));
                    painter.rect_filled(r, 0, p.code.back);
                }
                for (i, row) in out.galley.rows.iter().enumerate() {
                    let y = out.galley_pos.y + row.pos.y;
                    let h = row.size.y;
                    if y + h < clip.top() || y > clip.bottom() {
                        continue;
                    }
                    let line = i as u32 + 1;
                    let wrong = mark == Some(line);
                    if wrong {
                        let r = egui::Rect::from_min_size(pos2(clip.left(), y), vec2(clip.width(), h));
                        painter.rect_filled(r, 0, p.error.gamma_multiply(0.13));
                    }
                    painter.text(
                        pos2(right - 10.0, y + h / 2.0),
                        Align2::RIGHT_CENTER,
                        line,
                        FontId::monospace(font.size - 1.5),
                        if wrong { p.error } else { p.muted.gamma_multiply(0.75) },
                    );
                }
                if let Some(row) = go_to.and_then(|l| out.galley.rows.get((l as usize).saturating_sub(1))) {
                    let at = out.galley_pos + row.pos.to_vec2();
                    ui.scroll_to_rect(egui::Rect::from_min_size(at, vec2(1.0, row.size.y)), Some(egui::Align::Center));
                }
            });
        });
    });
    changed.then_some(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_byte_is_in_one_piece() {
        let text = "/* [A] */ w = 1.5e-3; // é\nmodule m() { cube([w,2.,.5]); echo(\"a\\\"b é\", $fn, x2); } \"open é";
        for (i, _) in text.char_indices().chain([(text.len(), ' ')]) {
            let mut at = 0;
            for (_, r) in tokens(&text[..i]) {
                assert_eq!(r.start, at);
                at = r.end;
                assert!(text.is_char_boundary(at));
            }
            assert_eq!(at, i);
        }
        let of = |w: &str| tokens(text).into_iter().find(|(_, r)| &text[r.clone()] == w).map(|(k, _)| k);
        assert_eq!(of("1.5e-3"), Some(Token::Number));
        assert_eq!(of("module"), Some(Token::Keyword));
        assert_eq!(of("cube"), Some(Token::Builtin));
        assert_eq!(of("\"a\\\"b é\""), Some(Token::String));
        assert_eq!(of("$fn"), Some(Token::Special));
        assert_eq!(of("// é"), Some(Token::Comment));
        for w in ["\\", "\"\\", "\"\\é", "/", "/*", ".", "1.."] {
            tokens(w);
        }
    }
}
