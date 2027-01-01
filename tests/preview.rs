//! The background worker and its timing.

use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use open_slider_cad::preview::{Outcome, Request, Schedule, Worker};
use open_slider_cad::scad::ErrorKind;

const MS: Duration = Duration::from_millis(1);

fn request(text: &str) -> Request {
    Request { text: text.into(), path: PathBuf::from("a.scad"), libraries: Vec::new(), draft: false }
}

fn wait(w: &mut Worker) -> Outcome {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(60) {
        if let Some(o) = w.poll() {
            return o;
        }
        std::thread::sleep(MS);
    }
    panic!("no answer");
}

#[test]
fn waits_until_the_changes_stop() {
    let t = Instant::now();
    let mut s = Schedule::default();
    assert_eq!(s.wait(t), None);
    assert!(!s.take(t));
    s.changed(t);
    assert_eq!(s.wait(t), Some(200 * MS));
    assert!(!s.take(t + 199 * MS));
    assert!(s.take(t + 200 * MS));
    assert!(!s.take(t + 900 * MS), "sent once");
}

#[test]
fn a_long_drag_shows_something_on_the_way() {
    let t = Instant::now();
    let mut s = Schedule::default();
    let mut sent = Vec::new();
    // A change every 10 ms for a second.
    for i in 0..100 {
        s.changed(t + i * 10 * MS);
        if s.take(t + i * 10 * MS) {
            sent.push(i * 10);
        }
    }
    assert_eq!(sent, [250, 510, 770]);
}

#[test]
fn letting_go_sends_at_once() {
    let t = Instant::now() + Duration::from_secs(5);
    let mut s = Schedule::default();
    s.flush();
    assert_eq!(s.wait(t), None);
    s.changed(t);
    s.flush();
    assert!(s.take(t));
    // The setting stays within 150 to 250 ms.
    assert_eq!((Schedule::with_delay(1).quiet, Schedule::with_delay(9999).quiet), (150 * MS, 250 * MS));
}

#[test]
fn gives_models_errors_and_messages() {
    let (tx, rx) = channel();
    let mut w = Worker::new(move || tx.send(()).unwrap());
    let id = w.send(request("echo(\"hi\"); cube(2);"));
    rx.recv_timeout(Duration::from_secs(60)).unwrap();
    let o = w.poll().unwrap();
    assert_eq!((o.id, o.messages.len()), (id, 1));
    assert_eq!(o.model.unwrap().bounds, Some(([0.0; 3], [2.0; 3])));
    w.send(request("cube(2;"));
    assert_eq!(wait(&mut w).model.unwrap_err().kind, ErrorKind::Syntax);
    w.send(request("cube(3);"));
    assert!(wait(&mut w).model.is_ok(), "goes on after an error");
}

#[test]
fn only_the_newest_counts() {
    let mut w = Worker::new(|| {});
    // Would run for minutes.
    w.send(request("function f(n) = n == 0 ? 0 : f(n - 1); echo([for (i = [0:900000]) f(900000)]); cube(1);"));
    std::thread::sleep(50 * MS);
    let start = Instant::now();
    let last = (2..30).map(|i| w.send(request(&format!("cube({i});")))).last().unwrap();
    let o = wait(&mut w);
    assert_eq!(o.id, last);
    assert_eq!(o.model.unwrap().bounds.unwrap().1, [29.0; 3]);
    assert!(start.elapsed() < Duration::from_secs(5), "the long one was not stopped: {:?}", start.elapsed());
}

#[test]
fn a_long_boolean_stops_too() {
    let mut w = Worker::new(|| {});
    w.send(request("minkowski() { difference() { sphere(20, $fn=100); sphere(18, $fn=100); } sphere(3, $fn=60); }"));
    std::thread::sleep(300 * MS);
    let start = Instant::now();
    w.send(request("cube(1);"));
    wait(&mut w);
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
}

#[test]
fn drafts_are_coarser() {
    let mut w = Worker::new(|| {});
    let count = |o: Outcome| o.model.unwrap().parts.iter().map(|p| p.mesh.tris.len()).sum::<usize>();
    let r = request("sphere(20, $fn=200); translate([60,0,0]) cylinder(h=2, r=9, $fa=1, $fs=0.1);");
    w.send(r.clone());
    let full = count(wait(&mut w));
    w.send(Request { draft: true, ..r });
    let draft = count(wait(&mut w));
    assert!(draft * 20 < full, "{draft} of {full}");
}
