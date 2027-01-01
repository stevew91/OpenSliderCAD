//! What appears on top of the window.

use eframe::egui::{self, Align, Layout, RichText};

use super::jobs::{self, Job, Script};
use super::{App, Next, theme};
use crate::export::mitcad::{Export, MANY_FACES, Mode, Report};
use crate::export::{fusion, step};
use crate::params::range::Range;
use crate::scad::{ErrorKind, ScadError};

const THIRD_PARTY: &str = include_str!("../../assets/THIRD-PARTY.txt");

#[derive(Default)]
#[allow(clippy::large_enum_variant)] // there is only one
pub(super) enum Dialog {
    #[default]
    None,
    Mitcad {
        script: Script,
        mode: Mode,
        job: Option<Job<Result<Export, ScadError>>>,
        made: Option<Result<Export, ScadError>>,
    },
    Step {
        script: Script,
        round: bool,
        job: Option<Job<Result<step::Export, ScadError>>>,
        made: Option<Result<step::Export, ScadError>>,
    },
    Fusion {
        job: Option<Job<Result<fusion::Export, ScadError>>>,
        made: Option<Result<fusion::Export, ScadError>>,
    },
    /// The folder of a written Fusion script.
    FusionDone(std::path::PathBuf),
    Stl(Job<Result<Vec<u8>, ScadError>>),
    Range {
        name: String,
        range: Range,
    },
    Preset(String),
    Unsaved(Next),
    Reload,
    Settings,
    About,
    Error(String),
}

impl Dialog {
    pub fn is_open(&self) -> bool {
        !matches!(self, Dialog::None)
    }

    pub fn mitcad(ctx: &egui::Context, script: Script, mode: Mode) -> Self {
        let s = script.clone();
        let job = Some(Job::start(ctx, move |c| jobs::mitcad(&s, mode, c)));
        Dialog::Mitcad { script, mode, job, made: None }
    }

    pub fn step(ctx: &egui::Context, script: Script, round: bool) -> Self {
        let s = script.clone();
        let job = Some(Job::start(ctx, move |c| jobs::step(&s, round, c)));
        Dialog::Step { script, round, job, made: None }
    }

    pub fn fusion(ctx: &egui::Context, script: Script) -> Self {
        Dialog::Fusion { job: Some(Job::start(ctx, move |c| jobs::fusion(&script, c))), made: None }
    }
}

fn title(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).heading());
    ui.add_space(6.0);
}

/// Buttons at the lower right, the main one last.
fn buttons<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.add_space(12.0);
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), Layout::right_to_left(Align::Center), add).inner
}

impl App {
    pub(super) fn show_dialog(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let dialog = std::mem::take(&mut self.dialog);
        if !dialog.is_open() {
            return;
        }
        let width = if matches!(dialog, Dialog::Mitcad { .. } | Dialog::Step { .. } | Dialog::Fusion { .. } | Dialog::FusionDone(_) | Dialog::Settings | Dialog::About) { 520.0 } else { 400.0 };
        let shown = egui::Modal::new(egui::Id::unique("dialog")).frame(egui::Frame::window(&ctx.global_style()).inner_margin(20)).show(ctx, |ui| {
            ui.set_width(width);
            self.dialog_content(ui, dialog, frame)
        });
        let close = shown.should_close();
        // A dialog may have opened another one meanwhile.
        if !self.dialog.is_open() && !close {
            self.dialog = shown.inner;
        }
    }

