//! The 3D view: mouse, picture and the small things on top of it.

use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, pos2, vec2};
use glam::{Vec2, Vec3};

use super::camera::{Camera, View};
use super::render::{Renderer, Scene, rgba};
use super::settings::Settings;
use super::theme;
use crate::geom::skin::Skin;

const MOVE: f32 = 0.25;

pub struct Viewport {
    pub camera: Camera,
    /// A move to another view that is under way.
    moving: Option<(Camera, Camera, Instant)>,
    /// Shows all of the next model.
    pub fit_next: bool,
    pub bounds: Option<(Vec3, Vec3)>,
    size: Vec2,
    /// The surface under the pointer, with what it was found for.
    picked: Option<(Camera, Vec2, usize, Option<u32>)>,
}

/// What the pointer does in the view.
#[derive(Default)]
pub struct Pointer {
    pub at: Option<egui::Pos2>,
    pub surface: Option<u32>,
    pub clicked: bool,
}

fn v2(v: egui::Vec2) -> Vec2 {
    Vec2::new(v.x, v.y)
}

impl Default for Viewport {
    fn default() -> Self {
        Viewport { camera: Camera::default(), moving: None, fit_next: true, bounds: None, size: Vec2::ZERO, picked: None }
    }
}

impl Viewport {
    pub fn set_bounds(&mut self, b: Option<([f64; 3], [f64; 3])>) {
        self.bounds = b.map(|(lo, hi)| (Vec3::from(lo.map(|v| v as f32)), Vec3::from(hi.map(|v| v as f32))));
        if self.fit_next && self.bounds.is_some() && self.size.y > 0.0 {
            self.fit_next = false;
            self.camera.fit(self.bounds.unwrap_or_default(), self.size);
        }
    }

    fn go(&mut self, to: Camera) {
        self.moving = Some((self.camera, to, Instant::now()));
    }

    pub fn fit(&mut self) {
        let mut to = self.camera;
        to.fit(self.bounds.unwrap_or((Vec3::splat(-20.0), Vec3::splat(20.0))), self.size.max(Vec2::ONE));
        self.go(to);
    }

    pub fn look(&mut self, v: View) {
        let mut to = self.camera;
        to.look(v);
        if self.bounds.is_some() {
            to.fit(self.bounds.unwrap_or_default(), self.size.max(Vec2::ONE));
        }
        self.go(to);
    }

