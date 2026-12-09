//! The sender against the simulated laser, end to end.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use carvepath_sender::machine::{Command, Event, JobKind, Options, run};
use carvepath_sender::sim::{SimConfig, SimGrbl};
use carvepath_sender::stream::Mode;

struct Rig {
    tx: Sender<Command>,
    rx: Receiver<Event>,
    handle: thread::JoinHandle<SimGrbl>,
}

fn rig(cfg: SimConfig, mode: Mode) -> Rig {
    let (tx, crx) = channel();
    let (etx, rx) = channel();
    let handle = thread::spawn(move || {
        let mut sim = SimGrbl::new(cfg);
        run(
            &mut sim,
            &crx,
            &etx,
            &Options {
                mode,
                poll: Duration::from_millis(20),
            },
        );
        sim
    });
    Rig { tx, rx, handle }
}

/// Events until one matches, or panic after 5 s.
fn until(rig: &Rig, f: impl Fn(&Event) -> bool) -> Vec<Event> {
    let end = Instant::now() + Duration::from_secs(5);
    let mut seen = Vec::new();
    while Instant::now() < end {
        if let Ok(e) = rig.rx.recv_timeout(Duration::from_millis(50)) {
            let hit = f(&e);
            seen.push(e);
            if hit {
                return seen;
            }
        }
    }
    panic!("timed out; saw {seen:?}");
}

fn close(rig: Rig) -> SimGrbl {
    let _ = rig.tx.send(Command::Close);
    rig.handle.join().unwrap()
}

fn program(n: usize) -> Vec<String> {
    let mut v = vec!["G21G90".to_string(), "M4S0".to_string()];
    for i in 0..n {
        v.push(format!("G1X{}.123Y{}.456S500F1500", i % 50, (i * 7) % 50));
    }
    v.push("M5".into());
    v
}

#[test]
fn every_line_arrives_in_order_send_wait() {
    let r = rig(SimConfig::default(), Mode::SendWait);
    let lines = program(200);
    r.tx.send(Command::Send {
        kind: JobKind::Program,
        lines: lines.clone(),
    })
    .unwrap();
    until(&r, |e| {
        matches!(
            e,
            Event::Finished {
                kind: JobKind::Program
            }
        )
    });
    let sim = close(r);
    assert_eq!(sim.received, lines);
    assert!(!sim.overflowed);
}

#[test]
fn char_counting_never_overflows_a_slow_machine() {
    let cfg = SimConfig {
        ms_per_block: 1,
        ..SimConfig::default()
    };
    let r = rig(cfg, Mode::CharCount { rx_buffer: 128 });
    let lines = program(300);
    r.tx.send(Command::Send {
        kind: JobKind::Program,
        lines: lines.clone(),
    })
    .unwrap();
    until(&r, |e| {
        matches!(
            e,
            Event::Finished {
                kind: JobKind::Program
            }
        )
    });
    let sim = close(r);
    assert_eq!(sim.received, lines);
    assert!(!sim.overflowed, "most {}", sim.most_rx);
    // It did keep the buffer busy, not one line at a time.
    assert!(sim.most_rx > 60, "most {}", sim.most_rx);
}

#[test]
fn a_refused_line_holds_until_resumed() {
    let cfg = SimConfig {
        fail_on: Some("G999".into()),
        ..SimConfig::default()
    };
    let r = rig(cfg, Mode::SendWait);
    let mut lines = program(5);
    lines.insert(3, "G999".into());
    r.tx.send(Command::Send {
        kind: JobKind::Program,
        lines: lines.clone(),
    })
    .unwrap();
    let seen = until(&r, |e| matches!(e, Event::Halted { .. }));
    assert!(seen.iter().any(|e| matches!(
        e,
        Event::Halted {
            index: 3,
            code: 20,
            ..
        }
    )));
    // Nothing more goes while halted.
    thread::sleep(Duration::from_millis(100));
    r.tx.send(Command::Resume).unwrap();
    until(&r, |e| {
        matches!(
            e,
            Event::Finished {
                kind: JobKind::Program
            }
        )
    });
    let sim = close(r);
    assert_eq!(sim.received, lines);
}

#[test]
fn stop_resets_and_drops_the_job() {
    let cfg = SimConfig {
        ms_per_block: 20,
        ..SimConfig::default()
    };
    let r = rig(cfg, Mode::CharCount { rx_buffer: 128 });
    r.tx.send(Command::Send {
        kind: JobKind::Program,
        lines: program(500),
    })
    .unwrap();
    until(
        &r,
        |e| matches!(e, Event::Progress { acked, .. } if *acked > 5),
    );
    r.tx.send(Command::Stop).unwrap();
    until(&r, |e| {
        matches!(
            e,
            Event::Aborted {
                kind: JobKind::Program,
                ..
            }
        )
    });
    // A new job is taken after the stop.
    r.tx.send(Command::Send {
        kind: JobKind::Manual,
        lines: vec!["$X".into()],
    })
    .unwrap();
    until(&r, |e| {
        matches!(
            e,
            Event::Finished {
                kind: JobKind::Manual
            }
        )
    });
    let sim = close(r);
    assert_eq!(sim.resets, 1);
    assert!(sim.received.len() < 500);
}

#[test]
fn a_second_job_is_refused_while_one_runs() {
    let cfg = SimConfig {
        ms_per_block: 10,
        ..SimConfig::default()
    };
    let r = rig(cfg, Mode::SendWait);
    r.tx.send(Command::Send {
        kind: JobKind::Program,
        lines: program(100),
    })
    .unwrap();
    r.tx.send(Command::Send {
        kind: JobKind::Frame,
        lines: vec!["G0X0Y0".into()],
    })
    .unwrap();
    until(&r, |e| matches!(e, Event::Refused(_)));
    r.tx.send(Command::Stop).unwrap();
    close(r);
}

#[test]
fn status_reports_arrive() {
    let r = rig(SimConfig::default(), Mode::SendWait);
    r.tx.send(Command::Send {
        kind: JobKind::Manual,
        lines: vec!["G0X12Y7".into()],
    })
    .unwrap();
    until(
        &r,
        |e| matches!(e, Event::Status(s) if s.mpos == Some([12.0, 7.0, 0.0])),
    );
    close(r);
}
