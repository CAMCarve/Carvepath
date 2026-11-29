//! The Toolpaths panel: the design's toolpaths in cutting order.
//! Edit, Move up, Move down and Delete act on the toolpath picked in the list; double-clicking a
//! toolpath edits it.

use crate::craft::plugin::types::{Datum, PluginError, Value as UiValue};
use crate::craft::plugin::{forms, ui, user_storage};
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

/// Redraw the panel from the design's toolpaths (depths in the Job Setup's units).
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
    // Clearing first blanks the panel for a moment, so only clear when the list changed length.
    let rows = job.toolpaths.len().max(1);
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

/// Reopen a toolpath's form filled in as it was made; Apply replaces the toolpath. The toolpath is
/// the double-clicked row, else the one picked in the list.
pub fn edit(p: &Value) -> Result<Value, PluginError> {
    if crate::tooldb::in_preview() {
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
    forms::open(entry, &params.to_string())?;
    refresh()?;
    Ok(json!({ "editing": name, "entry": entry }))
}
