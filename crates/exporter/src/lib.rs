//! SolidCraft exporter: "Carvepath G-code" (.nc / .gcode).
//! Writes the design's Carvepath toolpaths, recomputed from their sketches and models as they are
//! now, as GRBL-style G-code in the machine's coordinates (from the Job and Machine Setup).
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo))]

wit_bindgen::generate!({ world: "carvepath-gcode", path: "../../wit" });

use craft::plugin::commands;
use craft::plugin::types::{CommandFailure, FieldFailure, PluginError};
use serde_json::{json, Value};
use carvepath_engine::parse_sketch;

struct Exporter;

fn bad(field: &str, reason: impl Into<String>) -> PluginError {
    PluginError::InvalidInput(FieldFailure { field: field.into(), reason: reason.into() })
}

fn run(cmd: &str, params: Value) -> Result<Value, PluginError> {
    let reply = commands::run(cmd, &params.to_string())?;
    serde_json::from_str(&reply).map_err(|e| {
        PluginError::CommandFailed(CommandFailure { command: cmd.into(), reason: format!("reply is not JSON: {e}") })
    })
}

fn v3(v: &Value) -> Option<[f64; 3]> {
    let a = v.as_array()?;
    Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
}

/// The design's toolpath list, if it has one with entries.
fn stored_job() -> Result<Option<(carvepath_engine::job::Job, Value, Value, carvepath_engine::setup::Setup)>, PluginError> {
    // Exporters may only read the design: document.inspect carries its metadata.
    let doc = run("document.inspect", json!({ "timeline": false, "bodies": false }))?;
    // Kept height maps and images live across several metadata keys.
    let cached = doc["metadata"].clone();
    let images = doc["metadata"].clone();
    let setup = carvepath_engine::setup::stored(&doc["metadata"]);
    match carvepath_engine::job::stored(&doc["metadata"]) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let mut job: carvepath_engine::job::Job = serde_json::from_value(v.clone())
                .map_err(|e| bad("toolpaths", format!("the design's toolpath list can't be read: {e}")))?;
            // A toolpath whose drawing was deleted is deleted.
            job.drop_undrawn(&carvepath_engine::job::sketch_names(&doc));
            Ok((!job.toolpaths.is_empty()).then_some((job, cached, images, setup)))
        }
    }
}

use carvepath_engine::ops::Operation;
use carvepath_engine::setup::{Setup, Side};

/// The chosen toolpaths' operations in cutting order, recomputed from the sketches and models as
/// they are now, each with the side it cuts and its toolpath's name, turned to the machine's
/// axes; and the toolpath names asked for.
fn job_ops(job: &carvepath_engine::job::Job, options: &Value, cached: &Value, images: &Value, setup: &Setup) -> Result<(Vec<(Operation, Side, String)>, Vec<String>), PluginError> {
    use carvepath_engine::job::{compute, to_machine};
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
    let mut ops: Vec<(carvepath_engine::ops::Operation, Side, String)> = Vec::new();
    let detail = setup.job.map_or(1.0, |j| j.resolution.detail());
    // Height maps already read in this export: (body, placement, tool) -> map.
    let mut models: std::collections::HashMap<String, carvepath_engine::relief::Heightmap> = std::collections::HashMap::new();
    for def in job.toolpaths.iter().filter(|t| wanted.is_empty() || wanted.contains(&t.name)) {
        let def = &carvepath_engine::job::with_model_gap(&carvepath_engine::job::with_detail(def, detail), setup);
        let one = |o: Vec<carvepath_engine::ops::Operation>| o.into_iter().map(|o| (o, Side::One, def.name.clone())).collect::<Vec<_>>();
        if let Some(place) = def.kind.image() {
            let key = carvepath_engine::image::image_key(&place.image);
            let g = carvepath_engine::image::kept_image(images, &key).ok_or_else(|| {
                bad("toolpaths", format!("{}: the image '{}' isn't kept in the design; run the toolpath's command again to read it", def.name, place.image))
            })?;
            ops.extend(one(carvepath_engine::job::compute_image(def, &g).map_err(|e| bad("toolpaths", e.to_string()))?));
            continue;
        }
        if let Some((src, tool_d)) = def.kind.relief() {
            let key = format!("{}|{}|{}", def.sketch, serde_json::to_string(src).unwrap_or_default(), tool_d);
            if !models.contains_key(&key) {
                let hm = carvepath_engine::relief::read_body(src, &def.sketch, tool_d, cached, |cmd, params| {
                    run(cmd, params).map_err(|e| carvepath_engine::Error(format!("{cmd}: {e:?}")))
                })
                .map_err(|e| bad("toolpaths", format!("{} ({}): {}", def.name, def.sketch, e.0)))?
                .map;
                models.insert(key.clone(), hm);
            }
            // The Job Setup's model position lowers the model in the material.
            let mut hm = models[&key].clone();
            let gap = carvepath_engine::setup::gap_for_map(&hm, src.top_offset, setup);
            carvepath_engine::setup::lower_model(&mut hm, gap);
            let o = carvepath_engine::job::compute_relief(def, &hm).map_err(|e| bad("toolpaths", e.to_string()))?;
            ops.extend(one(o));
            continue;
        }
        let inspected = run("sketch.inspect", json!({ "sketch": def.sketch }))?;
        let sketch = parse_sketch(&inspected.to_string()).map_err(|e| bad("sketch", format!("{}: {e}", def.name)))?;
        let mut o = compute(def, &sketch).map_err(|e| bad("toolpaths", e.to_string()))?;
        let plane = &inspected["world_plane"];
        let (org, xd, yd) = match (v3(&plane["origin"]), v3(&plane["x_dir"]), v3(&plane["y_dir"])) {
            (Some(a), Some(b), Some(c)) => (a, b, c),
            _ => return Err(bad("sketch", format!("{}: no world plane", def.sketch))),
        };
        to_machine(&mut o, org, xd, yd).map_err(|e| bad("sketch", format!("{} ({}): {e}", def.name, def.sketch)))?;
        // A sketch facing down (on the underside) is cut from side 2.
        let side = if xd[0] * yd[1] - xd[1] * yd[0] < 0.0 { Side::Two } else { Side::One };
        ops.extend(o.into_iter().map(|o| (o, side, def.name.clone())));
    }
    let double = setup.job.is_some_and(|j| j.double_sided());
    if setup.job.is_some() && !double {
        if let Some((_, _, name)) = ops.iter().find(|(_, s, _)| *s == Side::Two) {
            return Err(bad("toolpaths", format!("{name} is on the underside of the material (its sketch faces down); set the Job Setup's job type to double sided to cut it")));
        }
    }
    Ok((ops, wanted))
}

