//! The Toolpaths panel: the design's toolpaths in cutting order.
//! Edit, Move up, Move down and Delete act on the toolpath picked in the list; double-clicking a
//! toolpath edits it.

use crate::craft::plugin::types::{PluginError, Value as UiValue};
use crate::craft::plugin::{forms, ui};
use crate::panel::{datum as d, next_rev, row_key, store, stored};
use carvepath_engine::setup;
use serde_json::{json, Value};

const PANEL: &str = "toolpaths";
/// Per-user: the toolpath picked in the list, by name.
const SELECTED_KEY: &str = "selected-toolpath";
/// Per-user: a counter that changes every redraw (see `panel::next_rev`).
const REV_KEY: &str = "toolpaths-panel-rev";
/// Per-user: how many rows the last redraw wrote, to clear left-over rows.
const ROWS_KEY: &str = "toolpaths-panel-rows";
/// Per-user: times worked out for toolpaths that have none kept in their design (made before
/// times were kept), by `fingerprint`, newest last. Kept here, not in the design, so opening the
/// panel never changes the design.
const TIMES_KEY: &str = "toolpath-times";
/// How many worked-out times to keep.
const TIMES_KEPT: usize = 500;

/// A toolpath's settings with the setup it is cut with: the same fingerprint, the same time.
fn fingerprint(def: &carvepath_engine::job::ToolpathDef, st: &setup::Setup) -> String {
    // FNV-1a: stable across runs and builds, unlike std's hasher.
    let text = format!("{}|{}", serde_json::to_string(def).unwrap_or_default(), serde_json::to_string(st).unwrap_or_default());
    let h = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{h:016x}")
}

/// A toolpath's time: kept in the design when it was made, else worked out by the Toolpaths button.
fn time_of(job: &carvepath_engine::job::Job, def: &carvepath_engine::job::ToolpathDef, st: &setup::Setup, times: &[(String, f64)]) -> Option<f64> {
    job.time(&def.name).or_else(|| {
        let key = fingerprint(def, st);
        times.iter().rev().find(|(k, _)| *k == key).map(|(_, s)| *s)
    })
}

/// Work out the times the panel has none for, by rebuilding those toolpaths from the design as the
/// exporter does: sketch toolpaths first, then images and bodies (the slow ones). Each time is
/// kept as soon as it is known; a toolpath that can't be rebuilt is left without one.
fn fill_missing_times() -> Result<(), PluginError> {
    let job = crate::read_job()?;
    let st = crate::read_setup()?;
    let mut times: Vec<(String, f64)> = stored(TIMES_KEY).unwrap_or_default();
    let mut missing: Vec<&carvepath_engine::job::ToolpathDef> = job.toolpaths.iter().filter(|t| time_of(&job, t, &st, &times).is_none()).collect();
    if missing.is_empty() {
        return Ok(());
    }
    missing.sort_by_key(|t| t.kind.relief().is_some() || t.kind.image().is_some());
    let doc = crate::doc()?;
    let meta = &doc["metadata"];
    let mut models = carvepath_engine::job::Models::new();
    for def in missing {
        let rebuilt = carvepath_engine::job::rebuild(def, meta, &st, &mut models, crate::engine_run);
        let Ok((ops, side)) = rebuilt else { continue };
        let seconds = setup::estimate_ops(&ops, &st, side).seconds;
        times.retain(|(k, _)| *k != fingerprint(def, &st));
        times.push((fingerprint(def, &st), seconds));
        let drop = times.len().saturating_sub(TIMES_KEPT);
        times.drain(..drop);
        store(TIMES_KEY, &times)?;
    }
    Ok(())
}

fn selected() -> Option<String> {
    stored(SELECTED_KEY)
}

fn set_selected(name: &str) -> Result<(), PluginError> {
    store(SELECTED_KEY, &name)
}

