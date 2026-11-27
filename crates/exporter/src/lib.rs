//! SolidCraft exporter: "Carvepath G-code" (.nc / .gcode).
//! Carves the closed profiles of one named sketch, or of every sketch that has
//! any, and writes GRBL-style G-code. Sketches must lie parallel to world XY;
//! Z0 is each sketch's plane (the top of the stock).
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo))]

wit_bindgen::generate!({ world: "carvepath-gcode", path: "../../wit" });

use craft::plugin::commands;
use craft::plugin::types::{CommandFailure, FieldFailure, PluginError};
use serde_json::{json, Value};
use carvepath_engine::{gcode_tools, parse_sketch, vcarve, Params, Stats, Toolpath, Tools};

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

fn num(p: &Value, key: &str, default: f64) -> Result<f64, PluginError> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_f64().filter(|x| x.is_finite()).ok_or_else(|| bad(key, "must be a number")),
    }
}

fn v3(v: &Value) -> Option<[f64; 3]> {
    let a = v.as_array()?;
    Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
}

fn export(options: &Value) -> Result<String, PluginError> {
    let mut params = Params::default();
    params.bit_angle_deg = num(options, "bit_angle_deg", params.bit_angle_deg)?;
    params.max_depth = num(options, "max_depth", params.max_depth)?;
    params.safe_z = num(options, "safe_z", params.safe_z)?;
    params.feed = num(options, "feed", params.feed)?;
    params.plunge_feed = num(options, "plunge_feed", params.plunge_feed)?;
    params.flat_tool_diameter = num(options, "flat_tool_diameter", params.flat_tool_diameter)?;
    params.stepover = num(options, "stepover", params.stepover)?;
    params.stepdown = num(options, "stepdown", params.stepdown)?;
    params.floor_ridge = num(options, "floor_ridge", params.floor_ridge)?;
    params.ramp_angle_deg = num(options, "ramp_angle_deg", params.ramp_angle_deg)?;
    let tools_opt = options.get("toolpath").and_then(Value::as_str).unwrap_or("both");
    let tools = Tools::parse(tools_opt).ok_or_else(|| bad("toolpath", "must be both, vbit or clearing"))?;

    // Which sketches: the named one, or every sketch with closed profiles.
    let wanted = options.get("sketch").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let names: Vec<String> = match wanted {
        Some(n) => vec![n.to_string()],
        None => {
            let doc = run("document.inspect", json!({ "timeline": false, "bodies": false }))?;
            doc["sketches"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter(|s| s["profiles"].as_u64().unwrap_or(0) > 0)
                        .filter_map(|s| s["name"].as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default()
        }
    };
    if names.is_empty() {
        return Err(bad("sketch", "the design has no sketch with closed profiles to carve"));
    }

    let mut all = Toolpath { passes: Vec::new(), clearing: Vec::new(), loops: Vec::new(), stats: Stats::default() };
    let mut notes = Vec::new();
    for name in &names {
        let inspected = run("sketch.inspect", json!({ "sketch": name }))?;
        let plane = &inspected["world_plane"];
        let (o, xd, yd) = match (v3(&plane["origin"]), v3(&plane["x_dir"]), v3(&plane["y_dir"])) {
            (Some(o), Some(x), Some(y)) => (o, x, y),
            _ => return Err(bad("sketch", format!("{name}: no world plane"))),
        };
        if xd[2].abs() > 1e-6 || yd[2].abs() > 1e-6 {
            notes.push(format!("skipped {name}: not parallel to XY"));
            continue;
        }
        let sketch = parse_sketch(&inspected.to_string()).map_err(|e| bad("sketch", format!("{name}: {e}")))?;
        let tp = vcarve(&sketch, &params).map_err(|e| bad("sketch", format!("{name}: {e}")))?;
        // Sketch plane -> machine XY. Z stays relative to the sketch plane.
        let to_xy = |x: f64, y: f64| [o[0] + x * xd[0] + y * yd[0], o[1] + x * xd[1] + y * yd[1]];
        for pass in tp.passes {
            all.passes.push(pass.into_iter().map(|q| { let p = to_xy(q[0], q[1]); [p[0], p[1], q[2]] }).collect());
        }
        for pass in tp.clearing {
            all.clearing.push(pass.into_iter().map(|q| { let p = to_xy(q[0], q[1]); [p[0], p[1], q[2]] }).collect());
        }
        let s = tp.stats;
        all.stats.regions += s.regions;
        all.stats.skipped_counters += s.skipped_counters;
        all.stats.passes += s.passes;
        all.stats.points += s.points;
        all.stats.cut_length_mm += s.cut_length_mm;
        all.stats.clamped_points += s.clamped_points;
        all.stats.deepest_mm = all.stats.deepest_mm.max(s.deepest_mm);
        all.stats.clearing_passes += s.clearing_passes;
        all.stats.clearing_length_mm += s.clearing_length_mm;
        notes.push(format!("{name}: {} regions, {} v-bit passes, {} clearing passes, deepest {:.3} mm", s.regions, s.passes, s.clearing_passes, s.deepest_mm));
    }
    if all.passes.is_empty() && all.clearing.is_empty() {
        return Err(bad("sketch", format!("nothing to carve ({})", notes.join("; "))));
    }
    let title = names.join(", ");
    let mut out = String::new();
    for n in &notes {
        out.push_str(&format!("( {} )\n", n.replace(['(', ')'], "")));
    }
    out.push_str(&gcode_tools(&all, &params, &title, tools));
    Ok(out)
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
            let job: carvepath_engine::job::Job = serde_json::from_value(v.clone())
                .map_err(|e| bad("toolpaths", format!("the design's toolpath list can't be read: {e}")))?;
            Ok((!job.toolpaths.is_empty()).then_some((job, cached, images, setup)))
        }
    }
}

/// Write the stored toolpath list, recomputed from the sketches as they are now.
fn export_job(job: &carvepath_engine::job::Job, options: &Value, cached: &Value, images: &Value, setup: &carvepath_engine::setup::Setup) -> Result<String, PluginError> {
    use carvepath_engine::job::{compute, to_machine};
    let safe_z = num(options, "safe_z", 5.0)?;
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
            // The Material Setup's model position lowers the model in the material.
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
    // Which tool: all, a number in running order (1, 2, ...), or a tool name.
    let tools = carvepath_engine::ops::job_tools(&ops);
    let only: Option<String> = match options.get("tool").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty() && *s != "all") {
        None => None,
        Some(t) => match t.parse::<usize>() {
            Ok(k) if k >= 1 && k <= tools.len() => Some(tools[k - 1].clone()),
            Ok(_) => return Err(bad("tool", format!("tool numbers run 1 to {}: {}", tools.len(), tools.join(", ")))),
            Err(_) if tools.iter().any(|x| x == t) => Some(t.to_string()),
            Err(_) => return Err(bad("tool", format!("no tool '{t}' in this job: {}", tools.join(", ")))),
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
        // The design's toolpath list when it has one; otherwise V-carve with the options.
        let text = match stored_job()? {
            Some((job, cached, images, setup)) => export_job(&job, &o, &cached, &images, &setup)?,
            None => export(&o)?,
        };
        Ok(text.into_bytes())
    }
}
export!(Exporter);
