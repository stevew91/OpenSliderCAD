//! Which surfaces of the model each parameter moves.
//!
//! Nothing is read out of the script for this. Every parameter is moved one
//! step down and one step up, and the results are compared with the model as
//! it is. So it holds for loops, conditions and any formula.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::geom::skin::Skin;
use crate::geom::{Builder, CancelToken};
use crate::params::{Control, ParamValue, Parameter, extract, rewrite};
use crate::scad::DiskLoader;
use crate::scad::eval::{Options, evaluate};

/// A parameter, or one number of a vector.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub name: String,
    pub part: Option<usize>,
}

impl Key {
    pub fn new(name: &str, part: Option<usize>) -> Self {
        Key { name: name.to_owned(), part }
    }

    /// Whether `self` is `other` or one of its numbers.
    pub fn within(&self, other: &Key) -> bool {
        self.name == other.name && (other.part.is_none() || self.part == other.part)
    }

    /// What a change of a value was about.
    pub fn of_change(name: &str, old: &ParamValue, new: &ParamValue) -> Self {
        let part = match (old, new) {
            (ParamValue::Vector(a), ParamValue::Vector(b)) => a.iter().zip(b).position(|(a, b)| a != b),
            _ => None,
        };
        Key::new(name, part)
    }
}

/// At most this many other choices of a dropdown are tried.
const CHOICES: usize = 4;

/// The values to compare with, for each key of a parameter.
fn nudges(p: &Parameter) -> Vec<(Key, Vec<ParamValue>)> {
    let steps = |v: f64, r: &crate::params::Range| -> Vec<f64> {
        let near = [v - r.step, v + r.step].map(crate::params::range::tidy);
        let inside: Vec<f64> = near.into_iter().filter(|n| *n >= r.min && *n <= r.max).collect();
        // A value outside its own range still can be moved.
        if inside.is_empty() { near.to_vec() } else { inside }
    };
    match (&p.control, &p.value) {
        (Control::Slider { ranges, .. }, ParamValue::Num(v)) => {
            vec![(Key::new(&p.name, None), steps(*v, &ranges[0]).into_iter().map(ParamValue::Num).collect())]
        }
        (Control::Slider { ranges, .. }, ParamValue::Vector(all)) => all
            .iter()
            .zip(ranges)
            .enumerate()
            .map(|(i, (v, r))| {
                let with = |n: f64| {
                    let mut new = all.clone();
                    new[i] = n;
                    ParamValue::Vector(new)
                };
                (Key::new(&p.name, Some(i)), steps(*v, r).into_iter().map(with).collect())
            })
            .collect(),
        (Control::Checkbox, ParamValue::Bool(b)) => vec![(Key::new(&p.name, None), vec![ParamValue::Bool(!b)])],
        (Control::Dropdown(choices), v) => {
            let others = choices.iter().map(|c| c.value.clone()).filter(|c| c != v).take(CHOICES).collect();
            vec![(Key::new(&p.name, None), others)]
        }
        (Control::Text { .. }, ParamValue::Str(s)) => {
            vec![(Key::new(&p.name, None), vec![ParamValue::Str(format!("{s}8"))])]
        }
        _ => Vec::new(),
    }
}

/// Longer than this, another value is not worth waiting for.
const PATIENCE: Duration = Duration::from_secs(4);

/// Stops a calculation that takes too long, or all when the search ends.
struct Watch {
    now: Arc<Mutex<Option<(Instant, CancelToken)>>>,
    over: Arc<AtomicBool>,
}

impl Watch {
    fn new(outer: &CancelToken) -> Self {
        let w = Watch { now: Arc::default(), over: Arc::default() };
        let (now, over, outer) = (w.now.clone(), w.over.clone(), outer.clone());
        std::thread::spawn(move || {
            while !over.load(Ordering::Relaxed) {
                if let Ok(slot) = now.lock()
                    && let Some((start, token)) = &*slot
                    && (outer.is_cancelled() || start.elapsed() > PATIENCE)
                {
                    token.cancel();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        w
    }

    fn start(&self) -> CancelToken {
        let token = CancelToken::new();
        if let Ok(mut slot) = self.now.lock() {
            *slot = Some((Instant::now(), token.clone()));
        }
        token
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.over.store(true, Ordering::Relaxed);
    }
}

/// Goes through all parameters and hands each result to `found`, until that
/// returns false or `cancel` is set. `skin` is the model of `text`. The
/// result is none when no other value gives a model, or not soon enough.
pub fn find(
    text: &str,
    path: &std::path::Path,
    libraries: &[PathBuf],
    skin: &Skin,
    cancel: &CancelToken,
    mut found: impl FnMut(Key, Option<Vec<u32>>) -> bool,
) {
    let Ok(params) = extract(text) else { return };
    let mut builder = Builder::default();
    let watch = Watch::new(cancel);
    let mut other = |p: &Parameter, v: &ParamValue| {
        if cancel.is_cancelled() {
            return None;
        }
        let token = watch.start();
        builder.set_cancel(Some(token.clone()));
        let options =
            Options { preview: true, cancel: Some(token), libraries: libraries.to_vec(), ..Default::default() };
        let text = rewrite::apply(text, &rewrite::set(p, v));
        let design = evaluate(&text, path, &options, &DiskLoader).ok()?;
        builder.model(&design.root).ok().map(|m| Skin::of(&m))
    };
    for p in &params {
        for (key, values) in nudges(p) {
            // A choice or a switch moves whatever any other value moves.
            let each = !matches!(p.control, Control::Slider { .. });
            let others: Vec<Skin> = values.iter().filter_map(|v| other(p, v)).collect();
            if cancel.is_cancelled() {
                return;
            }
            let mut moved = if each {
                others.chunks(1).flat_map(|o| skin.moved(o)).collect()
            } else {
                skin.moved(&others)
            };
            moved.sort_unstable();
            moved.dedup();
            if !found(key, (!others.is_empty()).then_some(moved)) {
                return;
            }
        }
    }
}