/// Redraw the panel from the design's toolpaths (depths in the Job Setup's units). The picked
/// toolpath is marked » (see `panel::next_rev`).
pub fn refresh() -> Result<(), PluginError> {
    let job = crate::read_job()?;
    let st = crate::read_setup()?;
    let u = st.job.map_or(setup::JobUnits::Mm, |j| j.units);
    let sel = selected().filter(|s| job.toolpaths.iter().any(|t| &t.name == s));
    let times: Vec<(String, f64)> = stored(TIMES_KEY).unwrap_or_default();
    let mut seen = std::collections::HashMap::new();
    let rev = next_rev(REV_KEY);
    let mut data = Vec::new();
    for (i, t) in job.toolpaths.iter().enumerate() {
        let row = |k: &str| format!("/toolpaths/{i}/{k}");
        let mark = if sel.as_deref() == Some(t.name.as_str()) { "» " } else { "" };
        let tool = t.kind.tool();
        let tool_text = match tool.number {
            Some(n) => format!("T{n} - {}", tool.name()),
            None => tool.name(),
        };
        let depth = t.kind.depth().map(|mm| crate::form::length_text(mm, u)).unwrap_or_default();
        data.push(d(row("id"), UiValue::Text(format!("{}#{rev}", t.name))));
        data.push(d(row("name"), UiValue::Text(format!("{mark}{}. {}", i + 1, t.name))));
        data.push(d(row("type"), UiValue::Text(t.kind.label().into())));
        data.push(d(row("tool"), UiValue::Text(tool_text)));
        data.push(d(row("depth"), UiValue::Text(depth)));
        let time = time_of(&job, t, &st, &times).map(carvepath_engine::estimate::duration_text).unwrap_or_default();
        data.push(d(row("time"), UiValue::Text(time)));
        data.push(d(row("status"), UiValue::Text(status(&job, t, &st, &mut seen).into())));
    }
    if job.toolpaths.is_empty() {
        data.push(d("/toolpaths/0/id".into(), UiValue::Text(format!("none#{rev}"))));
        data.push(d("/toolpaths/0/name".into(), UiValue::Text("No toolpaths yet: add one from Cut, Carve or Relief".into())));
        for k in ["type", "tool", "depth", "time", "status"] {
            data.push(d(format!("/toolpaths/0/{k}"), UiValue::Text(String::new())));
        }
    }
    // Clearing first blanks the panel for a moment, so only clear when the list changed length.
    let rows = job.toolpaths.len().max(1);
    if stored::<usize>(ROWS_KEY) != Some(rows) {
        ui::clear_data(PANEL)?;
    }
    store(ROWS_KEY, &rows)?;
    ui::set_data(PANEL, &data)?;
    Ok(())
}

/// Whether a toolpath still matches the design: its sketch or body and the setup as they were
/// when it was made. Blank when that isn't known (made before 0.2.4, or the design couldn't be
/// read).
fn status(job: &carvepath_engine::job::Job, def: &carvepath_engine::job::ToolpathDef, st: &setup::Setup, seen: &mut std::collections::HashMap<String, String>) -> &'static str {
    if !job.sources.contains_key(&def.name) {
        return "";
    }
    match carvepath_engine::job::sources_fingerprint(def, st, seen, crate::engine_run).map(|now| job.out_of_date(&def.name, &now)) {
        Ok(Some(true)) => "Changed: Redraw",
        Ok(Some(false)) => "Up to date",
        _ => "",
    }
}

/// Redraw the panel after the toolpaths or the setup changed, if it can be: a dialog's live
/// preview has no panel to draw in, and a missing panel is no reason to fail the change.
pub fn refresh_quietly() {
    if !crate::in_preview() {
        let _ = refresh();
    }
}

/// The ribbon's Toolpaths button: show the panel.
pub fn open() -> Result<Value, PluginError> {
    if crate::in_preview() {
        return Ok(json!({ "note": "opens the Toolpaths panel" }));
    }
    refresh()?;
    ui::show_panel(PANEL, true)?;
    // Toolpaths made before times were kept: worked out now, then shown.
    fill_missing_times()?;
    refresh()?;
    let job = crate::read_job()?;
    let st = crate::read_setup()?;
    let times: Vec<(String, f64)> = stored(TIMES_KEY).unwrap_or_default();
    // As the panel shows them, for scripts.
    let mut seen = std::collections::HashMap::new();
    let list: Vec<Value> = job
        .toolpaths
        .iter()
        .map(|t| json!({ "name": t.name, "time": time_of(&job, t, &st, &times).map(carvepath_engine::estimate::duration_text), "status": status(&job, t, &st, &mut seen) }))
        .collect();
    Ok(json!({ "toolpaths": list }))
}

/// A click in the list picks that toolpath.
pub fn on_change(p: &Value) -> Result<Value, PluginError> {
    if p["event"].as_str() == Some("select")
        && let Some(row) = p["row"].as_str() {
            let name = row_key(row);
            if crate::read_job()?.toolpaths.iter().any(|t| t.name == name) {
                set_selected(name)?;
            }
        }
    refresh()?;
    Ok(json!({ "selected": selected() }))
}

