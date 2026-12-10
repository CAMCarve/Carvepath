//! SolidCraft exporter: "Export G-code", into a folder or a .zip.
//! Writes the design's Carvepath toolpaths, recomputed from their sketches and models as they are
//! now, as GRBL-style G-code in the machine's coordinates (from the Job and Machine Setup): a file
//! per toolpath, per run of a tool, or one for the whole job, each named after its toolpaths.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo))]

wit_bindgen::generate!({ world: "carvepath-exporter", path: "../../wit" });

use carvepath_engine::job::Job;
use carvepath_engine::ops::Operation;
use carvepath_engine::setup::{Setup, Side};
use craft::plugin::commands;
use craft::plugin::types::{CommandFailure, FieldFailure, PluginError};
use serde_json::{Value, json};

struct Exporter;

fn bad(field: &str, reason: impl Into<String>) -> PluginError {
    PluginError::InvalidInput(FieldFailure { field: field.into(), reason: reason.into() })
}

/// A host error as a sentence for the user (its Debug form is for logs). The plugin has the same
/// function over its own generated `PluginError`.
fn error_text(e: &PluginError) -> String {
    match e {
        PluginError::CommandFailed(f) => format!("{} failed: {}", f.command, f.reason),
        PluginError::InvalidInput(f) | PluginError::InvalidManifest(f) => format!("{}: {}", f.field, f.reason),
        PluginError::PermissionDenied(s) | PluginError::LimitExceeded(s) | PluginError::Trap(s) | PluginError::Unsupported(s) => s.clone(),
        PluginError::Cancelled => "cancelled".into(),
    }
}

fn run(cmd: &str, params: Value) -> Result<Value, PluginError> {
    let reply = commands::run(cmd, &params.to_string())?;
    serde_json::from_str(&reply)
        .map_err(|e| PluginError::CommandFailed(CommandFailure { command: cmd.into(), reason: format!("reply is not JSON: {e}") }))
}

/// What the design keeps for export: its toolpaths, its metadata (where kept height maps and
/// images live, across several keys) and its setup.
struct Stored {
    job: Job,
    meta: Value,
    setup: Setup,
    /// The design's name, for a whole job's file.
    design: String,
}

/// The design's toolpath list, if it has one with entries.
fn stored_job() -> Result<Option<Stored>, PluginError> {
    // Exporters may only read the design: document.inspect carries its metadata.
    let mut doc = run("document.inspect", json!({ "timeline": false, "bodies": false }))?;
    let setup = carvepath_engine::setup::stored(&doc["metadata"]);
    let mut job: Job = match carvepath_engine::job::stored(&doc["metadata"]) {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| bad("toolpaths", format!("the design's toolpath list can't be read: {e}")))?,
    };
    // A toolpath whose drawing was deleted is deleted.
    job.drop_undrawn(&carvepath_engine::job::sketch_names(&doc));
    let meta = doc["metadata"].take();
    let design = doc["name"].as_str().unwrap_or_default().to_string();
    Ok((!job.toolpaths.is_empty()).then_some(Stored { job, meta, setup, design }))
}

/// Operations, each with the side it cuts and its toolpath's name.
type SideOps = Vec<(Operation, Side, String)>;

