//! SolidCraft "Carvepath" plugin: CNC router toolpaths kept as a list in the
//! design (its metadata), computed by carvepath-engine. Each toolpath command saves
//! (or replaces, by name) one toolpath and draws a preview of it; the
//! "Export G-code" exporter writes the whole list.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo))]

wit_bindgen::generate!({ world: "carvepath", path: "../../wit" });

use carvepath_engine::image::{self as img, Gray, ImagePlace};
use carvepath_engine::job::{self, Job, Kind, METADATA_KEY, Plane, ToolpathDef, compute, compute_relief};
use carvepath_engine::ops::Operation;
use carvepath_engine::relief;
use carvepath_engine::{parse_sketch, setup};
use craft::plugin::commands;
use craft::plugin::types::{CommandFailure, FieldFailure, PluginError};
use form::{Source, Toolpath, flag, text, word};
use serde_json::{Map, Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

mod form;
mod panel;
mod tooldb;
mod toolpaths_panel;
mod units_table;

struct Plugin;

fn bad(field: &str, reason: impl Into<String>) -> PluginError {
    PluginError::InvalidInput(FieldFailure { field: field.into(), reason: reason.into() })
}

/// A host error as a sentence for the user (its Debug form is for logs).
pub(crate) fn error_text(e: &PluginError) -> String {
    match e {
        PluginError::CommandFailed(f) => format!("{} failed: {}", f.command, f.reason),
        PluginError::InvalidInput(f) | PluginError::InvalidManifest(f) => format!("{}: {}", f.field, f.reason),
        PluginError::PermissionDenied(s) | PluginError::LimitExceeded(s) | PluginError::Trap(s) | PluginError::Unsupported(s) => s.clone(),
        PluginError::Cancelled => "cancelled".into(),
    }
}

// ------------------------------------------------------------ the host ----

/// Commands that only read the design: the rest may change it.
const READS: &[&str] = &["document.inspect", "document.metadata", "sketch.inspect", "plugin.preview"];

thread_local! {
    /// This run's `document.inspect` reply (no timeline, no bodies) as text, and parsed once
    /// something needs more than the setup. Cleared when a command may have changed the design.
    static DOC_TEXT: RefCell<Option<Rc<str>>> = const { RefCell::new(None) };
    static DOC: RefCell<Option<Rc<Value>>> = const { RefCell::new(None) };
    /// Whether this run is a dialog's live preview (it can't change within a run).
    static PREVIEW: Cell<Option<bool>> = const { Cell::new(None) };
    /// Host commands this run has made (a run may make 256).
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

/// Start a run afresh: the instance may be reused, and the design may have changed since the last.
fn begin_run() {
    forget_doc();
    PREVIEW.set(None);
    CALLS.set(0);
}

fn forget_doc() {
    DOC_TEXT.set(None);
    DOC.set(None);
}

/// Host commands this run has made so far.
pub(crate) fn host_calls() -> usize {
    CALLS.get()
}

fn run_text(cmd: &str, params: &Value) -> Result<String, PluginError> {
    CALLS.set(CALLS.get() + 1);
    let reply = commands::run(cmd, &params.to_string());
    if !READS.contains(&cmd) {
        forget_doc();
    }
    reply
}

fn run(cmd: &str, params: Value) -> Result<Value, PluginError> {
    let reply = run_text(cmd, &params)?;
    serde_json::from_str(&reply)
        .map_err(|e| PluginError::CommandFailed(CommandFailure { command: cmd.into(), reason: format!("reply is not JSON: {e}") }))
}

/// The design (`document.inspect`, without timeline or bodies) as text.
fn doc_text() -> Result<Rc<str>, PluginError> {
    if let Some(t) = DOC_TEXT.with_borrow(Clone::clone) {
        return Ok(t);
    }
    let t: Rc<str> = run_text("document.inspect", &json!({ "timeline": false, "bodies": false }))?.into();
    DOC_TEXT.set(Some(t.clone()));
    Ok(t)
}

/// The design (`document.inspect`, without timeline or bodies).
fn doc() -> Result<Rc<Value>, PluginError> {
    if let Some(d) = DOC.with_borrow(Clone::clone) {
        return Ok(d);
    }
    let d: Rc<Value> =
        Rc::new(serde_json::from_str(&doc_text()?).map_err(|e| {
            PluginError::CommandFailed(CommandFailure { command: "document.inspect".into(), reason: format!("reply is not JSON: {e}") })
        })?);
    DOC.set(Some(d.clone()));
    Ok(d)
}

/// Whether this run is a dialog's live preview (which has no folder grants and no panels).
fn in_preview() -> bool {
    if let Some(p) = PREVIEW.get() {
        return p;
    }
    let p = run("plugin.preview", json!({})).ok().and_then(|v| v["preview"].as_bool()).unwrap_or(false);
    PREVIEW.set(Some(p));
    p
}

/// Set design metadata values in one write (one undo step); nothing when there are none.
fn set_metadata(values: Map<String, Value>) -> Result<(), PluginError> {
    if !values.is_empty() {
        run("document.metadata.set", json!({ "values": values }))?;
    }
    Ok(())
}

/// Whether the timeline has a feature called `name`.
fn has_feature(name: &str) -> Result<bool, PluginError> {
    let doc = run("document.inspect", json!({ "timeline": "summary", "bodies": false }))?;
    Ok(doc["timeline"].as_array().is_some_and(|t| t.iter().any(|f| f["name"].as_str() == Some(name))))
}

// ----------------------------------------------------------- design access ----

/// The design's toolpaths, without those whose drawing was deleted (that deletes the toolpath;
/// the next change to the list writes it without them, and undoing the delete brings them back).
fn read_job() -> Result<Job, PluginError> {
    let doc = doc()?;
    let mut job: Job = match job::stored(&doc["metadata"]) {
        None | Some(Value::Null) => return Ok(Job::default()),
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| bad("toolpaths", format!("the design's toolpath list can't be read: {e}")))?,
    };
    job.drop_undrawn(&job::sketch_names(&doc));
    Ok(job)
}

/// The metadata values that keep `job`: under the current key, the pre-rename copy dropped so only
/// one list remains.
fn job_values(job: &Job) -> Map<String, Value> {
    let mut job = job.clone();
    job.version = 1;
    let mut m = Map::new();
    m.insert(METADATA_KEY.into(), json!(job));
    m.insert(job::LEGACY_METADATA_KEY.into(), Value::Null);
    m
}

fn write_job(job: &Job) -> Result<(), PluginError> {
    set_metadata(job_values(job))
}

/// The design's setup, read without parsing the rest of its properties (kept images can be large,
/// and a dialog hook has a small budget). Through document.inspect: the dialog hook runs as a read
/// entry, and SolidCraft doesn't mark document.metadata as read-only.
fn read_setup() -> Result<setup::Setup, PluginError> {
    Ok(setup::stored_in_reply(&doc_text()?))
}

fn setup_values(s: &setup::Setup) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert(setup::METADATA_KEY.into(), json!(s));
    m
}