/// One side's operations in the machine's coordinates (from the Job Setup), with the warnings
/// against the tools and the material. A single-sided job's side is all of them.
fn side_ops(all: &[(Operation, Side, String)], side: Side, setup: &Setup) -> (Vec<Operation>, Vec<String>) {
    let double = setup.job.is_some_and(|j| j.double_sided());
    let mut ops: Vec<Operation> = all.iter().filter(|(_, s, _)| !double || *s == side).map(|(o, _, _)| o.clone()).collect();
    let mut warnings = carvepath_engine::setup::check_tools(&ops);
    if let Some(j) = &setup.job {
        warnings.extend(carvepath_engine::setup::check_against(&ops, j));
        carvepath_engine::setup::place_side(&mut ops, j, side);
    }
    (ops, warnings)
}

fn title_for(wanted: &[String], double: bool, side: Side) -> String {
    let mut title = if wanted.is_empty() { "Carvepath job".to_string() } else { format!("Carvepath job: {}", wanted.join(", ")) };
    if double {
        title.push_str(if side == Side::Two { ", side 2 (turned over)" } else { ", side 1" });
    }
    title
}

/// A G-code program: the warnings as comments, then the operations.
fn program(ops: &[Operation], warnings: &[String], title: &str, setup: &Setup, side: Side, only: Option<&str>) -> String {
    // Without a Machine Setup: 5 mm clearance, as a new Machine Setup starts with.
    let safe_z = carvepath_engine::setup::MachineSetup::default().safe_z;
    let post = carvepath_engine::setup::Post::for_side(setup, safe_z, side);
    let mut out = String::new();
    for w in warnings {
        out.push_str(&format!("( WARNING: {} )\n", w.replace(['(', ')'], "")));
    }
    out.push_str(&carvepath_engine::ops::job_gcode_post(ops, title, &post, only));
    out
}

