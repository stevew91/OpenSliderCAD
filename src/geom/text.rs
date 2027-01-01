//! Outlines for `text()`.

use std::path::PathBuf;
use std::sync::OnceLock;

use manifold_rust::cross_section::CrossSection;
use manifold_rust::linalg::Vec2;
use rustybuzz::ttf_parser::{self, GlyphId, OutlineBuilder, name_id};
use rustybuzz::{Direction, Face, UnicodeBuffer};

use crate::scad::node::Text;

static SANS: &[u8] = include_bytes!("../../assets/fonts/LiberationSans-Regular.ttf");
static SANS_BOLD: &[u8] = include_bytes!("../../assets/fonts/LiberationSans-Bold.ttf");
static MONO: &[u8] = include_bytes!("../../assets/fonts/LiberationMono-Regular.ttf");
static SERIF: &[u8] = include_bytes!("../../assets/fonts/LiberationSerif-Regular.ttf");

/// The height of the em square of `size` 1: OpenSCAD asks FreeType for its
/// size at 100 dpi, where a point is 1/72 inch.
const EM: f64 = 100.0 / 72.0;
/// OpenSCAD divides advances and boxes by 1024 where outlines take 1000, so
/// letters stand 2.4% closer. Kept, so that texts have the same width.
const TIGHTER: f64 = 1000.0 / 1024.0;

struct Installed {
    family: String,
    style: String,
    path: PathBuf,
    index: u32,
}

/// The fonts installed on this computer, listed when a script first asks for
/// one that is not built in.
fn installed() -> &'static [Installed] {
    static LIST: OnceLock<Vec<Installed>> = OnceLock::new();
    LIST.get_or_init(|| {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(w) = std::env::var_os("WINDIR") {
            dirs.push(PathBuf::from(w).join("Fonts"));
        }
        if let Some(l) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(PathBuf::from(l).join("Microsoft").join("Windows").join("Fonts"));
        }
        let mut out = Vec::new();
        for file in dirs.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten() {
            let path = file.path();
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            if !["ttf", "otf", "ttc"].contains(&ext.as_str()) {
                continue;
            }
            let Ok(data) = std::fs::read(&path) else { continue };
            for index in 0..ttf_parser::fonts_in_collection(&data).unwrap_or(1) {
                let Ok(face) = ttf_parser::Face::parse(&data, index) else { continue };
                let name = |id: u16| {
                    face.names().into_iter().filter(|n| n.name_id == id).find_map(|n| n.to_string()).unwrap_or_default()
                };
                out.push(Installed {
                    family: name(name_id::FAMILY).to_lowercase(),
                    style: name(name_id::SUBFAMILY).to_lowercase(),
                    path: path.clone(),
                    index,
                });
            }
        }
        out
    })
}

/// The font for a name such as `Liberation Sans:style=Bold`, and whether it
/// is another one than asked for.
fn font(name: &str) -> (std::borrow::Cow<'static, [u8]>, u32, bool) {
    let lower = name.to_lowercase();
    let mut parts = lower.split(':');
    let family = parts.next().unwrap_or("").trim().to_owned();
    let style = parts.find_map(|p| p.trim().strip_prefix("style=").map(str::to_owned)).unwrap_or_default();
    let bold = style.contains("bold");
    let built_in = match family.as_str() {
        "" | "liberation sans" | "sans" | "sans-serif" => Some(if bold { SANS_BOLD } else { SANS }),
        "liberation mono" | "monospace" => Some(MONO),
        "liberation serif" | "serif" => Some(SERIF),
        _ => None,
    };
    if let Some(data) = built_in {
        return (data.into(), 0, false);
    }
    let wanted = if style.is_empty() { "regular" } else { &style };
    let of_family = || installed().iter().filter(|f| f.family == family);
    if let Some(f) = of_family().find(|f| f.style == wanted).or_else(|| of_family().next())
        && let Ok(data) = std::fs::read(&f.path)
    {
        return (data.into(), f.index, false);
    }
    ((if bold { SANS_BOLD } else { SANS }).into(), 0, true)
}

struct Pen {
    out: Vec<Vec<Vec2>>,
    at: (f64, f64),
    origin: (f64, f64),
    scale: f64,
    steps: u32,
}

impl Pen {
    fn push(&mut self, x: f64, y: f64) {
        self.at = (x, y);
        let p = Vec2::new(self.origin.0 + x * self.scale, self.origin.1 + y * self.scale);
        if let Some(c) = self.out.last_mut() {
            c.push(p);
        }
    }
}