/// The chosen toolpaths' operations in cutting order, recomputed from the sketches and models as
/// they are now, each with the side it cuts and its toolpath's name, turned to the machine's
/// axes; and the toolpath names asked for.
fn job_ops(st: &Stored, options: &Value) -> Result<(SideOps, Vec<String>), PluginError> {
    let Stored { job, meta, setup, .. } = st;
    let wanted: Vec<String> = options
        .get("toolpaths")
        .and_then(Value::as_str)
        .map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())
        .unwrap_or_default();
    for w in &wanted {
        if !job.toolpaths.iter().any(|t| &t.name == w) {
            let names: Vec<&str> = job.toolpaths.iter().map(|t| t.name.as_str()).collect();
            return Err(bad("toolpaths", format!("no toolpath called '{w}' (the design has: {})", names.join(", "))));
        }
    }
    // Operations with the side they cut: from the sketch's facing (up: side 1, down: side 2).
    let mut ops: SideOps = Vec::new();
    let mut models = carvepath_engine::job::Models::new();
    for def in job.toolpaths.iter().filter(|t| wanted.is_empty() || wanted.contains(&t.name)) {
        let (o, side) = carvepath_engine::job::rebuild(def, meta, setup, &mut models, |cmd, params| {
            run(cmd, params).map_err(|e| carvepath_engine::Error(format!("{cmd}: {}", error_text(&e))))
        })
        .map_err(|e| bad("toolpaths", e.0))?;
        ops.extend(o.into_iter().map(|o| (o, side, def.name.clone())));
    }
    let double = setup.job.is_some_and(|j| j.double_sided());
    if setup.job.is_some()
        && !double
        && let Some((_, _, name)) = ops.iter().find(|(_, s, _)| *s == Side::Two)
    {
        return Err(bad(
            "toolpaths",
            format!("{name} is on the underside of the material (its sketch faces down); set the Job Setup's job type to double sided to cut it"),
        ));
    }
    Ok((ops, wanted))
}

/// One side's operations in the machine's coordinates (from the Job Setup), each with its
/// toolpath's name, and the warnings against the tools and the material. A single-sided job's
/// side is all of them.
fn side_ops(all: &[(Operation, Side, String)], side: Side, setup: &Setup) -> (Vec<Operation>, Vec<String>, Vec<String>) {
    let double = setup.job.is_some_and(|j| j.double_sided());
    let mine: Vec<&(Operation, Side, String)> = all.iter().filter(|(_, s, _)| !double || *s == side).collect();
    let names: Vec<String> = mine.iter().map(|(_, _, n)| n.clone()).collect();
    let mut ops: Vec<Operation> = mine.into_iter().map(|(o, _, _)| o.clone()).collect();
    let mut warnings = carvepath_engine::setup::check_tools(&ops);
    if let Some(j) = &setup.job {
        warnings.extend(carvepath_engine::setup::check_against(&ops, j));
        carvepath_engine::setup::place_side(&mut ops, j, side);
    }
    (ops, names, warnings)
}

/// A G-code program: the warnings as comments, then the operations.
fn program(ops: &[Operation], warnings: &[String], title: &str, setup: &Setup, side: Side, only: Option<&str>) -> String {
    // Without a Machine Setup: 5 mm clearance, as a new Machine Setup starts with.
    let safe_z = carvepath_engine::setup::MachineSetup::default().safe_z;
    let post = carvepath_engine::setup::Post::for_side(setup, safe_z, side);
    let mut notes: Vec<String> = warnings.iter().map(|w| format!("WARNING: {w}")).collect();
    // A file holds one machine's operations (`file_plan` keeps them apart): a laser's go to the
    // laser writer.
    if !ops.is_empty() && ops.iter().all(Operation::is_laser) {
        if let Some(job) = &setup.job {
            notes.push(material_note(job));
        }
        return carvepath_engine::laser::laser_gcode(ops, title, &setup.laser_or_default(), &notes);
    }
    carvepath_engine::ops::job_gcode_notes(ops, title, &post, only, &notes)
}

/// Where the material lies in the program's coordinates, for a sender to show the job on it
/// (Carvepath Laser reads it). Turning the material over mirrors it across its own middle, so
/// side 2's is the same.
fn material_note(job: &carvepath_engine::setup::JobSetup) -> String {
    let [x0, y0] = job.origin();
    let (x, y) = (job.x - x0, job.y - y0);
    format!("Material: X {:.3} to {:.3}, Y {:.3} to {:.3} mm", x, x + job.width, y, y + job.height)
}

/// A Job Setup, set and sound: without one there is no X0 Y0 on the material, and the program
/// would run in the design's own coordinates (a part drawn round the origin goes off the bed).
fn require_job(setup: &Setup) -> Result<(), PluginError> {
    let Some(job) = &setup.job else {
        return Err(bad("job", "this design has no Job Setup: set the material's size and where X0 Y0 is (Setup › Job Setup), then export"));
    };
    job.check().map_err(|e| bad("job", format!("the Job Setup isn't valid ({e}): fix it in Setup › Job Setup, then export")))
}

