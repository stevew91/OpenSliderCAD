//! The open script: its text, its parameters and its history.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::params::range::Range;
use crate::params::rewrite::{self, Edit};
use crate::params::{Control, ParamValue, Parameter, RangeSource, extract};
use crate::scad::ScadError;

/// What changed the text. Changes of one kind in a row are one undo step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum By {
    Typing,
    /// A parameter, until [`Document::end_step`].
    Slider(String),
    Other,
}

/// How the file was written, so that saving keeps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Form {
    crlf: bool,
    bom: bool,
    latin1: bool,
}

pub struct Document {
    text: String,
    pub path: Option<PathBuf>,
    form: Form,
    /// The text that is on the disk.
    saved: String,
    /// When the file was last written, as far as is known here.
    pub written: Option<SystemTime>,
    /// The last parameters that could be read.
    pub params: Vec<Parameter>,
    /// Why the present text gives none; `params` is then out of date.
    pub broken: Option<ScadError>,
    /// The values when the file was opened.
    original: HashMap<String, ParamValue>,
    /// Ranges worked out here stay as they were at first.
    ranges: HashMap<String, Vec<Range>>,
    undo: Vec<String>,
    redo: Vec<String>,
    step: Option<(By, Instant)>,
}

const HISTORY: usize = 300;
const PAUSE: Duration = Duration::from_millis(900);

fn decode(bytes: &[u8]) -> (String, Form) {
    let mut form = Form::default();
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").inspect(|_| form.bom = true).unwrap_or(bytes);
    let text = String::from_utf8(bytes.to_vec()).unwrap_or_else(|_| {
        form.latin1 = true;
        bytes.iter().map(|b| char::from(*b)).collect()
    });
    // Mixed line ends stay as they are.
    let ends = text.matches('\n').count();
    if ends > 0 && text.matches("\r\n").count() == ends && text.matches('\r').count() == ends {
        form.crlf = true;
        return (text.replace("\r\n", "\n"), form);
    }
    (text, form)
}

fn encode(text: &str, form: Form) -> Vec<u8> {
    let text = if form.crlf { text.replace('\n', "\r\n") } else { text.to_owned() };
    if form.latin1
        && let Some(bytes) = text.chars().map(|c| u8::try_from(u32::from(c)).ok()).collect()
    {
        return bytes;
    }
    let mut out = if form.bom { b"\xEF\xBB\xBF".to_vec() } else { Vec::new() };
    out.extend(text.as_bytes());
    out
}

impl Document {
    pub fn new(text: &str) -> Self {
        let mut d = Document {
            text: text.to_owned(),
            path: None,
            form: Form { crlf: cfg!(windows), ..Form::default() },
            saved: text.to_owned(),
            written: None,
            params: Vec::new(),
            broken: None,
            original: HashMap::new(),
            ranges: HashMap::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            step: None,
        };
        d.read();
        d.original = d.params.iter().map(|p| (p.name.clone(), p.value.clone())).collect();
        d
    }

    pub fn open(path: &Path) -> std::io::Result<Self> {
        let bytes = std::fs::read(path)?;
        let (text, form) = decode(&bytes);
        let mut d = Self::new(&text);
        d.path = Some(path.to_owned());
        d.form = form;
        d.written = modified(path);
        Ok(d)
    }

