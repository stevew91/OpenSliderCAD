//! Sliders and surfaces that belong together, while the pointer is on one.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Align2, FontId, pos2, vec2};

use super::jobs::Script;
use super::theme;
use super::viewport::Pointer;
use crate::geom::CancelToken;
use crate::geom::skin::Skin;
use crate::links::{Key, find};

/// A search that is under way or done.
struct Search {
    results: Receiver<(Key, Option<Vec<u32>>)>,
    cancel: CancelToken,
    done: bool,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// What is known of a parameter.
pub enum Moves {
    These(Vec<u32>),
    Looking,
    Nothing,
    Unclear,
}

#[derive(Default)]
pub struct Highlight {
    /// The surfaces of the model that is shown.
    skin: Option<Arc<Skin>>,
    /// None: it could not be worked out.
    links: BTreeMap<Key, Option<Vec<u32>>>,
    search: Option<Search>,
    /// What the renderer marks now.
    marked: Vec<u32>,
    /// The parameter changed last, until its new model is there.
    pub touched: Option<Key>,
}

/// While a slider is dragged, larger models are not compared.
const QUICK: usize = 60_000;

impl Highlight {
    pub fn skin(&self) -> Option<&Arc<Skin>> {
        self.skin.as_ref()
    }

    /// A new model is shown. `whole`: not a draft.
    pub fn show(&mut self, skin: Option<Arc<Skin>>, whole: bool) {
        self.search = None;
        self.links.clear();
        self.marked.clear();
        // What moved just now belongs to the slider that was moved. Known at
        // once, so the highlight stays on while dragging.
        if let (Some(key), Some(old), Some(new)) = (self.touched.take(), &self.skin, &skin)
            && whole
            && new.triangles() + old.triangles() < QUICK
        {
            self.links.insert(key, Some(new.moved(std::slice::from_ref(old))));
        }
        self.skin = skin.filter(|_| whole);
    }

    /// The model on the screen is not that of the script any more.
    pub fn stop(&mut self) {
        self.search = None;
    }

    /// Starts looking, unless that is done already, and takes what is found.
    pub fn work(&mut self, ctx: &egui::Context, script: impl FnOnce() -> Script) {
        let Some(skin) = &self.skin else { return };
        if self.search.is_none() {
            let (send, results) = channel();
            let cancel = CancelToken::new();
            let (s, skin, token, ctx) = (script(), skin.clone(), cancel.clone(), ctx.clone());
            std::thread::spawn(move || {
                find(&s.text, &s.path, &s.libraries, &skin, &token, |k, v| {
                    let on = send.send((k, v)).is_ok();
                    ctx.request_repaint();
                    on
                });
                drop(send);
                ctx.request_repaint();
            });
            self.search = Some(Search { results, cancel, done: false });
        }
        if let Some(s) = &mut self.search {
            loop {
                match s.results.try_recv() {
                    Ok((k, v)) => drop(self.links.insert(k, v)),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        s.done = true;
                        break;
                    }
                }
            }
        }
    }

    fn done(&self) -> bool {
        self.search.as_ref().is_some_and(|s| s.done)
    }

    /// The surfaces a parameter moves.
    pub fn surfaces(&self, key: &Key) -> Moves {
        let mut all: Vec<u32> = Vec::new();
        let (mut known, mut unclear) = (false, false);
        for (_, v) in self.links.iter().filter(|(k, _)| k.within(key)) {
            match v {
                Some(v) => all.extend(v),
                None => unclear = true,
            }
            known = true;
        }
        all.sort_unstable();
        all.dedup();
        match (known, unclear) {
            _ if !all.is_empty() => Moves::These(all),
            (false, _) if !self.done() => Moves::Looking,
            (true, false) => Moves::Nothing,
            _ => Moves::Unclear,
        }
    }

    /// The parameters that move a surface.
    pub fn sliders(&self, surface: u32) -> Vec<Key> {
        self.links.iter().filter(|(_, v)| v.as_ref().is_some_and(|v| v.binary_search(&surface).is_ok())).map(|(k, _)| k.clone()).collect()
    }

    /// Whether other surfaces are to be marked than are now.
    pub fn mark(&mut self, surfaces: Vec<u32>) -> Option<&[u32]> {
        if surfaces == self.marked {
            return None;
        }
        self.marked = surfaces;
        Some(&self.marked)
    }

    /// For when the theme changes.
    pub fn forget(&mut self) {
        self.marked = vec![u32::MAX];
    }

    /// Names what moves the surface under the pointer. `known`: the
    /// sliders in the sidebar, by name.
    pub fn label(&self, ui: &egui::Ui, view: egui::Rect, pointer: &Pointer, names: &[String]) {
        let (Some(at), Some(_)) = (pointer.at, pointer.surface) else { return };
        let text = match names {
            [] if self.done() && self.links.values().all(Option::is_some) => "No slider moves this surface".to_owned(),
            [] if self.done() => "No slider was found for this surface".to_owned(),
            [] => "Looking for the slider…".to_owned(),
            n if n.len() > 5 => format!("{} and {} more", n[..5].join(", "), n.len() - 5),
            n => n.join(", "),
        };
        let place = at + vec2(16.0, 18.0);
        note(ui, view, place, Align2::LEFT_TOP, &text, !names.is_empty());
    }

    /// Says why no surface lights up for the slider under the pointer.
    pub fn nothing(&self, ui: &egui::Ui, view: egui::Rect, name: &str, moves: &Moves) {
        let text = match moves {
            Moves::These(_) => return,
            Moves::Looking => format!("Looking for what “{name}” moves…"),
            Moves::Nothing => format!("“{name}” moves no surface at the moment"),
            Moves::Unclear => format!("What “{name}” moves could not be worked out"),
        };
        let place = pos2(view.center().x, view.bottom() - 18.0);
        note(ui, view, place, Align2::CENTER_BOTTOM, &text, false);
    }
}

fn note(ui: &egui::Ui, view: egui::Rect, at: egui::Pos2, align: Align2, text: &str, strong: bool) {
    let p = theme::of(ui);
    let color = if strong { p.text } else { p.muted };
    let galley = ui.painter().layout(text.to_owned(), FontId::proportional(13.0), color, 320.0);
    let pad = vec2(9.0, 6.0);
    let mut rect = align.anchor_size(at, galley.size() + pad * 2.0);
    // Never beyond the edge of the view.
    let by = vec2((view.right() - 6.0 - rect.right()).min(0.0), (view.bottom() - 6.0 - rect.bottom()).min(0.0));
    rect = rect.translate(by);
    let painter = ui.painter_at(view);
    let line = if strong { p.mark } else { p.border };
    painter.rect(rect, 6, p.panel, egui::Stroke::new(1.0, line), egui::StrokeKind::Inside);
    painter.galley(rect.min + pad, galley, color);
}
