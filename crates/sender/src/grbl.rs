//! What a GRBL controller says back, and the real-time bytes it acts on at once.

/// Real-time commands: sent alone, acted on the moment they arrive, never acknowledged.
pub const STATUS: u8 = b'?';
pub const HOLD: u8 = b'!';
pub const RESUME: u8 = b'~';
/// Soft reset (Ctrl-X): stops at once and turns the laser off.
pub const RESET: u8 = 0x18;

/// A status report: `<Idle|MPos:1.000,2.000,0.000|FS:0,0>` (GRBL 1.1), or the older
/// `<Idle,MPos:1.000,2.000,0.000,WPos:...>`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    /// "Idle", "Run", "Hold:0", "Jog", "Alarm", "Door:1", "Home", "Check", "Sleep".
    pub state: String,
    pub mpos: Option<[f64; 3]>,
    pub wpos: Option<[f64; 3]>,
    /// Work coordinate offset (sent now and then, not in every report).
    pub wco: Option<[f64; 3]>,
    /// Feed, mm/min, and the laser's S.
    pub feed: Option<f64>,
    pub power: Option<f64>,
}

impl Status {
    /// The state without its sub-code: "Hold" for "Hold:0".
    pub fn base(&self) -> &str {
        self.state.split(':').next().unwrap_or("")
    }
    /// Where the head is in work coordinates, given the last offset reported.
    pub fn work(&self, wco: Option<[f64; 3]>) -> Option<[f64; 3]> {
        self.wpos.or_else(|| {
            let m = self.mpos?;
            let o = self.wco.or(wco).unwrap_or([0.0; 3]);
            Some([m[0] - o[0], m[1] - o[1], m[2] - o[2]])
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    Ok,
    Error(u32),
    Alarm(u32),
    Status(Status),
    /// The greeting after a reset: "Grbl 1.1h ['$' for help]".
    Welcome(String),
    /// Anything else: `[MSG:...]`, settings, `$I` replies.
    Other(String),
}

fn coords(text: &str) -> Option<[f64; 3]> {
    let mut v = [0.0; 3];
    let mut n = 0;
    for (k, part) in text.split(',').take(3).enumerate() {
        v[k] = part.trim().parse().ok()?;
        n += 1;
    }
    (n >= 2).then_some(v)
}

fn status(body: &str) -> Status {
    let mut s = Status::default();
    if body.contains('|') {
        let mut parts = body.split('|');
        s.state = parts.next().unwrap_or("").to_string();
        for part in parts {
            let (key, value) = part.split_once(':').unwrap_or((part, ""));
            match key {
                "MPos" => s.mpos = coords(value),
                "WPos" => s.wpos = coords(value),
                "WCO" => s.wco = coords(value),
                "FS" | "F" => {
                    let mut it = value.split(',');
                    s.feed = it.next().and_then(|f| f.parse().ok());
                    s.power = it.next().and_then(|f| f.parse().ok());
                }
                _ => {}
            }
        }
    } else {
        // GRBL 0.9: `Idle,MPos:1.000,2.000,0.000,WPos:1.000,2.000,0.000`.
        s.state = body.split(',').next().unwrap_or("").to_string();
        let grab = |key: &str| -> Option<[f64; 3]> {
            let at = body.find(key)? + key.len();
            let rest = &body[at..];
            let nums: Vec<&str> = rest.split(',').take(3).collect();
            coords(&nums.join(","))
        };
        s.mpos = grab("MPos:");
        s.wpos = grab("WPos:");
    }
    s
}

/// Read one line from the controller (without its line ending).
pub fn parse(line: &str) -> Reply {
    let line = line.trim();
    if line.eq_ignore_ascii_case("ok") {
        return Reply::Ok;
    }
    if let Some(code) = line.strip_prefix("error:") {
        return Reply::Error(code.trim().parse().unwrap_or(0));
    }
    if let Some(code) = line.strip_prefix("ALARM:") {
        return Reply::Alarm(code.trim().parse().unwrap_or(0));
    }
    if let Some(body) = line.strip_prefix('<').and_then(|b| b.strip_suffix('>')) {
        return Reply::Status(status(body));
    }
    if line.starts_with("Grbl ") || line.starts_with("GrblHAL ") {
        return Reply::Welcome(line.to_string());
    }
    Reply::Other(line.to_string())
}

/// What a GRBL 1.1 error code means.
pub fn error_text(code: u32) -> &'static str {
    match code {
        1 => "a word has no letter",
        2 => "a number is missing or can't be read",
        3 => "the $ system command isn't known",
        8 => "it can't run while the machine is busy (not Idle)",
        9 => "G-code is locked out in Alarm or Jog: home or unlock ($X) first",
        15 => "the jog goes past the machine's travel",
        16 => "the jog command is malformed",
        20 => "an unsupported or unknown G-code command",
        22 => "no feed rate (F) is set",
        24 | 25 => "two commands on one line need the same axis words",
        26 => "a motion command has no axis words",
        33 => "the arc or move target is invalid",
        _ => "see the GRBL error codes",
    }
}

/// What a GRBL 1.1 alarm code means.
pub fn alarm_text(code: u32) -> &'static str {
    match code {
        1 => "hard limit hit: position lost, home again",
        2 => "the move goes past the machine's travel",
        3 => "reset while moving: position may be lost, home again",
        8 | 9 => "homing failed: a limit switch wasn't found",
        _ => "see the GRBL alarm codes",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies() {
        assert_eq!(parse("ok\r"), Reply::Ok);
        assert_eq!(parse("error:20"), Reply::Error(20));
        assert_eq!(parse("ALARM:3"), Reply::Alarm(3));
        assert!(matches!(
            parse("Grbl 1.1h ['$' for help]"),
            Reply::Welcome(_)
        ));
        assert_eq!(
            parse("[MSG:'$H'|'$X' to unlock]"),
            Reply::Other("[MSG:'$H'|'$X' to unlock]".into())
        );
    }

    #[test]
    fn grbl_1_1_status() {
        let Reply::Status(s) =
            parse("<Run|MPos:12.500,3.000,0.000|FS:1200,600|WCO:2.000,1.000,0.000>")
        else {
            panic!("not a status")
        };
        assert_eq!(s.base(), "Run");
        assert_eq!(s.mpos, Some([12.5, 3.0, 0.0]));
        assert_eq!((s.feed, s.power), (Some(1200.0), Some(600.0)));
        assert_eq!(s.work(None), Some([10.5, 2.0, 0.0]));
    }

    #[test]
    fn two_axis_and_old_style_status() {
        let Reply::Status(s) = parse("<Hold:0|MPos:1.000,2.000|FS:0,0>") else {
            panic!("not a status")
        };
        assert_eq!(s.base(), "Hold");
        assert_eq!(s.mpos, Some([1.0, 2.0, 0.0]));
        let Reply::Status(s) = parse("<Idle,MPos:1.000,2.000,0.000,WPos:0.500,1.000,0.000>") else {
            panic!("not a status")
        };
        assert_eq!(s.state, "Idle");
        assert_eq!(s.wpos, Some([0.5, 1.0, 0.0]));
    }
}
