//! The window.

mod camera;
mod dialogs;
mod document;
mod editor;
mod highlight;
mod jobs;
mod render;
mod settings;
mod sidebar;
mod theme;
mod viewport;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Key, KeyboardShortcut, Layout, Modifiers, RichText, vec2};

use crate::geom::Model;
use crate::geom::drawing::Drawing;
use crate::geom::skin::Skin;
use crate::links::Key as Link;
use crate::params::Place;
use crate::params::presets::Presets;
use crate::preview::{DRAFT_ABOVE, Outcome, Request, Schedule, Worker};
use crate::scad::{ErrorKind, Level, Message, ScadError};
use camera::View;
use dialogs::Dialog;
use document::{By, Document};
use highlight::{Highlight, Moves};
use jobs::{Job, Script};
use render::Renderer;
use settings::Settings;
use sidebar::{Act, Sidebar};
use viewport::Viewport;

const SAMPLE: &str = include_str!("sample.scad");

/// What is asked for in a frame and done at its end.
enum Action {
    New,
    Open,
    OpenPath(PathBuf),
    Save,
    SaveAs,
    ExportMitcad,
    ExportStep,
    ExportFusion,
    ExportStl,
    Undo,
    Redo,
    Quit,
    GoTo(u32),
    Settings,
    About,
    WithOpenscad,
}

/// What follows once unsaved changes are dealt with.
#[derive(Clone)]
enum Next {
    New,
    Open,
    OpenPath(PathBuf),
    Quit,
}

pub struct App {
    doc: Document,
    settings: Settings,
    settings_file: Option<PathBuf>,
    settings_saved: (Settings, Instant),
    worker: Worker,
    schedule: Schedule,
    /// A slider is being moved.
    dragging: bool,
    /// The parameter it belongs to.
    dragged: Option<Link>,
    sent: Option<(u64, bool)>,
    /// How long the last evaluation in full quality took.
    last_full: Duration,
    waiting: bool,
    model: Option<Model>,
    took: Duration,
    error: Option<ScadError>,
    messages: Vec<Message>,
    viewport: Viewport,
    renderer: Option<Renderer>,
    sidebar: Sidebar,
    highlight: Highlight,
    /// The surface under the pointer.
    pointed: Option<u32>,
    dialog: Dialog,
    openscad: Option<Job<Result<(Model, Drawing), String>>>,
    presets: PresetFile,
    go_to: Option<u32>,
    /// A short word on what was done, for the status bar.
    note: Option<(String, Instant)>,
    title: String,
    looked: Instant,
    may_close: bool,
}

/// OpenSCAD's file of parameter sets, beside the script.
#[derive(Default)]
struct PresetFile {
    path: Option<PathBuf>,
    sets: Presets,
    /// There is a file of that name that holds something else.
    foreign: bool,
    chosen: Option<String>,
}

impl PresetFile {
    fn beside(script: Option<&Path>) -> Self {
        let Some(path) = script.map(|p| p.with_extension("json")) else { return Self::default() };
        let (sets, foreign) = match std::fs::read_to_string(&path) {
            Ok(t) => Presets::read(&t).map_or((Presets::default(), true), |s| (s, false)),
            Err(e) => (Presets::default(), e.kind() != std::io::ErrorKind::NotFound),
        };
        PresetFile { path: Some(path), sets, foreign, chosen: None }
    }

    fn write(&self) -> Result<(), String> {
        let path = self.path.as_ref().ok_or("Save the script first; presets are kept beside it.")?;
        if self.foreign {
            return Err(format!("{} is there already and holds something else.", path.display()));
        }
        std::fs::write(path, self.sets.write()).map_err(|e| format!("{} cannot be written: {e}", path.display()))
    }
}