/// The design's toolpaths as one G-code file: one side, all tools or one.
fn export_job(job: &carvepath_engine::job::Job, options: &Value, cached: &Value, images: &Value, setup: &Setup) -> Result<String, PluginError> {
    let (all, wanted) = job_ops(job, options, cached, images, setup)?;
    // Which side to write: double-sided jobs write one side per file.
    let double = setup.job.is_some_and(|j| j.double_sided());
    let side = match options.get("side").and_then(Value::as_str).map(str::trim) {
        Some("2") if double => Side::Two,
        _ => Side::One,
    };
    let (ops, warnings) = side_ops(&all, side, setup);
    if ops.is_empty() {
        return Err(bad("side", format!("no toolpaths cut side {}", if side == Side::Two { 2 } else { 1 })));
    }
    // Which tool: all, or one by its library number (2 or T2, as the G-code numbers it) or name.
    let tools = carvepath_engine::ops::job_tools(&ops);
    let numbered = |k: u32| ops.iter().find(|o| o.tool.number == Some(k)).map(|o| o.tool.name());
    let listing = || ops.iter().map(|o| match o.tool.number { Some(n) => format!("T{n} {}", o.tool.name()), None => o.tool.name() }).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(", ");
    let only: Option<String> = match options.get("tool").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all")) {
        None => None,
        Some(t) => match t.trim_start_matches(['T', 't']).parse::<u32>() {
            Ok(k) => Some(numbered(k).ok_or_else(|| bad("tool", format!("no T{k} in these toolpaths: {}", listing())))?),
            Err(_) if tools.iter().any(|x| x == t) => Some(t.to_string()),
            Err(_) => return Err(bad("tool", format!("no tool '{t}' in these toolpaths: {}", listing()))),
        },
    };
    Ok(program(&ops, &warnings, &title_for(&wanted, double, side), setup, side, only.as_deref()))
}
/// The design's toolpaths as several G-code files, for a machine without a tool changer: one per
/// run of a tool in cutting order (a tool used again after another gets a second file), and for a
/// double-sided job a set per side. Named to sort in running order: "1 T2 1-4 in end mill.nc",
/// "side 2 - 1 T2 ...". Returned as (name, text) pairs.
fn export_job_files(job: &carvepath_engine::job::Job, options: &Value, cached: &Value, images: &Value, setup: &Setup) -> Result<Vec<(String, String)>, PluginError> {
    let (all, wanted) = job_ops(job, options, cached, images, setup)?;
    let double = setup.job.is_some_and(|j| j.double_sided());
    let sides: &[Side] = if double { &[Side::One, Side::Two] } else { &[Side::One] };
    let mut files = Vec::new();
    for &side in sides {
        let (ops, warnings) = side_ops(&all, side, setup);
        // Runs of one tool, in cutting order.
        let mut runs: Vec<Vec<Operation>> = Vec::new();
        for o in ops {
            match runs.last_mut() {
                Some(r) if r.last().is_some_and(|l| l.tool.name() == o.tool.name()) => r.push(o),
                _ => runs.push(vec![o]),
            }
        }
        let width = runs.len().to_string().len();
        for (i, run) in runs.iter().enumerate() {
            let Some(first) = run.first() else { continue };
            let tool = match first.tool.number {
                Some(n) => format!("T{n} {}", first.tool.name()),
                None => first.tool.name(),
            };
            let prefix = if double { format!("side {} - ", if side == Side::Two { 2 } else { 1 }) } else { String::new() };
            let name = format!("{prefix}{:0width$} {}.nc", i + 1, file_safe(&tool));
            let mut title = title_for(&wanted, double, side);
            title.push_str(&format!(", file {} of {}: {tool}", i + 1, runs.len()));
            // The side's warnings go in its first file.
            let w: &[String] = if i == 0 { &warnings } else { &[] };
            files.push((name, program(run, w, &title, setup, side, None)));
        }
    }
    if files.is_empty() {
        return Err(bad("toolpaths", "nothing to write: no toolpaths cut any side"));
    }
    Ok(files)
}

/// A file name part: letters, digits, spaces and a few marks; anything else (such as the / in
/// "1/4 in") becomes a dash.
fn file_safe(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_alphanumeric() || " .,_-+()".contains(c) { c } else { '-' }).collect();
    let t = t.trim().trim_matches('.').trim().to_string();
    if t.is_empty() { "tool".into() } else { t.chars().take(80).collect() }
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
    fn names_are_safe_for_files() {
        assert_eq!(file_safe("T2 1/4 in end mill"), "T2 1-4 in end mill");
        assert_eq!(file_safe("../.."), "-");
        assert_eq!(file_safe("  "), "tool");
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
        let Some((job, cached, images, setup)) = stored_job()? else {
            return Err(bad("toolpaths", "this design has no toolpaths yet: add one from Cut, Carve or Relief, then export"));
        };
        // "gcode-files" returns a zip of several files (the slot's output is "files").
        if entry == "gcode-files" {
            return zip(&export_job_files(&job, &o, &cached, &images, &setup)?);
        }
        let text = export_job(&job, &o, &cached, &images, &setup)?;
        Ok(text.into_bytes())
    }
}
export!(Exporter);
