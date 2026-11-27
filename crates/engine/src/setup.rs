//! The job's setup, kept in the design next to its toolpath list: the material and where the
//! machine's zero is on it (Job Setup), and how the program moves the machine (Machine Setup).
//!
//! Toolpaths are computed in design coordinates with Z0 on the material top. [`place`] moves
//! them into the machine's coordinates; [`Post`] says how the program is written.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ops::Operation;

/// Where the setup lives in the design's metadata.
pub const METADATA_KEY: &str = "org.carvepath.setup";

/// Which point of the material is X0 Y0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Datum {
    #[default]
    LowerLeft,
    LowerRight,
    UpperLeft,
    UpperRight,
    Center,
}

/// Where Z0 is: the top of the material, or the machine bed (the material's underside).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ZZero {
    #[default]
    Surface,
    Bed,
}

/// The material and where the machine's zero is on it.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct JobSetup {
    /// Material size along X and Y, and its thickness, mm.
    pub width: f64,
    pub height: f64,
    pub thickness: f64,
    /// The material's lower-left corner in the design, mm.
    pub x: f64,
    pub y: f64,
    pub datum: Datum,
    /// X0 Y0 is this far from the datum point, mm.
    pub offset_x: f64,
    pub offset_y: f64,
    pub z_zero: ZZero,
}

impl Default for JobSetup {
    fn default() -> Self {
        JobSetup { width: 300.0, height: 200.0, thickness: 18.0, x: 0.0, y: 0.0, datum: Datum::LowerLeft, offset_x: 0.0, offset_y: 0.0, z_zero: ZZero::Surface }
    }
}

