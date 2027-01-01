//! The parameters, each with the control that fits it.

use eframe::egui::{self, Align, Color32, CursorIcon, Layout, Rect, Response, RichText, Sense, pos2, vec2};

use super::document::Document;
use super::theme;
use crate::links::Key;
use crate::params::range::{Range, decimals_of};
use crate::params::rewrite::{number_text, snap};
use crate::params::{Control, GLOBAL_GROUP, ParamValue, Parameter, Place, RangeSource};

/// What the user did in the sidebar.
pub enum Act {
    Set { name: String, value: ParamValue },
    /// A slider was let go, or a value was finished in one go.
    Done,
    AskRange { name: String, range: Range },
    GoTo(u32),
}

#[derive(Default)]
pub struct Sidebar {
    pub filter: String,
    /// The parameter under the pointer.
    pub hovered: Option<Key>,
    /// Those that move the surface under the pointer.
    pub lit: Vec<Key>,
    /// One to bring into view, once.
    pub reveal: Option<Key>,
}

/// How the sliders and the surfaces belong together, for drawing a row.
struct Link<'a> {
    lit: &'a [Key],
    reveal: Option<&'a Key>,
    hovered: Option<Key>,
}

impl Link<'_> {
    /// Draws a row with a mark behind it when it is lit, and notes whether
    /// the pointer is on it.
    fn row<R>(&mut self, ui: &mut egui::Ui, key: &Key, add: impl FnOnce(&mut egui::Ui, &mut Self) -> R) -> R {
        let behind = ui.painter().add(egui::Shape::Noop);
        let r = ui.scope(|ui| {
            ui.set_min_width(ui.available_width());
            add(ui, self)
        });
        let rect = r.response.rect;
        if ui.rect_contains_pointer(rect) && self.hovered.as_ref().is_none_or(|h| h.part.is_none()) {
            self.hovered = Some(key.clone());
        }
        if self.lit.contains(key) {
            let mark = theme::of(ui).mark;
            let area = rect.expand2(vec2(5.0, 2.0));
            let bar = Rect::from_min_max(area.left_top(), pos2(area.left() + 3.0, area.bottom()));
            let shapes = vec![
                egui::Shape::rect_filled(area, 4, mark.gamma_multiply(0.18)),
                egui::Shape::rect_filled(bar, 1, mark),
            ];
            ui.painter().set(behind, egui::Shape::Vec(shapes));
        }
        if self.reveal == Some(key) {
            ui.scroll_to_rect(rect.expand(24.0), None);
        }
        r.inner
    }
}

const AXES: [&str; 4] = ["x", "y", "z", "w"];
const BOX: f32 = 76.0;

impl Sidebar {
    pub fn show(&mut self, ui: &mut egui::Ui, doc: &Document, show_hidden: bool) -> Vec<Act> {
        let mut acts = Vec::new();
        let p = theme::of(ui);
        let filter = self.filter.trim().to_lowercase();
        let shown = |q: &&Parameter| {
            (show_hidden || q.place != Place::Hidden)
                && (filter.is_empty()
                    || [&q.name, &q.label(), q.description.as_ref().unwrap_or(&q.name)]
                        .iter()
                        .any(|t| t.to_lowercase().contains(&filter)))
        };
        let list: Vec<&Parameter> = doc.params.iter().filter(shown).collect();
        // Groups as they come in the script; the one for all comes first.
        let mut groups: Vec<&str> = Vec::new();
        for q in &list {
            if !groups.contains(&q.group.as_str()) {
                groups.push(&q.group);
            }
        }
        groups.sort_by_key(|g| {
            let more = list.iter().find(|q| q.group == **g).is_some_and(|q| q.place != Place::Normal);
            (more, *g != GLOBAL_GROUP)
        });
        if list.is_empty() {
            ui.add_space(12.0);
            ui.label(RichText::new(if doc.params.is_empty() {
                "This script has no parameters yet. A line such as\n\nwidth = 40; // [10:100]\n\nbecomes a slider."
            } else {
                "No parameter matches."
            }).color(p.muted));
        }
        let reveal = self.reveal.take();
        let mut link = Link { lit: &self.lit, reveal: reveal.as_ref(), hovered: None };
        ui.add_enabled_ui(doc.broken.is_none(), |ui| {
            for g in groups {
                let of_group: Vec<&&Parameter> = list.iter().filter(|q| q.group == g).collect();
                let open = of_group[0].place == Place::Normal || !filter.is_empty();
                let has = |k: &Key| of_group.iter().any(|q| q.name == k.name);
                let mut title = RichText::new(g).family(theme::bold());
                if link.lit.iter().any(has) {
                    // Seen even when the group is closed.
                    title = title.color(p.mark);
                }
                let show = link.reveal.filter(|k| has(k)).map(|_| true);
                let header = egui::CollapsingHeader::new(title).id_salt(("group", g)).default_open(open).open(show);
                header.show_unindented(ui, |ui| {
                    ui.add_space(2.0);
                    for q in of_group {
                        ui.push_id(&q.name, |ui| {
                            link.row(ui, &Key::new(&q.name, None), |ui, link| parameter(ui, doc, q, link, &mut acts))
                        });
                        ui.add_space(8.0);
                    }
                    ui.add_space(6.0);
                });
            }
        });
        self.hovered = link.hovered;
        acts
    }
}