fn write_setup(s: &setup::Setup) -> Result<(), PluginError> {
    set_metadata(setup_values(s))
}

/// The sketch to work on: the one named, else the one being edited, else the
/// only suitable sketch (closed profiles, or any curves).
fn pick_sketch(p: &Value, any_curves: bool) -> Result<Value, PluginError> {
    if let Some(n) = text(p, "sketch") {
        return Ok(json!(n));
    }
    let doc = doc()?;
    if let Some(active) = doc.get("active_sketch").filter(|v| !v.is_null()) {
        return Ok(active.clone());
    }
    // Circles don't make profiles reliably known from the summary: for them, any sketch with curves.
    let count = if any_curves { "curves" } else { "profiles" };
    let names: Vec<String> = doc["sketches"]
        .as_array()
        .map(|a| a.iter().filter(|s| s[count].as_u64().unwrap_or(0) > 0).filter_map(|s| s["name"].as_str().map(String::from)).collect())
        .unwrap_or_default();
    let names: Vec<String> = names.into_iter().filter(|n| !n.ends_with(" toolpath")).collect();
    match names.as_slice() {
        [] => Err(bad("sketch", "no suitable sketch in this design; name one")),
        [one] => Ok(json!(one)),
        _ => Err(bad("sketch", format!("several sketches could be meant; name one: {}", names.join(", ")))),
    }
}

// ---------------------------------------------------------------- preview ----

/// Draw operations (in `plane`'s coordinates) as 3D lines in a sketch "<name> toolpath",
/// replacing an earlier one of that name.
fn draw_preview(name: &str, ops: &[Operation], plane: &Plane) -> Result<Value, PluginError> {
    let sketch_name = format!("{name} toolpath");
    if has_feature(&sketch_name)? {
        run("timeline.delete", json!({ "feature": sketch_name }))?;
    }
    run("sketch.create", json!({ "plane": "XY", "name": sketch_name }))?;
    run("sketch.options", json!({ "sketch_3d": true }))?;
    let mut lines = 0usize;
    // The whole toolpath as the tool goes, with direction ticks: passes joined by the moves between
    // them, up to the clearance height (Z1) and across, so the order and the travel show. A sketch
    // holds at most 20,000 3D curves, one per segment, so a dense toolpath's drawing is simplified
    // to fit (see `ops::drawing`).
    let safe_z = read_setup()?.machine.unwrap_or_default().safe_z;
    let drawing = carvepath_engine::ops::drawing(ops, safe_z, carvepath_engine::ops::DRAWING_MAX_POINTS);
    let pts: Vec<[f64; 3]> = drawing.points.iter().map(|q| plane.to_world(*q)).collect();
    // sketch.line3d takes at most 500 points: draw it in chunks that share their joining point.
    if pts.len() >= 2 {
        for chunk in chunks_sharing_ends(&pts, 500) {
            run("sketch.line3d", json!({ "points": chunk }))?;
            lines += chunk.len() - 1;
        }
    }
    run("sketch.finish", json!({}))?;
    let mut reply = json!({ "sketch": sketch_name, "lines": lines });
    if !drawing.complete {
        reply["note"] = json!("the toolpath is too long to draw whole: the drawing shows its start only (the G-code has all of it)");
    } else if drawing.tolerance > 0.0 {
        reply["simplified_mm"] = json!(drawing.tolerance);
    }
    if !drawing.ticks && drawing.points.len() >= 2 {
        reply["ticks"] = json!(false);
    }
    Ok(reply)
}