impl OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.out.push(Vec::new());
        self.push(x.into(), y.into());
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.push(x.into(), y.into());
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (p, c, q) = (self.at, (f64::from(x1), f64::from(y1)), (f64::from(x), f64::from(y)));
        for i in 1..=self.steps {
            let t = f64::from(i) / f64::from(self.steps);
            let u = 1.0 - t;
            let f = |a: f64, b: f64, d: f64| a * u * u + b * 2.0 * u * t + d * t * t;
            self.push(f(p.0, c.0, q.0), f(p.1, c.1, q.1));
        }
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let p = self.at;
        let [a, b, q] = [(x1, y1), (x2, y2), (x, y)].map(|(x, y)| (f64::from(x), f64::from(y)));
        for i in 1..=self.steps {
            let t = f64::from(i) / f64::from(self.steps);
            let u = 1.0 - t;
            let f = |w: f64, x: f64, y: f64, z: f64| {
                w * u * u * u + x * 3.0 * u * u * t + y * 3.0 * u * t * t + z * t * t * t
            };
            self.push(f(p.0, a.0, b.0, q.0), f(p.1, a.1, b.1, q.1));
        }
    }
    fn close(&mut self) {}
}

/// The outline of a text and, when its font is not here, a warning.
pub fn outline(t: &Text) -> (CrossSection, Option<String>) {
    let (data, index, replaced) = font(&t.font);
    let warning = replaced.then(|| format!("the font “{}” is not installed; Liberation Sans is used", t.font));
    let Some(face) = Face::from_slice(&data, index) else {
        return (CrossSection::default(), Some(format!("the font “{}” cannot be read", t.font)));
    };
    let mut buffer = UnicodeBuffer::new();
    buffer.push_str(&t.text);
    match t.direction.as_str() {
        "rtl" => buffer.set_direction(Direction::RightToLeft),
        "ttb" => buffer.set_direction(Direction::TopToBottom),
        "btt" => buffer.set_direction(Direction::BottomToTop),
        "ltr" => buffer.set_direction(Direction::LeftToRight),
        _ => {}
    }
    if let Ok(l) = t.language.parse() {
        buffer.set_language(l);
    }
    buffer.guess_segment_properties();
    let upright = matches!(buffer.direction(), Direction::TopToBottom | Direction::BottomToTop);
    let shaped = rustybuzz::shape(&face, &[], buffer);

    let unit = EM / f64::from(face.units_per_em());
    let step = unit * TIGHTER;
    let (mut width, mut ascend, mut descend) = (0.0f64, 0.0f64, 0.0f64);
    let glyphs = || shaped.glyph_infos().iter().zip(shaped.glyph_positions());
    for (g, p) in glyphs() {
        let b = face.glyph_bounding_box(GlyphId(g.glyph_id as u16));
        let b = b.unwrap_or(ttf_parser::Rect { x_min: 0, y_min: 0, x_max: 0, y_max: 0 });
        if upright {
            width = width.max(f64::from(b.x_max - b.x_min) * step);
            ascend += f64::from(p.y_advance) * step * t.spacing;
        } else {
            width += f64::from(p.x_advance) * step * t.spacing;
            ascend = ascend.max(f64::from(b.y_max) * step);
            descend = descend.max(-f64::from(b.y_min) * step);
        }
    }
    let x0 = match t.halign.as_str() {
        "right" => -width,
        "center" => -width / 2.0,
        _ => 0.0,
    };
    let y0 = match t.valign.as_str() {
        "top" => -ascend,
        "center" => (descend - ascend) / 2.0,
        "bottom" => descend,
        _ => 0.0,
    };
    let steps = (t.frag.count(t.size) / 8 + 1).max(2) as u32;
    let mut pen = Pen { out: Vec::new(), at: (0.0, 0.0), origin: (0.0, 0.0), scale: unit * t.size, steps };
    let (mut x, mut y) = (0.0, 0.0);
    for (g, p) in glyphs() {
        pen.origin = (
            t.size * (x0 + x + f64::from(p.x_offset) * step),
            t.size * (y0 + y + f64::from(p.y_offset) * step),
        );
        face.outline_glyph(GlyphId(g.glyph_id as u16), &mut pen);
        x += f64::from(p.x_advance) * step * t.spacing;
        y += f64::from(p.y_advance) * step * t.spacing;
    }
    let mut polys = pen.out;
    polys.retain(|p| p.len() > 2);
    // TrueType draws outer outlines clockwise; the filling wants the other way.
    if polys.iter().map(|p| super::tess::area(p)).sum::<f64>() < 0.0 {
        polys.iter_mut().for_each(|p| p.reverse());
    }
    (CrossSection::new(polys), warning)
}