fn parameter(ui: &mut egui::Ui, doc: &Document, q: &Parameter, link: &mut Link<'_>, acts: &mut Vec<Act>) {
    let p = theme::of(ui);
    ui.spacing_mut().item_spacing.y = 2.0;
    let set = |value: ParamValue| Act::Set { name: q.name.clone(), value };
    let was = doc.original(q);
    if let (Control::Checkbox, ParamValue::Bool(b)) = (&q.control, &q.value) {
        let mut on = *b;
        let r = ui.checkbox(&mut on, q.label());
        menu(&r, q, was, acts);
        if r.changed() {
            acts.extend([set(ParamValue::Bool(on)), Act::Done]);
        }
        describe(ui, q);
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.spacing_mut().interact_size.y = 18.0;
        let r = ui.add(egui::Label::new(q.label()).sense(Sense::click()).truncate());
        let r = r.on_hover_text(format!("{}, line {}\nDouble-click to reset", q.name, q.line));
        if r.double_clicked()
            && let Some(v) = was
        {
            acts.extend([set(v.clone()), Act::Done]);
        }
        menu(&r, q, was, acts);
        if let Some(u) = &q.unit {
            ui.label(RichText::new(u).small().color(p.muted));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(v) = was {
                let b = egui::Button::new(RichText::new("Reset").small().color(p.accent)).frame(false);
                if ui.add(b).on_hover_text(format!("Back to {}", crate::params::rewrite::value_text(v))).clicked() {
                    acts.extend([set(v.clone()), Act::Done]);
                }
            }
            if matches!(q.control, Control::Slider { source: RangeSource::Guessed, .. }) {
                ui.label(RichText::new("auto").small().color(p.muted.gamma_multiply(0.8)))
                    .on_hover_text("The script gives no range, so this one was worked out.\nRight-click the name to set one.");
            }
        });
    });
    match (&q.control, &q.value) {
        (Control::Slider { ranges, source }, ParamValue::Num(v)) => {
            if let Some(v) = number(ui, &q.label(), None, *v, &ranges[0], *source, acts) {
                acts.push(set(ParamValue::Num(v)));
            }
        }
        (Control::Slider { ranges, source }, ParamValue::Vector(all)) => {
            for (i, v) in all.iter().enumerate() {
                let Some(r) = ranges.get(i) else { break };
                ui.push_id(i, |ui| {
                    let key = Key::new(&q.name, Some(i));
                    let new = link.row(ui, &key, |ui, _| {
                        number(ui, &q.label(), Some(AXES[i.min(3)]), *v, r, *source, acts)
                    });
                    if let Some(v) = new {
                        let mut new = all.clone();
                        new[i] = v;
                        acts.push(set(ParamValue::Vector(new)));
                    }
                });
            }
        }
        (Control::Dropdown(choices), value) => {
            let now = choices.iter().find(|c| c.value == *value).map_or_else(|| plain(value), |c| c.label.clone());
            egui::ComboBox::from_id_salt("choice").width(ui.available_width()).selected_text(now).truncate().show_ui(
                ui,
                |ui| {
                    for c in choices {
                        if ui.selectable_label(c.value == *value, &c.label).clicked() && c.value != *value {
                            acts.extend([set(c.value.clone()), Act::Done]);
                        }
                    }
                },
            );
        }
        (Control::Text { max_len }, ParamValue::Str(s)) => {
            let mut t = s.clone();
            let edit = egui::TextEdit::singleline(&mut t)
                .desired_width(f32::INFINITY)
                .char_limit(max_len.unwrap_or(usize::MAX));
            let r = ui.add(edit);
            if r.changed() {
                acts.push(set(ParamValue::Str(t)));
            }
            if r.lost_focus() {
                acts.push(Act::Done);
            }
        }
        (_, value) => {
            // Lists of lists and the like are edited as code.
            let r = ui.add(egui::Label::new(RichText::new(plain(value)).monospace().color(p.muted)).truncate());
            if r.interact(Sense::click()).on_hover_text("Click to change it in the code").clicked() {
                acts.push(Act::GoTo(q.line));
            }
        }
    }
    describe(ui, q);
}

fn plain(v: &ParamValue) -> String {
    match v {
        ParamValue::Str(s) | ParamValue::Other(s) => s.clone(),
        v => crate::params::rewrite::value_text(v),
    }
}

fn describe(ui: &mut egui::Ui, q: &Parameter) {
    if let Some(d) = &q.description {
        ui.add(egui::Label::new(RichText::new(d).small().color(theme::of(ui).muted)).wrap());
    }
}