    /// Returns the dialog as it goes on, or none when it is done.
    fn dialog_content(&mut self, ui: &mut egui::Ui, dialog: Dialog, frame: &eframe::Frame) -> Dialog {
        let p = theme::of(ui);
        let ctx = ui.ctx().clone();
        match dialog {
            Dialog::None => Dialog::None,
            Dialog::Error(text) => {
                title(ui, "That did not work");
                ui.add(egui::Label::new(&text).wrap().selectable(true));
                if buttons(ui, |ui| theme::main_button(ui, "OK", true).clicked()) { Dialog::None } else { Dialog::Error(text) }
            }
            Dialog::Unsaved(next) => {
                title(ui, "Save your changes?");
                ui.label(format!("{} has changes that are not saved.", self.doc.name()));
                enum Pick {
                    Save,
                    Drop,
                    Stay,
                }
                let pick = buttons(ui, |ui| {
                    [
                        (theme::main_button(ui, "Save", true).clicked(), Pick::Save),
                        (ui.button("Don't save").clicked(), Pick::Drop),
                        (ui.button("Cancel").clicked(), Pick::Stay),
                    ]
                    .into_iter()
                    .find_map(|(hit, p)| hit.then_some(p))
                });
                match pick {
                    None => return Dialog::Unsaved(next),
                    Some(Pick::Save) if self.save(frame, false) => self.next(next, &ctx, frame),
                    Some(Pick::Drop) => self.next(next, &ctx, frame),
                    Some(_) => {}
                }
                Dialog::None
            }
            Dialog::Reload => {
                title(ui, "The file has changed");
                ui.label(format!("Another program changed {}, and you have unsaved changes here.", self.doc.name()));
                match buttons(ui, |ui| {
                    if theme::main_button(ui, "Keep mine", true).clicked() {
                        return Some(false);
                    }
                    ui.button("Load the file").on_hover_text("Undo brings yours back").clicked().then_some(true)
                }) {
                    Some(true) => {
                        self.reload();
                        Dialog::None
                    }
                    Some(false) => {
                        self.doc.written = self.doc.path.as_deref().and_then(super::document::modified);
                        Dialog::None
                    }
                    None => Dialog::Reload,
                }
            }
            Dialog::Range { name, mut range } => {
                title(ui, &format!("Range of {name}"));
                egui::Grid::new("range").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                    for (label, v) in [("Lowest", &mut range.min), ("Highest", &mut range.max), ("Step", &mut range.step)] {
                        ui.label(label);
                        ui.add_sized([120.0, 24.0], egui::DragValue::new(v)
                            .speed(0.1)
                            .custom_formatter(|v, _| crate::params::rewrite::number_text(v, None)));
                        ui.end_row();
                    }
                });
                let good = range.max > range.min && range.step > 0.0 && range.step <= range.max - range.min;
                ui.add_space(4.0);
                let text = if good { "This is written into the script as a comment." } else { "The highest must be above the lowest, and the step above zero." };
                ui.label(RichText::new(text).small().color(if good { p.muted } else { p.error }));
                match buttons(ui, |ui| {
                    if theme::main_button(ui, "Set range", good).clicked() {
                        return Some(true);
                    }
                    ui.button("Cancel").clicked().then_some(false)
                }) {
                    Some(set) => {
                        if set && self.doc.set_range(&name, &range) {
                            self.changed();
                        }
                        Dialog::None
                    }
                    None => Dialog::Range { name, range },
                }
            }
            Dialog::Preset(mut name) => {
                title(ui, "Save the present values");
                let r = ui.add(egui::TextEdit::singleline(&mut name).hint_text("Name").desired_width(f32::INFINITY));
                if !ui.memory(|m| m.focused().is_some()) {
                    r.request_focus();
                }
                let good = !name.trim().is_empty();
                let enter = good && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                match buttons(ui, |ui| {
                    if theme::main_button(ui, "Save", good).clicked() || enter {
                        return Some(true);
                    }
                    ui.button("Cancel").clicked().then_some(false)
                }) {
                    Some(true) => {
                        let name = name.trim().to_owned();
                        self.presets.sets.save(&name, &self.doc.params);
                        match self.presets.write() {
                            Ok(()) => {
                                self.presets.chosen = Some(name);
                                Dialog::None
                            }
                            Err(e) => Dialog::Error(e),
                        }
                    }
                    Some(false) => Dialog::None,
                    None => Dialog::Preset(name),
                }
            }
            Dialog::Stl(job) => match job.poll() {
                Some(Ok(bytes)) => {
                    if let Some(path) = self.ask_save(frame, "STL", "stl") {
                        return self.write(&path, &bytes);
                    }
                    Dialog::None
                }
                Some(Err(e)) => Dialog::Error(format!("There is no STL file to write: {e}")),
                None => {
                    title(ui, "Export as STL");
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Calculating the solid…");
                    });
                    if buttons(ui, |ui| ui.button("Cancel").clicked()) { Dialog::None } else { Dialog::Stl(job) }
                }
            },
            Dialog::Mitcad { script, mode, mut job, mut made } => {
                if let Some(r) = job.as_ref().and_then(Job::poll) {
                    (job, made) = (None, Some(r));
                }
                title(ui, "Export as .mitcad");
                let mut want = mode;
                ui.radio_value(&mut want, Mode::Hybrid, "Parameters stay live where MitCad can follow them (hybrid)");
                ui.radio_value(&mut want, Mode::Faceted, "One fixed solid that matches the preview exactly");
                if want != mode {
                    return Dialog::mitcad(&ctx, script, want);
                }
                ui.separator();
                match &made {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Working out the features…");
                        });
                    }
                    Some(Err(e)) if e.kind == ErrorKind::Cancelled => {}
                    Some(Err(e)) => {
                        ui.add(egui::Label::new(RichText::new(e.to_string()).color(p.error)).wrap());
                    }
                    Some(Ok(x)) => {
                        egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            report(ui, &x.report, mode, "MitCad");
                        });
                    }
                }
                let ready = matches!(made, Some(Ok(_)));
                match buttons(ui, |ui| {
                    if theme::main_button(ui, "Save…", ready).clicked() {
                        return Some(true);
                    }
                    ui.button("Cancel").clicked().then_some(false)
                }) {
                    Some(true) => {
                        if let (Some(Ok(x)), Some(path)) = (&made, self.ask_save(frame, "MitCad design", "mitcad")) {
                            return self.write(&path, x.json.as_bytes());
                        }
                        Dialog::Mitcad { script, mode, job, made }
                    }
                    Some(false) => Dialog::None,
                    None => Dialog::Mitcad { script, mode, job, made },
                }
            }
            Dialog::Step { script, round, mut job, mut made } => {
                if let Some(r) = job.as_ref().and_then(Job::poll) {
                    (job, made) = (None, Some(r));
                }
                title(ui, "Export as STEP");
                ui.label("For Fusion, SolidWorks, FreeCAD and most other CAD programs.");
                ui.add(egui::Label::new(RichText::new("A STEP file holds the finished shape, without parameters.").small().color(p.muted)).wrap());
                ui.add_space(4.0);
                let mut want = round;
                ui.checkbox(&mut want, "True cylinders and cones");
                ui.add(egui::Label::new(RichText::new("For round holes and posts of 24 or more pieces. Off: exactly as in the preview.").small().color(p.muted)).wrap());
                if want != round {
                    return Dialog::step(&ctx, script, want);
                }
                ui.separator();
                match &made {
                    None => working(ui),
                    Some(Err(e)) => failed(ui, e),
                    Some(Ok(x)) => {
                        let r = &x.report;
                        let s = |n: usize| if n == 1 { "" } else { "s" };
                        ui.label(format!("{} solid{}, {} face{}, {} of them round", r.solids, s(r.solids), r.faces, s(r.faces), r.round));
                        if r.faces > MANY_FACES {
                            ui.add(egui::Label::new(RichText::new("That is a lot of faces: CAD programs will be slow with this file. A smaller $fn helps.").color(p.warning)).wrap());
                        }
                        if r.touching {
                            ui.add(egui::Label::new(RichText::new("Parts meet along a mere edge, which some programs refuse. Let them overlap a little.").color(p.warning)).wrap());
                        }
                    }
                }
                match save_or_cancel(ui, matches!(made, Some(Ok(_)))) {
                    Some(true) => {
                        if let (Some(Ok(x)), Some(path)) = (&made, self.ask_save(frame, "STEP", "step")) {
                            return self.write(&path, x.text.as_bytes());
                        }
                        Dialog::Step { script, round, job, made }
                    }
                    Some(false) => Dialog::None,
                    None => Dialog::Step { script, round, job, made },
                }
            }
            Dialog::Fusion { mut job, mut made } => {
                if let Some(r) = job.as_ref().and_then(Job::poll) {
                    (job, made) = (None, Some(r));
                }
                title(ui, "Export for Fusion (.f3d)");
                ui.add(egui::Label::new("Only Fusion itself can write .f3d files. This makes a small script that you run once in Fusion: it builds the design with its parameters and saves the .f3d file.").wrap());
                ui.separator();
                match &made {
                    None => working(ui),
                    Some(Err(e)) => failed(ui, e),
                    Some(Ok(x)) => {
                        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            report(ui, &x.report, Mode::Hybrid, "Fusion");
                        });
                    }
                }
                match save_or_cancel(ui, matches!(made, Some(Ok(_)))) {
                    Some(true) => {
                        let mut d = rfd::FileDialog::new().set_parent(frame).set_title("Where to put the script's folder");
                        if let Some(f) = self.doc.path.as_deref().and_then(std::path::Path::parent) {
                            d = d.set_directory(f);
                        }
                        if let (Some(Ok(x)), Some(folder)) = (&made, d.pick_folder()) {
                            return match fusion::save(x, &folder, &fusion::name(&self.doc.name())) {
                                Ok(path) => Dialog::FusionDone(path.parent().map_or(folder, Into::into)),
                                Err(e) => Dialog::Error(format!("The script cannot be written: {e}")),
                            };
                        }
                        Dialog::Fusion { job, made }
                    }
                    Some(false) => Dialog::None,
                    None => Dialog::Fusion { job, made },
                }
            }
            Dialog::FusionDone(folder) => {
                title(ui, "Now run it in Fusion");
                for (i, t) in [
                    "In Fusion, open Utilities > Add-Ins > Scripts and Add-Ins.",
                    "Press +, choose “Script or add-in from device”, and pick the folder below.",
                    "Select the script in the list and press Run.",
                ]
                .iter()
                .enumerate()
                {
                    ui.add(egui::Label::new(format!("{}.  {t}", i + 1)).wrap());
                }
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(folder.display().to_string()).monospace()).wrap().selectable(true));
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new("The .f3d file appears in that folder. The parameters are in Fusion under Modify > Change Parameters.").color(p.muted)).wrap());
                let (done, copy) = buttons(ui, |ui| (theme::main_button(ui, "Close", true).clicked(), ui.button("Copy path").clicked()));
                if copy {
                    ctx.copy_text(folder.display().to_string());
                }
                if done { Dialog::None } else { Dialog::FusionDone(folder) }
            }
            Dialog::Settings => {
                self.settings_content(ui);
                if buttons(ui, |ui| theme::main_button(ui, "Close", true).clicked()) { Dialog::None } else { Dialog::Settings }
            }
            Dialog::About => {
                title(ui, "Open Slider CAD");
                ui.label(format!("Version {}. Sliders for OpenSCAD scripts, with export to MitCad.", env!("CARGO_PKG_VERSION")));
                ui.add_space(4.0);
                ui.label(RichText::new("It works offline and sends nothing anywhere. OpenSCAD and MitCad are projects of their own; this program is not part of either.").color(p.muted));
                ui.add_space(8.0);
                ui.collapsing("Libraries and fonts in this program", |ui| {
                    egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(THIRD_PARTY).small().monospace()).selectable(true));
                    });
                });
                if buttons(ui, |ui| theme::main_button(ui, "Close", true).clicked()) { Dialog::None } else { Dialog::About }
            }
        }
    }

    fn write(&mut self, path: &std::path::Path, bytes: &[u8]) -> Dialog {
        match std::fs::write(path, bytes) {
            Ok(()) => {
                self.say(format!("Exported {}", path.file_name().unwrap_or_default().to_string_lossy()));
                Dialog::None
            }
            Err(e) => Dialog::Error(format!("{} cannot be written: {e}", path.display())),
        }
    }

    fn settings_content(&mut self, ui: &mut egui::Ui) {
        let p = theme::of(ui);
        let small = |t: &str| RichText::new(t).small().color(p.muted);
        title(ui, "Settings");
        ui.horizontal(|ui| {
            ui.label("Wait before the model follows a slider");
            if ui.add(egui::Slider::new(&mut self.settings.delay, 150..=250).suffix(" ms")).changed() {
                self.schedule = crate::preview::Schedule::with_delay(self.settings.delay);
            }
        });
        ui.separator();
        ui.label("Library folders");
        ui.label(small("Searched by use <…> and include <…> after the script's own folder."));
        let mut gone = None;
        for (i, f) in self.settings.libraries.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.small_button("Remove").clicked() {
                    gone = Some(i);
                }
                ui.add(egui::Label::new(f.display().to_string()).truncate());
            });
        }
        let mut changed = gone.map(|i| self.settings.libraries.remove(i)).is_some();
        if ui.button("Add a folder…").clicked()
            && let Some(f) = rfd::FileDialog::new().pick_folder()
            && !self.settings.libraries.contains(&f)
        {
            self.settings.libraries.push(f);
            changed = true;
        }
        if changed {
            self.evaluate_now();
        }
        ui.separator();
        ui.label("OpenSCAD on this computer (optional)");
        ui.label(small("Offered only for scripts this program cannot do, such as DXF import. Nothing else needs it."));
        ui.horizontal(|ui| {
            if ui.button("Choose openscad.exe…").clicked()
                && let Some(f) = rfd::FileDialog::new().add_filter("Program", &["exe"]).pick_file()
            {
                self.settings.openscad = Some(f);
            }
            if self.settings.openscad.is_some() && ui.button("Remove").clicked() {
                self.settings.openscad = None;
            }
        });
        if let Some(f) = &self.settings.openscad {
            ui.add(egui::Label::new(small(&f.display().to_string())).truncate());
        }
        ui.separator();
        let place = self.settings_file.as_ref().map_or("Settings are not kept: this folder is read-only.".into(), |f| format!("Kept in {}", f.display()));
        ui.add(egui::Label::new(small(&place)).truncate());
    }
}

