//! SolidCraft "Carvepath" plugin: CNC router toolpaths kept as a list in the
//! design (its metadata), computed by carvepath-engine. Each toolpath command saves
//! (or replaces, by name) one toolpath and draws a preview of it; the
//! "Carvepath G-code" exporter writes the whole list.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo))]

wit_bindgen::generate!({ world: "carvepath", path: "../../wit" });

use craft::plugin::commands;
use craft::plugin::types::{CommandFailure, FieldFailure, PluginError};
use serde_json::{json, Value};
use carvepath_engine::job::{self, compute, compute_relief, InlayPart, Job, Kind, ToolpathDef, METADATA_KEY};
use carvepath_engine::relief::{self, FinishParams, RasterDir, ReliefSource, RoughParams};
use carvepath_engine::image::{self as img, Gray, ImagePlace, ImageRelief, PhotoParams};
use carvepath_engine::ops::{self, Direction, Operation, PocketStyle, Side, Tool, ToolKind};
use carvepath_engine::{parse_sketch, setup, Params};

mod toolpaths_panel;
mod tooldb;
mod units_table;

struct Plugin;

fn bad(field: &str, reason: impl Into<String>) -> PluginError {
    PluginError::InvalidInput(FieldFailure { field: field.into(), reason: reason.into() })
}

fn run(cmd: &str, params: Value) -> Result<Value, PluginError> {
    let reply = commands::run(cmd, &params.to_string())?;
    serde_json::from_str(&reply).map_err(|e| {
        PluginError::CommandFailed(CommandFailure { command: cmd.into(), reason: format!("reply is not JSON: {e}") })
    })
}

// ------------------------------------------------------------ form values ----

fn num(p: &Value, key: &str, default: f64) -> Result<f64, PluginError> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_f64().filter(|x| x.is_finite()).ok_or_else(|| bad(key, "must be a number")),
    }
}

/// A length field in mm: a number in the form's units (`k` mm each), or text the person typed:
/// a decimal, a fraction or mixed number ("3/4", "1 1/2"), optionally with its unit ("19 mm",
/// "3/4 in", `3/4"`), which then wins over the form's units.
fn length_mm(p: &Value, key: &str, default_mm: f64, k: f64) -> Result<f64, PluginError> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default_mm),
        Some(Value::String(t)) if t.trim().is_empty() => Ok(default_mm),
        Some(Value::String(t)) => match tooldb::parse_amount(t) {
            Some((v, Some(u))) => Ok(v * u.mm()),
            Some((v, None)) => Ok(v * k),
            None => Err(bad(key, format!("can't read \"{}\": type a number, a fraction such as 3/4, or add a unit (19 mm, 3/4 in)", t.trim()))),
        },
        Some(v) => v.as_f64().filter(|x| x.is_finite()).map(|x| x * k).ok_or_else(|| bad(key, "must be a number")),
    }
}

