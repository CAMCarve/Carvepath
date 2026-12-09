//! The connection to the laser: one loop that sends lines, reads answers and polls status,
//! driven by [`Command`]s and reporting [`Event`]s over channels. The app runs it on a thread
//! of its own with a serial port; tests run it with [`crate::sim::SimGrbl`].

use std::io;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use crate::grbl::{self, Reply, Status};
use crate::stream::{Mode, Streamer};

/// Where bytes go to and come from: a serial port, a socket, the simulator.
pub trait Port: Send {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// What has arrived, waiting a short while at most; `Ok(0)` when nothing came.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;
}

/// What is being sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    /// The program.
    Program,
    /// Tracing the program's box.
    Frame,
    /// A line typed in the console, a jog, home or unlock.
    Manual,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Send these lines. Refused while something else is being sent.
    Send { kind: JobKind, lines: Vec<String> },
    /// Feed hold: the laser stops moving and goes off.
    Hold,
    /// Go on after a hold or after the controller refused a line.
    Resume,
    /// Soft reset: everything stops at once and the laser goes off. What was being sent is
    /// dropped.
    Stop,
    /// Close the connection; the loop returns.
    Close,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Status(Status),
    /// A line the controller sent that isn't `ok` or a status: greetings, messages, errors.
    Said(String),
    /// A line sent by hand, for the console.
    Sent(String),
    Progress {
        kind: JobKind,
        acked: usize,
        total: usize,
    },
    Finished {
        kind: JobKind,
    },
    /// The controller refused a line; sending waits for Resume or Stop. `index` is into the
    /// lines sent.
    Halted {
        kind: JobKind,
        index: usize,
        line: String,
        code: u32,
    },
    /// The job ended without finishing: an alarm, a reset, a Stop.
    Aborted {
        kind: JobKind,
        why: String,
    },
    Alarm {
        code: u32,
    },
    /// A command was turned down (something else is being sent).
    Refused(String),
    /// The loop has ended; with the error that ended it.
    Closed(Option<String>),
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub mode: Mode,
    /// How often to ask for status.
    pub poll: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            mode: Mode::SendWait,
            poll: Duration::from_millis(200),
        }
    }
}

/// The longest wait for the greeting after a reset.
const RESET_WAIT: Duration = Duration::from_millis(1500);

struct Job {
    kind: JobKind,
    s: Streamer,
}

/// Run the connection until [`Command::Close`], the command channel closing, or an I/O error.
pub fn run(
    port: &mut dyn Port,
    commands: &Receiver<Command>,
    events: &Sender<Event>,
    opts: &Options,
) {
    let result = run_inner(port, commands, events, opts);
    let _ = events.send(Event::Closed(result.err().map(|e| e.to_string())));
}

fn run_inner(
    port: &mut dyn Port,
    commands: &Receiver<Command>,
    events: &Sender<Event>,
    opts: &Options,
) -> io::Result<()> {
    let emit = |e: Event| {
        let _ = events.send(e);
    };
    let mut job: Option<Job> = None;
    let mut acc: Vec<u8> = Vec::new();
    let mut buf = [0u8; 512];
    let mut last_poll: Option<Instant> = None;
    // After a reset, until the controller greets (or a while passes, for firmware that
    // doesn't): lines wait, and the greeting doesn't end the job sent meanwhile. Opening a port
    // resets many controllers, so the loop starts this way.
    let mut resetting: Option<Instant> = Some(Instant::now());
    loop {
        if resetting.is_some_and(|t| t.elapsed() >= RESET_WAIT) {
            resetting = None;
        }
        // Commands.
        loop {
            let c = match commands.try_recv() {
                Ok(c) => c,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            };
            match c {
                Command::Close => return Ok(()),
                Command::Send { kind, lines } => {
                    if let Some(j) = &job {
                        emit(Event::Refused(format!(
                            "busy sending the {}",
                            kind_name(j.kind)
                        )));
                        continue;
                    }
                    if kind == JobKind::Manual {
                        for l in &lines {
                            emit(Event::Sent(l.clone()));
                        }
                    }
                    job = Some(Job {
                        kind,
                        s: Streamer::new(lines, opts.mode),
                    });
                }
                Command::Hold => port.write_all(&[grbl::HOLD])?,
                Command::Resume => {
                    if let Some(j) = job.as_mut() {
                        j.s.resume();
                    }
                    port.write_all(&[grbl::RESUME])?;
                }
                Command::Stop => {
                    port.write_all(&[grbl::RESET])?;
                    resetting = Some(Instant::now());
                    if let Some(j) = job.take() {
                        emit(Event::Aborted {
                            kind: j.kind,
                            why: "stopped".into(),
                        });
                    }
                }
            }
        }
        // Status.
        if last_poll.is_none_or(|t| t.elapsed() >= opts.poll) {
            port.write_all(&[grbl::STATUS])?;
            last_poll = Some(Instant::now());
        }
        // Lines out.
        if let (Some(j), None) = (job.as_mut(), resetting) {
            while let Some((_, line)) = j.s.next_line() {
                port.write_all(line.as_bytes())?;
            }
        }
        // Answers in.
        let n = port.read(&mut buf)?;
        acc.extend_from_slice(&buf[..n]);
        while let Some(at) = acc.iter().position(|&b| b == b'\n') {
            let raw: Vec<u8> = acc.drain(..=at).collect();
            let text = String::from_utf8_lossy(&raw).trim().to_string();
            if text.is_empty() {
                continue;
            }
            match grbl::parse(&text) {
                Reply::Ok => {
                    if let Some(j) = job.as_mut() {
                        j.s.ack();
                        emit(Event::Progress {
                            kind: j.kind,
                            acked: j.s.acked(),
                            total: j.s.total(),
                        });
                        if j.s.done() {
                            emit(Event::Finished { kind: j.kind });
                            job = None;
                        }
                    }
                }
                Reply::Error(code) => {
                    emit(Event::Said(format!("{text}: {}", grbl::error_text(code))));
                    if let Some(j) = job.as_mut() {
                        let Some(index) = j.s.reject(code) else {
                            continue;
                        };
                        if j.kind == JobKind::Manual {
                            // Nothing to hold for: a typed line is just refused.
                            j.s.resume();
                            if j.s.done() {
                                emit(Event::Finished { kind: j.kind });
                                job = None;
                            }
                        } else {
                            // Stop moving with the laser off until the person decides.
                            port.write_all(&[grbl::HOLD])?;
                            let line = j.s.line(index).unwrap_or("").to_string();
                            emit(Event::Halted {
                                kind: j.kind,
                                index,
                                line,
                                code,
                            });
                        }
                    }
                }
                Reply::Alarm(code) => {
                    emit(Event::Alarm { code });
                    if let Some(j) = job.take() {
                        emit(Event::Aborted {
                            kind: j.kind,
                            why: format!("alarm {code}: {}", grbl::alarm_text(code)),
                        });
                    }
                }
                Reply::Welcome(w) => {
                    emit(Event::Said(w));
                    if resetting.take().is_some() {
                        continue;
                    }
                    if let Some(j) = job.take() {
                        emit(Event::Aborted {
                            kind: j.kind,
                            why: "the controller reset".into(),
                        });
                    }
                }
                Reply::Status(s) => emit(Event::Status(s)),
                Reply::Other(t) => emit(Event::Said(t)),
            }
        }
    }
}

fn kind_name(k: JobKind) -> &'static str {
    match k {
        JobKind::Program => "program",
        JobKind::Frame => "frame",
        JobKind::Manual => "last command",
    }
}