/// Laser toolpaths must stay on the material: refuse any whose cut runs past the Job Setup's
/// edges (in the design's coordinates). The beam's centre may sit half a kerf outside, as an
/// outside cut along the very edge does.
fn lasers_within<'a>(ops: impl IntoIterator<Item = (&'a Operation, &'a str)>, job: &carvepath_engine::setup::JobSetup) -> Result<(), PluginError> {
    let mut out = Vec::new();
    for (o, name) in ops {
        if !o.is_laser() {
            continue;
        }
        let tol = o.tool.diameter / 2.0 + 1e-3;
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for m in o.passes.iter().flat_map(|p| &p.moves).filter(|m| !m.rapid) {
            for i in 0..2 {
                lo[i] = lo[i].min(m.to[i]);
                hi[i] = hi[i].max(m.to[i]);
            }
        }
        if lo[0] > hi[0] {
            continue;
        }
        if lo[0] < job.x - tol || lo[1] < job.y - tol || hi[0] > job.x + job.width + tol || hi[1] > job.y + job.height + tol {
            out.push(format!(
                "{name} runs X {:.1} to {:.1}, Y {:.1} to {:.1}; the material is X {:.1} to {:.1}, Y {:.1} to {:.1}",
                lo[0],
                hi[0],
                lo[1],
                hi[1],
                job.x,
                job.x + job.width,
                job.y,
                job.y + job.height
            ));
        }
    }
    if out.is_empty() {
        return Ok(());
    }
    Err(bad(
        "job",
        format!("a laser toolpath runs off the material ({}). Move the material or make it bigger in Setup › Job Setup, then export", out.join("; ")),
    ))
}

/// A laser program's file extension.
const LASER_EXTENSION: &str = "gcode";

/// How an export splits the toolpaths into files.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Split {
    /// A file for each toolpath, named after it.
    Toolpath,
    /// A file for each run of one tool in cutting order, named after the toolpaths in it.
    Tool,
    /// One file for the whole job (pausing at each tool change), named as the export says.
    Job,
}

fn split_of(options: &Value) -> Result<Split, PluginError> {
    match options.get("files").and_then(Value::as_str).map(str::trim).unwrap_or("toolpath") {
        "toolpath" | "" => Ok(Split::Toolpath),
        "tool" => Ok(Split::Tool),
        "job" => Ok(Split::Job),
        other => Err(bad("files", format!("unknown choice {other}: toolpath, tool or job"))),
    }
}

/// One side's files: each file's name, what it holds (its toolpaths' names, or the job's) and the
/// operations in it, by index. `ops` holds each
/// operation's toolpath and tool, in cutting order. Names sort in running order when `numbered`
/// (and a side has more than one file), start "side 2 - " on a double-sided job's second side,
/// and repeat only with " (2)" after them (a toolpath can use two tools). They end in `.extension`,
/// the controller's, or [`LASER_EXTENSION`] for a laser's. Laser operations (the third of each
/// op) never share a file with router ones, whatever the split: the whole job becomes a file for
/// each run of one machine, the laser's named "<job> laser".
fn file_plan(
    ops: &[(&str, String, bool)],
    split: Split,
    job_name: &str,
    numbered: bool,
    side: Option<Side>,
    extension: &str,
) -> Vec<(String, String, Vec<usize>)> {
    // Runs of operations that share a file, in cutting order.
    let mut runs: Vec<Vec<usize>> = Vec::new();
    for (i, (toolpath, tool, laser)) in ops.iter().enumerate() {
        let same = |j: usize| {
            ops.get(j).is_some_and(|o| o.2 == *laser)
                && match split {
                    Split::Toolpath => ops.get(j).is_some_and(|o| o.0 == *toolpath),
                    Split::Tool => ops.get(j).is_some_and(|o| o.1 == *tool),
                    Split::Job => true,
                }
        };
        match runs.last_mut() {
            Some(r) if r.last().is_some_and(|&j| same(j)) => r.push(i),
            _ => runs.push(vec![i]),
        }
    }
    let width = runs.len().to_string().len();
    let numbered = numbered && runs.len() > 1;
    let prefix = match side {
        Some(Side::Two) => "side 2 - ",
        Some(Side::One) => "side 1 - ",
        None => "",
    };
    let mut taken: Vec<String> = Vec::new();
    let mut files = Vec::new();
    for (k, run) in runs.into_iter().enumerate() {
        let laser = run.first().and_then(|&i| ops.get(i)).is_some_and(|o| o.2);
        let base = match split {
            Split::Job if laser => format!("{job_name} laser"),
            Split::Job => job_name.to_string(),
            _ => {
                let mut names: Vec<&str> = Vec::new();
                for &i in &run {
                    if let Some((n, _, _)) = ops.get(i)
                        && !names.contains(n)
                    {
                        names.push(n);
                    }
                }
                names.join(" + ")
            }
        };
        let number = if numbered { format!("{:0width$} ", k + 1) } else { String::new() };
        let stem = format!("{prefix}{number}{}", file_safe(&base));
        let extension = if laser { LASER_EXTENSION } else { extension };
        let mut name = format!("{stem}.{extension}");
        let mut again = 2;
        while taken.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
            name = format!("{stem} ({again}).{extension}");
            again += 1;
        }
        taken.push(name.clone());
        files.push((name, base, run));
    }
    files
}

