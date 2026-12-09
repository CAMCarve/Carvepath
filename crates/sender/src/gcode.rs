//! Reading a G-code program before it goes to the laser: the lines to send (comments and
//! spaces taken out), what it draws, its bounds for framing, a rough run time, and checks.
//!
//! The checks matter most: a router program on a laser fires it at whatever power its spindle
//! speed reads as, on every cutting move. Such a program is marked [`Severity::Danger`] and the
//! app won't start it unless the person says they mean it.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

pub type P2 = [f64; 2];

/// A box round points, mm.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub min: P2,
    pub max: P2,
}

impl Bounds {
    fn at(p: P2) -> Bounds {
        Bounds { min: p, max: p }
    }
    fn add(&mut self, p: P2) {
        self.min = [self.min[0].min(p[0]), self.min[1].min(p[1])];
        self.max = [self.max[0].max(p[0]), self.max[1].max(p[1])];
    }
    pub fn width(&self) -> f64 {
        self.max[0] - self.min[0]
    }
    pub fn height(&self) -> f64 {
        self.max[1] - self.min[1]
    }
}

fn grow(b: &mut Option<Bounds>, p: P2) {
    match b {
        Some(b) => b.add(p),
        None => *b = Some(Bounds::at(p)),
    }
}

/// A straight piece of what the program draws, mm in its own coordinates. Arcs come as several.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub from: P2,
    pub to: P2,
    /// The laser is on along it (a G1/G2/G3 with M3 or M4 and a power above 0).
    pub cut: bool,
    /// Index into [`Program::lines`] of the line that makes it.
    pub line: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Note,
    Warning,
    /// Would harm the machine or start a fire: the app asks before starting.
    Danger,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub severity: Severity,
    pub text: String,
}

/// What the program is checked against.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// The `S` value for full power (`$30` in GRBL; 1000 on the D1 Pro).
    pub s_max: f64,
    /// The longest line the controller takes, characters (GRBL's line buffer is 80, so 79 and
    /// the newline).
    pub max_line: usize,
    /// Travel speed for the run time, mm/min.
    pub rapid: f64,
    /// The work area, mm (0: not checked).
    pub area: P2,
}

impl Default for Limits {
    fn default() -> Self {
        // The D1 Pro: S1000 is full power; 432 x 406 mm work area (verify against the manual);
        // rapids are a guess for the estimate only.
        Limits {
            s_max: 1000.0,
            max_line: 79,
            rapid: 6000.0,
            area: [432.0, 406.0],
        }
    }
}

/// A program read for sending.
#[derive(Debug, Clone, Default)]
pub struct Program {
    /// The lines to send, without comments and spaces, upper case.
    pub lines: Vec<String>,
    /// For each line, its number in the file (from 1).
    pub file_lines: Vec<usize>,
    pub segments: Vec<Segment>,
    /// Where the laser is on, mm.
    pub cut_bounds: Option<Bounds>,
    /// Every move, mm.
    pub bounds: Option<Bounds>,
    pub checks: Vec<Check>,
    /// The highest `S` written.
    pub max_s: f64,
    /// Rough run time, seconds: feeds and travel, no acceleration.
    pub seconds: f64,
    /// The material the job is cut from, mm, when the file says (Carvepath writes a
    /// `( Material: X a to b, Y c to d mm )` comment).
    pub material: Option<Bounds>,
}

impl Program {
    /// The worst check, if any.
    pub fn worst(&self) -> Option<Severity> {
        self.checks.iter().map(|c| c.severity).max()
    }
    /// Whether the person must confirm before it starts.
    pub fn needs_confirmation(&self) -> bool {
        self.worst() == Some(Severity::Danger)
    }
    /// The box to frame: where it cuts, else every move.
    pub fn frame_bounds(&self) -> Option<Bounds> {
        self.cut_bounds.or(self.bounds)
    }
}

