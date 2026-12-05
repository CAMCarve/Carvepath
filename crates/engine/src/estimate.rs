//! How long a G-code program takes to run, read from the program itself: feed moves (lines and
//! arcs, helical ones too) at their feed rate, rapids at the machine's rapid speeds, and dwells.
//! Acceleration is left out, so short moves at high feeds (V-carving, 3D finishing) take
//! longer than this says. Stops (M0 pauses, M6 tool changes) wait for the operator and are
//! counted, not timed.

use crate::setup::{Dwell, Syntax};

/// Rapid (G0) speeds, mm/min, across (X and Y each) and up and down: 500 and 118 in/min, a hobby
/// router's (a Onefinity with its Buildbotics controller). Rapids are a small part of most jobs,
/// so a machine's own speeds change the estimate little.
pub const RAPID: [f64; 2] = [12_700.0, 3_000.0];

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Estimate {
    /// Machine time, seconds.
    pub seconds: f64,
    /// Stops for the operator: M0 pauses and M6 tool changes.
    pub stops: usize,
}

impl Estimate {
    /// For the program's header: "Estimated 12 min 40 s cut time".
    pub fn text(&self) -> String {
        format!("Estimated {} cut time", duration_text(self.seconds))
    }
}

/// A duration, rounded: "45 s", "12 min 40 s", "1 h 05 min".
pub fn duration_text(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min {:02} s", s / 60, s % 60)
    } else {
        let m = (s + 30) / 60;
        format!("{} h {:02} min", m / 60, m % 60)
    }
}

/// The time `program` takes, written as `syntax` spells it, on a machine whose rapids run at
/// `rapid` mm/min (across, each of X and Y; up and down).
pub fn estimate(program: &str, syntax: &Syntax, rapid: [f64; 2]) -> Estimate {
    let mut e = Estimate::default();
    // Program units per mm: G20 switches to inches.
    let mut per_mm = 1.0;
    let mut at = [0.0_f64; 3];
    let mut motion = 0_u32;
    let mut feed = 0.0_f64;
    for raw in program.lines() {
        let words = words(raw);
        if words.is_empty() {
            continue;
        }
        let get = |c: char| words.iter().find(|w| w.0 == c).map(|w| w.1);
        let mut dwell = false;
        for &(c, v) in &words {
            match (c, v as i64) {
                ('G', 20) => per_mm = 1.0 / 25.4,
                ('G', 21) => per_mm = 1.0,
                ('G', 0..=3) if v.fract() == 0.0 => motion = v as u32,
                ('G', 4) => dwell = true,
                ('M', 0) | ('M', 1) | ('M', 6) => e.stops += 1,
                ('F', _) => feed = v,
                _ => {}
            }
        }
        if dwell {
            e.seconds += match (get('P'), get('S'), syntax.dwell) {
                (Some(p), _, Dwell::PMillis) => p / 1000.0,
                (Some(p), _, _) => p,
                (None, Some(s), _) => s,
                _ => 0.0,
            };
            continue;
        }
        let (x, y, z) = (get('X'), get('Y'), get('Z'));
        if x.is_none() && y.is_none() && z.is_none() {
            continue;
        }
        let to = [x.unwrap_or(at[0]), y.unwrap_or(at[1]), z.unwrap_or(at[2])];
        let d = [to[0] - at[0], to[1] - at[1], to[2] - at[2]];
        // The quickest the axes can get there: each at its rapid speed (program units a minute).
        let fastest = (d[0].abs().max(d[1].abs()) / (rapid[0] * per_mm)).max(d[2].abs() / (rapid[1] * per_mm));
        let minutes = match motion {
            0 => fastest,
            1 => (d[0].hypot(d[1]).hypot(d[2]) / feed).max(fastest),
            _ => {
                let c = [at[0] + get('I').unwrap_or(0.0), at[1] + get('J').unwrap_or(0.0)];
                let r = (at[0] - c[0]).hypot(at[1] - c[1]);
                let a0 = (at[1] - c[1]).atan2(at[0] - c[0]);
                let a1 = (to[1] - c[1]).atan2(to[0] - c[0]);
                let tau = std::f64::consts::TAU;
                let mut sweep = if motion == 3 { a1 - a0 } else { a0 - a1 }.rem_euclid(tau);
                // Back where it started: a whole circle.
                if sweep < 1e-9 {
                    sweep = tau;
                }
                ((r * sweep).hypot(d[2]) / feed).max(fastest)
            }
        };
        if minutes.is_finite() {
            e.seconds += minutes * 60.0;
        }
        at = to;
    }
    e
}