/// The design's toolpaths as G-code files, a set for each side of a double-sided job. Returned as
/// (name, text) pairs.
fn export_files(st: &Stored, options: &Value) -> Result<Vec<(String, String)>, PluginError> {
    let setup = &st.setup;
    require_job(setup)?;
    let split = split_of(options)?;
    let numbered = options.get("numbered").and_then(Value::as_bool).unwrap_or(true);
    let job_name = options
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| if st.design.trim().is_empty() { "Carvepath job".into() } else { st.design.trim().to_string() });
    let (all, _) = job_ops(st, options)?;
    if let Some(job) = &setup.job {
        lasers_within(all.iter().map(|(o, _, n)| (o, n.as_str())), job)?;
    }
    let double = setup.job.is_some_and(|j| j.double_sided());
    let sides: &[Side] = if double { &[Side::One, Side::Two] } else { &[Side::One] };
    let extension = setup.machine.unwrap_or_default().dialect.syntax().extension;
    let mut files = Vec::new();
    // Which of them are laser programs.
    let mut laser_files: Vec<usize> = Vec::new();
    for &side in sides {
        let (ops, names, warnings) = side_ops(&all, side, setup);
        let keyed: Vec<(&str, String, bool)> = ops.iter().zip(&names).map(|(o, n)| (n.as_str(), o.tool.name(), o.is_laser())).collect();
        let plan = file_plan(&keyed, split, &job_name, numbered && split != Split::Job, double.then_some(side), extension);
        let count = plan.len();
        for (k, (name, holds, run)) in plan.into_iter().enumerate() {
            let part: Vec<Operation> = run.iter().filter_map(|&i| ops.get(i).cloned()).collect();
            let mut title = format!("Carvepath: {holds}");
            if double {
                title.push_str(if side == Side::Two { ", side 2 (turned over)" } else { ", side 1" });
            }
            if count > 1 {
                title.push_str(&format!(", file {} of {count}", k + 1));
            }
            // The side's warnings go in its first file.
            let w: &[String] = if k == 0 { &warnings } else { &[] };
            if part.first().is_some_and(Operation::is_laser) {
                laser_files.push(files.len());
            }
            files.push((name, program(&part, w, &title, setup, side, None)));
        }
    }
    if files.is_empty() {
        return Err(bad("toolpaths", "nothing to write: no toolpaths cut any side"));
    }
    // The D1 Pro runs a file offline (from its card, or sent over Wi-Fi) only when it is called
    // tmp.gcode.
    if options.get("laser_tmp").and_then(Value::as_bool).unwrap_or(false) {
        match laser_files.as_slice() {
            [i] => files[*i].0 = "tmp.gcode".into(),
            [] => return Err(bad("laser_tmp", "no laser toolpath to name tmp.gcode")),
            _ => {
                return Err(bad(
                    "laser_tmp",
                    format!(
                        "{} laser files: tmp.gcode can name only one. Export one laser toolpath at a time (Toolpaths), or choose one file for the whole job",
                        laser_files.len()
                    ),
                ));
            }
        }
    }
    Ok(files)
}