/// The material from a `( Material: X a to b, Y c to d mm )` comment.
fn material_comment(line: &str) -> Option<Bounds> {
    let rest = line.trim().strip_prefix('(')?.trim_start().strip_prefix("Material:")?;
    let rest = rest.trim().trim_end_matches(')').trim().trim_end_matches("mm").trim();
    let (xs, ys) = rest.split_once(',')?;
    let range = |s: &str, axis: &str| -> Option<(f64, f64)> {
        let (a, b) = s.trim().strip_prefix(axis)?.split_once("to")?;
        Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
    };
    let (x0, x1) = range(xs, "X")?;
    let (y0, y1) = range(ys, "Y")?;
    (x1 > x0 && y1 > y0).then_some(Bounds { min: [x0, y0], max: [x1, y1] })
}

/// A line without its comments: `( ... )` and everything after `;`.
fn strip_comments(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_paren = false;
    for c in line.chars() {
        match c {
            ';' if !in_paren => break,
            '(' => in_paren = true,
            ')' if in_paren => in_paren = false,
            _ if !in_paren => out.push(c),
            _ => {}
        }
    }
    out
}

/// The words of a cleaned line: a letter and its number. `None` if one can't be read.
fn words(line: &str) -> Option<Vec<(char, f64)>> {
    let b = line.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        let letter = b[i] as char;
        if !letter.is_ascii_alphabetic() {
            return None;
        }
        i += 1;
        let start = i;
        while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.' || b[i] == b'-' || b[i] == b'+')
        {
            i += 1;
        }
        let v: f64 = line.get(start..i)?.parse().ok()?;
        out.push((letter, v));
    }
    Some(out)
}

fn fmt(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".to_string()
    } else {
        s.to_string()
    }
}

/// The modal state that drawing and checking need.
struct State {
    pos: P2,
    absolute: bool,
    /// mm per program unit.
    unit: f64,
    motion: Option<u8>,
    /// M3 or M4 is on.
    laser: bool,
    s: f64,
    /// mm/min.
    feed: f64,
}