    pub fn save(&mut self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, encode(&self.text, self.form))?;
        self.path = Some(path.to_owned());
        self.saved = self.text.clone();
        self.written = modified(path);
        self.step = None;
        Ok(())
    }

    /// Takes the text on the disk, as one undo step.
    pub fn reload(&mut self) -> std::io::Result<()> {
        let Some(path) = self.path.clone() else { return Ok(()) };
        let (text, form) = decode(&std::fs::read(&path)?);
        self.form = form;
        self.written = modified(&path);
        self.saved = text.clone();
        self.replace(text, By::Other);
        Ok(())
    }

    /// Whether another program has written the file since.
    pub fn changed_on_disk(&self) -> bool {
        let Some(path) = &self.path else { return false };
        modified(path).is_some_and(|t| Some(t) != self.written)
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn unsaved(&self) -> bool {
        self.text != self.saved
    }

    /// The file's name, for titles.
    pub fn name(&self) -> String {
        self.path.as_deref().and_then(Path::file_name).map_or("Untitled".into(), |n| n.to_string_lossy().into_owned())
    }

    /// The path the script is evaluated as; imports are looked up beside it.
    pub fn path_or_name(&self) -> PathBuf {
        self.path.clone().unwrap_or_else(|| "Untitled.scad".into())
    }

    /// Changes the text. Returns whether anything changed.
    pub fn replace(&mut self, text: String, by: By) -> bool {
        self.replace_at(text, by, Instant::now())
    }

    fn replace_at(&mut self, text: String, by: By, now: Instant) -> bool {
        if text == self.text {
            return false;
        }
        let same = match (&self.step, &by) {
            (_, By::Other) | (None, _) => false,
            (Some((last, at)), by) => last == by && (*by != By::Typing || now.duration_since(*at) < PAUSE),
        };
        let old = std::mem::replace(&mut self.text, text);
        if !same {
            self.undo.push(old);
            if self.undo.len() > HISTORY {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.step = Some((by, now));
        self.read();
        true
    }

    /// The slider was let go: moving it again is a new undo step.
    pub fn end_step(&mut self) {
        self.step = None;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(text) = self.undo.pop() else { return false };
        self.redo.push(std::mem::replace(&mut self.text, text));
        self.step = None;
        self.read();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(text) = self.redo.pop() else { return false };
        self.undo.push(std::mem::replace(&mut self.text, text));
        self.step = None;
        self.read();
        true
    }

    // ---- parameters ----

    fn read(&mut self) {
        match extract(&self.text) {
            Ok(p) => {
                self.params = p;
                self.broken = None;
            }
            Err(e) => self.broken = Some(e),
        }
        for p in &mut self.params {
            let Control::Slider { ranges, source: RangeSource::Guessed } = &mut p.control else { continue };
            let kept = self.ranges.entry(p.name.clone()).or_insert_with(|| ranges.clone());
            if kept.len() != ranges.len() {
                *kept = ranges.clone();
            }
            let values = match &p.value {
                ParamValue::Num(v) => vec![*v],
                ParamValue::Vector(v) => v.clone(),
                _ => continue,
            };
            for ((k, new), v) in kept.iter_mut().zip(ranges.iter()).zip(values) {
                if v < k.min || v > k.max {
                    (k.min, k.max) = (k.min.min(new.min), k.max.max(new.max));
                }
            }
            ranges.clone_from(kept);
        }
    }

    pub fn param(&self, name: &str) -> Option<&Parameter> {
        self.params.iter().find(|p| p.name == name)
    }

    /// Writes a parameter's value into the text.
    pub fn set(&mut self, name: &str, value: &ParamValue) -> bool {
        let Some(p) = self.param(name).filter(|_| self.broken.is_none()) else { return false };
        let edits = rewrite::set(p, value);
        self.edit(&edits, By::Slider(name.to_owned()))
    }

    pub fn edit(&mut self, edits: &[Edit], by: By) -> bool {
        self.broken.is_none() && self.replace(rewrite::apply(&self.text, edits), by)
    }

    /// Writes a range into the script, as `// [min:step:max]`.
    pub fn set_range(&mut self, name: &str, r: &Range) -> bool {
        let Some(p) = self.param(name) else { return false };
        let edits = rewrite::set_range(&self.text, p, r);
        self.ranges.remove(name);
        self.edit(&edits, By::Other)
    }

    /// The value the file was opened with, when it is another one now.
    pub fn original(&self, p: &Parameter) -> Option<&ParamValue> {
        self.original.get(&p.name).filter(|v| **v != p.value)
    }

    pub fn reset_all(&mut self) -> bool {
        let edits: Vec<Edit> =
            self.params.iter().filter_map(|p| Some(rewrite::set(p, self.original(p)?))).flatten().collect();
        self.edit(&edits, By::Other)
    }
}

pub fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num(v: f64) -> ParamValue {
        ParamValue::Num(v)
    }

    #[test]
    fn files_keep_their_form() {
        for bytes in [
            &b"a = 1;\r\nb = 2;\r\n"[..],
            b"a = 1;\nb = 2;\n",
            b"a = 1;\r\nb = 2;\nc = 3;\r",
            b"\xEF\xBB\xBFa = 1; // \xC3\xA9\r\n",
            b"a = 1; // caf\xE9\r\n",
            b"",
        ] {
            let (text, form) = decode(bytes);
            assert_eq!(encode(&text, form), bytes);
        }
        let (text, form) = decode(b"a = 1; // caf\xE9\n");
        assert_eq!(encode(&(text + "\u{20AC}"), form), "a = 1; // caf\u{e9}\n\u{20AC}".as_bytes());
    }

    #[test]
    fn a_drag_is_one_step() {
        let mut d = Document::new("w = 10; // [0:100]\nh = 5;\ncube([w, h, 1]);");
        for v in 11..40 {
            assert!(d.set("w", &num(f64::from(v))));
        }
        d.end_step();
        d.set("w", &num(50.0));
        d.set("h", &num(6.0));
        assert!(d.text().starts_with("w = 50; // [0:100]\nh = 6;") && d.unsaved());
        d.undo();
        assert!(d.text().starts_with("w = 50; // [0:100]\nh = 5;"));
        d.undo();
        assert!(d.text().starts_with("w = 39;"));
        d.undo();
        assert!(d.text().starts_with("w = 10;") && !d.unsaved() && !d.can_undo());
        d.redo();
        assert!(d.text().starts_with("w = 39;"));
        assert!(d.reset_all() && d.text().starts_with("w = 10;"));
    }

    #[test]
    fn typing_makes_a_step_after_a_pause() {
        let t = Instant::now();
        let mut d = Document::new("");
        d.replace_at("a".into(), By::Typing, t);
        d.replace_at("ab".into(), By::Typing, t + Duration::from_millis(200));
        d.replace_at("abc".into(), By::Typing, t + Duration::from_millis(2200));
        d.undo();
        assert_eq!(d.text(), "ab");
        d.undo();
        assert_eq!(d.text(), "");
    }

    #[test]
    fn worked_out_ranges_stay_put() {
        let range = |d: &Document| match &d.params[0].control {
            Control::Slider { ranges, .. } => ranges[0],
            c => panic!("{c:?}"),
        };
        let mut d = Document::new("w = 60;\ncube(w);");
        let first = range(&d);
        d.set("w", &num(7.0));
        assert_eq!(range(&d), first);
        d.set("w", &num(1000.0));
        assert!(range(&d).max >= 1000.0 && range(&d).min == first.min);
        assert!(d.set_range("w", &Range { min: 1.0, max: 9.0, step: 0.5 }));
        assert_eq!(d.text(), "w = 1000; // [1:0.5:9]\ncube(w);");
    }

    #[test]
    fn a_broken_script_is_left_alone() {
        let mut d = Document::new("w = 60;\ncube(w);");
        d.replace("w = 60;\ncube(w;".into(), By::Typing);
        assert!(d.broken.is_some() && d.params.len() == 1);
        assert!(!d.set("w", &num(1.0)));
        d.undo();
        assert!(d.broken.is_none() && d.set("w", &num(1.0)));
    }
}