/// Move up, Move down or Delete, on the picked toolpath.
pub fn action(entry: &str) -> Result<Value, PluginError> {
    if crate::in_preview() {
        return Ok(json!({ "note": "acts on the toolpath picked in the Toolpaths panel" }));
    }
    let mut job = crate::read_job()?;
    let Some(name) = selected().filter(|s| job.toolpaths.iter().any(|t| &t.name == s)) else {
        return Err(crate::bad("toolpath", "pick a toolpath in the Toolpaths list first"));
    };
    let at = job.toolpaths.iter().position(|t| t.name == name).unwrap_or(0);
    let note = match entry {
        "toolpath-up" => {
            if at > 0 {
                job.move_to(&name, at - 1);
            }
            format!("{name} is now {}", job.toolpaths.iter().position(|t| t.name == name).unwrap_or(0) + 1)
        }
        "toolpath-down" => {
            job.move_to(&name, at + 1);
            format!("{name} is now {}", job.toolpaths.iter().position(|t| t.name == name).unwrap_or(0) + 1)
        }
        "toolpath-delete" => {
            job.remove(&name);
            crate::delete_preview(&name)?;
            // The next toolpath (else the one before) becomes the picked one.
            if let Some(t) = job.toolpaths.get(at).or_else(|| job.toolpaths.last()) {
                set_selected(&t.name)?;
            }
            format!("removed {name}")
        }
        other => return Err(PluginError::Unsupported(format!("unknown entry {other}"))),
    };
    crate::write_job(&job)?;
    refresh()?;
    ui::show_panel(PANEL, true)?;
    Ok(json!({ "note": note }))
}

/// Redraw: make the picked toolpath again from the form it was made with, as Edit then OK would
/// (OK runs nothing when no value changed), so its drawing, time and cut follow the design as it
/// is now. Its drawing is turned on.
pub fn redraw() -> Result<Value, PluginError> {
    if crate::in_preview() {
        return Ok(json!({ "note": "redraws the toolpath picked in the Toolpaths panel" }));
    }
    let job = crate::read_job()?;
    let Some(name) = selected().filter(|s| job.toolpaths.iter().any(|t| &t.name == s)) else {
        return Err(crate::bad("toolpath", "pick a toolpath in the Toolpaths list first"));
    };
    let Some(t) = job.toolpaths.iter().find(|t| t.name == name) else {
        return Err(crate::bad("toolpath", format!("no toolpath called '{name}'")));
    };
    let form = t.form.as_ref();
    let (Some(entry), Some(params)) = (form.and_then(|f| f["entry"].as_str()), form.map(|f| &f["params"])) else {
        return Err(crate::bad(
            "toolpath",
            format!("{name} was made before Carvepath kept toolpath settings, so it can't be redrawn: make it again with the same name to replace it"),
        ));
    };
    let Some(tp) = crate::form::toolpath(entry) else {
        return Err(crate::bad("toolpath", format!("{name}: unknown toolpath type {entry}")));
    };
    // In the job's units now, as Edit reopens it.
    let mut params = params.clone();
    let units = crate::read_setup()?.job.map_or(setup::JobUnits::Mm, |j| j.units);
    crate::form::in_units(entry, &mut params, units);
    params["preview"] = json!(true);
    params["name"] = json!(name);
    let out = crate::apply_toolpath_form(tp, params)?;
    refresh()?;
    ui::show_panel(PANEL, true)?;
    Ok(json!({ "redrawn": name, "preview": out["preview"] }))
}

/// Reopen a toolpath's form filled in as it was made; Apply replaces the toolpath. The toolpath is
/// the double-clicked row, else the one picked in the list.
pub fn edit(p: &Value) -> Result<Value, PluginError> {
    if crate::in_preview() {
        return Ok(json!({ "note": "opens the picked toolpath's form" }));
    }
    let job = crate::read_job()?;
    let clicked = p["row"].as_str().map(|r| row_key(r).to_string());
    let Some(name) = clicked.or_else(selected).filter(|s| job.toolpaths.iter().any(|t| &t.name == s)) else {
        return Err(crate::bad("toolpath", "pick a toolpath in the Toolpaths list first"));
    };
    set_selected(&name)?;
    let Some(t) = job.toolpaths.iter().find(|t| t.name == name) else {
        return Err(crate::bad("toolpath", format!("no toolpath called '{name}'")));
    };
    let (Some(entry), Some(params)) = (t.form.as_ref().and_then(|f| f["entry"].as_str()), t.form.as_ref().map(|f| &f["params"])) else {
        return Err(crate::bad(
            "toolpath",
            format!("{name} was made before Carvepath kept toolpath settings, so it can't be edited: make it again with the same name to replace it"),
        ));
    };
    // Reopened in the job's units now: a form filled in inches reopens in mm after the Job Setup
    // changed to mm, the same cut in either.
    let mut params = params.clone();
    let units = crate::read_setup()?.job.map_or(setup::JobUnits::Mm, |j| j.units);
    crate::form::in_units(entry, &mut params, units);
    forms::open(entry, &params.to_string())?;
    refresh()?;
    Ok(json!({ "editing": name, "entry": entry }))
}