/// `pts` in runs of at most `max` points (at least 2), each starting where the last ended.
fn chunks_sharing_ends<T>(pts: &[T], max: usize) -> Vec<&[T]> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < pts.len() {
        let end = (i + max.max(2) - 1).min(pts.len() - 1);
        out.push(&pts[i..=end]);
        i = end;
    }
    out
}

/// Delete a toolpath's preview sketch ("<name> toolpath"), if there is one.
fn delete_preview(name: &str) -> Result<(), PluginError> {
    let preview = format!("{name} toolpath");
    if has_feature(&preview)? {
        run("timeline.delete", json!({ "feature": preview }))?;
    }
    Ok(())
}

fn summary(ops: &[Operation]) -> Value {
    json!(
        ops.iter()
            .map(|o| json!({
                "operation": o.name,
                "tool": o.tool.name(),
                "chip_load_mm": o.tool.chip_load().map(|c| (c * 10000.0).round() / 10000.0),
                "warning": Some(setup::check_tools(std::slice::from_ref(o)).join("; ")).filter(|w| !w.is_empty()),
                "passes": o.passes.len(),
                "deepest_mm": (o.deepest() * 1000.0).round() / 1000.0,
                "cut_length_mm": (o.cut_length() * 10.0).round() / 10.0,
            }))
            .collect::<Vec<_>>()
    )
}

/// The design's toolpaths for a reply, each with what it is made from under `source`.
fn toolpath_list(job: &Job, source: &str) -> Value {
    json!(job.toolpaths.iter().map(|t| json!({ "name": t.name, "type": t.kind.label(), source: t.sketch })).collect::<Vec<_>>())
}

/// A lighter copy of a 3D toolpath for its drawing: finishing with about 60 raster lines across
/// `span` mm, so the drawing stays readable and quick to make.
fn for_drawing(def: &ToolpathDef, span: f64) -> ToolpathDef {
    let mut light = def.clone();
    if let Kind::Finishing3d(f) = &mut light.kind {
        let lines_step = (span / 60.0).max(f.tool.stepover_width());
        f.tool.stepover = (lines_step / f.tool.stepover_base()).min(1.0);
    }
    light
}

// ------------------------------------------------------------ definitions ----

/// The toolpath's settings, with a library tool's exact shape, flutes and number when the form
/// names one ("tool").
fn kind_for(t: &Toolpath, p: &Value) -> Result<Kind, PluginError> {
    let detail = read_setup()?.job.map_or(1.0, |j| j.resolution.detail());
    let mut kind = form::toolpath_kind_from_form(t, p, detail)?;
    if let Some(tool) = tooldb::lookup(p)? {
        kind.use_library_tool(&tool).map_err(|e| bad("tool", e.0))?;
    }
    Ok(kind)
}

/// A new toolpath's definition: named as the form says, else afresh.
fn new_def(job: &Job, kind: Kind, p: &Value, sketch: String, profiles: Vec<usize>, curves: Vec<String>, form: &Value) -> ToolpathDef {
    // A leading "#" is left off: the Toolpaths panel's Total row is "#total".
    let name = text(p, "name")
        .map(|n| n.trim_start_matches('#').trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| job.fresh_name(kind.label()));
    // The form, named as saved, so reopening it replaces this toolpath.
    let mut form = form.clone();
    form["params"]["name"] = json!(name);
    ToolpathDef { name, sketch, profiles, curves, drawn: Some(flag(p, "preview", true)), form: Some(form), kind }
}

/// Save `def` in the design's list together with `values` (images or models it keeps, the setup)
/// in one write, then draw it (`shown`, in `plane`'s coordinates) or delete an earlier drawing.
/// Save a toolpath, with how long its `ops` take as a file of their own, and draw it (`shown`)
/// or remove its drawing.
fn store(
    job: &mut Job,
    def: ToolpathDef,
    ops: &[Operation],
    mut values: Map<String, Value>,
    shown: Option<(Vec<Operation>, Plane)>,
) -> Result<Value, PluginError> {
    let name = def.name.clone();
    job.upsert(def);
    let st = read_setup()?;
    job.seconds.insert(name.clone(), setup::estimate_ops(ops, &st, setup::Side::One).seconds);
    // What it was made from, to tell later when the design has moved on (see the Toolpaths panel).
    if let Some(def) = job.toolpaths.iter().find(|t| t.name == name)
        && let Ok(f) = carvepath_engine::job::sources_fingerprint(def, &st, &mut Default::default(), engine_run)
    {
        job.sources.insert(name.clone(), f);
    }
    values.extend(job_values(job));
    set_metadata(values)?;
    match shown {
        Some((ops, plane)) => draw_preview(&name, &ops, &plane),
        None => delete_preview(&name).map(|()| Value::Null),
    }
}

