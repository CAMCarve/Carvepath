//! A simulated GRBL laser: enough of GRBL 1.1 to test the sender and to try the app without
//! a machine. It keeps a 128-byte receive buffer and a 16-block planner, answers `ok` as a line
//! moves into the planner (as GRBL does), runs a block every `ms_per_block`, and answers
//! real-time `?`, `!`, `~` and reset.

use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

use crate::machine::Port;

#[derive(Debug, Clone)]
pub struct SimConfig {
    pub rx_buffer: usize,
    pub planner: usize,
    /// How long each block takes; 0 runs them at once.
    pub ms_per_block: u64,
    /// A line containing this is refused with `error:20`.
    pub fail_on: Option<String>,
}

impl Default for SimConfig {
    fn default() -> Self {
        SimConfig {
            rx_buffer: 128,
            planner: 16,
            ms_per_block: 0,
            fail_on: None,
        }
    }
}

pub struct SimGrbl {
    cfg: SimConfig,
    /// Bytes received and not yet read into the planner.
    rx: VecDeque<u8>,
    planner: VecDeque<[f64; 2]>,
    out: VecDeque<u8>,
    pos: [f64; 2],
    absolute: bool,
    held: bool,
    last_step: Instant,
    /// Every line taken in, in order.
    pub received: Vec<String>,
    /// The most bytes ever waiting in the receive buffer: never above `rx_buffer` if the sender
    /// counts right.
    pub most_rx: usize,
    pub overflowed: bool,
    pub resets: usize,
}

impl SimGrbl {
    pub fn new(cfg: SimConfig) -> SimGrbl {
        let mut s = SimGrbl {
            cfg,
            rx: VecDeque::new(),
            planner: VecDeque::new(),
            out: VecDeque::new(),
            pos: [0.0, 0.0],
            absolute: true,
            held: false,
            last_step: Instant::now(),
            received: Vec::new(),
            most_rx: 0,
            overflowed: false,
            resets: 0,
        };
        s.say("Grbl 1.1h ['$' for help]");
        s
    }

    fn say(&mut self, line: &str) {
        self.out.extend(line.bytes());
        self.out.extend(b"\r\n");
    }

    fn state(&self) -> &'static str {
        if self.held {
            "Hold:0"
        } else if self.planner.is_empty() {
            "Idle"
        } else {
            "Run"
        }
    }

    /// Take whole lines from the receive buffer into the planner while it has room.
    fn take_lines(&mut self) {
        while self.planner.len() < self.cfg.planner {
            let Some(at) = self.rx.iter().position(|&b| b == b'\n') else {
                return;
            };
            let raw: Vec<u8> = self.rx.drain(..=at).collect();
            let line = String::from_utf8_lossy(&raw).trim().to_string();
            self.received.push(line.clone());
            if self
                .cfg
                .fail_on
                .as_deref()
                .is_some_and(|f| line.contains(f))
            {
                self.say("error:20");
                continue;
            }
            let mut target = self.planner.back().copied().unwrap_or(self.pos);
            let mut moves = false;
            let mut letter = ' ';
            let mut num = String::new();
            let mut words = Vec::new();
            for c in line.chars().chain(std::iter::once(' ')) {
                if c.is_ascii_alphabetic() || c == ' ' || c == '=' || c == '$' {
                    if letter != ' ' {
                        words.push((letter, num.parse::<f64>().unwrap_or(0.0)));
                    }
                    letter = if c.is_ascii_alphabetic() { c } else { ' ' };
                    num.clear();
                } else {
                    num.push(c);
                }
            }
            let jog = line.starts_with("$J=");
            let mut absolute = self.absolute;
            for (l, v) in &words {
                match (l, *v as i32) {
                    ('G', 90) => absolute = true,
                    ('G', 91) => absolute = false,
                    _ => {}
                }
            }
            if !jog {
                self.absolute = absolute;
            }
            for (l, v) in words {
                let k = match l {
                    'X' => 0,
                    'Y' => 1,
                    _ => continue,
                };
                target[k] = if absolute { v } else { target[k] + v };
                moves = true;
            }
            if moves {
                self.planner.push_back(target);
            }
            self.say("ok");
        }
    }

    fn step(&mut self) {
        if self.held {
            self.last_step = Instant::now();
            return;
        }
        let every = Duration::from_millis(self.cfg.ms_per_block);
        while !self.planner.is_empty()
            && (self.cfg.ms_per_block == 0 || self.last_step.elapsed() >= every)
        {
            if let Some(p) = self.planner.pop_front() {
                self.pos = p;
            }
            self.last_step += every;
        }
        if self.planner.is_empty() {
            self.last_step = Instant::now();
        }
        self.take_lines();
    }
}

impl Port for SimGrbl {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        for &b in bytes {
            match b {
                b'?' => {
                    let st = format!(
                        "<{}|MPos:{:.3},{:.3},0.000|FS:0,0>",
                        self.state(),
                        self.pos[0],
                        self.pos[1]
                    );
                    self.say(&st);
                }
                b'!' => self.held = !self.planner.is_empty() || self.held,
                b'~' => self.held = false,
                0x18 => {
                    self.rx.clear();
                    self.planner.clear();
                    self.held = false;
                    self.resets += 1;
                    self.say("Grbl 1.1h ['$' for help]");
                }
                _ => {
                    self.rx.push_back(b);
                    if self.rx.len() > self.cfg.rx_buffer {
                        self.overflowed = true;
                    }
                    self.most_rx = self.most_rx.max(self.rx.len());
                }
            }
        }
        self.take_lines();
        Ok(())
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.step();
        if self.out.is_empty() {
            std::thread::sleep(Duration::from_millis(1));
            return Ok(0);
        }
        let n = buf.len().min(self.out.len());
        for (slot, b) in buf.iter_mut().zip(self.out.drain(..n)) {
            *slot = b;
        }
        Ok(n)
    }
}
