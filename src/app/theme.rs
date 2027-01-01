//! The dark and the light look.

use std::sync::Arc;

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle, vec2};

pub struct Palette {
    pub back: Color32,
    pub panel: Color32,
    pub raised: Color32,
    pub hover: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub warning: Color32,
    pub error: Color32,
    pub plain: Color32,
    pub edge: Color32,
    pub grid: Color32,
    /// For surfaces and the sliders that move them.
    pub mark: Color32,
    pub code: Code,
}

/// Colours of the script's text, on `back` in the dark look and on `panel`
/// in the light one.
#[derive(Clone, Copy)]
pub struct Code {
    pub back: Color32,
    pub text: Color32,
    pub keyword: Color32,
    pub builtin: Color32,
    pub number: Color32,
    pub string: Color32,
    pub special: Color32,
    pub comment: Color32,
}

const fn c(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const DARK: Palette = Palette {
    back: c(0x14171C),
    panel: c(0x1B1F26),
    raised: c(0x242A33),
    hover: c(0x2E3641),
    border: c(0x323A46),
    text: c(0xE6EAF0),
    muted: c(0x9AA5B4),
    accent: c(0x2DD4BF),
    on_accent: c(0x06201C),
    warning: c(0xF5B14C),
    error: c(0xFF7A7A),
    plain: c(0xA9B7C9),
    edge: c(0x11151A),
    grid: c(0x4A5564),
    mark: c(0xFF9D2E),
    code: Code {
        back: c(0x14171C),
        text: c(0xE6EAF0),
        keyword: c(0xC4A5FF),
        builtin: c(0x6CB8FF),
        number: c(0xF5B14C),
        string: c(0x9BD88A),
        special: c(0xFF9BB3),
        comment: c(0x8593A5),
    },
};

pub const LIGHT: Palette = Palette {
    back: c(0xF4F6F8),
    panel: c(0xFFFFFF),
    raised: c(0xEEF1F5),
    hover: c(0xE0E6ED),
    border: c(0xCBD3DD),
    text: c(0x1B2230),
    muted: c(0x566273),
    accent: c(0x0B7A6E),
    on_accent: c(0xFFFFFF),
    warning: c(0x8F5600),
    error: c(0xB42323),
    plain: c(0xB4C3D6),
    edge: c(0x2B3442),
    grid: c(0x9AA8B8),
    mark: c(0xF07800),
    code: Code {
        back: c(0xFFFFFF),
        text: c(0x1B2230),
        keyword: c(0x6D3FC9),
        builtin: c(0x1762A8),
        number: c(0x8F5600),
        string: c(0x2C6E22),
        special: c(0xA82B56),
        comment: c(0x5F6B7A),
    },
};

pub fn palette(dark: bool) -> &'static Palette {
    if dark { &DARK } else { &LIGHT }
}

/// The palette in use.
pub fn of(ui: &egui::Ui) -> &'static Palette {
    palette(ui.visuals().dark_mode)
}

pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

pub fn set_up(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut add = |family: FontFamily, files: [(&str, &'static [u8]); 2]| {
        // The library's own fonts stay behind these, for other scripts.
        let base = if family == FontFamily::Monospace { FontFamily::Monospace } else { FontFamily::Proportional };
        let rest: Vec<String> = fonts
            .families
            .get(&base)
            .into_iter()
            .flatten()
            .filter(|n| !n.starts_with("Inter"))
            .cloned()
            .collect();
        for (name, data) in files {
            fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(data)));
        }
        let list = files.iter().map(|(n, _)| (*n).to_owned()).chain(rest).collect();
        fonts.families.insert(family, list);
    };
    macro_rules! font {
        ($n:literal) => {
            ($n, include_bytes!(concat!("../../assets/fonts/", $n, ".ttf")).as_slice())
        };
    }
    add(FontFamily::Proportional, [font!("Inter-Regular"), font!("Inter-Regular-Ext")]);
    add(bold(), [font!("Inter-SemiBold"), font!("Inter-SemiBold-Ext")]);
    add(FontFamily::Monospace, [font!("JetBrainsMono-Regular"), font!("JetBrainsMono-Regular-Ext")]);
    ctx.set_fonts(fonts);
    ctx.style_mut_of(egui::Theme::Dark, |s| style(s, &DARK, true));
    ctx.style_mut_of(egui::Theme::Light, |s| style(s, &LIGHT, false));
}

fn style(s: &mut egui::Style, p: &Palette, dark: bool) {
    s.text_styles = [
        (TextStyle::Small, FontId::proportional(11.5)),
        (TextStyle::Body, FontId::proportional(13.5)),
        (TextStyle::Button, FontId::proportional(13.5)),
        (TextStyle::Heading, FontId::new(17.0, bold())),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    s.spacing.item_spacing = vec2(8.0, 6.0);
    s.spacing.button_padding = vec2(10.0, 5.0);
    s.spacing.interact_size = vec2(32.0, 26.0);
    s.spacing.menu_margin = 6.into();
    s.spacing.window_margin = 16.into();
    s.spacing.icon_width = 17.0;
    s.spacing.combo_height = 320.0;
    s.spacing.scroll.bar_width = 8.0;
    s.interaction.selectable_labels = false;

    let v = &mut s.visuals;
    *v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.panel_fill = p.panel;
    v.window_fill = p.panel;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.extreme_bg_color = p.raised;
    v.text_edit_bg_color = Some(p.raised);
    v.faint_bg_color = p.raised;
    v.weak_text_color = Some(p.muted);
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warning;
    v.error_fg_color = p.error;
    v.selection.bg_fill = p.accent.gamma_multiply(if dark { 0.35 } else { 0.25 });
    v.selection.stroke = Stroke::new(1.0, p.text);
    let w = &mut v.widgets;
    for (state, fill, line, text) in [
        (&mut w.noninteractive, p.panel, p.border, p.text),
        (&mut w.inactive, p.raised, p.border, p.text),
        (&mut w.hovered, p.hover, p.muted, p.text),
        (&mut w.active, p.hover, p.accent, p.text),
        (&mut w.open, p.hover, p.border, p.text),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, line);
        state.fg_stroke = Stroke::new(1.0, text);
        state.corner_radius = CornerRadius::same(6);
        state.expansion = 0.0;
    }
}

/// The button for the main thing to do.
pub fn main_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    let p = of(ui);
    let text = egui::RichText::new(text).color(p.on_accent).family(bold());
    ui.add_enabled(enabled, egui::Button::new(text).fill(p.accent).stroke(Stroke::NONE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Color32, b: Color32) -> f64 {
        let light = |c: Color32| {
            let [r, g, b] = [c.r(), c.g(), c.b()].map(|v| {
                let v = f64::from(v) / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn everything_is_readable() {
        for p in [&DARK, &LIGHT] {
            for t in [p.text, p.muted, p.accent, p.warning, p.error] {
                for b in [p.back, p.panel, p.raised] {
                    assert!(contrast(t, b) >= 4.5, "{t:?} on {b:?}: {}", contrast(t, b));
                }
            }
            assert!(contrast(p.text, p.hover) >= 4.5 && contrast(p.on_accent, p.accent) >= 4.5);
            let c = &p.code;
            for t in [c.text, c.keyword, c.builtin, c.number, c.string, c.special, c.comment] {
                assert!(contrast(t, c.back) >= 4.5, "{t:?}");
            }
        }
    }
}
