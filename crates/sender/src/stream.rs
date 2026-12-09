//! Which line goes to the controller next.
//!
//! GRBL answers every line with `ok` or `error:N` once it has taken it from its receive
//! buffer. Two ways to keep it fed:
//! - [`Mode::SendWait`]: one line, wait for its answer, the next. Always safe; can stutter on
//!   many short moves.
//! - [`Mode::CharCount`]: keep sending while the lines not yet answered fit in its receive
//!   buffer (128 bytes on GRBL). Smooth, but needs the controller to answer exactly once per
//!   line, as GRBL does; to be checked on the xTool firmware before it is the default.

use std::collections::VecDeque;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    SendWait,
    CharCount { rx_buffer: usize },
}

/// A program being sent.
#[derive(Debug, Clone)]
pub struct Streamer {
    lines: Vec<String>,
    mode: Mode,
    /// The next line to send.
    next: usize,
    /// Lines sent and not yet answered: their index and length with the newline.
    in_flight: VecDeque<(usize, usize)>,
    acked: usize,
    /// The line the controller refused, and its error; nothing more is sent until `resume`.
    halted: Option<(usize, u32)>,
    errors: Vec<(usize, u32)>,
}

impl Streamer {
    pub fn new(lines: Vec<String>, mode: Mode) -> Streamer {
        Streamer {
            lines,
            mode,
            next: 0,
            in_flight: VecDeque::new(),
            acked: 0,
            halted: None,
            errors: Vec::new(),
        }
    }

    /// The next line to write (with its newline) and its index, if the controller has room
    /// for it now. Call until `None`.
    pub fn next_line(&mut self) -> Option<(usize, String)> {
        if self.halted.is_some() || self.next >= self.lines.len() {
            return None;
        }
        let bytes = self.lines[self.next].len() + 1;
        let room = match self.mode {
            Mode::SendWait => self.in_flight.is_empty(),
            Mode::CharCount { rx_buffer } => {
                let used: usize = self.in_flight.iter().map(|(_, b)| b).sum();
                // A line longer than the buffer goes alone.
                used + bytes <= rx_buffer || self.in_flight.is_empty()
            }
        };
        if !room {
            return None;
        }
        let i = self.next;
        self.next += 1;
        self.in_flight.push_back((i, bytes));
        Some((i, format!("{}\n", self.lines[i])))
    }

    /// The controller answered `ok`: the index of the line it was for.
    pub fn ack(&mut self) -> Option<usize> {
        let (i, _) = self.in_flight.pop_front()?;
        self.acked += 1;
        Some(i)
    }

    /// The controller answered `error:code`: the line it was for. Sending stops until
    /// [`Streamer::resume`]; lines already sent still run.
    pub fn reject(&mut self, code: u32) -> Option<usize> {
        let (i, _) = self.in_flight.pop_front()?;
        self.acked += 1;
        self.errors.push((i, code));
        if self.halted.is_none() {
            self.halted = Some((i, code));
        }
        Some(i)
    }

    /// Go on after an error.
    pub fn resume(&mut self) {
        self.halted = None;
    }

    pub fn halted(&self) -> Option<(usize, u32)> {
        self.halted
    }
    pub fn errors(&self) -> &[(usize, u32)] {
        &self.errors
    }
    /// Every line answered.
    pub fn done(&self) -> bool {
        self.acked >= self.lines.len() && self.in_flight.is_empty()
    }
    pub fn acked(&self) -> usize {
        self.acked
    }
    pub fn sent(&self) -> usize {
        self.next
    }
    pub fn total(&self) -> usize {
        self.lines.len()
    }
    pub fn line(&self, i: usize) -> Option<&str> {
        self.lines.get(i).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(n: usize, len: usize) -> Vec<String> {
        (0..n).map(|_| "G".repeat(len)).collect()
    }

    #[test]
    fn send_wait_sends_one_at_a_time() {
        let mut s = Streamer::new(lines(3, 5), Mode::SendWait);
        assert_eq!(s.next_line().map(|l| l.0), Some(0));
        assert_eq!(s.next_line(), None);
        assert_eq!(s.ack(), Some(0));
        assert_eq!(s.next_line().map(|l| l.0), Some(1));
        s.ack();
        s.next_line();
        s.ack();
        assert!(s.done());
    }

    #[test]
    fn char_count_fills_the_buffer_and_no_more() {
        // 20-byte lines with their newline into a 64-byte buffer: three fit.
        let mut s = Streamer::new(lines(10, 19), Mode::CharCount { rx_buffer: 64 });
        let mut sent = 0;
        while s.next_line().is_some() {
            sent += 1;
        }
        assert_eq!(sent, 3);
        s.ack();
        assert!(s.next_line().is_some());
        assert!(s.next_line().is_none());
    }

    #[test]
    fn an_error_stops_sending_until_resumed() {
        let mut s = Streamer::new(lines(5, 3), Mode::CharCount { rx_buffer: 128 });
        while s.next_line().is_some() {}
        assert_eq!(s.sent(), 5);
        let mut s = Streamer::new(lines(5, 3), Mode::SendWait);
        s.next_line();
        assert_eq!(s.reject(20), Some(0));
        assert_eq!(s.halted(), Some((0, 20)));
        assert!(s.next_line().is_none());
        s.resume();
        assert_eq!(s.next_line().map(|l| l.0), Some(1));
    }

    #[test]
    fn a_line_longer_than_the_buffer_goes_alone() {
        let mut s = Streamer::new(lines(2, 200), Mode::CharCount { rx_buffer: 128 });
        assert!(s.next_line().is_some());
        assert!(s.next_line().is_none());
    }
}
