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

/// Write the stored toolpath list, recomputed from the sketches as they are now.
fn export_job(job: &carvepath_engine::job::Job, options: &Value, cached: &Value, images: &Value, setup: &carvepath_engine::setup::Setup) -> Result<String, PluginError> {
    use carvepath_engine::job::{compute, to_machine};
    // Without a Machine Setup: 5 mm clearance, as a new Machine Setup starts with.
    let safe_z = carvepath_engine::setup::MachineSetup::default().safe_z;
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
    use carvepath_engine::setup::Side;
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
    // Which side to write: double-sided jobs write one side per file.
    let want_side = match options.get("side").and_then(Value::as_str).map(str::trim) {
        Some("2") => Side::Two,
        _ => Side::One,
    };
    let double = setup.job.is_some_and(|j| j.double_sided());
    if setup.job.is_some() && !double {
        if let Some((_, _, name)) = ops.iter().find(|(_, s, _)| *s == Side::Two) {
            return Err(bad("toolpaths", format!("{name} is on the underside of the material (its sketch faces down); set the Job Setup's job type to double sided to cut it")));
        }
    }
    let side = if double { want_side } else { Side::One };
    let mut ops: Vec<carvepath_engine::ops::Operation> = ops.into_iter().filter(|(_, s, _)| !double || *s == side).map(|(o, _, _)| o).collect();
    if ops.is_empty() {
        return Err(bad("side", format!("no toolpaths cut side {}", if side == Side::Two { 2 } else { 1 })));
    }
    // Into the machine's coordinates, from the Job Setup; first, warnings against the material.
    let mut warnings = carvepath_engine::setup::check_tools(&ops);
    if let Some(j) = &setup.job {
        warnings.extend(carvepath_engine::setup::check_against(&ops, j));
        carvepath_engine::setup::place_side(&mut ops, j, side);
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
    let mut title = if wanted.is_empty() { "Carvepath job".to_string() } else { format!("Carvepath job: {}", wanted.join(", ")) };
    if double {
        title.push_str(if side == Side::Two { ", side 2 (turned over)" } else { ", side 1" });
    }
    let post = carvepath_engine::setup::Post::for_side(setup, safe_z, side);
    let mut out = String::new();
    for w in &warnings {
        out.push_str(&format!("( WARNING: {} )\n", w.replace(['(', ')'], "")));
    }
    out.push_str(&carvepath_engine::ops::job_gcode_post(&ops, &title, &post, only.as_deref()));
    Ok(out)
}

impl exports::craft::plugin::formats_provider::Guest for Exporter {
    fn export_file(_entry: String, options: String) -> Result<Vec<u8>, PluginError> {
        let o: Value = if options.trim().is_empty() || options.trim() == "null" {
            json!({})
        } else {
            serde_json::from_str(&options).map_err(|e| bad("options", format!("not JSON: {e}")))?
        };
        let Some((job, cached, images, setup)) = stored_job()? else {
            return Err(bad("toolpaths", "this design has no toolpaths yet: add one from Cut, Carve or Relief, then export"));
        };
        let text = export_job(&job, &o, &cached, &images, &setup)?;
        Ok(text.into_bytes())
    }
}
export!(Exporter);