/// Opens the window; `file` is shown in it.
pub fn run(file: Option<PathBuf>) -> eframe::Result {
    let settings_file = Settings::file();
    let settings = Settings::load(settings_file.as_deref());
    let size = settings.window.unwrap_or([1280.0, 800.0]);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Open Slider CAD")
        .with_inner_size(size)
        .with_min_inner_size([760.0, 480.0])
        .with_drag_and_drop(true);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icon/icon.png")) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, renderer: eframe::Renderer::Wgpu, centered: true, ..Default::default() };
    eframe::run_native(
        "Open Slider CAD",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, settings, settings_file, file)))),
    )
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, settings: Settings, file: Option<PathBuf>, open: Option<PathBuf>) -> Self {
        let ctx = cc.egui_ctx.clone();
        theme::set_up(&ctx);
        ctx.set_zoom_factor(settings.zoom);
        set_theme(&ctx, settings.dark);
        let wake = ctx.clone();
        let mut app = App {
            doc: Document::new(SAMPLE),
            settings_saved: (settings.clone(), Instant::now()),
            schedule: Schedule::with_delay(settings.delay),
            settings,
            settings_file: file,
            worker: Worker::new(move || wake.request_repaint()),
            dragging: false,
            dragged: None,
            sent: None,
            last_full: Duration::ZERO,
            waiting: false,
            model: None,
            took: Duration::ZERO,
            error: None,
            messages: Vec::new(),
            viewport: Viewport::default(),
            renderer: cc.wgpu_render_state.as_ref().map(Renderer::new),
            sidebar: Sidebar::default(),
            highlight: Highlight::default(),
            pointed: None,
            dialog: Dialog::None,
            openscad: None,
            presets: PresetFile::default(),
            go_to: None,
            note: None,
            title: String::new(),
            looked: Instant::now(),
            may_close: false,
        };
        match open {
            Some(p) => app.open(&p),
            None => app.evaluate_now(),
        }
        app
    }

    fn script(&self) -> Script {
        Script {
            text: self.doc.text().to_owned(),
            path: self.doc.path_or_name(),
            libraries: self.settings.libraries.clone(),
        }
    }

    fn say(&mut self, text: impl Into<String>) {
        self.note = Some((text.into(), Instant::now()));
    }

    // ---- the preview ----

    fn evaluate_now(&mut self) {
        self.schedule.changed(Instant::now());
        self.schedule.flush();
    }

    /// The text changed.
    fn changed(&mut self) {
        self.presets.chosen = None;
        self.schedule.changed(Instant::now());
    }

    fn done(&mut self) {
        self.doc.end_step();
        self.dragging = false;
        // What was only drafted is shown in full now.
        if self.schedule.wait(Instant::now()).is_some() || self.sent.is_some_and(|(_, draft)| draft) {
            self.evaluate_now();
        }
    }

    fn drive(&mut self, ctx: &egui::Context) {
        if self.dragging && !ctx.input(|i| i.pointer.any_down()) {
            self.done();
        }
        let now = Instant::now();
        if self.schedule.take(now) {
            // The result of a calculation that was running is out of date.
            self.openscad = None;
            let draft = self.dragging && self.last_full > DRAFT_ABOVE;
            let s = self.script();
            let id = self.worker.send(Request { text: s.text, path: s.path, libraries: s.libraries, draft });
            self.sent = Some((id, draft));
            self.waiting = true;
            self.highlight.stop();
        } else if let Some(wait) = self.schedule.wait(now) {
            ctx.request_repaint_after(wait);
        }
        if let Some(o) = self.worker.poll() {
            self.take(o);
        }
        // The surfaces belong to the script as it is only when all is quiet.
        let quiet = !self.waiting && !self.dragging && self.error.is_none() && self.doc.broken.is_none();
        if self.settings.highlight && quiet && self.schedule.wait(now).is_none() {
            let s = Script {
                text: self.doc.text().to_owned(),
                path: self.doc.path_or_name(),
                libraries: self.settings.libraries.clone(),
            };
            self.highlight.work(ctx, || s);
        }
        if let Some(r) = self.openscad.as_ref().and_then(Job::poll) {
            self.openscad = None;
            match r {
                Ok((model, drawing)) => {
                    self.error = None;
                    self.show_model(model, &drawing, None, true);
                    self.say("Calculated by OpenSCAD");
                }
                Err(e) => self.dialog = Dialog::Error(e),
            }
        }
    }

    fn take(&mut self, o: Outcome) {
        self.waiting = false;
        self.took = o.took;
        if !o.draft {
            self.last_full = o.took;
        }
        match o.model {
            Ok(m) => {
                self.error = None;
                self.messages = o.messages;
                self.show_model(m, &o.drawing, Some(o.skin), !o.draft);
            }
            Err(e) => {
                self.messages = o.messages;
                self.error = Some(e);
            }
        }
    }

    fn show_model(&mut self, m: Model, d: &Drawing, skin: Option<Arc<Skin>>, whole: bool) {
        self.highlight.show(skin, whole);
        self.pointed = None;
        if self.renderer.as_mut().is_some_and(|r| !r.load(d)) {
            self.messages.push(Message {
                level: Level::Warning,
                text: "the model is too large to be drawn whole".into(),
                line: 0,
                file: None,
            });
        }
        self.viewport.set_bounds(m.bounds);
        self.model = Some(m);
    }

    // ---- files ----

    fn start(&mut self, doc: Document) {
        self.presets = PresetFile::beside(doc.path.as_deref());
        self.doc = doc;
        self.model = None;
        self.highlight = Highlight::default();
        self.error = None;
        self.messages.clear();
        self.last_full = Duration::ZERO;
        self.viewport.bounds = None;
        self.viewport.fit_next = true;
        if let Some(r) = &mut self.renderer {
            r.load(&Drawing::default());
        }
        self.evaluate_now();
    }

    fn open(&mut self, path: &Path) {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        match Document::open(&path) {
            Ok(d) => {
                self.settings.opened(&path);
                self.start(d);
            }
            Err(e) => {
                self.settings.recent.retain(|p| *p != path);
                self.dialog = Dialog::Error(format!("{} cannot be opened: {e}", path.display()));
                self.evaluate_now();
            }
        }
    }

    /// Whether it was saved.
    fn save(&mut self, frame: &eframe::Frame, ask: bool) -> bool {
        let path = match &self.doc.path {
            Some(p) if !ask => p.clone(),
            _ => match self.ask_save(frame, "OpenSCAD script", "scad") {
                Some(p) => p,
                None => return false,
            },
        };
        let moved = self.doc.path.as_ref() != Some(&path);
        match self.doc.save(&path) {
            Ok(()) => {
                self.settings.opened(&path);
                if moved {
                    self.presets = PresetFile::beside(Some(&path));
                    self.evaluate_now();
                }
                self.say(format!("Saved {}", self.doc.name()));
                true
            }
            Err(e) => {
                self.dialog = Dialog::Error(format!("{} cannot be written: {e}", path.display()));
                false
            }
        }
    }

    fn ask_save(&self, frame: &eframe::Frame, what: &str, ending: &str) -> Option<PathBuf> {
        let stem = self.doc.path.as_deref().and_then(Path::file_stem).map_or("Untitled".into(), |s| s.to_string_lossy().into_owned());
        let mut d = rfd::FileDialog::new()
            .set_parent(frame)
            .add_filter(what, &[ending])
            .set_file_name(format!("{stem}.{ending}"));
        if let Some(folder) = self.doc.path.as_deref().and_then(Path::parent) {
            d = d.set_directory(folder);
        }
        let path = d.save_file()?;
        Some(if path.extension().is_none() { path.with_extension(ending) } else { path })
    }

    fn next(&mut self, next: Next, ctx: &egui::Context, frame: &eframe::Frame) {
        match next {
            Next::New => self.start(Document::new("")),
            Next::Open => {
                let mut d = rfd::FileDialog::new().set_parent(frame).add_filter("OpenSCAD script", &["scad"]);
                if let Some(folder) = self.settings.recent.first().and_then(|p| p.parent()).filter(|p| p.is_dir()) {
                    d = d.set_directory(folder);
                }
                if let Some(p) = d.pick_file() {
                    self.open(&p);
                }
            }
            Next::OpenPath(p) => self.open(&p),
            Next::Quit => {
                self.may_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Goes on at once, or asks about unsaved changes first.
    fn leave(&mut self, next: Next, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.doc.unsaved() {
            self.dialog = Dialog::Unsaved(next);
        } else {
            self.next(next, ctx, frame);
        }
    }

    fn act(&mut self, a: Action, ctx: &egui::Context, frame: &eframe::Frame) {
        match a {
            Action::New => self.leave(Next::New, ctx, frame),
            Action::Open => self.leave(Next::Open, ctx, frame),
            Action::OpenPath(p) => self.leave(Next::OpenPath(p), ctx, frame),
            Action::Quit => self.leave(Next::Quit, ctx, frame),
            Action::Save => drop(self.save(frame, false)),
            Action::SaveAs => drop(self.save(frame, true)),
            Action::Undo => {
                if self.doc.undo() {
                    self.changed();
                }
            }
            Action::Redo => {
                if self.doc.redo() {
                    self.changed();
                }
            }
            Action::GoTo(line) => {
                self.settings.show_code = true;
                self.go_to = Some(line);
            }
            Action::ExportMitcad => {
                self.dialog = Dialog::mitcad(ctx, self.script(), crate::export::mitcad::Mode::Hybrid);
            }
            Action::ExportStep => self.dialog = Dialog::step(ctx, self.script(), true),
            Action::ExportFusion => self.dialog = Dialog::fusion(ctx, self.script()),
            Action::ExportStl => {
                let s = self.script();
                self.dialog = Dialog::Stl(Job::start(ctx, move |c| jobs::stl_bytes(&s, c)));
            }
            Action::Settings => self.dialog = Dialog::Settings,
            Action::About => self.dialog = Dialog::About,
            Action::WithOpenscad => {
                if let Some(program) = self.settings.openscad.clone() {
                    let s = self.script();
                    self.openscad = Some(Job::start(ctx, move |c| jobs::openscad(&program, &s, &c)));
                }
            }
        }
    }

    // ---- the window ----

    fn keys(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if self.dialog.is_open() {
            return;
        }
        const COMMAND: Modifiers = Modifiers::COMMAND;
        let both = Modifiers::COMMAND | Modifiers::SHIFT;
        let hit = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)));
        // The longer ones first: a shortcut also takes those with more keys.
        if hit(both, Key::S) {
            actions.push(Action::SaveAs);
        }
        for (k, a) in [(Key::S, Action::Save), (Key::O, Action::Open), (Key::N, Action::New), (Key::E, Action::ExportMitcad)] {
            if hit(COMMAND, k) {
                actions.push(a);
            }
        }
        // Text boxes other than the code have an undo of their own.
        let focus = ctx.memory(|m| m.focused());
        if focus.is_none_or(|f| f == editor::id()) || !ctx.text_edit_focused() {
            if hit(both, Key::Z) || hit(COMMAND, Key::Y) {
                actions.push(Action::Redo);
            }
            if hit(COMMAND, Key::Z) {
                actions.push(Action::Undo);
            }
        }
        if !ctx.text_edit_focused() {
            let none = Modifiers::NONE;
            if hit(none, Key::H) {
                self.settings.highlight = !self.settings.highlight;
            }
            if hit(none, Key::F) {
                self.viewport.fit();
            }
            for (k, v) in [(Key::Num1, View::Iso), (Key::Num2, View::Top), (Key::Num3, View::Front), (Key::Num4, View::Right)] {
                if hit(none, k) {
                    self.viewport.look(v);
                }
            }
        }
    }

    fn menus(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let p = theme::of(ui);
        let ready = self.doc.broken.is_none();
        egui::MenuBar::new().ui(ui, |ui| {
            let item = |ui: &mut egui::Ui, name: &str, keys: &str, on: bool| {
                ui.add_enabled(on, egui::Button::new(name).shortcut_text(keys)).clicked()
            };
            ui.menu_button("File", |ui| {
                ui.set_min_width(230.0);
                if item(ui, "New", "Ctrl+N", true) {
                    actions.push(Action::New);
                }
                if item(ui, "Open…", "Ctrl+O", true) {
                    actions.push(Action::Open);
                }
                ui.add_enabled_ui(!self.settings.recent.is_empty(), |ui| {
                    ui.menu_button("Open recent", |ui| {
                        for f in &self.settings.recent {
                            let name = f.file_name().unwrap_or_default().to_string_lossy();
                            if ui.button(name).on_hover_text(f.display().to_string()).clicked() {
                                actions.push(Action::OpenPath(f.clone()));
                            }
                        }
                    });
                });
                ui.separator();
                if item(ui, "Save", "Ctrl+S", true) {
                    actions.push(Action::Save);
                }
                if item(ui, "Save as…", "Ctrl+Shift+S", true) {
                    actions.push(Action::SaveAs);
                }
                ui.separator();
                ui.menu_button("Export", |ui| {
                    ui.set_min_width(230.0);
                    if item(ui, "Export as .mitcad…", "Ctrl+E", ready) {
                        actions.push(Action::ExportMitcad);
                    }
                    if item(ui, "Export as STEP…", "", ready) {
                        actions.push(Action::ExportStep);
                    }
                    if item(ui, "Export for Fusion (.f3d)…", "", ready) {
                        actions.push(Action::ExportFusion);
                    }
                    if item(ui, "Export as STL…", "", ready) {
                        actions.push(Action::ExportStl);
                    }
                });
                ui.separator();
                if item(ui, "Exit", "", true) {
                    actions.push(Action::Quit);
                }
            });
            ui.menu_button("Edit", |ui| {
                ui.set_min_width(200.0);
                if item(ui, "Undo", "Ctrl+Z", self.doc.can_undo()) {
                    actions.push(Action::Undo);
                }
                if item(ui, "Redo", "Ctrl+Y", self.doc.can_redo()) {
                    actions.push(Action::Redo);
                }
                ui.separator();
                if item(ui, "Reset all parameters", "", ready) && self.doc.reset_all() {
                    self.changed();
                }
                ui.separator();
                if item(ui, "Settings…", "", true) {
                    actions.push(Action::Settings);
                }
            });
            ui.menu_button("View", |ui| {
                ui.set_min_width(200.0);
                let s = &mut self.settings;
                ui.checkbox(&mut s.show_code, "Code");
                ui.checkbox(&mut s.show_console, "Messages");
                ui.checkbox(&mut s.show_hidden, "Hidden parameters");
                ui.separator();
                ui.checkbox(&mut s.show_grid, "Grid");
                ui.checkbox(&mut s.show_edges, "Edges");
                ui.checkbox(&mut s.orthographic, "Without perspective");
                ui.checkbox(&mut s.highlight, "Link sliders and surfaces (H)");
                ui.separator();
                if item(ui, "Fit", "F", true) {
                    self.viewport.fit();
                }
                for (name, key, v) in [("Iso", "1", View::Iso), ("Top", "2", View::Top), ("Front", "3", View::Front), ("Right", "4", View::Right)] {
                    if item(ui, name, key, true) {
                        self.viewport.look(v);
                    }
                }
            });
            ui.menu_button("Help", |ui| {
                if ui.button("About Open Slider CAD").clicked() {
                    actions.push(Action::About);
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().button_padding = vec2(12.0, 5.0);
                let (name, tip) = if self.settings.dark { ("Light", "Change to the light look") } else { ("Dark", "Change to the dark look") };
                if ui.button(name).on_hover_text(tip).clicked() {
                    self.settings.dark = !self.settings.dark;
                    set_theme(ui.ctx(), self.settings.dark);
                    self.highlight.forget();
                }
                if ui.selectable_label(self.settings.show_code, "Code").on_hover_text("Show or hide the script").clicked() {
                    self.settings.show_code = !self.settings.show_code;
                }
                let tip = "Point at a slider to see what it moves,\nor at a surface to see its sliders (H)";
                if ui.selectable_label(self.settings.highlight, "Highlight").on_hover_text(tip).clicked() {
                    self.settings.highlight = !self.settings.highlight;
                }
                if theme::main_button(ui, "Export .mitcad", ready).clicked() {
                    actions.push(Action::ExportMitcad);
                }
                let mark = if self.doc.unsaved() { " •" } else { "" };
                let hover = self.doc.path.as_ref().map_or("Not saved yet".into(), |p| p.display().to_string());
                ui.with_layout(Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                    ui.add(egui::Label::new(RichText::new(self.doc.name() + mark).color(p.muted)).truncate()).on_hover_text(hover);
                });
            });
        });
    }

    fn parameters(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let p = theme::of(ui);
        self.preset_row(ui);
        ui.add(
            egui::TextEdit::singleline(&mut self.sidebar.filter)
                .hint_text("Find a parameter")
                .desired_width(f32::INFINITY),
        );
        if let Some(e) = &self.doc.broken {
            let text = format!("The script has a mistake in line {}. The sliders work again once it is fixed.", e.line);
            if ui.add(egui::Label::new(RichText::new(text).color(p.error)).wrap().sense(egui::Sense::click())).clicked() {
                actions.push(Action::GoTo(e.line));
            }
        }
        ui.separator();
        let mut acts = Vec::new();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // Room for the scroll bar.
            egui::Frame::new().inner_margin(egui::Margin { right: 6, ..Default::default() }).show(ui, |ui| {
                acts = self.sidebar.show(ui, &self.doc, self.settings.show_hidden);
            });
        });
        for a in acts {
            match a {
                Act::Set { name, value } => {
                    let key = self.doc.param(&name).map(|p| Link::of_change(&name, &p.value, &value));
                    if self.doc.set(&name, &value) {
                        self.highlight.touched = key.clone();
                        self.dragged = key;
                        self.dragging = ui.input(|i| i.pointer.any_down());
                        self.changed();
                    }
                }
                Act::Done => self.done(),
                Act::AskRange { name, range } => self.dialog = Dialog::Range { name, range },
                Act::GoTo(line) => actions.push(Action::GoTo(line)),
            }
        }
    }

    fn preset_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Parameters").heading());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let names: Vec<String> = self.presets.sets.names().into_iter().map(str::to_owned).collect();
                let title = self.presets.chosen.clone().unwrap_or_else(|| "Presets".into());
                let mut pick = None;
                ui.menu_button(egui::RichText::new(title), |ui| {
                    ui.set_min_width(180.0);
                    for n in &names {
                        if ui.selectable_label(self.presets.chosen.as_ref() == Some(n), n).clicked() {
                            pick = Some(n.clone());
                        }
                    }
                    if names.is_empty() {
                        ui.label(RichText::new("None saved yet").weak());
                    }
                    ui.separator();
                    if ui.button("Save as preset…").clicked() {
                        self.dialog = if self.doc.path.is_some() {
                            Dialog::Preset(self.presets.chosen.clone().unwrap_or_default())
                        } else {
                            Dialog::Error("Save the script first; presets are kept in a file beside it.".into())
                        };
                    }
                    if let Some(c) = self.presets.chosen.clone()
                        && ui.button(format!("Delete “{c}”")).clicked()
                    {
                        self.presets.sets.remove(&c);
                        self.presets.chosen = None;
                        if let Err(e) = self.presets.write() {
                            self.dialog = Dialog::Error(e);
                        }
                    }
                });
                if let Some(n) = pick {
                    let edits = self.presets.sets.apply(&n, &self.doc.params);
                    if self.doc.edit(&edits, By::Other) {
                        self.changed();
                        self.schedule.flush();
                    }
                    self.presets.chosen = Some(n);
                }
            });
        });
    }

    fn status(&mut self, ui: &mut egui::Ui) {
        let p = theme::of(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let busy = self.waiting || self.schedule.wait(Instant::now()).is_some() || self.openscad.is_some();
            if let Some(e) = &self.error {
                ui.label(RichText::new(if e.kind == ErrorKind::Unsupported { "Not supported" } else { "Mistake in the script" }).color(p.error));
            } else if busy && self.last_full > DRAFT_ABOVE || self.openscad.is_some() {
                ui.label(RichText::new("Calculating…").color(p.accent));
            } else {
                ui.label(RichText::new("Ready").color(p.muted));
            }
            if let Some(m) = &self.model {
                if let Some((lo, hi)) = m.bounds {
                    let n = |i: usize| crate::params::rewrite::number_text(((hi[i] - lo[i]) * 100.0).round() / 100.0, None);
                    ui.label(if m.flat { format!("{} × {} mm (2D)", n(0), n(1)) } else { format!("{} × {} × {} mm", n(0), n(1), n(2)) });
                } else {
                    ui.label(RichText::new("Nothing to show").color(p.muted));
                }
                ui.label(RichText::new(format!("{} triangles", thousands(m.triangles()))).color(p.muted));
                ui.label(RichText::new(format!("{} ms", self.took.as_millis())).color(p.muted));
            }
            if self.note.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(6)) {
                self.note = None;
            }
            if let Some((t, at)) = &self.note {
                ui.label(RichText::new(t).color(p.accent));
                ui.ctx().request_repaint_after(Duration::from_secs(6).saturating_sub(at.elapsed()));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let warnings = self.messages.iter().filter(|m| m.level != Level::Echo).count();
                let text = match (warnings, self.messages.len()) {
                    (0, 0) => RichText::new("No messages").color(p.muted),
                    (0, n) => RichText::new(format!("{n} message{}", if n == 1 { "" } else { "s" })).color(p.muted),
                    (w, _) => RichText::new(format!("{w} warning{}", if w == 1 { "" } else { "s" })).color(p.warning),
                };
                if ui.add(egui::Button::new(text).frame(false)).on_hover_text("Show or hide the messages").clicked() {
                    self.settings.show_console = !self.settings.show_console;
                }
            });
        });
    }

    fn console(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let p = theme::of(ui);
        egui::ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show_rows(
            ui,
            17.0,
            self.messages.len(),
            |ui, rows| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for m in &self.messages[rows] {
                    let color = match m.level {
                        Level::Echo => p.text,
                        Level::Warning => p.warning,
                        Level::Error => p.error,
                    };
                    let place = if m.line > 0 && m.level != Level::Echo { format!("Line {}: ", m.line) } else { String::new() };
                    let text = RichText::new(place + &m.text).monospace().size(12.0).color(color);
                    let r = ui.add(egui::Label::new(text).truncate().sense(egui::Sense::click()));
                    if m.line > 0 && m.file.is_none() && r.clicked() {
                        actions.push(Action::GoTo(m.line));
                    }
                }
            },
        );
    }

    /// The slider that is pointed at or being moved.
    fn active(&self) -> Option<&Link> {
        if self.dragging { self.dragged.as_ref() } else { self.sidebar.hovered.as_ref() }
    }

    /// Marks the surfaces that belong to the slider in use, or the one under
    /// the pointer.
    fn mark(&mut self, ui: &egui::Ui) {
        let on = self.settings.highlight && self.error.is_none();
        let surfaces = match (self.active(), self.pointed) {
            (Some(key), _) if on => match self.highlight.surfaces(key) {
                Moves::These(s) => s,
                _ => Vec::new(),
            },
            (None, Some(s)) if on => vec![s],
            _ => Vec::new(),
        };
        let Some(skin) = self.highlight.skin().cloned() else { return };
        if let (Some(surfaces), Some(r)) = (self.highlight.mark(surfaces), &mut self.renderer) {
            r.mark(&skin, surfaces, theme::of(ui).mark);
        }
    }

    /// Lights up the sliders of the surface under the pointer.
    fn point(&mut self, ui: &egui::Ui, view: egui::Rect, pointer: &viewport::Pointer) {
        // Hidden ones, such as $fn, would only be noise unless they are shown.
        let shown = |k: &Link| self.settings.show_hidden || self.doc.param(&k.name).is_some_and(|p| p.place != Place::Hidden);
        let mut lit: Vec<Link> =
            pointer.surface.map(|s| self.highlight.sliders(s)).unwrap_or_default().into_iter().filter(shown).collect();
        // As they come in the script.
        lit.sort_by_key(|k| (self.doc.params.iter().position(|p| p.name == k.name), k.part));
        let names: Vec<String> = lit
            .iter()
            .filter_map(|k| {
                let label = self.doc.param(&k.name)?.label();
                Some(k.part.map_or(label.clone(), |i| format!("{label} {}", ["x", "y", "z", "w"][i.min(3)])))
            })
            .collect();
        self.highlight.label(ui, view, pointer, &names);
        if pointer.clicked
            && let Some(k) = lit.first()
        {
            // A filter could hide it.
            self.sidebar.filter.clear();
            self.sidebar.reveal = Some(k.clone());
        }
        if self.settings.highlight
            && !self.dragging
            && let Some(key) = &self.sidebar.hovered
            && self.error.is_none()
            && self.highlight.skin().is_some()
            && let Some(q) = self.doc.param(&key.name)
        {
            self.highlight.nothing(ui, view, &q.label(), &self.highlight.surfaces(key));
        }
        // The sidebar and the picture are drawn before this.
        if (&lit, pointer.surface) != (&self.sidebar.lit, self.pointed) || self.sidebar.reveal.is_some() {
            self.sidebar.lit = lit;
            self.pointed = pointer.surface;
            ui.ctx().request_repaint();
        }
    }

    /// The mistake, on top of the last good model.
    fn banner(&self, ui: &mut egui::Ui, rect: egui::Rect, actions: &mut Vec<Action>) {
        let Some(e) = &self.error else { return };
        let p = theme::of(ui);
        let area = egui::Area::new(egui::Id::unique("banner")).fixed_pos(rect.left_top() + vec2(12.0, 12.0)).order(egui::Order::Middle);
        area.show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).stroke(egui::Stroke::new(1.0, p.error)).inner_margin(12).show(ui, |ui| {
                ui.set_max_width((rect.width() - 350.0).clamp(240.0, 480.0));
                ui.add(egui::Label::new(RichText::new(capital(&e.to_string())).color(p.text)).wrap());
                ui.horizontal(|ui| {
                    if e.line > 0 && e.file.is_none() && ui.button("Show in code").clicked() {
                        actions.push(Action::GoTo(e.line));
                    }
                    if e.kind == ErrorKind::Unsupported {
                        if self.settings.openscad.is_none() {
                            if ui.button("Use OpenSCAD for this…").clicked() {
                                actions.push(Action::Settings);
                            }
                        } else if self.openscad.is_some() {
                            ui.spinner();
                            ui.label("OpenSCAD is calculating");
                        } else if ui.button("Calculate with OpenSCAD").clicked() {
                            actions.push(Action::WithOpenscad);
                        }
                    }
                });
            });
        });
    }

    fn look_at_disk(&mut self, ctx: &egui::Context) {
        const EVERY: Duration = Duration::from_secs(2);
        if self.doc.path.is_none() || self.dialog.is_open() {
            return;
        }
        if self.looked.elapsed() < EVERY {
            ctx.request_repaint_after(EVERY - self.looked.elapsed());
            return;
        }
        self.looked = Instant::now();
        if self.doc.changed_on_disk() {
            if self.doc.unsaved() {
                self.dialog = Dialog::Reload;
            } else {
                self.reload();
            }
        }
        ctx.request_repaint_after(EVERY);
    }

    fn reload(&mut self) {
        match self.doc.reload() {
            Ok(()) => {
                self.say("Reloaded, because the file changed");
                self.changed();
            }
            Err(e) => self.dialog = Dialog::Error(format!("{} cannot be read again: {e}", self.doc.name())),
        }
    }

    fn keep_settings(&mut self, now: bool) {
        let (saved, at) = &self.settings_saved;
        if self.settings == *saved || !now && at.elapsed() < Duration::from_secs(1) {
            return;
        }
        if let Some(Err(_)) = self.settings_file.as_ref().map(|f| self.settings.save(f)) {
            self.settings_file = None;
            self.say("Settings cannot be kept: this folder is read-only");
        }
        self.settings_saved = (self.settings.clone(), Instant::now());
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let mut actions = Vec::new();
        self.drive(&ctx);
        self.look_at_disk(&ctx);
        self.keys(&ctx, &mut actions);
        if let Some(f) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned())) {
            actions.push(Action::OpenPath(f));
        }
        self.settings.zoom = ctx.zoom_factor();
        if let Some(r) = ctx.input(|i| i.viewport().inner_rect.filter(|_| i.viewport().maximized != Some(true))) {
            // In the units of a window without zoom.
            self.settings.window = Some([r.width(), r.height()].map(|v| (v * self.settings.zoom).round()));
        }

        let p = theme::of(ui);
        let bar = |v: i8| egui::Frame::new().fill(p.panel).inner_margin(egui::Margin::symmetric(12, v));
        egui::Panel::top("menu").frame(bar(7)).show(ui, |ui| self.menus(ui, &mut actions));
        egui::Panel::bottom("status").frame(bar(4)).show(ui, |ui| self.status(ui));
        let side = egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 16, right: 12, top: 12, bottom: 0 });
        egui::Panel::left("parameters").frame(side).default_size(330.0).size_range(250.0..=600.0).show(ui, |ui| {
            self.parameters(ui, &mut actions);
        });
        if self.settings.show_code {
            let frame = egui::Frame::new().fill(p.code.back);
            egui::Panel::right("code pane").frame(frame).default_size(440.0).size_range(240.0..=1200.0).show(ui, |ui| {
                let mark = self.doc.broken.as_ref().or(self.error.as_ref()).filter(|e| e.file.is_none()).map(|e| e.line);
                let go_to = self.go_to.take();
                if let Some(t) = editor::show(ui, self.doc.text(), mark, go_to)
                    && self.doc.replace(t, By::Typing)
                {
                    self.changed();
                }
            });
        }
        if self.settings.show_console {
            egui::Panel::bottom("messages").frame(bar(8)).resizable(true).default_size(130.0).size_range(60.0..=500.0).show(
                ui,
                |ui| self.console(ui, &mut actions),
            );
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.back)).show(ui, |ui| {
            let rect = ui.available_rect_before_wrap();
            self.mark(ui);
            let skin = self.highlight.skin().filter(|_| self.settings.highlight && self.error.is_none());
            let pointer =
                self.viewport.show(ui, self.renderer.as_mut(), &self.settings, self.error.is_some(), skin);
            self.point(ui, rect, &pointer);
            self.banner(ui, rect, &mut actions);
        });
        self.show_dialog(&ctx, frame);
        for a in actions {
            self.act(a, &ctx, frame);
        }

        if ctx.input(|i| i.viewport().close_requested()) && self.doc.unsaved() && !self.may_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialog = Dialog::Unsaved(Next::Quit);
        }
        let title = format!("{}{} - Open Slider CAD", if self.doc.unsaved() { "*" } else { "" }, self.doc.name());
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        self.keep_settings(false);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.keep_settings(true);
    }
}

fn set_theme(ctx: &egui::Context, dark: bool) {
    ctx.set_theme(if dark { egui::Theme::Dark } else { egui::Theme::Light });
    // The title bar goes along.
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(if dark { egui::SystemTheme::Dark } else { egui::SystemTheme::Light }));
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