/// Read a program for the laser.
pub fn read(text: &str, limits: &Limits) -> Program {
    let mut p = Program::default();
    let mut st = State {
        pos: [0.0, 0.0],
        absolute: true,
        unit: 1.0,
        motion: None,
        laser: false,
        s: 0.0,
        feed: 0.0,
    };
    let mut z_moves = 0usize;
    let mut tool_changes = 0usize;
    let mut pauses = 0usize;
    let mut realtime = 0usize;
    let mut long_lines = Vec::new();
    let mut unread = Vec::new();
    let mut other_planes = false;
    let mut g92 = false;
    let mut no_feed = false;
    for (n, raw) in text.lines().enumerate() {
        let file_line = n + 1;
        if p.material.is_none() {
            p.material = material_comment(raw);
        }
        let mut line: String = strip_comments(raw)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_ascii_uppercase();
        if line.contains(['?', '!', '~']) {
            // Real-time commands to GRBL: it would act on them the moment they arrive.
            realtime += 1;
            line.retain(|c| !matches!(c, '?' | '!' | '~'));
        }
        if line.is_empty() || line == "%" {
            continue;
        }
        let index = p.lines.len();
        if line.len() > limits.max_line {
            long_lines.push(file_line);
        }
        if line.starts_with('$') {
            p.lines.push(line);
            p.file_lines.push(file_line);
            continue;
        }
        let Some(ws) = words(&line) else {
            unread.push(file_line);
            p.lines.push(line);
            p.file_lines.push(file_line);
            continue;
        };
        p.lines.push(line);
        p.file_lines.push(file_line);
        let (mut x, mut y, mut i, mut j, mut r) = (None, None, None, None, None);
        let mut has_z = false;
        let mut moves_axes = true;
        for &(letter, v) in &ws {
            match letter {
                'G' => match (v * 10.0).round() as i32 {
                    0 => st.motion = Some(0),
                    10 => st.motion = Some(1),
                    20 => st.motion = Some(2),
                    30 => st.motion = Some(3),
                    170 => {}
                    180 | 190 => other_planes = true,
                    200 => st.unit = 25.4,
                    210 => st.unit = 1.0,
                    900 => st.absolute = true,
                    910 => st.absolute = false,
                    920 => {
                        g92 = true;
                        moves_axes = false;
                    }
                    // Dwell, home, coordinate-system data: their numbers aren't a move.
                    40 | 100 | 280 | 300 => moves_axes = false,
                    _ => {}
                },
                'M' => match v.round() as i32 {
                    3 | 4 => st.laser = true,
                    5 => st.laser = false,
                    0 | 1 => pauses += 1,
                    6 => tool_changes += 1,
                    _ => {}
                },
                'S' => {
                    st.s = v;
                    p.max_s = p.max_s.max(v);
                }
                'F' => st.feed = v * st.unit,
                'X' => x = Some(v),
                'Y' => y = Some(v),
                'Z' => has_z = true,
                'I' => i = Some(v),
                'J' => j = Some(v),
                'R' => r = Some(v),
                _ => {}
            }
        }
        if !moves_axes {
            continue;
        }
        if has_z && st.motion.is_some() {
            z_moves += 1;
        }
        if x.is_none() && y.is_none() {
            continue;
        }
        let Some(motion) = st.motion else { continue };
        let target = |cur: f64, v: Option<f64>| match v {
            Some(v) if st.absolute => v * st.unit,
            Some(v) => cur + v * st.unit,
            None => cur,
        };
        let to = [target(st.pos[0], x), target(st.pos[1], y)];
        let from = st.pos;
        let cut = motion != 0 && st.laser && st.s > 0.0;
        if cut && st.feed <= 0.0 {
            no_feed = true;
        }
        let speed = if motion == 0 {
            limits.rapid
        } else if st.feed > 0.0 {
            st.feed
        } else {
            limits.rapid
        };
        let add = |a: P2, b: P2, p: &mut Program| {
            p.segments.push(Segment {
                from: a,
                to: b,
                cut,
                line: index,
            });
            grow(&mut p.bounds, a);
            grow(&mut p.bounds, b);
            if cut {
                grow(&mut p.cut_bounds, a);
                grow(&mut p.cut_bounds, b);
            }
        };
        match motion {
            2 | 3 if !other_planes => {
                let ccw = motion == 3;
                let centre = match (i, j, r) {
                    (_, _, Some(r)) => radius_centre(from, to, r * st.unit, ccw),
                    (i, j, None) => Some([
                        from[0] + i.unwrap_or(0.0) * st.unit,
                        from[1] + j.unwrap_or(0.0) * st.unit,
                    ]),
                };
                match centre {
                    Some(c) => {
                        let pts = arc_points(from, to, c, ccw);
                        let len: f64 = pts.windows(2).map(|w| dist(w[0], w[1])).sum();
                        p.seconds += len / speed * 60.0;
                        for w in pts.windows(2) {
                            add(w[0], w[1], &mut p);
                        }
                        for e in arc_extremes(from, to, c, ccw) {
                            grow(&mut p.bounds, e);
                            if cut {
                                grow(&mut p.cut_bounds, e);
                            }
                        }
                    }
                    None => {
                        p.seconds += dist(from, to) / speed * 60.0;
                        add(from, to, &mut p);
                    }
                }
            }
            _ => {
                p.seconds += dist(from, to) / speed * 60.0;
                add(from, to, &mut p);
            }
        }
        st.pos = to;
    }

    let mut checks = Vec::new();
    let mut check = |severity, text: String| checks.push(Check { severity, text });
    if p.max_s > limits.s_max + 1e-9 {
        check(
            Severity::Danger,
            format!(
                "S{} is above the laser's full power (S{}): this looks like a router program. A laser runs it at full power on every cutting move.",
                fmt(p.max_s),
                fmt(limits.s_max)
            ),
        );
    }
    if tool_changes > 0 {
        check(
            Severity::Danger,
            format!(
                "It has {tool_changes} tool change{} (M6): a router program, not a laser one.",
                plural(tool_changes)
            ),
        );
    }
    if z_moves > 0 {
        check(
            Severity::Warning,
            format!(
                "{z_moves} line{} move Z; the D1 Pro has no Z axis, so focus is set by hand.",
                plural(z_moves)
            ),
        );
    }
    if !p.segments.iter().any(|s| s.cut) && !p.segments.is_empty() {
        check(
            Severity::Warning,
            "No move fires the laser (no M3 or M4 with an S above 0).".into(),
        );
    }
    if no_feed {
        check(
            Severity::Warning,
            "A cutting move has no feed rate (F) set before it.".into(),
        );
    }
    if pauses > 0 {
        check(
            Severity::Note,
            format!(
                "It pauses {pauses} time{} (M0/M1): press Resume to go on.",
                plural(pauses)
            ),
        );
    }
    if realtime > 0 {
        check(
            Severity::Warning,
            format!(
                "{realtime} line{} held ?, ! or ~ outside a comment; they were taken out, since GRBL acts on them at once.",
                plural(realtime)
            ),
        );
    }
    if !long_lines.is_empty() {
        check(
            Severity::Danger,
            format!(
                "Line {} is longer than the controller's {} characters.",
                list(&long_lines),
                limits.max_line
            ),
        );
    }
    if !unread.is_empty() {
        check(
            Severity::Warning,
            format!(
                "Line {} can't be read; it is sent as it is and the controller will likely refuse it.",
                list(&unread)
            ),
        );
    }
    if other_planes {
        check(
            Severity::Note,
            "It has arcs outside the XY plane (G18/G19); the drawing shows them as straight lines."
                .into(),
        );
    }
    if g92 {
        check(
            Severity::Note,
            "It sets its own origin (G92): the drawing and bounds may not match the machine."
                .into(),
        );
    }
    if let Some(b) = p.frame_bounds()
        && limits.area[0] > 0.0
        && (b.width() > limits.area[0] + 1e-6 || b.height() > limits.area[1] + 1e-6)
    {
        check(
            Severity::Warning,
            format!(
                "It is {} x {} mm; the work area is {} x {} mm.",
                fmt(b.width()),
                fmt(b.height()),
                fmt(limits.area[0]),
                fmt(limits.area[1])
            ),
        );
    }
    p.checks = checks;
    p
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// "12", "12 and 40", "12, 40 and 3 more".
fn list(lines: &[usize]) -> String {
    match lines {
        [a] => a.to_string(),
        [a, b] => format!("{a} and {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
        [] => String::new(),
    }
}

fn dist(a: P2, b: P2) -> f64 {
    ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt()
}

/// The centre of an arc given by its radius (`R`; negative: the long way round).
fn radius_centre(a: P2, b: P2, r: f64, ccw: bool) -> Option<P2> {
    let d = dist(a, b);
    if d < 1e-9 || d > 2.0 * r.abs() + 1e-6 {
        return None;
    }
    let h = (r * r - d * d / 4.0).max(0.0).sqrt();
    let m = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let u = [(b[0] - a[0]) / d, (b[1] - a[1]) / d];
    // Left of a→b for a counter-clockwise short arc, right for clockwise; R < 0 swaps.
    let left = ccw == (r > 0.0);
    let s = if left { 1.0 } else { -1.0 };
    Some([m[0] - s * u[1] * h, m[1] + s * u[0] * h])
}

/// The angle swept from a to b round c, positive, in the arc's direction. A full circle when
/// they meet.
fn sweep(a: P2, b: P2, c: P2, ccw: bool) -> (f64, f64) {
    let a0 = (a[1] - c[1]).atan2(a[0] - c[0]);
    let a1 = (b[1] - c[1]).atan2(b[0] - c[0]);
    let mut d = if ccw { a1 - a0 } else { a0 - a1 };
    while d <= 1e-9 {
        d += TAU;
    }
    (a0, d.min(TAU))
}

/// Points along an arc, about every 3 degrees (at least 4 pieces).
fn arc_points(a: P2, b: P2, c: P2, ccw: bool) -> Vec<P2> {
    let r = dist(a, c);
    let (a0, d) = sweep(a, b, c, ccw);
    let n = ((d / (PI / 60.0)).ceil() as usize).max(4);
    let s = if ccw { 1.0 } else { -1.0 };
    let mut pts: Vec<P2> = (0..n)
        .map(|k| {
            let t = a0 + s * d * k as f64 / n as f64;
            [c[0] + r * t.cos(), c[1] + r * t.sin()]
        })
        .collect();
    pts.push(b);
    pts
}

/// The points of an arc furthest left, right, down and up that it passes (its ends aside).
fn arc_extremes(a: P2, b: P2, c: P2, ccw: bool) -> Vec<P2> {
    let r = dist(a, c);
    let (a0, d) = sweep(a, b, c, ccw);
    let mut out = vec![a, b];
    for k in 0..4 {
        let q = k as f64 * FRAC_PI_2;
        // How far round from the start, in the arc's direction, the axis direction q lies.
        let mut off = if ccw { q - a0 } else { a0 - q };
        off = off.rem_euclid(TAU);
        if off <= d {
            out.push([c[0] + r * q.cos(), c[1] + r * q.sin()]);
        }
    }
    out
}

/// Lines that trace a box with the laser off (`power_s` 0) or at a low power: for checking
/// where the job lands on the material. Ends where it began, at the lower left corner.
pub fn frame_lines(b: &Bounds, feed: f64, power_s: f64) -> Vec<String> {
    let (x0, y0, x1, y1) = (fmt(b.min[0]), fmt(b.min[1]), fmt(b.max[0]), fmt(b.max[1]));
    let f = fmt(feed.max(1.0));
    let mut v = vec![
        "G21G90".to_string(),
        "M5S0".to_string(),
        format!("G0X{x0}Y{y0}"),
    ];
    if power_s > 0.0 {
        // Constant power, so a slow corner doesn't dim it.
        v.push(format!("M3S{}", fmt(power_s)));
    }
    v.push(format!("G1X{x1}Y{y0}F{f}"));
    v.push(format!("G1X{x1}Y{y1}"));
    v.push(format!("G1X{x0}Y{y1}"));
    v.push(format!("G1X{x0}Y{y0}"));
    v.push("M5S0".to_string());
    v
}

/// Turn the pointer on: the laser lit at `power_s`, standing still, to show where the head is.
/// GRBL's laser mode ($32=1) lights a stationary laser only in constant power (M3) with a feed
/// motion mode (G1) in effect, so this sets G1 with no move, then M3.
pub fn pointer_on_lines(power_s: f64) -> Vec<String> {
    vec!["G21G90".to_string(), "G1F1000".to_string(), format!("M3S{}", fmt(power_s.max(0.0)))]
}

/// Turn the pointer off.
pub fn pointer_off_lines() -> Vec<String> {
    vec!["M5S0".to_string()]
}

/// Frame with the pointer: the box traced at the pointer's power, which stays on at the end
/// (back at the lower left corner) instead of going off.
pub fn frame_with_pointer(b: &Bounds, feed: f64, power_s: f64) -> Vec<String> {
    let mut v = frame_lines(b, feed, power_s.max(0.0));
    v.pop();
    v.push(format!("M3S{}", fmt(power_s.max(0.0))));
    v
}

/// A jog move, `dx`/`dy` mm from where the head is, at `feed` mm/min (GRBL 1.1's `$J=`).
pub fn jog_line(dx: f64, dy: f64, feed: f64) -> String {
    format!("$J=G21G91X{}Y{}F{}", fmt(dx), fmt(dy), fmt(feed.max(1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn comments_spaces_and_blank_lines_go() {
        let p = read(
            "( LASER program )\n%\ng21 g90 ; mm\n\nM4 S0\nG1 X10 Y0 S500 F1200 (edge)\n",
            &Limits::default(),
        );
        assert_eq!(p.lines, vec!["G21G90", "M4S0", "G1X10Y0S500F1200"]);
        assert_eq!(p.file_lines, vec![3, 5, 6]);
    }

    #[test]
    fn the_material_comes_from_carvepaths_comment() {
        let p = read("( Laser Profile 2 )\n( Material: X -50.000 to 50.000, Y 0.000 to 80.000 mm )\nG21G90\nG1X1Y1S10F600\n", &Limits::default());
        let m = p.material.unwrap_or(Bounds::at([0.0, 0.0]));
        assert_eq!((m.min, m.max), ([-50.0, 0.0], [50.0, 80.0]));
        assert_eq!(p.lines, vec!["G21G90", "G1X1Y1S10F600"]);
        // Without it, or with one that can't be read: none.
        assert!(read("G1X1Y1S10F600\n", &Limits::default()).material.is_none());
        assert!(read("( Material: plywood )\n", &Limits::default()).material.is_none());
        assert!(read("( Material: X 5 to 1, Y 0 to 1 mm )\n", &Limits::default()).material.is_none());
    }

    #[test]
    fn a_square_cut_has_its_bounds_and_no_checks() {
        let p = read(
            "G21G90\nM4S0\nG0X5Y5\nG1X35Y5S600F1500\nG1X35Y35\nG1X5Y35\nG1X5Y5\nM5\n",
            &Limits::default(),
        );
        let b = p.cut_bounds.unwrap_or(Bounds::at([0.0, 0.0]));
        assert_eq!((b.min, b.max), ([5.0, 5.0], [35.0, 35.0]));
        // The travel from 0,0 counts in the bounds of every move but not the cut's.
        assert_eq!(p.bounds.map(|b| b.min), Some([0.0, 0.0]));
        assert!(p.checks.is_empty(), "{:?}", p.checks);
        assert_eq!(p.segments.iter().filter(|s| s.cut).count(), 4);
        // 120 mm at 1500 mm/min, plus the travel.
        assert!(p.seconds > 4.8 && p.seconds < 5.0, "{}", p.seconds);
    }

    #[test]
    fn a_router_program_is_a_danger() {
        let p = read(
            "G21G90G17\nG0Z5\nT1M6\nM3S18000\nG1Z-1F300\nG1X10F1000\nM5\nM30\n",
            &Limits::default(),
        );
        assert!(p.needs_confirmation());
        assert!(p.checks.iter().any(|c| c.text.contains("S18000")));
        assert!(p.checks.iter().any(|c| c.text.contains("tool change")));
        assert!(p.checks.iter().any(|c| c.text.contains("Z")));
    }

    #[test]
    fn inches_are_read_as_mm() {
        let p = read("G20G90\nM4S100F10\nG1X1Y2\n", &Limits::default());
        let b = p.cut_bounds.unwrap_or(Bounds::at([0.0, 0.0]));
        assert!(close(b.max[0], 25.4) && close(b.max[1], 50.8));
    }

    #[test]
    fn relative_moves_add_up() {
        let p = read(
            "G91\nM4S100F600\nG1X10\nG1Y10\nG1X-10\n",
            &Limits::default(),
        );
        let b = p.cut_bounds.unwrap_or(Bounds::at([0.0, 0.0]));
        assert_eq!((b.min, b.max), ([0.0, 0.0], [10.0, 10.0]));
    }

    #[test]
    fn a_full_circle_reaches_all_four_sides() {
        // A 10 mm radius circle round 20,20, starting at its right.
        let p = read("M4S300F900\nG0X30Y20\nG2X30Y20I-10J0\n", &Limits::default());
        let b = p.cut_bounds.unwrap_or(Bounds::at([0.0, 0.0]));
        assert!(
            close(b.min[0], 10.0)
                && close(b.max[0], 30.0)
                && close(b.min[1], 10.0)
                && close(b.max[1], 30.0),
            "{b:?}"
        );
    }

    #[test]
    fn a_quarter_arc_bulges_only_where_it_goes() {
        // Counter-clockwise from 10,0 to 0,10 round the origin: through 45 degrees, no extremes
        // beyond its ends, and bulging out past the chord.
        let p = read("M4S300F900\nG0X10Y0\nG3X0Y10I-10J0\n", &Limits::default());
        let b = p.cut_bounds.unwrap_or(Bounds::at([0.0, 0.0]));
        assert!(
            close(b.min[0], 0.0)
                && close(b.max[0], 10.0)
                && close(b.min[1], 0.0)
                && close(b.max[1], 10.0),
            "{b:?}"
        );
        // Clockwise the other way: three quarters, out to -10 on both axes.
        let p = read("M4S300F900\nG0X10Y0\nG2X0Y10I-10J0\n", &Limits::default());
        let b = p.cut_bounds.unwrap_or(Bounds::at([0.0, 0.0]));
        assert!(close(b.min[0], -10.0) && close(b.min[1], -10.0), "{b:?}");
    }

    #[test]
    fn radius_arcs_find_their_centre() {
        // A half circle of radius 10 from 0,0 to 20,0, clockwise: over the top.
        let p = read("M4S300F900\nG0X0Y0\nG2X20Y0R10\n", &Limits::default());
        let b = p.cut_bounds.unwrap_or(Bounds::at([0.0, 0.0]));
        assert!(close(b.max[1], 10.0) && close(b.min[1], 0.0), "{b:?}");
    }

    #[test]
    fn real_time_characters_are_taken_out() {
        let p = read("G1X1?\n", &Limits::default());
        assert_eq!(p.lines, vec!["G1X1"]);
        assert!(p.checks.iter().any(|c| c.severity == Severity::Warning));
    }

    #[test]
    fn long_lines_are_refused() {
        let long = format!("G1X{}", "1".repeat(100));
        let p = read(&long, &Limits::default());
        assert!(p.needs_confirmation());
    }

    #[test]
    fn too_big_for_the_bed_warns() {
        let p = read("M4S100F600\nG1X500Y10\n", &Limits::default());
        assert!(p.checks.iter().any(|c| c.text.contains("work area")));
    }

    #[test]
    fn a_frame_goes_round_and_ends_off() {
        let b = Bounds {
            min: [5.0, 5.0],
            max: [35.0, 25.5],
        };
        let v = frame_lines(&b, 3000.0, 0.0);
        assert_eq!(
            v,
            vec![
                "G21G90",
                "M5S0",
                "G0X5Y5",
                "G1X35Y5F3000",
                "G1X35Y25.5",
                "G1X5Y25.5",
                "G1X5Y5",
                "M5S0"
            ]
        );
        let lit = frame_lines(&b, 3000.0, 10.0);
        assert!(lit.contains(&"M3S10".to_string()));
        // Framed with the laser off, it draws nothing.
        let p = read(&v.join("\n"), &Limits::default());
        assert!(!p.segments.iter().any(|s| s.cut));
    }

    #[test]
    fn the_pointer_lights_standing_still_and_frames_with_it() {
        assert_eq!(pointer_on_lines(10.0), ["G21G90", "G1F1000", "M3S10"]);
        assert_eq!(pointer_off_lines(), ["M5S0"]);
        let b = Bounds { min: [5.0, 5.0], max: [35.0, 25.5] };
        let v = frame_with_pointer(&b, 3000.0, 10.0);
        assert_eq!(v[..4], ["G21G90", "M5S0", "G0X5Y5", "M3S10"]);
        assert_eq!(v.last().map(String::as_str), Some("M3S10"), "still on at the end");
        assert_eq!(v.iter().filter(|l| l.starts_with("G1")).count(), 4);
        // Low power: within the checks, nothing a router would send.
        let p = read(&v.join("\n"), &Limits::default());
        assert!(!p.needs_confirmation());
    }

    #[test]
    fn jog_lines() {
        assert_eq!(jog_line(10.0, 0.0, 3000.0), "$J=G21G91X10Y0F3000");
        assert_eq!(jog_line(-0.1, 1.0, 600.0), "$J=G21G91X-0.1Y1F600");
    }
}