impl JobSetup {
    /// X0 Y0 in design coordinates.
    pub fn origin(&self) -> [f64; 2] {
        let (fx, fy) = match self.datum {
            Datum::LowerLeft => (0.0, 0.0),
            Datum::LowerRight => (1.0, 0.0),
            Datum::UpperLeft => (0.0, 1.0),
            Datum::UpperRight => (1.0, 1.0),
            Datum::Center => (0.5, 0.5),
        };
        [self.x + fx * self.width + self.offset_x, self.y + fy * self.height + self.offset_y]
    }
    /// What to add to a Z measured from the material top to get machine Z.
    pub fn z_shift(&self) -> f64 {
        match self.z_zero {
            ZZero::Surface => 0.0,
            ZZero::Bed => self.thickness,
        }
    }
    pub fn check(&self) -> Result<(), String> {
        for (v, what) in [(self.width, "width"), (self.height, "height"), (self.thickness, "thickness")] {
            if !(v.is_finite() && v > 0.0) {
                return Err(format!("the material {what} must be more than 0"));
            }
        }
        for v in [self.x, self.y, self.offset_x, self.offset_y] {
            if !v.is_finite() {
                return Err("positions must be numbers".into());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Units {
    #[default]
    Mm,
    Inch,
}

/// How a tool change is written: a pause (M0) for a manual change, which GRBL needs, or a
/// T.. M6 for a machine that changes tools itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolChange {
    #[default]
    Pause,
    M6,
}

/// How the program moves the machine.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct MachineSetup {
    /// Rapid moves happen this far above the material top, mm.
    pub safe_z: f64,
    /// Home: where the program starts and, with `return_home`, ends. X and Y from X0 Y0; Z above
    /// the material top, mm.
    pub home_x: f64,
    pub home_y: f64,
    pub home_z: f64,
    pub return_home: bool,
    pub units: Units,
    pub tool_change: ToolChange,
    /// Wait after starting the spindle, seconds.
    pub spindle_delay_s: f64,
}

impl Default for MachineSetup {
    fn default() -> Self {
        MachineSetup { safe_z: 5.0, home_x: 0.0, home_y: 0.0, home_z: 20.0, return_home: true, units: Units::Mm, tool_change: ToolChange::Pause, spindle_delay_s: 0.0 }
    }
}

impl MachineSetup {
    pub fn check(&self) -> Result<(), String> {
        if !(self.safe_z.is_finite() && self.safe_z > 0.0) {
            return Err("safe Z must be above the material (more than 0)".into());
        }
        if !(self.home_z.is_finite() && self.home_z > 0.0) {
            return Err("home Z must be above the material (more than 0)".into());
        }
        if !(self.home_x.is_finite() && self.home_y.is_finite()) {
            return Err("the home position must be numbers".into());
        }
        if !(self.spindle_delay_s.is_finite() && (0.0..=600.0).contains(&self.spindle_delay_s)) {
            return Err("the spindle wait must be 0 to 600 seconds".into());
        }
        Ok(())
    }
}

/// Both halves, as kept in the design. Either may be missing: toolpaths then keep the design's
/// own XY and Z0 on the material top, and the program the built-in defaults.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
pub struct Setup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<JobSetup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineSetup>,
}

/// The setup from the design's metadata object.
pub fn stored(metadata: &Value) -> Setup {
    metadata.get(METADATA_KEY).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default()
}

/// The setup from a `document.metadata` or `document.inspect` reply as text, without parsing the
/// rest of it (kept images can make the reply large, and a dialog hook has a small budget).
pub fn stored_in_reply(reply: &str) -> Setup {
    let key = format!("\"{METADATA_KEY}\"");
    let Some(at) = reply.find(&key) else { return Setup::default() };
    let rest = reply[at + key.len()..].trim_start();
    let Some(rest) = rest.strip_prefix(':') else { return Setup::default() };
    serde_json::Deserializer::from_str(rest).into_iter::<Setup>().next().and_then(Result::ok).unwrap_or_default()
}

/// Move operations from design coordinates (Z0 on the material top) to the machine's.
pub fn place(ops: &mut [Operation], job: &JobSetup) {
    let [x0, y0] = job.origin();
    let dz = job.z_shift();
    for o in ops {
        for p in &mut o.passes {
            for m in &mut p.moves {
                m.to[0] -= x0;
                m.to[1] -= y0;
                m.to[2] += dz;
            }
        }
    }
}

/// Warnings about the job against its material: cuts through the bottom, or outside it.
pub fn check_against(ops: &[Operation], job: &JobSetup) -> Vec<String> {
    let mut notes = Vec::new();
    for o in ops {
        let deepest = o.deepest();
        if deepest > job.thickness + 1e-6 {
            notes.push(format!("{} cuts {:.2} mm into the bed (the material is {:.2} mm thick)", o.name, deepest - job.thickness, job.thickness));
        }
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in &o.passes {
            for m in &p.moves {
                if m.rapid {
                    continue;
                }
                for i in 0..2 {
                    lo[i] = lo[i].min(m.to[i]);
                    hi[i] = hi[i].max(m.to[i]);
                }
            }
        }
        if lo[0] <= hi[0] {
            let tol = 1e-3;
            let out = lo[0] < job.x - tol || lo[1] < job.y - tol || hi[0] > job.x + job.width + tol || hi[1] > job.y + job.height + tol;
            if out {
                notes.push(format!("{} goes outside the material (it spans X {:.1} to {:.1}, Y {:.1} to {:.1} in the design)", o.name, lo[0], hi[0], lo[1], hi[1]));
            }
        }
    }
    notes
}

/// How the program is written, in machine coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct Post {
    /// Rapid height, machine Z, mm.
    pub safe_z: f64,
    /// Start and end position, machine coordinates, mm; `None`: no home moves.
    pub home: Option<[f64; 3]>,
    pub return_home: bool,
    pub units: Units,
    pub tool_change: ToolChange,
    pub spindle_delay_s: f64,
    /// What Z0 is, for the program's comments.
    pub z_zero: ZZero,
    /// Machine Z of the material top (0, or the thickness with Z0 on the bed), for depths.
    pub surface_z: f64,
}

impl Post {
    /// The program as Carvepath has always written it: mm, Z0 on the material top, no home moves.
    pub fn plain(safe_z: f64) -> Post {
        Post { safe_z, home: None, return_home: false, units: Units::Mm, tool_change: ToolChange::Pause, spindle_delay_s: 0.0, z_zero: ZZero::Surface, surface_z: 0.0 }
    }
    /// From the design's setup; `fallback_safe_z` when there is no Machine Setup.
    pub fn from_setup(setup: &Setup, fallback_safe_z: f64) -> Post {
        let job = setup.job;
        let dz = job.map_or(0.0, |j| j.z_shift());
        let z_zero = job.map_or(ZZero::Surface, |j| j.z_zero);
        match setup.machine {
            None => Post { safe_z: fallback_safe_z + dz, z_zero, surface_z: dz, ..Post::plain(fallback_safe_z) },
            Some(m) => Post {
                safe_z: m.safe_z + dz,
                home: Some([m.home_x, m.home_y, m.home_z + dz]),
                return_home: m.return_home,
                units: m.units,
                tool_change: m.tool_change,
                spindle_delay_s: m.spindle_delay_s,
                z_zero,
                surface_z: dz,
            },
        }
    }
}