    /// `skin`: the surfaces to look for under the pointer.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        renderer: Option<&mut Renderer>,
        settings: &Settings,
        old: bool,
        skin: Option<&Arc<Skin>>,
    ) -> Pointer {
        let p = theme::of(ui);
        let rect = ui.available_rect_before_wrap();
        let r = ui.allocate_rect(rect, Sense::click_and_drag());
        self.size = v2(rect.size()).max(Vec2::ONE);
        self.camera.orthographic = settings.orthographic;
        self.mouse(ui, &r, rect);
        if let Some((from, to, since)) = &self.moving {
            let t = since.elapsed().as_secs_f32() / MOVE;
            self.camera = Camera::between(from, to, t.min(1.0));
            self.camera.orthographic = settings.orthographic;
            if t >= 1.0 {
                self.moving = None;
            }
            ui.ctx().request_repaint();
        }
        let camera = &self.camera;
        // As far as the model and the grid go.
        let spacing = 10f32.powf((camera.distance / 25.0).log10().floor()).max(1e-3);
        let reach = camera.distance * 2.5;
        let around = self.bounds.map_or(0.0, |(lo, hi)| {
            (lo - camera.target).length().max((hi - camera.target).length()).max((hi - lo).length())
        });
        let axes = camera.axes();
        let middle = |v: f32| (v / spacing / 10.0).round() * spacing * 10.0;
        let scene = Scene {
            matrix: camera.matrix(self.size, around.max(reach) * 1.1),
            axes,
            lift: camera.distance * 0.0008,
            background: rgba(p.back),
            plain: rgba(p.plain),
            edge: rgba(p.edge.gamma_multiply(0.8)),
            grid: rgba(p.grid),
            ground: [middle(camera.target.x), middle(camera.target.y), spacing, reach],
            show_edges: settings.show_edges,
            show_grid: settings.show_grid,
        };
        let pixels = ui.ctx().pixels_per_point();
        let size = [rect.width(), rect.height()].map(|v| (v * pixels).round() as u32);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0, p.back);
        if let Some(id) = renderer.and_then(|r| r.draw(size, &scene)) {
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            // The last model that worked is shown fainter.
            let tint = if old { Color32::WHITE.gamma_multiply(0.45) } else { Color32::WHITE };
            painter.image(id, rect, uv, tint);
        } else {
            painter.text(rect.center(), Align2::CENTER_CENTER, "No 3D graphics on this computer", FontId::proportional(14.0), p.muted);
        }
        // The directions, bottom left.
        let origin = rect.left_bottom() + vec2(38.0, -38.0);
        let mut arrows: Vec<(f32, egui::Vec2, Color32, &str)> = [
            (Vec3::X, Color32::from_rgb(222, 82, 82), "x"),
            (Vec3::Y, Color32::from_rgb(92, 168, 78), "y"),
            (Vec3::Z, Color32::from_rgb(82, 138, 230), "z"),
        ]
        .into_iter()
        .map(|(a, c, n)| (a.dot(axes[2]), vec2(a.dot(axes[0]), -a.dot(axes[1])) * 24.0, c, n))
        .collect();
        arrows.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, to, color, name) in arrows {
            painter.line_segment([origin, origin + to], Stroke::new(2.0, color));
            if to.length() > 6.0 {
                painter.text(origin + to * 1.35, Align2::CENTER_CENTER, name, FontId::proportional(12.0), color);
            }
        }
        self.buttons(ui, rect);
        let at = r.hover_pos().filter(|_| r.contains_pointer() && !ui.input(|i| i.pointer.any_down()));
        let surface = at.zip(skin).and_then(|(at, skin)| self.pick(skin, v2(at - rect.center())));
        Pointer { at, surface, clicked: r.clicked() }
    }

    fn pick(&mut self, skin: &Arc<Skin>, at: Vec2) -> Option<u32> {
        let this = Arc::as_ptr(skin) as usize;
        if let Some((camera, was, of, found)) = &self.picked
            && (camera, *was, *of) == (&self.camera, at, this)
        {
            return *found;
        }
        let (from, along) = self.camera.ray(at, self.size);
        let found = skin.pick(from.as_dvec3().to_array(), along.as_dvec3().to_array());
        self.picked = Some((self.camera, at, this, found));
        found
    }

    fn mouse(&mut self, ui: &egui::Ui, r: &egui::Response, rect: Rect) {
        let by = v2(r.drag_delta());
        let shift = ui.input(|i| i.modifiers.shift);
        if by != Vec2::ZERO {
            self.moving = None;
            if r.dragged_by(egui::PointerButton::Primary) && !shift {
                self.camera.orbit(by);
            } else {
                self.camera.pan(by, self.size);
            }
        }
        if r.double_clicked() {
            self.fit();
        }
        if r.contains_pointer() {
            let (scroll, pinch, at) =
                ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta(), i.pointer.latest_pos().unwrap_or(rect.center())));
            let factor = (scroll * 0.0028).exp() * pinch;
            if factor != 1.0 {
                self.moving = None;
                self.camera.zoom(factor, v2(at - rect.center()), self.size);
            }
        }
    }

    fn buttons(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let area = Rect::from_min_max(rect.right_top() + vec2(-300.0, 10.0), rect.right_top() + vec2(-10.0, 44.0));
        let mut ui = ui.new_child(
            egui::UiBuilder::new().max_rect(area).layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        ui.spacing_mut().item_spacing.x = 4.0;
        for (name, view, tip) in [
            ("Right", Some(View::Right), "Along the x axis (4)"),
            ("Front", Some(View::Front), "Along the y axis (3)"),
            ("Top", Some(View::Top), "From above (2)"),
            ("Iso", Some(View::Iso), "At an angle (1)"),
            ("Fit", None, "Show all of the model (F)"),
        ] {
            if ui.button(name).on_hover_text(tip).clicked() {
                match view {
                    Some(v) => self.look(v),
                    None => self.fit(),
                }
            }
        }
    }
}