fn working(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label("Working out the shape…");
    });
}

fn failed(ui: &mut egui::Ui, e: &ScadError) {
    let color = theme::of(ui).error;
    ui.add(egui::Label::new(RichText::new(e.to_string()).color(color)).wrap());
}

fn save_or_cancel(ui: &mut egui::Ui, ready: bool) -> Option<bool> {
    buttons(ui, |ui| {
        if theme::main_button(ui, "Save…", ready).clicked() {
            return Some(true);
        }
        ui.button("Cancel").clicked().then_some(false)
    })
}

fn report(ui: &mut egui::Ui, r: &Report, mode: Mode, program: &str) {
    let p = theme::of(ui);
    let list = |ui: &mut egui::Ui, title: &str, names: &[String], text: &str| {
        if !names.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new(title).family(theme::bold()));
            ui.add(egui::Label::new(names.join(", ")).wrap());
            if !text.is_empty() {
                ui.add(egui::Label::new(RichText::new(text).small().color(p.muted)).wrap());
            }
        }
    };
    if mode == Mode::Hybrid {
        let s = |n: usize| if n == 1 { "" } else { "s" };
        ui.label(format!(
            "{} shape{} with live dimensions, {} fixed solid{}",
            r.live,
            s(r.live),
            r.fixed.len(),
            s(r.fixed.len())
        ));
        list(ui, &format!("Change the whole model in {program}"), &r.driving, "");
        list(ui, "Change only part of it", &r.partly, "These also shape something that is fixed in the file.");
        list(ui, "For reference only", &r.reference, &format!("Changing these in {program} does nothing."));
        if !r.fixed.is_empty() {
            ui.add_space(4.0);
            ui.label(RichText::new("Fixed solids").family(theme::bold()));
            for f in &r.fixed {
                ui.add(egui::Label::new(format!("Line {}: {}", f.line, f.why)).wrap());
            }
        }
        if r.live > 0 {
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(format!("Round shapes become true curves in {program}, so they can differ a little from the preview.")).small().color(p.muted)).wrap());
        }
    } else {
        ui.label(format!("One solid with {} flat faces. The parameters are listed but change nothing.", r.faces));
    }
    if r.faces > MANY_FACES {
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(format!("{} faces are a lot: {program} will be slow with this file. A smaller $fn helps.", r.faces)).color(p.warning)).wrap());
    }
    for n in &r.notes {
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(n).color(p.warning)).wrap());
    }
}