/// A length for a text field, in `units`, with the unit written: "18 mm", "3/4 in", "1 1/2 in"
/// (inches as a fraction when the value is a whole number of 64ths), else up to 4 decimals.
fn length_text(mm: f64, units: setup::JobUnits) -> String {
    let v = mm / units.mm();
    let dec = |v: f64| {
        let s = format!("{:.4}", (v * 10000.0).round() / 10000.0);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    match units {
        setup::JobUnits::Mm => format!("{} mm", dec(v)),
        setup::JobUnits::In => {
            let n64 = (v * 64.0).round();
            if (v * 64.0 - n64).abs() > 1e-6 || n64 == 0.0 || n64 % 64.0 == 0.0 {
                return format!("{} in", dec(v));
            }
            let sign = if n64 < 0.0 { "-" } else { "" };
            let n = n64.abs() as i64;
            let (whole, mut num, mut den) = (n / 64, n % 64, 64);
            while num % 2 == 0 {
                num /= 2;
                den /= 2;
            }
            if whole > 0 { format!("{sign}{whole} {num}/{den} in") } else { format!("{sign}{num}/{den} in") }
        }
    }
}

fn text<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn flag(p: &Value, key: &str, default: bool) -> bool {
    p.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn choice<T: serde::de::DeserializeOwned>(p: &Value, key: &str, default: &str, allowed: &str) -> Result<T, PluginError> {
    let v = text(p, key).unwrap_or(default).to_ascii_lowercase();
    serde_json::from_value(json!(v)).map_err(|_| bad(key, format!("must be one of {allowed}")))
}

fn one_of(p: &Value, key: &str, default: &str, allowed: &[&str]) -> Result<String, PluginError> {
    let v = text(p, key).unwrap_or(default).to_ascii_lowercase();
    if allowed.contains(&v.as_str()) {
        Ok(v)
    } else {
        Err(bad(key, format!("must be one of {}", allowed.join(", "))))
    }
}

/// The cutter fields every toolpath form has.
fn tool_from(p: &Value, kind: ToolKind, defaults: &Tool) -> Result<Tool, PluginError> {
    Ok(Tool {
        kind,
        diameter: num(p, "tool_diameter", defaults.diameter)?,
        angle_deg: num(p, "bit_angle_deg", defaults.angle_deg)?,
        tip_diameter: num(p, "tip_diameter", defaults.tip_diameter)?,
        feed: num(p, "feed", defaults.feed)?,
        plunge_feed: num(p, "plunge_feed", defaults.plunge_feed)?,
        rpm: num(p, "rpm", defaults.rpm)?,
        pass_depth: num(p, "pass_depth", defaults.pass_depth)?,
        stepover: num(p, "stepover", defaults.stepover)?,
        ..defaults.clone()
    })
}

// ----------------------------------------------------------- design access ----

/// The design's toolpaths, without those whose drawing was deleted (that deletes the toolpath;
/// the next change to the list writes it without them, and undoing the delete brings them back).
fn read_job() -> Result<Job, PluginError> {
    let doc = run("document.inspect", json!({ "timeline": false, "bodies": false }))?;
    let mut job: Job = match job::stored(&doc["metadata"]) {
        None | Some(Value::Null) => return Ok(Job::default()),
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| bad("toolpaths", format!("the design's toolpath list can't be read: {e}")))?,
    };
    job.drop_undrawn(&job::sketch_names(&doc));
    Ok(job)
}

fn write_job(job: &Job) -> Result<(), PluginError> {
    let mut job = job.clone();
    job.version = 1;
    // Written under the current key; the pre-rename copy is dropped so only one list remains.
    run("document.metadata.set", json!({ "values": { METADATA_KEY: job, job::LEGACY_METADATA_KEY: null } }))?;
    Ok(())
}

fn sketch_names_with_profiles(doc: &Value) -> Vec<String> {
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

/// The sketch to work on: the one named, else the one being edited, else the
/// only suitable sketch (closed profiles, or circles for drilling).
fn pick_sketch(p: &Value, want_circles: bool) -> Result<Value, PluginError> {
    if let Some(n) = text(p, "sketch") {
        return Ok(json!(n));
    }
    let doc = run("document.inspect", json!({ "timeline": false, "bodies": false }))?;
    if let Some(active) = doc.get("active_sketch").filter(|v| !v.is_null()) {
        return Ok(active.clone());
    }
    let names: Vec<String> = if want_circles {
        // Circles don't make profiles reliably known from the summary; any sketch with curves.
        doc["sketches"].as_array().map(|a| a.iter().filter(|s| s["curves"].as_u64().unwrap_or(0) > 0)
            .filter_map(|s| s["name"].as_str().map(String::from)).collect()).unwrap_or_default()
    } else {
        sketch_names_with_profiles(&doc)
    };
    let names: Vec<String> = names.into_iter().filter(|n| !n.ends_with(" toolpath")).collect();
    match names.len() {
        0 => Err(bad("sketch", "no suitable sketch in this design; name one")),
        1 => Ok(json!(names[0])),
        _ => Err(bad("sketch", format!("several sketches could be meant; name one: {}", names.join(", ")))),
    }
}

fn v3(v: &Value) -> Option<[f64; 3]> {
    let a = v.as_array()?;
    Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
}

// ---------------------------------------------------------------- preview ----

/// Draw operations (sketch-plane coordinates of `inspected`) as 3D lines in a
/// sketch "<name> toolpath", replacing an earlier one of that name.
fn draw_preview(name: &str, ops: &[Operation], inspected: &Value) -> Result<Value, PluginError> {
    let plane = &inspected["world_plane"];
    let (o, xd, yd) = match (v3(&plane["origin"]), v3(&plane["x_dir"]), v3(&plane["y_dir"])) {
        (Some(o), Some(x), Some(y)) => (o, x, y),
        _ => return Err(bad("sketch", "sketch.inspect gave no world_plane")),
    };
    let n = [xd[1] * yd[2] - xd[2] * yd[1], xd[2] * yd[0] - xd[0] * yd[2], xd[0] * yd[1] - xd[1] * yd[0]];
    let world = |q: [f64; 3]| -> [f64; 3] {
        let mut w = [0.0; 3];
        for i in 0..3 {
            w[i] = o[i] + q[0] * xd[i] + q[1] * yd[i] + q[2] * n[i];
        }
        w
    };
    let sketch_name = format!("{name} toolpath");
    let doc = run("document.inspect", json!({ "timeline": "summary", "bodies": false }))?;
    let exists = doc["timeline"].as_array().map_or(false, |t| t.iter().any(|f| f["name"].as_str() == Some(sketch_name.as_str())));
    if exists {
        run("timeline.delete", json!({ "feature": sketch_name }))?;
    }
    run("sketch.create", json!({ "plane": "XY", "name": sketch_name }))?;
    run("sketch.options", json!({ "sketch_3d": true }))?;
    let mut lines = 0usize;
    // Direction ticks: one every 20 mm of cut, fewer on long jobs (at most 600 in all), sized to
    // the tool so they read at the scale of the cut.
    let total: f64 = ops.iter().map(|o| o.cut_length()).sum();
    let spacing = (total / 600.0).max(20.0);
    let mut budget = 600usize;
    for op in ops {
        let size = (op.tool.diameter * 0.5).clamp(1.5, 5.0);
        for pass in &op.passes {
            // Distinct consecutive points only (a 3D line needs length).
            let mut pts: Vec<[f64; 3]> = Vec::new();
            for q in carvepath_engine::ops::with_direction_ticks(pass, spacing, size, &mut budget) {
                let w = world(q);
                if pts.last().map_or(true, |l: &[f64; 3]| (0..3).any(|i| (l[i] - w[i]).abs() > 1e-6)) {
                    pts.push(w);
                }
            }
            // sketch.line3d takes at most 500 points: draw long passes in
            // chunks that share their joining point.
            let mut i = 0;
            while i + 1 < pts.len() {
                let end = (i + 499).min(pts.len() - 1);
                run("sketch.line3d", json!({ "points": &pts[i..=end] }))?;
                lines += end - i;
                i = end;
            }
        }
    }
    run("sketch.finish", json!({}))?;
    Ok(json!({ "sketch": sketch_name, "lines": lines }))
}

fn summary(ops: &[Operation]) -> Value {
    json!(ops.iter().map(|o| json!({
        "operation": o.name,
        "tool": o.tool.name(),
        "chip_load_mm": o.tool.chip_load().map(|c| (c * 10000.0).round() / 10000.0),
        "warning": setup::check_tools(std::slice::from_ref(o)).into_iter().next(),
        "passes": o.passes.len(),
        "deepest_mm": (o.deepest() * 1000.0).round() / 1000.0,
        "cut_length_mm": (o.cut_length() * 10.0).round() / 10.0,
    })).collect::<Vec<_>>())
}

// ------------------------------------------------------------ definitions ----

fn vcarve_params(p: &Value) -> Result<Params, PluginError> {
    let d = Params::default();
    Ok(Params {
        bit_angle_deg: num(p, "bit_angle_deg", d.bit_angle_deg)?,
        max_depth: num(p, "max_depth", d.max_depth)?,
        safe_z: num(p, "safe_z", d.safe_z)?,
        feed: num(p, "feed", d.feed)?,
        plunge_feed: num(p, "plunge_feed", d.plunge_feed)?,
        flat_tool_diameter: num(p, "flat_tool_diameter", d.flat_tool_diameter)?,
        stepover: num(p, "stepover", d.stepover)?,
        stepdown: num(p, "stepdown", d.stepdown)?,
        floor_ridge: num(p, "floor_ridge", d.floor_ridge)?,
        ramp_angle_deg: num(p, "ramp_angle_deg", d.ramp_angle_deg)?,
        rpm: num(p, "rpm", d.rpm)?,
        ..d
    })
}

/// The toolpath's settings, with a library tool's exact shape, flutes and number when the form
/// names one ("tool").
fn kind_for(entry: &str, p: &Value) -> Result<Kind, PluginError> {
    let mut kind = kind_for_form(entry, p)?;
    if let Some(t) = tooldb::lookup(p)? {
        kind.use_library_tool(&t).map_err(|e| bad("tool", e.0))?;
    }
    Ok(kind)
}

fn kind_for_form(entry: &str, p: &Value) -> Result<Kind, PluginError> {
    let em = Tool::default();
    Ok(match entry {
        "carve" => {
            let params = vcarve_params(p)?;
            Kind::Vcarve {
                params,
                v_tool: job::v_tool_for(&params, params.feed, params.plunge_feed, params.rpm),
                clear_tool: job::clear_tool_for(&params, params.feed, params.plunge_feed, params.rpm),
            }
        }
        "profile" => {
            let d = ops::ProfileParams::default();
            Kind::Profile(ops::ProfileParams {
                tool: tool_from(p, ToolKind::EndMill, &em)?,
                depth: num(p, "depth", d.depth)?,
                side: choice::<Side>(p, "side", "outside", "outside, inside, on")?,
                direction: choice::<Direction>(p, "direction", "climb", "climb, conventional")?,
                allowance: num(p, "allowance", d.allowance)?,
                ramp_angle_deg: num(p, "ramp_angle_deg", d.ramp_angle_deg)?,
                tabs: num(p, "tabs", 0.0)?.max(0.0).round() as usize,
                tab_length: num(p, "tab_length", d.tab_length)?,
                tab_thickness: num(p, "tab_thickness", d.tab_thickness)?,
                step: d.step,
            })
        }
        "pocket" => {
            let d = ops::PocketParams::default();
            Kind::Pocket(ops::PocketParams {
                tool: tool_from(p, ToolKind::EndMill, &em)?,
                depth: num(p, "depth", d.depth)?,
                style: choice::<PocketStyle>(p, "style", "offset", "offset, raster")?,
                raster_angle_deg: num(p, "raster_angle_deg", d.raster_angle_deg)?,
                allowance: num(p, "allowance", d.allowance)?,
                ramp_angle_deg: num(p, "ramp_angle_deg", d.ramp_angle_deg)?,
                step: d.step,
            })
        }
        "drill" => {
            let d = ops::DrillParams::default();
            Kind::Drill(ops::DrillParams {
                tool: tool_from(p, ToolKind::Drill, &d.tool)?,
                depth: num(p, "depth", d.depth)?,
                peck: num(p, "peck", d.peck)?,
                full_retract: flag(p, "full_retract", d.full_retract),
                dwell_s: num(p, "dwell_s", d.dwell_s)?,
                min_diameter: num(p, "min_diameter", d.min_diameter)?,
                max_diameter: num(p, "max_diameter", d.max_diameter)?,
            })
        }
        "chamfer" => {
            let d = ops::ChamferParams::default();
            Kind::Chamfer(ops::ChamferParams {
                tool: tool_from(p, ToolKind::VBit, &d.tool)?,
                width: num(p, "width", d.width)?,
                side: choice::<Side>(p, "side", "outside", "outside, inside")?,
                direction: choice::<Direction>(p, "direction", "climb", "climb, conventional")?,
                step: d.step,
            })
        }
        "inlay" => {
            let d = ops::InlayParams::default();
            let params = vcarve_params(p)?;
            Kind::Inlay {
                inlay: ops::InlayParams {
                    pocket_depth: num(p, "pocket_depth", d.pocket_depth)?,
                    start_depth: num(p, "start_depth", d.start_depth)?,
                    male_depth: num(p, "male_depth", d.male_depth)?,
                    margin: num(p, "margin", d.margin)?,
                },
                params,
                v_tool: job::v_tool_for(&params, params.feed, params.plunge_feed, params.rpm),
                clear_tool: job::clear_tool_for(&params, params.feed, params.plunge_feed, params.rpm),
                part: choice::<InlayPart>(p, "part", "both", "both, female, male")?,
            }
        }
        "quick-engrave" => {
            let d = ops::EngraveParams::default();
            let kind_name = text(p, "tool_type").unwrap_or("v_bit").to_ascii_lowercase().replace('-', "_").replace(' ', "_");
            let tk: ToolKind = serde_json::from_value(json!(kind_name)).map_err(|_| bad("tool_type", "must be v_bit or end_mill"))?;
            Kind::QuickEngrave(ops::EngraveParams {
                tool: tool_from(p, tk, &d.tool)?,
                depth: num(p, "depth", d.depth)?,
                fill: choice::<ops::Fill>(p, "fill", "none", "none, offset, raster")?,
                fill_stepover: num(p, "fill_stepover", d.fill_stepover)?,
                raster_angle_deg: num(p, "raster_angle_deg", d.raster_angle_deg)?,
                step: d.step,
            })
        }
        "fluting" => {
            let d = ops::FluteParams::default();
            let kind_name = text(p, "tool_type").unwrap_or("ball_nose").to_ascii_lowercase().replace('-', "_").replace(' ', "_");
            let tk: ToolKind = serde_json::from_value(json!(kind_name)).map_err(|_| bad("tool_type", "must be ball_nose, v_bit or end_mill"))?;
            Kind::Fluting(ops::FluteParams {
                tool: tool_from(p, tk, &d.tool)?,
                depth: num(p, "depth", d.depth)?,
                ramp: choice::<ops::FluteRamp>(p, "ramp", "both", "full, start, end, both")?,
                ramp_length: num(p, "ramp_length", d.ramp_length)?,
                smooth: flag(p, "smooth", d.smooth),
                step: d.step,
            })
        }
        "prism" => {
            let d = ops::PrismParams::default();
            Kind::Prism(ops::PrismParams {
                tool: tool_from(p, ToolKind::VBit, &d.tool)?,
                height: num(p, "height", d.height)?,
                direction: choice::<Direction>(p, "direction", "climb", "climb, conventional")?,
                step: d.step,
            })
        }
        "thread-milling" => {
            let d = ops::ThreadParams::default();
            Kind::ThreadMill(ops::ThreadParams {
                tool: tool_from(p, ToolKind::ThreadMill, &d.tool)?,
                pitch: num(p, "pitch", d.pitch)?,
                length: num(p, "length", d.length)?,
                internal: one_of(p, "kind", "internal", &["internal", "external"])? == "internal",
                right_hand: one_of(p, "hand", "right", &["right", "left"])? == "right",
                major_diameter: num(p, "major_diameter", d.major_diameter)?,
                thread_depth: num(p, "thread_depth", d.thread_depth)?,
                radial_passes: num(p, "radial_passes", d.radial_passes as f64)?.max(1.0).round() as usize,
                min_diameter: num(p, "min_diameter", d.min_diameter)?,
                max_diameter: num(p, "max_diameter", d.max_diameter)?,
            })
        }
        "3d-roughing" => {
            let d = RoughParams::default();
            let tk = relief_tool_kind(p, "end_mill")?;
            Kind::Roughing3d(RoughParams {
                tool: tool_from(p, tk, &d.tool)?,
                allowance: num(p, "allowance", d.allowance)?,
                ramp_angle_deg: num(p, "ramp_angle_deg", d.ramp_angle_deg)?,
                source: relief_source(p)?,
                image: image_relief(p)?,
            })
        }
        "3d-finishing" => {
            let d = FinishParams::default();
            let tk = relief_tool_kind(p, "ball_nose")?;
            Kind::Finishing3d(FinishParams {
                tool: tool_from(p, tk, &d.tool)?,
                direction: choice::<RasterDir>(p, "direction", "x", "x, y, xy")?,
                allowance: num(p, "allowance", d.allowance)?,
                tolerance: num(p, "tolerance", d.tolerance)?,
                source: relief_source(p)?,
                image: image_relief(p)?,
            })
        }
        "photo-v-carve" => {
            let d = PhotoParams::default();
            let place = image_place(p, "width")?.ok_or_else(|| bad("image", "name the image file (in the images folder)"))?;
            Kind::PhotoVcarve(PhotoParams {
                tool: tool_from(p, ToolKind::VBit, &d.tool)?,
                place,
                line_spacing: num(p, "line_spacing", d.line_spacing)?,
                max_depth: num(p, "max_depth", d.max_depth)?,
                min_depth: num(p, "min_depth", d.min_depth)?,
                direction: choice::<img::LineDir>(p, "direction", "x", "x, y")?,
                lift_length: num(p, "lift_length", d.lift_length)?,
            })
        }
        other => return Err(PluginError::Unsupported(format!("unknown entry {other}"))),
    })
}

/// An image's placement from the form (`image`, its width under `width_key`,
/// `image_x`, `image_y`, `image_invert`); None without an image.
fn image_place(p: &Value, width_key: &str) -> Result<Option<ImagePlace>, PluginError> {
    let Some(path) = text(p, "image") else { return Ok(None) };
    let d = ImagePlace::default();
    let place = ImagePlace {
        image: path.to_string(),
        width: num(p, width_key, d.width)?,
        x: num(p, "image_x", d.x)?,
        y: num(p, "image_y", d.y)?,
        invert: flag(p, "image_invert", d.invert),
    };
    place.check().map_err(|e| bad("image", e.0))?;
    Ok(Some(place))
}

fn image_relief(p: &Value) -> Result<Option<ImageRelief>, PluginError> {
    Ok(match image_place(p, "image_width")? {
        None => None,
        Some(place) => Some(ImageRelief { place, depth: num(p, "image_depth", ImageRelief::default().depth)? }),
    })
}

/// The design's metadata as it will be once anything kept under the V-Carve plugin's keys
/// has moved to Carvepath's, and the values that move it. Writes merge these values in, so
/// the old and new copies never both count against the design's 256 KiB of properties.
fn migrated_metadata() -> Result<(Value, serde_json::Map<String, Value>), PluginError> {
    let meta = run("document.metadata", json!({}))?["metadata"].clone();
    let (mut meta, mut values) = carvepath_engine::store::migrate(&meta, img::LEGACY_IMAGES_KEY, img::IMAGES_KEY);
    let caches = carvepath_engine::store::drop_all(&meta, relief::LEGACY_CACHE_KEY);
    carvepath_engine::store::apply(&mut meta, &caches);
    values.extend(caches);
    // The app checks its size limit after each key it sets, in key order, and the new keys sort
    // before the old ones: removing the old copies first keeps a full design under the limit.
    let removals: serde_json::Map<String, Value> = values.iter().filter(|(_, v)| v.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect();
    if !removals.is_empty() {
        run("document.metadata.set", json!({ "values": removals }))?;
        values.retain(|_, v| !v.is_null());
    }
    Ok((meta, values))
}

/// Read an image from the granted "images" folder, shrink it to fit beside
/// the other images the job uses and keep it in the design, where the
/// exporter finds it.
fn read_image(place: &ImagePlace, job: &Job, replacing: &str) -> Result<Gray, PluginError> {
    // A dialog's live preview runs without folder grants (and a refused read ends the run): use the
    // copy of the picture kept in the design.
    if tooldb::in_preview() {
        let meta = run("document.metadata", json!({}))?["metadata"].clone();
        return img::kept_image(&meta, &img::image_key(&place.image)).ok_or_else(|| {
            bad("image", format!("the preview can't open {} from the images folder; press OK to make the toolpath, and later previews use the copy kept in the design", place.image))
        });
    }
    let bytes = craft::plugin::files::read_file("images", place.image.trim()).map_err(|e| match e {
        PluginError::LimitExceeded(m) => bad("image", format!("{}: too big to read ({m}); a plugin reads files up to about 1 MiB: save it smaller (or as JPEG)", place.image)),
        other => other,
    })?;
    let g = Gray::decode(&bytes).map_err(|e| bad("image", format!("{}: {}", place.image, e.0)))?;
    let key = img::image_key(&place.image);
    let others: Vec<String> = job
        .toolpaths
        .iter()
        .filter(|t| t.name != replacing)
        .filter_map(|t| t.kind.image())
        .map(|p| img::image_key(&p.image))
        .filter(|k| *k != key)
        .collect();
    let (meta, mut values) = migrated_metadata()?;
    let kept = img::for_keeping(&g, img::budget_for(&meta, &others));
    values.extend(img::keep_image(&meta, &key, &kept, &others));
    run("document.metadata.set", json!({ "values": values }))?;
    Ok(kept)
}

/// Create or replace a toolpath made from an image.
fn save_image_toolpath(entry: &str, p: &Value) -> Result<Value, PluginError> {
    let kind = kind_for(entry, p)?;
    let place = kind.image().cloned().ok_or_else(|| bad("image", "this toolpath is not made from an image"))?;
    let mut job = read_job()?;
    let name = text(p, "name").map(String::from).unwrap_or_else(|| job.fresh_name(kind.label()));
    let g = read_image(&place, &job, &name)?;
    let def = ToolpathDef { name: name.clone(), sketch: place.image.clone(), profiles: Vec::new(), curves: Vec::new(), drawn: Some(flag(p, "preview", true)), form: None, kind };
    let mut st = read_setup()?;
    if let Some(img) = match &def.kind { Kind::Roughing3d(r) => r.image.as_ref(), Kind::Finishing3d(f) => f.image.as_ref(), _ => None } {
        record_model_thickness(&mut st, img.depth)?;
    }
    let placed = job::with_model_gap(&def, &st);
    let ops = job::compute_image(&placed, &g).map_err(|e| bad("settings", e.to_string()))?;
    job.upsert(def.clone());
    write_job(&job)?;
    let preview = if flag(p, "preview", true) {
        let mut light = placed.clone();
        if let Kind::Finishing3d(f) = &mut light.kind {
            let span = place.width.max(place.height(&g));
            let lines_step = (span / 60.0).max(f.tool.stepover * f.tool.diameter);
            f.tool.stepover = (lines_step / f.tool.diameter).min(1.0);
        }
        let shown = job::compute_image(&light, &g).map_err(|e| bad("settings", e.to_string()))?;
        let shown = relief::thin_for_preview(&shown, 12_000);
        let plane = json!({ "world_plane": { "origin": [0.0, 0.0, 0.0], "x_dir": [1.0, 0.0, 0.0], "y_dir": [0.0, 1.0, 0.0] } });
        draw_preview(&name, &shown, &plane)?
    } else {
        delete_preview(&name)?;
        Value::Null
    };
    Ok(json!({
        "saved": name,
        "image": { "file": place.image, "kept_pixels": [g.w, g.h], "size_mm": [place.width, (place.height(&g) * 1000.0).round() / 1000.0], "at": [place.x, place.y] },
        "operations": summary(&ops),
        "preview": preview,
        "toolpaths": job.toolpaths.iter().map(|t| json!({ "name": t.name, "type": t.kind.label(), "source": t.sketch })).collect::<Vec<_>>(),
    }))
}

fn relief_tool_kind(p: &Value, default: &str) -> Result<ToolKind, PluginError> {
    let name = text(p, "tool_type").unwrap_or(default).to_ascii_lowercase().replace(['-', ' '], "_");
    match name.as_str() {
        "ball_nose" => Ok(ToolKind::BallNose),
        "end_mill" => Ok(ToolKind::EndMill),
        "bull_nose" => Ok(ToolKind::BullNose),
        "tapered_ball_nose" => Ok(ToolKind::TaperedBallNose),
        _ => Err(bad("tool_type", "must be ball_nose, end_mill, bull_nose or tapered_ball_nose")),
    }
}

fn relief_source(p: &Value) -> Result<ReliefSource, PluginError> {
    let d = ReliefSource::default();
    let s = ReliefSource {
        scale: num(p, "scale", d.scale)?,
        z_scale: num(p, "z_scale", d.z_scale)?,
        top_offset: num(p, "top_offset", d.top_offset)?,
        resolution: num(p, "resolution", d.resolution)?,
        // The Job Setup's modeling resolution (export applies the current one again).
        detail: read_setup()?.job.map_or(1.0, |j| j.resolution.detail()),
    };
    s.check().map_err(|e| bad("scale", e.0))?;
    Ok(s)
}

/// The body to machine: the one named, else the only visible body.
fn pick_body(p: &Value) -> Result<String, PluginError> {
    // A body picked in the view: [{type: body, name}].
    if let Some(n) = p.get("body").and_then(Value::as_array).and_then(|a| a.first()).and_then(|b| b["name"].as_str()).filter(|n| !n.is_empty()) {
        return Ok(n.to_string());
    }
    if let Some(n) = text(p, "body") {
        return Ok(n.to_string());
    }
    let doc = run("document.inspect", json!({ "timeline": false }))?;
    let names: Vec<String> = doc["bodies"]
        .as_array()
        .map(|a| a.iter().filter(|b| b["visible"].as_bool() != Some(false)).filter_map(|b| b["name"].as_str().map(String::from)).collect())
        .unwrap_or_default();
    match names.len() {
        0 => Err(bad("body", "the design has no visible body to machine; insert a model (mesh or solid) first")),
        1 => Ok(names[0].clone()),
        _ => Err(bad("body", format!("several bodies could be meant; name one: {}", names.join(", ")))),
    }
}

/// Read a body into a height map for a 3D toolpath. A map read by rays
/// (slow) is kept in the design so exports needn't read it again.
fn read_model(body: &str, src: &ReliefSource, tool_diameter: f64) -> Result<relief::ReadModel, PluginError> {
    let (cached, mut values) = migrated_metadata()?;
    let r = relief::read_body(src, body, tool_diameter, &cached, |cmd, params| {
        run(cmd, params).map_err(|e| carvepath_engine::Error(format!("{cmd}: {e:?}")))
    })
    .map_err(|e| bad("body", format!("{body}: {}", e.0)))?;
    if r.by == relief::ReadBy::Rays {
        values.extend(relief::cache_with(&cached, &r.key, &r.map));
        run("document.metadata.set", json!({ "values": values }))?;
    }
    Ok(r)
}

/// Create or replace a 3D toolpath, machining a body.
fn save_relief(entry: &str, p: &Value) -> Result<Value, PluginError> {
    let kind = kind_for(entry, p)?;
    let body = pick_body(p)?;
    let (src, tool_d) = kind.relief().map(|(s, d)| (s.clone(), d)).ok_or_else(|| bad("body", "this toolpath is not made from a body"))?;
    let rm = read_model(&body, &src, tool_d)?;
    let (mut hm, top) = (rm.map, rm.top);
    // The Job Setup's model position lowers the model in the material.
    let mut st = read_setup()?;
    record_model_thickness(&mut st, setup::model_depth(&hm) - src.top_offset)?;
    let gap = setup::gap_for_map(&hm, src.top_offset, &st);
    setup::lower_model(&mut hm, gap);
    let mut job = read_job()?;
    let name = text(p, "name").map(String::from).unwrap_or_else(|| job.fresh_name(kind.label()));
    let def = ToolpathDef { name: name.clone(), sketch: body.clone(), profiles: Vec::new(), curves: Vec::new(), drawn: Some(flag(p, "preview", true)), form: None, kind };
    let ops = compute_relief(&def, &hm).map_err(|e| bad("settings", e.to_string()))?;
    job.upsert(def.clone());
    write_job(&job)?;
    let preview = if flag(p, "preview", true) {
        // Finishing: fewer raster lines, so the preview stays readable and light.
        let mut light = def.clone();
        if let Kind::Finishing3d(f) = &mut light.kind {
            let span = ((hm.nx.max(hm.ny) - 1) as f64) * hm.d;
            let lines_step = (span / 60.0).max(f.tool.stepover * f.tool.diameter);
            f.tool.stepover = (lines_step / f.tool.diameter).min(1.0);
        }
        let shown = compute_relief(&light, &hm).map_err(|e| bad("settings", e.to_string()))?;
        let shown = relief::thin_for_preview(&shown, 12_000);
        // Toolpath Z0 is the stock top: the model's top (plus any offset).
        let plane = json!({ "world_plane": { "origin": [0.0, 0.0, top[2] + src.top_offset + gap], "x_dir": [1.0, 0.0, 0.0], "y_dir": [0.0, 1.0, 0.0] } });
        draw_preview(&name, &shown, &plane)?
    } else {
        delete_preview(&name)?;
        Value::Null
    };
    Ok(json!({
        "saved": name,
        "body": body,
        "model_samples": { "grid": [hm.nx, hm.ny], "spacing_mm": (hm.d * 10000.0).round() / 10000.0, "read_by": match rm.by { relief::ReadBy::Mesh => "mesh", relief::ReadBy::Rays => "rays (kept in the design for export)", relief::ReadBy::Cache => "kept from an earlier read" } },
        "note": rm.note,
        "operations": summary(&ops),
        "preview": preview,
        "toolpaths": job.toolpaths.iter().map(|t| json!({ "name": t.name, "type": t.kind.label(), "source": t.sketch })).collect::<Vec<_>>(),
    }))
}

/// The profiles picked in the view (`profiles`, from a selection field): their sketch and their
/// indices in it. All must be in one sketch.
fn picked_profiles(p: &Value) -> Result<(Option<Value>, Vec<usize>, Vec<String>), PluginError> {
    let Some(picks) = p.get("profiles").and_then(Value::as_array).filter(|a| !a.is_empty()) else { return Ok((None, Vec::new(), Vec::new())) };
    let mut sketch: Option<Value> = None;
    let mut indices = Vec::new();
    let mut curves = Vec::new();
    for pick in picks {
        let Some(sk) = pick.get("sketch").filter(|v| !v.is_null()) else {
            return Err(bad("profiles", "pick shapes in a sketch"));
        };
        match &sketch {
            Some(s) if s != sk => return Err(bad("profiles", "the picks are in different sketches: pick them in one sketch")),
            _ => sketch = Some(sk.clone()),
        }
        // A closed profile ({type: profile, index}) or a sketch curve ({type: external_sketch_curve, id}).
        if let Some(i) = pick.get("index").and_then(Value::as_u64) {
            if !indices.contains(&(i as usize)) {
                indices.push(i as usize);
            }
        } else if let Some(id) = pick.get("id").and_then(Value::as_str) {
            if !curves.iter().any(|c| c == id) {
                curves.push(id.to_string());
            }
        } else {
            return Err(bad("profiles", "pick closed profiles or lines of a sketch"));
        }
    }
    Ok((sketch, indices, curves))
}

/// Create or replace one toolpath in the design's list.
fn save_toolpath(entry: &str, p: &Value) -> Result<Value, PluginError> {
    let kind = kind_for(entry, p)?;
    let (picked_sketch, profiles, curves) = picked_profiles(p)?;
    let sketch_ref = match picked_sketch {
        Some(s) => s,
        None => pick_sketch(p, matches!(entry, "drill" | "quick-engrave" | "fluting" | "thread-milling"))?,
    };
    let inspected = run("sketch.inspect", json!({ "sketch": sketch_ref }))?;
    let sketch = parse_sketch(&inspected.to_string()).map_err(|e| bad("sketch", e.to_string()))?;
    let mut job = read_job()?;
    let name = text(p, "name").map(String::from).unwrap_or_else(|| job.fresh_name(kind.label()));
    let def = ToolpathDef { name: name.clone(), sketch: sketch.name.clone(), profiles, curves, drawn: Some(flag(p, "preview", true)), form: None, kind };
    // Compute now: it checks the settings against the geometry before saving.
    let ops = compute(&def, &sketch).map_err(|e| bad("settings", e.to_string()))?;
    job.upsert(def);
    write_job(&job)?;
    let preview = if flag(p, "preview", true) {
        draw_preview(&name, &ops, &inspected)?
    } else {
        delete_preview(&name)?;
        Value::Null
    };
    Ok(json!({
        "saved": name,
        "sketch": sketch.name,
        "operations": summary(&ops),
        "preview": preview,
        "toolpaths": job.toolpaths.iter().map(|t| json!({ "name": t.name, "type": t.kind.label(), "sketch": t.sketch })).collect::<Vec<_>>(),
    }))
}

/// The entries that make a toolpath.
const TOOLPATH_ENTRIES: [&str; 13] = ["carve", "profile", "pocket", "drill", "chamfer", "inlay", "quick-engrave", "fluting", "prism", "thread-milling", "3d-roughing", "3d-finishing", "photo-v-carve"];

/// Keep the form a toolpath was made with, named as saved so reopening it replaces the toolpath.
fn keep_form(name: &str, entry: &str, mut params: Value) -> Result<(), PluginError> {
    let mut job = read_job()?;
    if let Some(t) = job.toolpaths.iter_mut().find(|t| t.name == name) {
        if let Some(o) = params.as_object_mut() {
            o.insert("name".into(), json!(name));
        }
        t.form = Some(json!({ "entry": entry, "params": params }));
        write_job(&job)?;
    }
    Ok(())
}

/// Delete a toolpath's preview sketch ("<name> toolpath"), if there is one.
fn delete_preview(name: &str) -> Result<(), PluginError> {
    let preview = format!("{name} toolpath");
    let doc = run("document.inspect", json!({ "timeline": "summary", "bodies": false }))?;
    if doc["timeline"].as_array().map_or(false, |t| t.iter().any(|f| f["name"].as_str() == Some(preview.as_str()))) {
        run("timeline.delete", json!({ "feature": preview }))?;
    }
    Ok(())
}

/// List, remove, reorder or clear the design's toolpaths (scripts: the toolpaths-manage entry).
fn manage(p: &Value) -> Result<Value, PluginError> {
    let mut job = read_job()?;
    let action = text(p, "action").unwrap_or("list").to_ascii_lowercase();
    let name = text(p, "name");
    let mut note = String::new();
    match action.as_str() {
        "list" => {}
        "remove" => {
            let n = name.ok_or_else(|| bad("name", "which toolpath to remove"))?;
            if !job.remove(n) {
                return Err(bad("name", format!("no toolpath called '{n}'")));
            }
            // Its preview goes too, if there is one.
            delete_preview(n)?;
            write_job(&job)?;
            note = format!("removed {n}");
        }
        "move" => {
            let n = name.ok_or_else(|| bad("name", "which toolpath to move"))?;
            let pos = num(p, "position", 1.0)?.max(1.0) as usize - 1;
            if !job.move_to(n, pos) {
                return Err(bad("name", format!("no toolpath called '{n}'")));
            }
            write_job(&job)?;
            note = format!("moved {n} to position {}", pos + 1);
        }
        "clear" => {
            job.toolpaths.clear();
            write_job(&job)?;
            note = "cleared the list (preview sketches are left in place)".into();
        }
        _ => return Err(bad("action", "must be list, remove, move or clear")),
    }
    // "Show the material and setup above the list".
    let st = read_setup()?;
    let summary = if flag(p, "summary", false) { setup_summary(&st) } else { Value::Null };
    Ok(json!({
        "setup": summary,
        "note": note,
        "toolpaths": job.toolpaths.iter().enumerate().map(|(i, t)| json!({ "position": i + 1, "name": t.name, "type": t.kind.label(), "sketch": t.sketch })).collect::<Vec<_>>(),
    }))
}

// ------------------------------------------------------------------ setup ----

/// The design's setup, read without parsing the rest of its properties (kept images can be large).
/// Through document.inspect: the dialog hook runs as a read entry, and SolidCraft 0.50.0 doesn't
/// mark document.metadata as read-only.
fn read_setup() -> Result<setup::Setup, PluginError> {
    let raw = commands::run("document.inspect", &json!({ "timeline": false, "bodies": false }).to_string())?;
    Ok(setup::stored_in_reply(&raw))
}

fn write_setup(s: &setup::Setup) -> Result<(), PluginError> {
    run("document.metadata.set", json!({ "values": { setup::METADATA_KEY: s } }))?;
    Ok(())
}

/// An enum's name as the forms spell it.
/// Toolpath forms that pick their profiles in the view, choose a library tool by number and work
/// in the Job Setup's units (no Units choice of their own).
const JOB_UNITS_FORMS: &[&str] = &[
    "v-carve", "v-carve-inlay", "profile", "pocket", "drilling", "chamfer", "quick-engrave", "fluting", "prism", "thread-milling",
    "3d-roughing", "3d-finishing", "photo-v-carve",
];

fn word<T: serde::Serialize>(v: T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
}

fn job_setup_from(p: &Value, base: &setup::JobSetup) -> Result<setup::JobSetup, PluginError> {
    let units: setup::JobUnits = choice(p, "units", &word(base.units), "mm, in")?;
    // Lengths come in the form's units and are kept in mm.
    let k = units.mm();
    let len = |key: &str, mm: f64| length_mm(p, key, mm, k);
    let j = setup::JobSetup {
        job_type: choice(p, "job_type", &word(base.job_type), "single_sided, double_sided")?,
        units,
        width: len("width", base.width)?,
        height: len("height", base.height)?,
        thickness: len("thickness", base.thickness)?,
        x: len("material_x", base.x)?,
        y: len("material_y", base.y)?,
        datum: choice(p, "xy_datum", &word(base.datum), "lower_left, lower_right, upper_left, upper_right, center")?,
        use_offset: flag(p, "use_offset", base.use_offset),
        offset_x: len("datum_offset_x", base.offset_x)?,
        offset_y: len("datum_offset_y", base.offset_y)?,
        z_zero: choice(p, "z_zero", &word(base.z_zero), "surface, bed")?,
        zero_same_side: flag(p, "zero_same_side", base.zero_same_side),
        flip: choice(p, "flip", &word(base.flip), "end_over_end, side_over_side")?,
        resolution: choice(p, "resolution", &word(base.resolution), "standard, high, very_high")?,
        model_position: Some(choice(p, "model_position", &word(base.model_position.unwrap_or_default()), "gap_above, gap_below")?),
        model_gap: Some(len("model_gap", base.model_gap.unwrap_or(0.0))?),
    };
    j.check().map_err(|e| bad("material", e))?;
    Ok(j)
}

/// The Machine Setup form: heights, home and how the G-code is written. Lengths come in the
/// job's units (the form's hidden `units`).
fn machine_setup_from(p: &Value, job: &setup::JobSetup, base: &setup::MachineSetup) -> Result<setup::MachineSetup, PluginError> {
    let units: setup::JobUnits = choice(p, "units", &word(job.units), "mm, in")?;
    let k = units.mm();
    let len = |key: &str, mm: f64| length_mm(p, key, mm, k);
    let m = setup::MachineSetup {
        safe_z: len("safe_z", base.safe_z)?,
        plunge_gap: Some(len("plunge_gap", base.plunge_gap.unwrap_or(base.safe_z.min(2.0)))?),
        home_x: len("home_x", base.home_x)?,
        home_y: len("home_y", base.home_y)?,
        home_z: len("home_z", base.home_z)?,
        return_home: flag(p, "return_home", base.return_home),
        units: choice(p, "output_units", &word(base.units), "mm, inch")?,
        tool_change: choice(p, "tool_change", &word(base.tool_change), "pause, m6")?,
        spindle_delay_s: num(p, "spindle_delay_s", base.spindle_delay_s)?,
        spindle_start: Some(choice(p, "spindle_start", &word(base.spindle_start()), "pause, wait, none")?),
        ..*base
    };
    m.check().map_err(|e| bad("machine", e))?;
    Ok(m)
}

/// Draw the material as a box in a 3D sketch "Job material" (its top on the design's XY plane),
/// with X and Y arrows at X0 Y0 and a Z mark at Z0, replacing an earlier one.
fn draw_material(j: &setup::JobSetup) -> Result<Value, PluginError> {
    const NAME: &str = "Job material";
    let doc = run("document.inspect", json!({ "timeline": "summary", "bodies": false }))?;
    if doc["timeline"].as_array().map_or(false, |t| t.iter().any(|f| f["name"].as_str() == Some(NAME))) {
        run("timeline.delete", json!({ "feature": NAME }))?;
    }
    run("sketch.create", json!({ "plane": "XY", "name": NAME }))?;
    run("sketch.options", json!({ "sketch_3d": true }))?;
    let (x0, y0, x1, y1, t) = (j.x, j.y, j.x + j.width, j.y + j.height, j.thickness);
    let rect = |z: f64| vec![[x0, y0, z], [x1, y0, z], [x1, y1, z], [x0, y1, z], [x0, y0, z]];
    let mut lines: Vec<Vec<[f64; 3]>> = vec![rect(0.0), rect(-t)];
    for (x, y) in [(x0, y0), (x1, y0), (x1, y1), (x0, y1)] {
        lines.push(vec![[x, y, 0.0], [x, y, -t]]);
    }
    let [ox, oy] = j.origin();
    let oz = -j.z_shift();
    let a = (j.width.min(j.height) * 0.2).max(1.0);
    let h = a * 0.25;
    lines.push(vec![[ox, oy, oz], [ox + a, oy, oz]]);
    lines.push(vec![[ox + a - h, oy + h * 0.5, oz], [ox + a, oy, oz], [ox + a - h, oy - h * 0.5, oz]]);
    lines.push(vec![[ox, oy, oz], [ox, oy + a, oz]]);
    lines.push(vec![[ox - h * 0.5, oy + a - h, oz], [ox, oy + a, oz], [ox + h * 0.5, oy + a - h, oz]]);
    lines.push(vec![[ox, oy, oz], [ox, oy, oz + a]]);
    for pts in &lines {
        run("sketch.line3d", json!({ "points": pts }))?;
    }
    run("sketch.finish", json!({}))?;
    Ok(json!(NAME))
}

fn job_setup(p: &Value) -> Result<Value, PluginError> {
    let mut s = read_setup()?;
    let (position, gap) = s.model_placement();
    let base = setup::JobSetup { model_position: Some(position), model_gap: Some(gap), ..s.job.unwrap_or_default() };
    let j = job_setup_from(p, &base)?;
    s.job = Some(j);
    write_setup(&s)?;
    let preview = if flag(p, "preview", true) { draw_material(&j)? } else { Value::Null };
    let [ox, oy] = j.origin();
    let k = j.units.mm();
    let r = |v: f64| (v / k * 10000.0).round() / 10000.0;
    let double = j.double_sided();
    Ok(json!({
        "job_type": word(j.job_type),
        "units": word(j.units),
        "material": [r(j.width), r(j.height), r(j.thickness)],
        "material_corner": [r(j.x), r(j.y)],
        "x0_y0_at": [r(ox), r(oy)],
        "z0": match j.z_zero { setup::ZZero::Surface => "top of the material", setup::ZZero::Bed => "machine bed (underside of the material)" },
        "side_2": if double { json!({ "flip": word(j.flip), "z0_same_side": j.zero_same_side, "how": "toolpaths whose sketch faces down (on the underside) cut side 2; export each side to its own file" }) } else { Value::Null },
        "modeling_resolution": word(j.resolution),
        "preview": preview,
        "note": "G-code from File › Export now uses this setup; existing toolpaths need no change.",
    }))
}

/// Keep the 3D model's thickness for the Job Setup to show (only when it changed).
fn record_model_thickness(s: &mut setup::Setup, mm: f64) -> Result<(), PluginError> {
    let mm = (mm * 1000.0).round() / 1000.0;
    if mm > 0.0 && s.model_thickness != Some(mm) {
        s.model_thickness = Some(mm);
        write_setup(s)?;
    }
    Ok(())
}

fn material_setup(p: &Value) -> Result<Value, PluginError> {
    let mut s = read_setup()?;
    let m = machine_setup_from(p, &s.job.unwrap_or_default(), &s.machine.unwrap_or_default())?;
    s.machine = Some(m);
    write_setup(&s)?;
    Ok(json!({ "summary": setup_summary(&s) }))
}

/// The setup in words, in the job's units: for the Machine Setup's reply and the Toolpaths list.
fn setup_summary(s: &setup::Setup) -> Value {
    let j = s.job.unwrap_or_default();
    let m = s.machine.unwrap_or_default();
    let k = j.units.mm();
    let u = word(j.units);
    let f = |v: f64| format!("{} {u}", (v / k * 1000.0).round() / 1000.0);
    let [ox, oy] = j.origin();
    let mut out = json!({
        "material": format!("{} x {} x {}", f(j.width), f(j.height), f(j.thickness)),
        "job_type": word(j.job_type),
        "xy_datum": format!("{}{} (at {}, {} in the design)", word(j.datum), if j.use_offset { format!(", offset {} {}", f(j.offset_x), f(j.offset_y)) } else { String::new() }, f(ox), f(oy)),
        "z_zero": word(j.z_zero),
        "clearance_z1": f(m.safe_z),
        "plunge_z2": m.plunge_gap.map_or("from Z1".to_string(), f),
        "home": format!("X {} Y {}, Z {} above the material{}", f(m.home_x), f(m.home_y), f(m.home_z), if m.return_home { ", returns there" } else { "" }),
    });
    if let Some(mt) = s.model_thickness {
        let above = s.model_gap_above(mt).unwrap_or(0.0);
        out["model"] = json!(format!("{} thick, {} below the top (modeling plane Z {})", f(mt), f(above), f(-(above + mt))));
    }
    out
}

impl exports::craft::plugin::ui_provider::Guest for Plugin {
    fn describe() -> craft::plugin::ui::Declarations {
        tooldb::declarations()
    }
    /// Panel actions run as their entries (with the event as params); nothing more to do here.
    fn on_event(_event: craft::plugin::ui::UiEvent) -> Result<(), PluginError> {
        Ok(())
    }
    fn on_enter(_workspace: String) -> Result<(), PluginError> {
        Ok(())
    }
    fn on_exit(_workspace: String) -> Result<(), PluginError> {
        Ok(())
    }
}

impl exports::craft::plugin::dialog_provider::Guest for Plugin {
    /// Fill the setup forms with what the design has, so reopening one shows the current setup.
    fn update_fields(entry: String, values: String) -> Result<String, PluginError> {
        let values: Value = serde_json::from_str(&values).unwrap_or(Value::Null);
        let s = read_setup()?;
        let d = |v: Value| json!({ "default": v });
        let out = match entry.as_str() {
            "job-setup" => {
                let j = s.job.unwrap_or_default();
                // Lengths in the units picked in the form, so switching Units converts every
                // length still showing the setup's value (fields typed in are left as typed).
                let shown: setup::JobUnits = choice(&values, "units", &word(j.units), "mm, in").unwrap_or(j.units);
                let l = |v: f64| d(json!(length_text(v, shown)));
                let mut o = json!({
                    "job_type": d(json!(word(j.job_type))), "units": d(json!(word(j.units))),
                    "width": l(j.width), "height": l(j.height), "thickness": l(j.thickness),
                    "material_x": l(j.x), "material_y": l(j.y),
                    "xy_datum": d(json!(word(j.datum))), "use_offset": d(json!(j.use_offset)),
                    "datum_offset_x": l(j.offset_x), "datum_offset_y": l(j.offset_y),
                    "z_zero": d(json!(word(j.z_zero))), "zero_same_side": d(json!(j.zero_same_side)),
                    "flip": d(json!(word(j.flip))), "resolution": d(json!(word(j.resolution))),
                });
                if s.job.is_none() {
                    o["width"]["hint"] = json!("No setup yet: enter your material's size");
                }
                let (position, gap) = s.model_placement();
                o["model_position"] = d(json!(word(position)));
                o["model_gap"] = d(json!(length_text(gap, shown)));
                // As Vectric shows them: the model's thickness and its modeling plane.
                let r = |v: f64| (v / shown.mm() * 10000.0).round() / 10000.0;
                let u = word(shown);
                o["model_gap"]["hint"] = json!(match s.model_thickness {
                    Some(mt) => {
                        let above = s.model_gap_above(mt).unwrap_or(0.0);
                        format!("Model thickness {} {u} · modeling plane Z {} {u}", r(mt), r(-(above + mt)))
                    }
                    None => "No 3D model yet: a 3D toolpath records its model's thickness".to_string(),
                });
                o
            }
            "material-setup" => {
                let j = s.job.unwrap_or_default();
                let m = s.machine.unwrap_or_default();
                let k = j.units.mm();
                let r = |v: f64| (v / k * 10000.0).round() / 10000.0;
                let l = |v: f64| d(json!(r(v)));
                // The job's units, for the lengths; set in the Job Setup, so not shown here.
                json!({
                    "units": { "default": word(j.units), "value": word(j.units), "visible": false },
                    "safe_z": l(m.safe_z), "plunge_gap": l(m.plunge_gap.unwrap_or(m.safe_z.min(2.0))),
                    "home_x": l(m.home_x), "home_y": l(m.home_y), "home_z": l(m.home_z), "return_home": d(json!(m.return_home)),
                    "output_units": d(json!(word(m.units))), "tool_change": d(json!(word(m.tool_change))), "spindle_delay_s": d(json!(m.spindle_delay_s)), "spindle_start": d(json!(word(m.spindle_start()))),
                })
            }
            // Every toolpath form takes the job's units.
            _ if units_table::FIELDS.iter().any(|f| f.0 == entry) => {
                let u = s.job.map_or(setup::JobUnits::Mm, |j| j.units);
                let mut o = json!({ "units": d(json!(word(u))) });
                // Forms laid out as Pocket is: the job's units, not a choice of their own, with
                // their lengths' and feeds' defaults in those units.
                if JOB_UNITS_FORMS.contains(&entry.as_str()) {
                    o["units"] = json!({ "default": word(u), "value": word(u), "visible": false });
                    if u == setup::JobUnits::In {
                        for (e, field, mm, feed) in units_table::FIELDS {
                            if *e == entry && *mm != 0.0 {
                                let k = if *feed { 10.0 } else { 10_000.0 };
                                o[*field] = json!({ "default": (mm / 25.4 * k).round() / k });
                            }
                        }
                    }
                }
                // The named library tool's sizes, speeds and feeds.
                tooldb::form_defaults(&entry, &values, u, &mut o);
                o
            }
            _ => json!({}),
        };
        Ok(out.to_string())
    }
}

impl exports::craft::plugin::entry::Guest for Plugin {
    fn execute(entry: String, params: String) -> Result<String, PluginError> {
        let p: Value = if params.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&params).map_err(|e| bad("params", format!("not JSON: {e}")))?
        };
        // The form as filled in, kept with a new toolpath so it can be reopened for editing.
        let as_filled = p.clone();
        // Lengths and feeds in inches become mm; the rest of the plugin works in mm.
        let mut p = p;
        // Forms laid out as Pocket is are always in the job's units.
        if JOB_UNITS_FORMS.contains(&entry.as_str()) {
            if let Some(j) = read_setup()?.job {
                p["units"] = json!(word(j.units));
            }
        }
        if text(&p, "units") == Some("in") {
            for (e, field, _, _) in units_table::FIELDS {
                if *e == entry {
                    if let Some(v) = p.get(*field).and_then(Value::as_f64) {
                        p[*field] = json!(v * 25.4);
                    }
                }
            }
        }
        // Menu-facing entry names -> internal kinds.
        let kind = match entry.as_str() {
            "v-carve" | "carve" => "carve",
            "drilling" | "drill" => "drill",
            "v-carve-inlay" | "inlay" => "inlay",
            other => other,
        };
        let out = match kind {
            "toolpaths-manage" => manage(&p)?,
            // The ribbon button opens the panel; the panel's own events come back here too.
            "toolpaths" if p.get("panel").is_some() => toolpaths_panel::on_change(&p)?,
            "toolpaths" => toolpaths_panel::open()?,
            "toolpath-up" | "toolpath-down" | "toolpath-delete" => toolpaths_panel::action(kind)?,
            "toolpath-edit" => toolpaths_panel::edit(&p)?,
            "job-setup" => job_setup(&p)?,
            // The ribbon button opens the panel; the panel's own events come back here too.
            "tool-database" if p.get("panel").is_some() => tooldb::on_change(&p)?,
            "tool-database" => tooldb::open()?,
            "tool-new" | "tool-copy" | "tool-delete" => tooldb::action(kind)?,
            "material-setup" | "machine-setup" => material_setup(&p)?,
            "carve" | "profile" | "pocket" | "drill" | "chamfer" | "inlay" | "quick-engrave" | "fluting" | "prism" | "thread-milling" => save_toolpath(kind, &p)?,
            "3d-roughing" | "3d-finishing" if text(&p, "image").is_some() => save_image_toolpath(kind, &p)?,
            "3d-roughing" | "3d-finishing" => save_relief(kind, &p)?,
            "photo-v-carve" => save_image_toolpath(kind, &p)?,
            other => return Err(PluginError::Unsupported(format!("unknown entry {other}"))),
        };
        // A toolpath made from its form keeps that form, for Edit in the Toolpaths panel.
        if TOOLPATH_ENTRIES.contains(&kind) && !tooldb::in_preview() {
            if let Some(name) = out["saved"].as_str() {
                keep_form(name, &entry, as_filled)?;
            }
        }
        // Whatever changed the toolpaths or the setup shows in the Toolpaths panel.
        if matches!(
            kind,
            "toolpaths-manage" | "job-setup" | "material-setup" | "machine-setup" | "carve" | "profile" | "pocket" | "drill" | "chamfer" | "inlay" | "quick-engrave" | "fluting" | "prism" | "thread-milling" | "3d-roughing" | "3d-finishing" | "photo-v-carve"
        ) {
            toolpaths_panel::refresh_quietly();
        }
        Ok(out.to_string())
    }
}
export!(Plugin);

#[cfg(test)]
mod length_tests {
    use super::*;
    use setup::JobUnits::{In, Mm};

    #[test]
    fn setup_lengths_take_fractions_and_units() {
        let p = json!({"a": "3/4", "b": "1 1/2", "c": "19 mm", "d": "3/4 in", "e": 0.75, "f": "", "g": "3/4x"});
        let mm = |key: &str| length_mm(&p, key, 5.0, 25.4).unwrap();
        assert!((mm("a") - 19.05).abs() < 1e-9);
        assert!((mm("b") - 38.1).abs() < 1e-9);
        assert!((mm("c") - 19.0).abs() < 1e-9, "a written unit wins over the job's");
        assert!((mm("d") - 19.05).abs() < 1e-9);
        assert!((mm("e") - 19.05).abs() < 1e-9);
        assert_eq!(mm("f"), 5.0, "empty keeps the default");
        assert!(length_mm(&p, "g", 5.0, 25.4).is_err());
    }

    #[test]
    fn setup_lengths_show_with_their_unit() {
        assert_eq!(length_text(19.05, In), "3/4 in");
        assert_eq!(length_text(38.1, In), "1 1/2 in");
        assert_eq!(length_text(25.4 * 24.0, In), "24 in");
        assert_eq!(length_text(20.0, In), "0.7874 in");
        assert_eq!(length_text(0.0, In), "0 in");
        assert_eq!(length_text(18.0, Mm), "18 mm");
        assert_eq!(length_text(12.7, Mm), "12.7 mm");
    }
}
