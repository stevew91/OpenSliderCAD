//! Evaluates scripts in the background while sliders move.
//!
//! [`Schedule`] decides when to start: a little after the last change, but
//! never so late that nothing shows until the mouse stops. [`Worker`] runs
//! one script at a time; a newer one stops it.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use std::sync::Arc;

use crate::geom::drawing::Drawing;
use crate::geom::skin::Skin;
use crate::geom::{Builder, CancelToken, Model};
use crate::scad::eval::{Options, evaluate};
use crate::scad::node::{Frag, Kind, Node};
use crate::scad::{DiskLoader, ErrorKind, Message, ScadError};

/// When a changed script is evaluated. It holds no clock, so tests can give
/// it any time.
#[derive(Debug, Clone)]
pub struct Schedule {
    /// After the last change.
    pub quiet: Duration,
    /// After the first change that is not shown yet.
    pub at_most: Duration,
    first: Option<Instant>,
    last: Option<Instant>,
}

impl Default for Schedule {
    fn default() -> Self {
        Self::with_delay(200)
    }
}

impl Schedule {
    /// `ms`: the delay from the settings, 150 to 250.
    pub fn with_delay(ms: u64) -> Self {
        let ms = ms.clamp(150, 250);
        Schedule {
            quiet: Duration::from_millis(ms),
            at_most: Duration::from_millis(ms + 50),
            first: None,
            last: None,
        }
    }

    pub fn changed(&mut self, now: Instant) {
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    /// How long to wait before evaluating, `None` when nothing changed.
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        let due = (self.last? + self.quiet).min(self.first? + self.at_most);
        Some(due.saturating_duration_since(now))
    }

    /// Whether it is time; if so, the changes count as sent.
    pub fn take(&mut self, now: Instant) -> bool {
        let due = self.wait(now) == Some(Duration::ZERO);
        if due {
            (self.first, self.last) = (None, None);
        }
        due
    }

    /// Makes a pending change due at once: the slider was let go.
    pub fn flush(&mut self) {
        if let (Some(_), Some(last)) = (self.first, self.last) {
            self.first = last.checked_sub(self.at_most);
        }
    }
}

/// A script to show.
#[derive(Debug, Clone)]
pub struct Request {
    pub text: String,
    pub path: PathBuf,
    pub libraries: Vec<PathBuf>,
    /// Coarser circles, for quick feedback while a slider moves.
    pub draft: bool,
}

/// What came of a request.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// The number [`Worker::send`] gave.
    pub id: u64,
    pub draft: bool,
    pub model: Result<Model, ScadError>,
    /// The model ready to be drawn.
    pub drawing: Drawing,
    /// Its surfaces.
    pub skin: Arc<Skin>,
    pub messages: Vec<Message>,
    pub took: Duration,
}

/// A draft takes over when the last evaluation took longer than this.
pub const DRAFT_ABOVE: Duration = Duration::from_millis(300);
/// The most pieces of a circle in a draft.
const DRAFT_PIECES: f64 = 32.0;

struct Job {
    id: u64,
    request: Request,
    cancel: CancelToken,
}

/// The background thread. Dropping it stops the running evaluation.
pub struct Worker {
    jobs: Sender<Job>,
    outcomes: Receiver<Outcome>,
    running: Option<CancelToken>,
    last_id: u64,
}

impl Worker {
    /// `wake` is called whenever an outcome is ready, for the window to
    /// redraw.
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        let (jobs, inbox) = channel::<Job>();
        let (outbox, outcomes) = channel();
        std::thread::spawn(move || {
            let mut builder = Builder::default();
            while let Ok(mut job) = inbox.recv() {
                // Only the newest request matters.
                while let Ok(newer) = inbox.try_recv() {
                    job = newer;
                }
                let start = Instant::now();
                let (model, messages) = run(&mut builder, &job);
                if matches!(&model, Err(e) if e.kind == ErrorKind::Cancelled) {
                    continue;
                }
                let drawing = model.as_ref().map(Drawing::of).unwrap_or_default();
                let skin = Arc::new(model.as_ref().map(Skin::of).unwrap_or_default());
                let outcome =
                    Outcome { id: job.id, draft: job.request.draft, model, drawing, skin, messages, took: start.elapsed() };
                if outbox.send(outcome).is_err() {
                    return;
                }
                wake();
            }
        });
        Worker { jobs, outcomes, running: None, last_id: 0 }
    }

    /// Evaluates a script; whatever is running for an older one stops.
    pub fn send(&mut self, request: Request) -> u64 {
        if let Some(c) = self.running.take() {
            c.cancel();
        }
        let cancel = CancelToken::new();
        self.running = Some(cancel.clone());
        self.last_id += 1;
        // Fails only when the thread is gone, and then nothing can be shown.
        let _ = self.jobs.send(Job { id: self.last_id, request, cancel });
        self.last_id
    }

    /// The newest finished outcome. Those of older requests are dropped.
    pub fn poll(&mut self) -> Option<Outcome> {
        let mut newest = None;
        loop {
            match self.outcomes.try_recv() {
                Ok(o) if o.id == self.last_id => newest = Some(o),
                Ok(_) => {}
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return newest,
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(c) = self.running.take() {
            c.cancel();
        }
    }
}

fn run(builder: &mut Builder, job: &Job) -> (Result<Model, ScadError>, Vec<Message>) {
    let options = Options {
        preview: true,
        cancel: Some(job.cancel.clone()),
        libraries: job.request.libraries.clone(),
        ..Default::default()
    };
    let mut design = match evaluate(&job.request.text, &job.request.path, &options, &DiskLoader) {
        Ok(d) => d,
        Err(e) => return (Err(e), Vec::new()),
    };
    if job.request.draft {
        coarsen(&mut design.root);
    }
    builder.set_cancel(Some(job.cancel.clone()));
    let model = builder.model(&design.root);
    let mut messages = design.messages;
    messages.append(&mut builder.messages);
    (model, messages)
}

/// Limits every circle to [`DRAFT_PIECES`].
pub fn coarsen(n: &mut Node) {
    let limit = |f: &mut Frag| {
        if f.n > 0.0 {
            f.n = f.n.min(DRAFT_PIECES);
        } else {
            f.fa = f.fa.max(360.0 / DRAFT_PIECES);
        }
    };
    match &mut n.kind {
        Kind::Sphere { frag, .. }
        | Kind::Cylinder { frag, .. }
        | Kind::Circle { frag, .. }
        | Kind::LinearExtrude { frag, .. }
        | Kind::RotateExtrude { frag, .. }
        | Kind::Offset { frag, .. } => limit(frag),
        Kind::Text(t) => limit(&mut t.frag),
        _ => {}
    }
    n.children.iter_mut().for_each(coarsen);
}