/// The design's metadata as it will be once anything kept under the V-Carve plugin's keys
/// has moved to Carvepath's, and the values that move it. Writes merge these values in, so
/// the old and new copies never both count against the design's 256 KiB of properties.
fn migrated_metadata() -> Result<(Value, Map<String, Value>), PluginError> {
    let meta = run("document.metadata", json!({}))?["metadata"].clone();
    let (mut meta, mut values) = carvepath_engine::store::migrate(&meta, img::LEGACY_IMAGES_KEY, img::IMAGES_KEY);
    let caches = carvepath_engine::store::drop_all(&meta, relief::LEGACY_CACHE_KEY);
    carvepath_engine::store::apply(&mut meta, &caches);
    values.extend(caches);
    // The app checks its size limit after each key it sets, in key order, and the new keys sort
    // before the old ones: removing the old copies first keeps a full design under the limit.
    let removals: Map<String, Value> = values.iter().filter(|(_, v)| v.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect();
    if !removals.is_empty() {
        set_metadata(removals)?;
        values.retain(|_, v| !v.is_null());
    }
    Ok((meta, values))
}

/// Read an image from the granted "images" folder and shrink it to fit beside the other images the
/// job uses. Returns it with the metadata values that keep it in the design, where the exporter
/// finds it.
fn read_image(place: &ImagePlace, job: &Job, replacing: &str) -> Result<(Gray, Map<String, Value>), PluginError> {
    // A dialog's live preview runs without folder grants (and a refused read ends the run): use the
    // copy of the picture kept in the design.
    if in_preview() {
        let meta = run("document.metadata", json!({}))?["metadata"].clone();
        let g = img::kept_image(&meta, &img::image_key(&place.image)).ok_or_else(|| {
            bad("image", format!("the preview can't open {} from the images folder; press OK to make the toolpath, and later previews use the copy kept in the design", place.image))
        })?;
        return Ok((g, Map::new()));
    }
    let bytes = craft::plugin::files::read_file("images", place.image.trim()).map_err(|e| match e {
        PluginError::LimitExceeded(m) => {
            bad("image", format!("{}: too big to read ({m}); a plugin reads files up to about 1 MiB: save it smaller (or as JPEG)", place.image))
        }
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
    Ok((kept, values))
}

/// Create or replace a toolpath made from an image.
fn save_image_toolpath(t: &Toolpath, p: &Value, form: &Value) -> Result<Value, PluginError> {
    let kind = kind_for(t, p)?;
    let place = kind.image().cloned().ok_or_else(|| bad("image", "this toolpath is not made from an image"))?;
    let mut job = read_job()?;
    let def = new_def(&job, kind, p, place.image.clone(), Vec::new(), Vec::new(), form);
    let (g, mut values) = read_image(&place, &job, &def.name)?;
    let mut st = read_setup()?;
    if let Some(img) = match &def.kind {
        Kind::Roughing3d(r) => r.image.as_ref(),
        Kind::Finishing3d(f) => f.image.as_ref(),
        _ => None,
    } && record_model_thickness(&mut st, img.depth)
    {
        values.extend(setup_values(&st));
    }
    let placed = job::with_model_gap(&def, &st);
    let ops = job::compute_image(&placed, &g).map_err(|e| bad("settings", e.to_string()))?;
    let shown = if flag(p, "preview", true) {
        let light = for_drawing(&placed, place.width.max(place.height(&g)));
        let shown = job::compute_image(&light, &g).map_err(|e| bad("settings", e.to_string()))?;
        Some((relief::thin_for_preview(&shown, 12_000), Plane::xy(0.0)))
    } else {
        None
    };
    let name = def.name.clone();
    let preview = store(&mut job, def, &ops, values, shown)?;
    Ok(json!({
        "saved": name,
        "image": { "file": place.image, "kept_pixels": [g.w, g.h], "size_mm": [place.width, (place.height(&g) * 1000.0).round() / 1000.0], "at": [place.x, place.y] },
        "operations": summary(&ops),
        "preview": preview,
        "toolpaths": toolpath_list(&job, "source"),
    }))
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
    match names.as_slice() {
        [] => Err(bad("body", "the design has no visible body to machine; insert a model (mesh or solid) first")),
        [one] => Ok(one.clone()),
        _ => Err(bad("body", format!("several bodies could be meant; name one: {}", names.join(", ")))),
    }
}

/// `run` for the engine: a host command, its failure as the engine's error.
pub(crate) fn engine_run(cmd: &str, params: Value) -> Result<Value, carvepath_engine::Error> {
    run(cmd, params).map_err(|e| carvepath_engine::Error(format!("{cmd}: {}", error_text(&e))))
}

/// Read a body into a height map for a 3D toolpath. A map read by rays (slow) is kept in the
/// design so exports needn't read it again: returned with the metadata values that keep it.
fn read_model(body: &str, src: &relief::ReliefSource, tool_diameter: f64) -> Result<(relief::ReadModel, Map<String, Value>), PluginError> {
    let (cached, mut values) = migrated_metadata()?;
    let r = relief::read_body(src, body, tool_diameter, &cached, |cmd, params| {
        run(cmd, params).map_err(|e| carvepath_engine::Error(format!("{cmd}: {}", error_text(&e))))
    })
    .map_err(|e| bad("body", format!("{body}: {}", e.0)))?;
    if r.by == relief::ReadBy::Rays {
        values.extend(relief::cache_with(&cached, &r.key, &r.map));
    }
    Ok((r, values))
}

/// Create or replace a 3D toolpath, machining a body.
fn save_relief(t: &Toolpath, p: &Value, form: &Value) -> Result<Value, PluginError> {
    let kind = kind_for(t, p)?;
    let body = pick_body(p)?;
    let (src, tool_d) = kind.relief().map(|(s, d)| (s.clone(), d)).ok_or_else(|| bad("body", "this toolpath is not made from a body"))?;
    let (rm, mut values) = read_model(&body, &src, tool_d)?;
    let mut hm = rm.map;
    // The Job Setup's model position lowers the model in the material.
    let mut st = read_setup()?;
    if record_model_thickness(&mut st, setup::model_depth(&hm) - src.top_offset) {
        values.extend(setup_values(&st));
    }
    let gap = setup::gap_for_map(&hm, src.top_offset, &st);
    setup::lower_model(&mut hm, gap);
    let mut job = read_job()?;
    let def = new_def(&job, kind, p, body.clone(), Vec::new(), Vec::new(), form);
    let ops = compute_relief(&def, &hm).map_err(|e| bad("settings", e.to_string()))?;
    let shown = if flag(p, "preview", true) {
        let light = for_drawing(&def, ((hm.nx.max(hm.ny) - 1) as f64) * hm.d);
        let shown = compute_relief(&light, &hm).map_err(|e| bad("settings", e.to_string()))?;
        // Toolpath Z0 is the top of the material, the design's XY plane, as for every other
        // toolpath and the Job material drawing (the G-code's Z0).
        Some((relief::thin_for_preview(&shown, 12_000), Plane::xy(0.0)))
    } else {
        None
    };
    let name = def.name.clone();
    let preview = store(&mut job, def, &ops, values, shown)?;
    let read_by = match rm.by {
        relief::ReadBy::Mesh => "mesh",
        relief::ReadBy::Rays => "rays (kept in the design for export)",
        relief::ReadBy::Cache => "kept from an earlier read",
    };
    Ok(json!({
        "saved": name,
        "body": body,
        "model_samples": { "grid": [hm.nx, hm.ny], "spacing_mm": (hm.d * 10000.0).round() / 10000.0, "read_by": read_by },
        "note": rm.note,
        "operations": summary(&ops),
        "preview": preview,
        "toolpaths": toolpath_list(&job, "source"),
    }))
}

/// Shapes picked in the view: their sketch (None when nothing was picked), the closed profiles'
/// indices in it and the curves' ids.
#[derive(Default)]
struct Picks {
    sketch: Option<Value>,
    profiles: Vec<usize>,
    curves: Vec<String>,
}

/// The profiles picked in the view (`profiles`, from a selection field). All must be in one sketch.
fn picked_profiles(p: &Value) -> Result<Picks, PluginError> {
    let Some(picks) = p.get("profiles").and_then(Value::as_array).filter(|a| !a.is_empty()) else { return Ok(Picks::default()) };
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
    Ok(Picks { sketch, profiles: indices, curves })
}

/// Create or replace a toolpath cut from a sketch.
fn save_toolpath(t: &Toolpath, p: &Value, form: &Value) -> Result<Value, PluginError> {
    let kind = kind_for(t, p)?;
    let Picks { sketch: picked_sketch, profiles, curves } = picked_profiles(p)?;
    let sketch_ref = match picked_sketch {
        Some(s) => s,
        None => pick_sketch(p, t.source == Source::Curves)?,
    };
    let inspected = run("sketch.inspect", json!({ "sketch": sketch_ref }))?;
    let plane = Plane::of_sketch(&inspected).ok_or_else(|| bad("sketch", "sketch.inspect gave no world_plane"))?;
    let sketch = parse_sketch(&inspected.to_string()).map_err(|e| bad("sketch", e.to_string()))?;
    let mut job = read_job()?;
    let def = new_def(&job, kind, p, sketch.name.clone(), profiles, curves, form);
    // Compute now: it checks the settings against the geometry before saving.
    let ops = compute(&def, &sketch).map_err(|e| bad("settings", e.to_string()))?;
    let name = def.name.clone();
    let shown = flag(p, "preview", true).then(|| (ops.clone(), plane));
    let preview = store(&mut job, def, &ops, Map::new(), shown)?;
    Ok(json!({
        "saved": name,
        "sketch": sketch.name,
        "operations": summary(&ops),
        "preview": preview,
        "toolpaths": toolpath_list(&job, "sketch"),
    }))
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
            let pos = form::num(p, "position", 1.0)?.max(1.0) as usize - 1;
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
    let summary = if flag(p, "summary", false) { setup_summary(&read_setup()?) } else { Value::Null };
    Ok(json!({
        "setup": summary,
        "note": note,
        "toolpaths": job.toolpaths.iter().enumerate().map(|(i, t)| json!({ "position": i + 1, "name": t.name, "type": t.kind.label(), "sketch": t.sketch })).collect::<Vec<_>>(),
    }))
}

// ------------------------------------------------------------------ setup ----

/// Draw the material as a box in a 3D sketch "Job material" (its top on the design's XY plane),
/// with X and Y arrows at X0 Y0 and a Z mark at Z0, replacing an earlier one.
fn draw_material(j: &setup::JobSetup) -> Result<Value, PluginError> {
    const NAME: &str = "Job material";
    if has_feature(NAME)? {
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
    let j = form::job_setup_from_form(p, &base)?;
    s.job = Some(j);
    if let Some(m) = text(p, "material") {
        s.material_name = Some(job_material(&s, m)?);
    }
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

/// Keep the 3D model's thickness for the Job Setup to show. Whether it changed (and so needs
/// writing).
fn record_model_thickness(s: &mut setup::Setup, mm: f64) -> bool {
    let mm = (mm * 1000.0).round() / 1000.0;
    let changed = mm > 0.0 && s.model_thickness != Some(mm);
    if changed {
        s.model_thickness = Some(mm);
    }
    changed
}

fn material_setup(p: &Value) -> Result<Value, PluginError> {
    let mut s = read_setup()?;
    let m = form::machine_setup_from_form(p, &s.job.unwrap_or_default(), &s.machine_or_default())?;
    s.machine = Some(m);
    // The Laser section: kept once a laser toolpath exists or a value differs from the defaults,
    // so a router-only design's setup stays as it was.
    let l = form::laser_setup_from_form(p, &s.laser_or_default())?;
    let lasers = read_job().is_ok_and(|j| j.toolpaths.iter().any(|t| t.kind.tool().is_laser()));
    if s.laser.is_some() || lasers || l != carvepath_engine::laser::LaserSetup::default() {
        s.laser = Some(l);
    }
    write_setup(&s)?;
    Ok(json!({ "summary": setup_summary(&s) }))
}

/// The setup in words, in the job's units: for the Machine Setup's reply and the Toolpaths list.
fn setup_summary(s: &setup::Setup) -> Value {
    let j = s.job.unwrap_or_default();
    let m = s.machine_or_default();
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

// ---------------------------------------------------------------- exports ----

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

/// The setup forms' values: what the design has, so reopening one shows the current setup.
/// Job Setup's Material: one of the design's Tool Database's materials, spelled as it spells it;
/// any name when no database is loaded (its feeds apply once one with that material is).
fn job_material(s: &setup::Setup, typed: &str) -> Result<String, PluginError> {
    let Some((name, materials)) = tooldb::design_materials(s) else { return Ok(typed.to_string()) };
    materials.iter().find(|m| m.eq_ignore_ascii_case(typed)).cloned().ok_or_else(|| {
        bad(
            "material",
            format!(
                "{typed} isn't a material of the Tool Database {name} ({}): pick one of those, or add it in the Tool Database panel's Material",
                materials.join(", ")
            ),
        )
    })
}

/// Job Setup's Material field: the job's material, and the database's to pick from.
fn material_field(s: &setup::Setup) -> Value {
    match tooldb::design_materials(s) {
        Some((name, materials)) => {
            let current = s.material_name.clone().or_else(|| materials.first().cloned()).unwrap_or_default();
            json!({ "default": current, "hint": format!("From the Tool Database {name}: {}", materials.join(", ")) })
        }
        None => json!({
            "default": s.material_name.clone().unwrap_or_default(),
            "hint": "Load a Tool Database (Setup › Tool Database) to pick one of its materials",
        }),
    }
}

fn job_setup_fields(s: &setup::Setup, values: &Value) -> Value {
    let d = |v: Value| json!({ "default": v });
    let j = s.job.unwrap_or_default();
    // Lengths in the units picked in the form, so switching Units converts every length still
    // showing the setup's value (fields typed in are left as typed).
    let shown: setup::JobUnits = form::choice(values, "units", &word(j.units), "mm, in").unwrap_or(j.units);
    let l = |v: f64| d(json!(form::length_text(v, shown)));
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
    o["material"] = material_field(s);
    let (position, gap) = s.model_placement();
    o["model_position"] = d(json!(word(position)));
    o["model_gap"] = d(json!(form::length_text(gap, shown)));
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

/// What to know about each controller's G-code, shown under the Controller field.
fn dialect_hint(d: setup::Dialect) -> &'static str {
    match d {
        setup::Dialect::Grbl => "What Carvepath has always written; tested on a Buildbotics controller",
        setup::Dialect::Mach => {
            "T.. M6 is followed by G43 H... Waits are written as G4 P in seconds, so set Mach's or UCCNC's General Config to read dwells in seconds"
        }
        setup::Dialect::Masso => {
            "With T.. M6, Masso measures each tool. Waits are written as G4 P in milliseconds, converted from the seconds you type"
        }
        setup::Dialect::LinuxCnc => "T.. M6 is followed by G43 H.., the tool table's length",
        setup::Dialect::Marlin => "No tool changer (M6): tool changes pause. Arcs need ARC_SUPPORT, and M3 the spindle feature",
    }
}

fn machine_setup_fields(s: &setup::Setup, values: &Value) -> Value {
    let d = |v: Value| json!({ "default": v });
    let j = s.job.unwrap_or_default();
    let m = s.machine_or_default();
    let k = j.units.mm();
    let l = |v: f64| d(json!((v / k * 10000.0).round() / 10000.0));
    // The job's units, for the lengths; set in the Job Setup, so not shown here.
    let mut o = json!({
        "units": { "default": word(j.units), "value": word(j.units), "visible": false },
        "safe_z": l(m.safe_z), "plunge_gap": l(m.plunge_gap.unwrap_or(m.safe_z.min(2.0))),
        "home_x": l(m.home_x), "home_y": l(m.home_y), "home_z": l(m.home_z), "return_home": d(json!(m.return_home)),
        "output_units": d(json!(word(m.units))), "tool_change": d(json!(word(m.tool_change))), "spindle_delay_s": d(json!(m.spindle_delay_s)), "spindle_start": d(json!(word(m.spindle_start()))),
    });
    // The controller chosen in the form, else the saved one.
    let dialect = values.get("post").and_then(|v| serde_json::from_value::<setup::Dialect>(v.clone()).ok()).unwrap_or(m.dialect);
    o["post"] = json!({ "default": word(m.dialect), "hint": dialect_hint(dialect) });
    // The wait is typed in seconds whatever the controller: show how it will be written.
    let wait = values
        .get("spindle_delay_s")
        .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|t| t.trim().parse().ok())))
        .unwrap_or(m.spindle_delay_s);
    let unit = if dialect.syntax().dwell == setup::Dwell::PMillis { "milliseconds" } else { "seconds" };
    o["spindle_delay_s"]["hint"] = json!(format!("Written as {} ({unit}, for {})", dialect.syntax().dwell_code(wait, 1), dialect.name()));
    if !dialect.syntax().m6 {
        o["tool_change"] = json!({ "default": "pause", "choices": ["pause"] });
    }
    let l = s.laser_or_default();
    o["laser_s_max"] = d(json!(l.s_max));
    o["laser_power_mode"] = d(json!(if l.dynamic_power { "m4" } else { "m3" }));
    o["laser_enable_steppers"] = d(json!(l.enable_steppers));
    o["laser_air_assist"] = d(json!(l.air_assist_codes));
    o["laser_return_home"] = d(json!(l.return_home));
    o
}

/// A toolpath form's values: in the Job Setup's units (not a choice of its own), with its lengths'
/// and feeds' defaults in those units, and the named library tool's sizes, speeds and feeds.
fn toolpath_fields(t: &Toolpath, s: &setup::Setup, values: &Value) -> Value {
    let u = s.job.map_or(setup::JobUnits::Mm, |j| j.units);
    let mut o = json!({ "units": { "default": word(u), "value": word(u), "visible": false } });
    if u == setup::JobUnits::In {
        for (_, field, mm, feed) in units_table::FIELDS.iter().filter(|f| f.0 == t.entry && f.2 != 0.0) {
            let k = if *feed { 10.0 } else { 10_000.0 };
            o[*field] = json!({ "default": (mm / 25.4 * k).round() / k });
        }
    }
    tooldb::form_defaults(t.entry, values, u, &mut o);
    // The Name field always shows the name the toolpath (and its G-code file) will have.
    if let Ok(job) = read_job() {
        let existing: Vec<&str> = job.toolpaths.iter().map(|t| t.name.as_str()).collect();
        if let Some(n) = form::shown_name(t.entry, values, &existing) {
            o["name"] = json!({ "default": n });
        }
    }
    o
}

impl exports::craft::plugin::dialog_provider::Guest for Plugin {
    fn update_fields(entry: String, values: String) -> Result<String, PluginError> {
        begin_run();
        let values: Value = serde_json::from_str(&values).unwrap_or(Value::Null);
        let s = read_setup()?;
        let out = match (entry.as_str(), form::toolpath(&entry)) {
            ("job-setup", _) => job_setup_fields(&s, &values),
            ("material-setup", _) => machine_setup_fields(&s, &values),
            (tooldb::EDIT_FORM, _) => tooldb::editor_hook(&values),
            (tooldb::LOAD_FORM, _) => tooldb::load_hook(&s, &values),
            (_, Some(t)) => toolpath_fields(t, &s, &values),
            _ => json!({}),
        };
        Ok(out.to_string())
    }
}

/// A toolpath form applied, as its dialog's OK does (and the Toolpaths panel's Redraw, with the
/// form a toolpath was made with): read in the job's units, kept with the toolpath, saved.
fn apply_toolpath_form(t: &Toolpath, mut p: Value) -> Result<Value, PluginError> {
    // Toolpath forms are always in the job's units.
    if let Some(j) = read_setup()?.job {
        p["units"] = json!(word(j.units));
    } else if text(&p, "units").is_none() {
        p["units"] = json!("mm");
    }
    // The form as filled in, with the units it was read in, kept with the toolpath so
    // Edit can reopen it (in the job's units then).
    let filled = json!({ "entry": t.entry, "params": p.clone() });
    // Lengths and feeds in inches become mm; the rest of the plugin works in mm.
    form::to_mm(t.entry, &mut p);
    save(t, &p, &filled)
}

/// Make or replace a toolpath from its form. `form`: the form as filled in, kept with the
/// toolpath for Edit.
fn save(t: &Toolpath, p: &Value, form: &Value) -> Result<Value, PluginError> {
    match t.source {
        Source::Image => save_image_toolpath(t, p, form),
        Source::Model if text(p, "image").is_some() => save_image_toolpath(t, p, form),
        Source::Model => save_relief(t, p, form),
        Source::Profiles | Source::Curves => save_toolpath(t, p, form),
    }
}

/// Whether this run may be another plugin's (`plugin.run` from an add-on), which reaches no folder:
/// the host refuses any read of the tool library, and a refused read ends the whole run, even
/// when the plugin carries on without it. So such a run must not touch the library, and the Tool
/// Database panel isn't brought up to date after it. A plugin can't tell it is nested, so this
/// goes by what add-ons send: `toolpaths-manage` (a script entry, with no button), and toolpath
/// forms with Tool › None (`tooldb::NO_TOOL`; carvepath-addon sends it on every request).
fn may_be_nested(entry: &str, p: &Value) -> bool {
    entry == "toolpaths-manage" || (form::toolpath(entry).is_some() && text(p, "tool") == Some(tooldb::NO_TOOL))
}

impl exports::craft::plugin::entry::Guest for Plugin {
    fn execute(entry: String, params: String) -> Result<String, PluginError> {
        begin_run();
        let p: Value =
            if params.trim().is_empty() { json!({}) } else { serde_json::from_str(&params).map_err(|e| bad("params", format!("not JSON: {e}")))? };
        if !p.is_object() {
            return Err(bad("params", "must be a JSON object"));
        }
        let sync_tools = !may_be_nested(&entry, &p);
        if let Some(t) = form::toolpath(&entry) {
            let out = apply_toolpath_form(t, p)?;
            // Whatever changed the toolpaths or the setup shows in the Toolpaths panel.
            toolpaths_panel::refresh_quietly();
            if sync_tools && !in_preview() {
                tooldb::sync_panel_quietly();
            }
            return Ok(out.to_string());
        }
        let out = match entry.as_str() {
            "toolpaths-manage" => manage(&p)?,
            // The ribbon button opens the panel; the panel's own events come back here too.
            "toolpaths" if p.get("panel").is_some() => toolpaths_panel::on_change(&p)?,
            "toolpaths" => toolpaths_panel::open()?,
            "toolpath-up" | "toolpath-down" | "toolpath-delete" => toolpaths_panel::action(&entry)?,
            "toolpath-edit" => toolpaths_panel::edit(&p)?,
            "toolpath-redraw" => toolpaths_panel::redraw()?,
            "toolpath-redraw-changed" => toolpaths_panel::redraw_changed()?,
            "job-setup" => job_setup(&p)?,
            // Setup › Tool Database loads a tool database for the design and shows the panel.
            tooldb::LOAD_FORM => tooldb::load(&p)?,
            // The panel's own events; a script's call shows the panel.
            "tool-database" if p.get("panel").is_some() => tooldb::on_change(&p)?,
            "tool-database" => tooldb::open()?,
            "tool-new" | "tool-copy" | "tool-delete" => tooldb::action(&entry, &p)?,
            "tool-edit" => tooldb::edit(&p)?,
            tooldb::EDIT_FORM => tooldb::apply_edit(&p)?,
            "material-setup" | "machine-setup" => material_setup(&p)?,
            other => return Err(PluginError::Unsupported(format!("unknown entry {other}"))),
        };
        if matches!(entry.as_str(), "toolpaths-manage" | "job-setup" | "material-setup" | "machine-setup") {
            toolpaths_panel::refresh_quietly();
        }
        // The Tool Database panel shows the design's own database, and only once one is loaded
        // for it: other commands bring it up to date, or hide it. (It starts hidden, declared
        // `initially_visible: false`, but stays open when the user moves to a design without one.)
        let tool_db = matches!(
            entry.as_str(),
            "tool-database" | tooldb::LOAD_FORM | tooldb::EDIT_FORM | "tool-new" | "tool-copy" | "tool-delete" | "tool-edit"
        );
        if !tool_db && sync_tools && !in_preview() {
            tooldb::sync_panel_quietly();
        }
        Ok(out.to_string())
    }
}
export!(Plugin);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_drawings_go_in_chunks_that_join() {
        let pts: Vec<u32> = (0..1200).collect();
        let chunks = chunks_sharing_ends(&pts, 500);
        assert_eq!(chunks.iter().map(|c| c.len()).collect::<Vec<_>>(), vec![500, 500, 202]);
        for w in chunks.windows(2) {
            assert_eq!(w[0].last(), w[1].first(), "each chunk starts where the last ended");
        }
        assert!(chunks_sharing_ends(&pts[..1], 500).is_empty(), "one point draws nothing");
        assert_eq!(chunks_sharing_ends(&pts[..2], 500), vec![&pts[..2]]);
    }
}
