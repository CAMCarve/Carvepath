//! The Toolpaths panel: the design's toolpaths in cutting order, with the setup above them.
//! Move up, Move down and Delete act on the toolpath picked in the list.

use crate::craft::plugin::types::{Datum, PluginError, Value as UiValue};
use crate::craft::plugin::{ui, user_storage};
use carvepath_engine::setup;
use serde_json::{json, Value};

const PANEL: &str = "toolpaths";
/// Per-user: the toolpath picked in the list, by name.
const SELECTED_KEY: &str = "selected-toolpath";
/// Per-user: a counter that changes every redraw (see `refresh`).
const REV_KEY: &str = "toolpaths-panel-rev";
/// Per-user: how many rows the last redraw wrote, to clear left-over rows.
const ROWS_KEY: &str = "toolpaths-panel-rows";

fn d(path: String, value: UiValue) -> Datum {
    Datum { path, value }
}

fn selected() -> Option<String> {
    user_storage::get(SELECTED_KEY).ok().flatten().and_then(|v| serde_json::from_str::<String>(&v).ok())
}

fn set_selected(name: &str) -> Result<(), PluginError> {
    user_storage::set(SELECTED_KEY, &json!(name).to_string())
}

fn next_rev() -> u64 {
    let r = user_storage::get(REV_KEY).ok().flatten().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) + 1;
    let _ = user_storage::set(REV_KEY, &r.to_string());
    r
}

/// A row id without its redraw counter.
fn row_key(row: &str) -> &str {
    row.rsplit_once('#').map_or(row, |(k, _)| k)
}

/// The setup, as a few lines above the list.
fn setup_rows(s: &setup::Setup) -> Vec<(String, String)> {
    let Some(j) = s.job else {
        return vec![("Material".into(), "No Job Setup yet: open Setup › Job Setup".into())];
    };
    let u = j.units;
    let l = |mm: f64| crate::length_text(mm, u);
    let zero = match j.z_zero {
        setup::ZZero::Surface => "top of the material",
        setup::ZZero::Bed => "machine bed",
    };
    let datum = match j.datum {
        setup::Datum::LowerLeft => "lower left",
        setup::Datum::LowerRight => "lower right",
        setup::Datum::UpperLeft => "upper left",
        setup::Datum::UpperRight => "upper right",
        setup::Datum::Center => "centre",
    };
    let mut rows = vec![
        ("Material".into(), format!("{} × {} × {}", l(j.width), l(j.height), l(j.thickness))),
        ("Zero".into(), format!("X0 Y0 {datum}, Z0 {zero}")),
    ];
    match s.machine {
        Some(m) => {
            let units = match m.units {
                setup::Units::Inch => "inches",
                setup::Units::Mm => "millimetres",
            };
            rows.push(("Clearance".into(), l(m.safe_z)));
            rows.push(("G-code".into(), units.into()));
        }
        None => rows.push(("Machine".into(), "No Machine Setup: defaults are used".into())),
    }
    rows
}

/// Redraw the panel from the design's toolpaths and setup.
///
/// The app keeps the list's row highlight itself and a plugin can't move it, so after a move or
/// a delete it would mark the wrong row. Row ids therefore carry a counter that changes on every
/// redraw, and the picked toolpath is marked » instead (as in the Tool Database).
pub fn refresh() -> Result<(), PluginError> {
    let job = crate::read_job()?;
    let st = crate::read_setup()?;
    let u = st.job.map_or(setup::JobUnits::Mm, |j| j.units);
    let sel = selected().filter(|s| job.toolpaths.iter().any(|t| &t.name == s));
    let rev = next_rev();
    let mut data = Vec::new();
    let setup = setup_rows(&st);
    for (i, (k, v)) in setup.iter().enumerate() {
        data.push(d(format!("/setup/{i}/id"), UiValue::Text(format!("{k}#{rev}"))));
        data.push(d(format!("/setup/{i}/setting"), UiValue::Text(k.clone())));
        data.push(d(format!("/setup/{i}/value"), UiValue::Text(v.clone())));
    }
    for (i, t) in job.toolpaths.iter().enumerate() {
        let row = |k: &str| format!("/toolpaths/{i}/{k}");
        let mark = if sel.as_deref() == Some(t.name.as_str()) { "» " } else { "" };
        let tool = t.kind.tool();
        let tool_text = match tool.number {
            Some(n) => format!("T{n} - {}", tool.name()),
            None => tool.name(),
        };
        let depth = t.kind.depth().map(|mm| crate::length_text(mm, u)).unwrap_or_default();
        data.push(d(row("id"), UiValue::Text(format!("{}#{rev}", t.name))));
        data.push(d(row("name"), UiValue::Text(format!("{mark}{}. {}", i + 1, t.name))));
        data.push(d(row("type"), UiValue::Text(t.kind.label().into())));
        data.push(d(row("tool"), UiValue::Text(tool_text)));
        data.push(d(row("depth"), UiValue::Text(depth)));
    }
    if job.toolpaths.is_empty() {
        data.push(d("/toolpaths/0/id".into(), UiValue::Text(format!("none#{rev}"))));
        data.push(d("/toolpaths/0/name".into(), UiValue::Text("No toolpaths yet: add one from Cut, Carve or Relief".into())));
        for k in ["type", "tool", "depth"] {
            data.push(d(format!("/toolpaths/0/{k}"), UiValue::Text(String::new())));
        }
    }
    // Clearing first blanks the panel for a moment, so only clear when a list got shorter.
    let rows = setup.len() * 100 + job.toolpaths.len().max(1);
    let before = user_storage::get(ROWS_KEY).ok().flatten().and_then(|v| v.parse::<usize>().ok()).unwrap_or(usize::MAX);
    if rows != before {
        ui::clear_data(PANEL)?;
    }
    user_storage::set(ROWS_KEY, &rows.to_string())?;
    ui::set_data(PANEL, &data)?;
    Ok(())
}

/// Redraw the panel after the toolpaths or the setup changed, if it can be: a dialog's live
/// preview has no panel to draw in, and a missing panel is no reason to fail the change.
pub fn refresh_quietly() {
    if !crate::tooldb::in_preview() {
        let _ = refresh();
    }
}

/// The ribbon's Toolpaths button: show the panel.
pub fn open() -> Result<Value, PluginError> {
    if crate::tooldb::in_preview() {
        return Ok(json!({ "note": "opens the Toolpaths panel" }));
    }
    refresh()?;
    ui::show_panel(PANEL, true)?;
    let job = crate::read_job()?;
    Ok(json!({ "toolpaths": job.toolpaths.iter().map(|t| t.name.clone()).collect::<Vec<_>>() }))
}

/// A click in the list picks that toolpath.
pub fn on_change(p: &Value) -> Result<Value, PluginError> {
    if p["event"].as_str() == Some("select") {
        if let Some(row) = p["row"].as_str() {
            let name = row_key(row);
            if crate::read_job()?.toolpaths.iter().any(|t| t.name == name) {
                set_selected(name)?;
            }
        }
    }
    refresh()?;
    Ok(json!({ "selected": selected() }))
}

/// Move up, Move down or Delete, on the picked toolpath.
pub fn action(entry: &str) -> Result<Value, PluginError> {
    if crate::tooldb::in_preview() {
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