fn menu(r: &Response, q: &Parameter, was: Option<&ParamValue>, acts: &mut Vec<Act>) {
    r.context_menu(|ui| {
        if ui.add_enabled(was.is_some(), egui::Button::new("Reset")).clicked()
            && let Some(v) = was
        {
            acts.extend([Act::Set { name: q.name.clone(), value: v.clone() }, Act::Done]);
        }
        if let Control::Slider { ranges, .. } = &q.control
            && ui.button("Set range…").clicked()
        {
            acts.push(Act::AskRange { name: q.name.clone(), range: ranges[0] });
        }
        if ui.button("Show in code").clicked() {
            acts.push(Act::GoTo(q.line));
        }
    });
}

/// A slider with its number box. Returns the new value.
fn number(
    ui: &mut egui::Ui,
    name: &str,
    axis: Option<&str>,
    v: f64,
    range: &Range,
    source: RangeSource,
    acts: &mut Vec<Act>,
) -> Option<f64> {
    let p = theme::of(ui);
    let mut new = v;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        if let Some(a) = axis {
            ui.add_sized([10.0, 20.0], egui::Label::new(RichText::new(a).color(p.muted)));
        }
        let width = (ui.available_width() - BOX - 10.0).max(40.0);
        let label = axis.map_or(name.to_owned(), |a| format!("{name} {a}"));
        let r = slider(ui, &label, &mut new, range, width);
        if r.drag_stopped() || (r.changed() && !r.dragged()) {
            acts.push(Act::Done);
        }
        let digits = decimals_of(v).max(decimals_of(range.step)) as usize;
        let limits = if source == RangeSource::Annotated { range.min..=range.max } else { f64::MIN..=f64::MAX };
        let field = egui::DragValue::new(&mut new)
            .speed(range.step)
            .range(limits)
            .clamp_existing_to_range(false)
            .update_while_editing(false)
            .custom_formatter(move |v, _| number_text(crate::params::range::tidy(v), None))
            .max_decimals(digits.max(6));
        let r = ui.add_sized([BOX, 24.0], field);
        if r.drag_stopped() || r.lost_focus() {
            acts.push(Act::Done);
        }
        if r.dragged() {
            // Dragging the box moves in steps too; typing need not.
            new = (new / range.step).round() * range.step;
        }
    });
    let new = crate::params::range::tidy(new);
    (new != v && new.is_finite()).then_some(new)
}

fn slider(ui: &mut egui::Ui, label: &str, v: &mut f64, range: &Range, width: f32) -> Response {
    let p = theme::of(ui);
    let (rect, mut r) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click_and_drag());
    let knob = 7.0;
    let line = rect.shrink2(vec2(knob, 0.0)).x_range();
    let span = range.max - range.min;
    let old = *v;
    if let Some(at) = r.interact_pointer_pos().filter(|_| r.is_pointer_button_down_on()) {
        let t = f64::from(egui::remap_clamp(at.x, line, 0.0..=1.0));
        *v = snap(range.min + t * span, range);
        r.request_focus();
    }
    if r.has_focus() {
        let keep = egui::EventFilter { horizontal_arrows: true, ..Default::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(r.id, keep));
        let steps = ui.input(|i| {
            let big = if i.modifiers.shift { 10.0 } else { 1.0 };
            (i.num_presses(egui::Key::ArrowRight) as f64 - i.num_presses(egui::Key::ArrowLeft) as f64) * big
        });
        if steps != 0.0 {
            *v = snap(*v + steps * range.step, range);
        }
    }
    if *v != old {
        r.mark_changed();
    }
    let enabled = ui.is_enabled();
    r.widget_info(|| egui::WidgetInfo::slider(enabled, *v, label));
    if ui.is_rect_visible(rect) {
        let t = if span > 0.0 { ((*v - range.min) / span).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let x = egui::lerp(line, t);
        let y = rect.center().y;
        let paint = ui.painter();
        let rail = |from: f32, to: f32| Rect::from_min_max(pos2(from, y - 2.0), pos2(to, y + 2.0));
        paint.rect_filled(rail(line.min - 2.0, line.max + 2.0), 2, p.border);
        // From zero, where the range has both signs.
        let zero = if range.min < 0.0 && range.max > 0.0 { (-range.min / span) as f32 } else { 0.0 };
        let from = egui::lerp(line, zero);
        paint.rect_filled(rail(from.min(x) - if zero == 0.0 { 2.0 } else { 0.0 }, from.max(x)), 2, p.accent);
        let live = r.hovered() || r.dragged() || r.has_focus();
        if live {
            paint.circle_filled(pos2(x, y), knob + 4.0, p.accent.gamma_multiply(0.22));
        }
        paint.circle(pos2(x, y), knob, p.accent, egui::Stroke::new(2.0, p.panel));
        if live {
            paint.circle_filled(pos2(x, y), 2.0, if p.on_accent == Color32::WHITE { p.panel } else { p.on_accent });
        }
    }
    let r = r.on_hover_cursor(CursorIcon::PointingHand);
    r.on_hover_text_at_pointer(format!("{} to {}, step {}", number_text(range.min, None), number_text(range.max, None), number_text(range.step, None)))
}