/// A line's words (letter, number), without its line number, comments and messages.
fn words(line: &str) -> Vec<(char, f64)> {
    let mut code = String::new();
    let mut depth = 0;
    for ch in line.chars() {
        match ch {
            ';' if depth == 0 => break,
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            _ if depth == 0 => code.push(ch.to_ascii_uppercase()),
            _ => {}
        }
    }
    // M117 shows the rest of the line as a message.
    if let Some(i) = code.find("M117") {
        code.truncate(i);
    }
    let mut out = Vec::new();
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        if !c.is_ascii_alphabetic() {
            continue;
        }
        let mut num = String::new();
        while let Some(&n) = chars.peek() {
            if n.is_ascii_digit() || n == '.' || n == '-' || n == '+' || n == ' ' {
                if n != ' ' {
                    num.push(n);
                }
                chars.next();
            } else {
                break;
            }
        }
        match num.parse::<f64>() {
            Ok(v) if c != 'N' => out.push((c, v)),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::Syntax;

    const RAPID: [f64; 2] = [6000.0, 1200.0];

    fn secs(program: &str) -> f64 {
        estimate(program, &Syntax::GRBL, RAPID).seconds
    }

    #[test]
    fn feeds_rapids_and_dwells() {
        // 100 mm at 1000 mm/min: 6 s.
        assert!((secs("G21 G90\nG1 X100 F1000\n") - 6.0).abs() < 1e-9);
        // A rapid 60 mm across (0.6 s) and 12 mm down (0.6 s): the slower axis, 0.6 s.
        assert!((secs("G0 X60 Y30 Z-12\n") - 0.6).abs() < 1e-9);
        // A feed faster than the machine's rapids is held to them.
        assert!((secs("G1 Z-12 F100000\n") - 0.6).abs() < 1e-9);
        // The same in inches.
        assert!((secs("G20\nG1 X1 F10\n") - 6.0).abs() < 1e-9);
        assert!((secs("M3 S18000\nG4 P2.5\n") - 2.5).abs() < 1e-9);
        let masso = Syntax { dwell: Dwell::PMillis, ..Syntax::GRBL };
        assert!((estimate("G4 P2500\n", &masso, RAPID).seconds - 2.5).abs() < 1e-9);
    }

    #[test]
    fn arcs_and_helices() {
        let tau = std::f64::consts::TAU;
        // A whole circle of radius 10 at 600 mm/min.
        let circle = secs("G0 X10 Y0\nG2 X10 Y0 I-10 J0 F600\n") - 10.0 / 6000.0 * 60.0;
        assert!((circle - 10.0 * tau / 600.0 * 60.0).abs() < 1e-9, "{circle}");
        // A quarter, each way round: G3 from (10,0) to (0,10) is a quarter, G2 three quarters.
        let start = secs("G0 X10\n");
        let ccw = secs("G0 X10\nG3 X0 Y10 I-10 F600\n") - start;
        let cw = secs("G0 X10\nG2 X0 Y10 I-10 F600\n") - start;
        assert!((ccw - 10.0 * tau / 4.0 / 10.0).abs() < 1e-9 && (cw - 3.0 * ccw).abs() < 1e-9);
        // A helix: the circle's length and its drop together.
        let helix = secs("G0 X10\nG2 X10 Y0 Z-3 I-10 F600\n") - start;
        assert!((helix - (10.0 * tau).hypot(3.0) / 10.0).abs() < 1e-9);
    }

    #[test]
    fn comments_line_numbers_and_stops() {
        let p = "( G1 X1000 F1 )\n; G1 X1000 F1\nN10 G1 X60 F600 ( to X60 )\nN20 M0\n(MSG, change to the 6 mm end mill)\nT2 M6\nM117 G1 X1000 F1\n";
        let e = estimate(p, &Syntax::GRBL, RAPID);
        assert!((e.seconds - 6.0).abs() < 1e-9, "{e:?}");
        assert_eq!(e.stops, 2);
    }

    #[test]
    fn durations_read_as_people_say_them() {
        assert_eq!(duration_text(44.6), "45 s");
        assert_eq!(duration_text(760.0), "12 min 40 s");
        assert_eq!(duration_text(3900.0), "1 h 05 min");
        assert_eq!(Estimate { seconds: 127.0, stops: 2 }.text(), "Estimated 2 min 07 s cut time");
    }
}