/// A file name part: letters, digits, spaces and a few marks; anything else (such as the / in
/// "1/4 in") becomes a dash.
fn file_safe(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_alphanumeric() || " .,_-+()".contains(c) { c } else { '-' }).collect();
    let t = t.trim().trim_matches('.').trim().to_string();
    if t.is_empty() { "toolpath".into() } else { t.chars().take(120).collect() }
}

/// A zip archive of the files, stored without compression (G-code is small, and SolidCraft
/// accepts stored entries): each file's local header and bytes, then the central directory.
fn zip(files: &[(String, String)]) -> Result<Vec<u8>, PluginError> {
    let too_big = || bad("output", "the G-code files are too large for a zip archive");
    fn le16(v: &mut Vec<u8>, x: u16) {
        v.extend_from_slice(&x.to_le_bytes());
    }
    fn le32(v: &mut Vec<u8>, x: u32) {
        v.extend_from_slice(&x.to_le_bytes());
    }
    // 1 January 1980, 00:00: the earliest date a zip holds. Flag bit 11: names are UTF-8.
    let (time, date, utf8) = (0u16, (1u16 << 5) | 1, 1u16 << 11);
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, text) in files {
        let data = text.as_bytes();
        let crc = crc32fast::hash(data);
        let size = u32::try_from(data.len()).map_err(|_| too_big())?;
        let name_len = u16::try_from(name.len()).map_err(|_| too_big())?;
        let offset = u32::try_from(out.len()).map_err(|_| too_big())?;
        le32(&mut out, 0x0403_4b50);
        for x in [20, utf8, 0, time, date] {
            le16(&mut out, x);
        }
        for x in [crc, size, size] {
            le32(&mut out, x);
        }
        le16(&mut out, name_len);
        le16(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        le32(&mut central, 0x0201_4b50);
        for x in [20, 20, utf8, 0, time, date] {
            le16(&mut central, x);
        }
        for x in [crc, size, size] {
            le32(&mut central, x);
        }
        for x in [name_len, 0, 0, 0, 0] {
            le16(&mut central, x);
        }
        le32(&mut central, 0);
        le32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    let count = u16::try_from(files.len()).map_err(|_| too_big())?;
    let cd_offset = u32::try_from(out.len()).map_err(|_| too_big())?;
    let cd_size = u32::try_from(central.len()).map_err(|_| too_big())?;
    out.extend_from_slice(&central);
    le32(&mut out, 0x0605_4b50);
    for x in [0, 0, count, count] {
        le16(&mut out, x);
    }
    le32(&mut out, cd_size);
    le32(&mut out, cd_offset);
    le16(&mut out, 0);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_needs_a_valid_job_setup() {
        assert!(require_job(&Setup::default()).is_err(), "no Job Setup");
        let job = carvepath_engine::setup::JobSetup::default();
        assert!(require_job(&Setup { job: Some(job), ..Setup::default() }).is_ok());
        let flat = carvepath_engine::setup::JobSetup { thickness: 0.0, ..job };
        assert!(require_job(&Setup { job: Some(flat), ..Setup::default() }).is_err(), "no thickness");
    }

    #[test]
    fn a_laser_file_says_where_the_material_is() {
        use carvepath_engine::ops::{Move, Pass, Tool, ToolKind};
        use carvepath_engine::setup::{Datum, JobSetup};
        // Drawn round the design's origin, X0 Y0 at the material's lower left: 0 to 100.
        let job = JobSetup { x: -50.0, y: -50.0, width: 100.0, height: 80.0, thickness: 3.0, ..JobSetup::default() };
        assert_eq!(material_note(&job), "Material: X 0.000 to 100.000, Y 0.000 to 80.000 mm");
        // X0 Y0 in the middle: the material is round it.
        let centred = JobSetup { datum: Datum::Center, ..job };
        assert_eq!(material_note(&centred), "Material: X -50.000 to 50.000, Y -40.000 to 40.000 mm");

        let laser = Operation {
            name: "t".into(),
            tool: Tool { kind: ToolKind::Laser, diameter: 0.1, ..Tool::default() },
            passes: vec![Pass { moves: vec![Move { to: [0.0, 0.0, 0.0], rapid: false }, Move { to: [10.0, 0.0, 0.0], rapid: false }] }],
            warnings: Vec::new(),
            dwell_s: 0.0,
        };
        let setup = Setup { job: Some(job), ..Setup::default() };
        let text = program(&[laser], &[], "t", &setup, Side::One, None);
        assert!(text.contains("( Material: X 0.000 to 100.000, Y 0.000 to 80.000 mm )"), "{text}");
    }

    #[test]
    fn laser_cuts_must_stay_on_the_material() {
        use carvepath_engine::ops::{Move, Pass, Tool, ToolKind};
        use carvepath_engine::setup::JobSetup;
        let job = JobSetup { x: -50.0, y: -50.0, width: 100.0, height: 100.0, thickness: 3.0, ..JobSetup::default() };
        let op = |kind: ToolKind, edge: f64| Operation {
            name: "t".into(),
            tool: Tool { kind, diameter: 0.1, ..Tool::default() },
            passes: vec![Pass {
                moves: vec![
                    Move { to: [-edge, 0.0, 0.0], rapid: false },
                    Move { to: [edge, 0.0, 0.0], rapid: false },
                    Move { to: [80.0, 80.0, 1.0], rapid: true },
                ],
            }],
            warnings: Vec::new(),
            dwell_s: 0.0,
        };
        // An outside cut along the edge: half a kerf over.
        assert!(lasers_within([(&op(ToolKind::Laser, 50.05), "a")], &job).is_ok(), "rapids don't count");
        let e = lasers_within([(&op(ToolKind::Laser, 51.0), "Laser Profile 1")], &job).unwrap_err();
        assert!(format!("{e:?}").contains("Laser Profile 1"), "{e:?}");
        // A router's cut past the edge is still only a warning.
        assert!(lasers_within([(&op(ToolKind::EndMill, 60.0), "b")], &job).is_ok());
    }

    #[test]
    fn names_are_safe_for_files() {
        assert_eq!(file_safe("T2 1/4 in end mill"), "T2 1-4 in end mill");
        assert_eq!(file_safe("../.."), "-");
        assert_eq!(file_safe("  "), "toolpath");
    }

    fn plan(ops: &[(&str, &str)], split: Split, numbered: bool, side: Option<Side>) -> Vec<(String, String, Vec<usize>)> {
        let keyed: Vec<(&str, String, bool)> = ops.iter().map(|(n, t)| (*n, t.to_string(), t.starts_with('L'))).collect();
        file_plan(&keyed, split, "Sign", numbered, side, "nc")
    }
    fn names(p: &[(String, String, Vec<usize>)]) -> Vec<&str> {
        p.iter().map(|(n, _, _)| n.as_str()).collect()
    }
    // Profile 1 and Pocket 1 with the end mill, then V-carve 1 with a clearance end mill and a V-bit.
    const JOB: &[(&str, &str)] = &[("Profile 1", "T2"), ("Pocket 1", "T2"), ("V-carve 1", "T2"), ("V-carve 1", "T5")];

    #[test]
    fn a_file_for_each_toolpath_is_named_after_it() {
        let p = plan(JOB, Split::Toolpath, true, None);
        assert_eq!(names(&p), ["1 Profile 1.nc", "2 Pocket 1.nc", "3 V-carve 1.nc"]);
        assert_eq!(p[2].2, [2, 3], "a toolpath's two tools stay in its file");
        assert_eq!(names(&plan(JOB, Split::Toolpath, false, None)), ["Profile 1.nc", "Pocket 1.nc", "V-carve 1.nc"]);
        assert_eq!(names(&plan(&JOB[..1], Split::Toolpath, true, None)), ["Profile 1.nc"], "one file: no number");
    }

    #[test]
    fn a_file_for_each_tool_is_named_after_its_toolpaths() {
        let p = plan(JOB, Split::Tool, true, None);
        assert_eq!(names(&p), ["1 Profile 1 + Pocket 1 + V-carve 1.nc", "2 V-carve 1.nc"]);
        assert_eq!(p[0].1, "Profile 1 + Pocket 1 + V-carve 1", "the file's title names its toolpaths, unnumbered");
        assert_eq!(p[0].2, [0, 1, 2]);
        // Unnumbered, the repeated name gets a mark.
        assert_eq!(names(&plan(&JOB[2..], Split::Tool, false, None)), ["V-carve 1.nc", "V-carve 1 (2).nc"]);
    }

    #[test]
    fn one_file_for_the_job_and_a_set_per_side() {
        let p = plan(JOB, Split::Job, true, None);
        assert_eq!(names(&p), ["Sign.nc"]);
        assert_eq!(p[0].2, [0, 1, 2, 3]);
        assert_eq!(names(&plan(JOB, Split::Toolpath, true, Some(Side::Two)))[0], "side 2 - 1 Profile 1.nc");
        assert!(plan(&[], Split::Toolpath, true, None).is_empty());
    }

    #[test]
    fn files_take_the_controller_s_extension() {
        let keyed: Vec<(&str, String, bool)> = JOB.iter().map(|(n, t)| (*n, t.to_string(), false)).collect();
        let p = file_plan(&keyed[..2], Split::Toolpath, "Sign", true, None, "tap");
        assert_eq!(names(&p), ["1 Profile 1.tap", "2 Pocket 1.tap"]);
        let again = file_plan(&keyed[2..], Split::Tool, "Sign", false, None, "gcode");
        assert_eq!(names(&again), ["V-carve 1.gcode", "V-carve 1 (2).gcode"]);
    }

    // A routed pocket, a laser outline, then a routed profile. "L.." tools are lasers here.
    const MIXED: &[(&str, &str)] = &[("Pocket 1", "T2"), ("Laser Profile 1", "L90"), ("Profile 1", "T2")];

    #[test]
    fn laser_and_router_never_share_a_file() {
        let p = plan(MIXED, Split::Job, false, None);
        assert_eq!(names(&p), ["Sign.nc", "Sign laser.gcode", "Sign (2).nc"]);
        assert_eq!(p[1].2, [1]);
        // One tool run each, though the router's tool is the same either side of the laser.
        assert_eq!(names(&plan(MIXED, Split::Tool, true, None)), ["1 Pocket 1.nc", "2 Laser Profile 1.gcode", "3 Profile 1.nc"]);
        assert_eq!(names(&plan(MIXED, Split::Toolpath, false, None))[1], "Laser Profile 1.gcode");
    }

    #[test]
    fn zip_holds_the_files_as_stored() {
        let files = vec![("1 T2 a.nc".to_string(), "G21\n".to_string()), ("2 T1 b.nc".to_string(), "G20\nM2\n".to_string())];
        let z = zip(&files).unwrap();
        // Local headers, then the central directory and its end record naming two entries.
        assert_eq!(&z[0..4], &[0x50, 0x4b, 0x03, 0x04]);
        let end = z.len() - 22;
        assert_eq!(&z[end..end + 4], &[0x50, 0x4b, 0x05, 0x06]);
        assert_eq!(u16::from_le_bytes([z[end + 10], z[end + 11]]), 2);
        // The first entry's name and bytes follow its 30-byte header.
        assert_eq!(&z[30..30 + 9], b"1 T2 a.nc");
        assert_eq!(&z[39..43], b"G21\n");
        assert_eq!(u32::from_le_bytes([z[14], z[15], z[16], z[17]]), crc32fast::hash(b"G21\n"));
    }
}

impl exports::craft::plugin::formats_provider::Guest for Exporter {
    fn export_file(entry: String, options: String) -> Result<Vec<u8>, PluginError> {
        let o: Value = if options.trim().is_empty() || options.trim() == "null" {
            json!({})
        } else {
            serde_json::from_str(&options).map_err(|e| bad("options", format!("not JSON: {e}")))?
        };
        let Some(st) = stored_job()? else {
            return Err(bad("toolpaths", "this design has no toolpaths yet: add one from Cut, Carve or Relief, then export"));
        };
        if entry != "gcode" {
            return Err(PluginError::Unsupported(format!("unknown format {entry}")));
        }
        // The slot's output is "files": a zip, which the app writes into a folder or keeps as is.
        zip(&export_files(&st, &o)?)
    }
}
export!(Exporter);
