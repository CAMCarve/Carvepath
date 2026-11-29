//! The tool library: its file in the granted "library" folder, tool lookup for toolpath forms,
//! and the Tool Database panel.

use crate::craft::plugin::types::{Datum, PluginError, Value as UiValue};
use crate::craft::plugin::{files, ui, user_storage};
use carvepath_engine::library::{self, Cutting, Geometry, Group, LibTool, Library, Number};
use carvepath_engine::ops::{Tool, ToolKind};
use carvepath_engine::setup;
use serde::Deserialize;
use serde_json::{json, Value};

/// The folder grant the library file lives in.
pub const GRANT: &str = "library";
const PANEL: &str = "tool-database";
/// Per-user: the tool being edited in the Tool Database panel.
const SELECTED_KEY: &str = "selected-tool";

fn bad(field: &str, reason: impl Into<String>) -> PluginError {
    crate::bad(field, reason)
}

// ------------------------------------------------------------------ file ----

/// The library: the file in the granted folder, or the starter set when there is none yet.
pub fn read() -> Result<Library, PluginError> {
    match files::read_file(GRANT, library::FILE_NAME) {
        Ok(bytes) => Library::parse(&String::from_utf8_lossy(&bytes)).map_err(|e| bad("library", e)),
        Err(PluginError::PermissionDenied(e)) => Err(bad("library", format!("the tool library folder isn't granted ({e}); reinstall Carvepath and approve the \"library\" folder"))),
        Err(_) => Ok(library::starter()),
    }
}

pub fn write(lib: &Library) -> Result<(), PluginError> {
    lib.check().map_err(|e| bad("library", e))?;
    files::write_file(GRANT, library::FILE_NAME, lib.to_text().as_bytes())?;
    let st = crate::read_setup()?;
    remember_for_forms(lib, &st)
}

/// Per-user: the tools as the toolpath forms need them (for the current material and machine).
/// The forms' dialog hook can read this, but not the library file.
const FORMS_KEY: &str = "tools-for-forms";

pub fn remember_for_forms(lib: &Library, st: &setup::Setup) -> Result<(), PluginError> {
    let (material, machine) = context(lib, st);
    let mut tools: Vec<Value> = Vec::new();
    let mut size = 0;
    for (_, t) in lib.tools() {
        let v = json!({ "id": t.id, "name": t.name, "tool": t.tool_for(&material, &machine) });
        size += v.to_string().len();
        // Per-user storage holds 64 KiB in all: keep well under it.
        if size > 48_000 {
            break;
        }
        tools.push(v);
    }
    user_storage::set(FORMS_KEY, &json!({ "material": material, "machine": machine, "tools": tools }).to_string())
}

fn remembered() -> Option<Value> {
    user_storage::get(FORMS_KEY).ok().flatten().and_then(|v| serde_json::from_str(&v).ok())
}

/// The job's material and machine: the design's, else the library's first.
pub fn context(lib: &Library, s: &setup::Setup) -> (String, String) {
    let material = s.material_name.clone().or_else(|| lib.materials.first().cloned()).unwrap_or_default();
    let machine = s.machine_name.clone().or_else(|| lib.machines.first().cloned()).unwrap_or_default();
    (material, machine)
}

fn selected() -> Option<String> {
    user_storage::get(SELECTED_KEY).ok().flatten().and_then(|v| serde_json::from_str::<String>(&v).ok())
}

fn set_selected(id: &str) -> Result<(), PluginError> {
    user_storage::set(SELECTED_KEY, &json!(id).to_string())
}

// ------------------------------------------------------- toolpath forms ----

/// The library tool a toolpath form names ("tool"), with the job's cutting data.
pub fn lookup(p: &Value) -> Result<Option<Tool>, PluginError> {
    let Some(key) = crate::text(p, "tool") else { return Ok(None) };
    // A dialog's live preview runs without folder grants, and a refused read ends the run: so ask
    // first, and use the per-user copy of the tools in a preview.
    if in_preview() {
        let tools = remembered_tools();
        return match find_remembered(&tools, key) {
            Some((_, _, t)) => Ok(Some(t.clone())),
            None => Err(bad("tool", format!("no tool '{key}' in the Tool Database"))),
        };
    }
    let lib = read()?;
    let (material, machine) = context(&lib, &crate::read_setup()?);
    let t = lib.find(key, &machine).ok_or_else(|| {
        let names: Vec<&str> = lib.tools().map(|(_, t)| t.name.as_str()).collect();
        bad("tool", format!("no tool '{key}' in the library (it has: {})", names.join(", ")))
    })?;
    Ok(Some(t.tool_for(&material, &machine)))
}

/// Whether this run is a dialog's live preview (which has no folder grants).
pub fn in_preview() -> bool {
    crate::run("plugin.preview", json!({})).ok().and_then(|v| v["preview"].as_bool()).unwrap_or(false)
}

/// The per-user copy of the tools: (id, name, tool with the cutting data for the job).
fn remembered_tools() -> Vec<(String, String, Tool)> {
    remembered()
        .and_then(|mem| {
            mem["tools"].as_array().map(|a| {
                a.iter()
                    .filter_map(|v| Some((v["id"].as_str()?.to_string(), v["name"].as_str()?.to_string(), serde_json::from_value::<Tool>(v["tool"].clone()).ok()?)))
                    .collect()
            })
        })
        .unwrap_or_default()
}

/// A tool by id, name or number (`T7`, `7`).
fn find_remembered<'a>(tools: &'a [(String, String, Tool)], key: &str) -> Option<&'a (String, String, Tool)> {
    let key = key.trim();
    tools.iter().find(|(id, name, _)| id == key || name.eq_ignore_ascii_case(key)).or_else(|| {
        let n = key.trim_start_matches(['T', 't', '#']).parse::<u32>().ok()?;
        tools.iter().find(|(_, _, t)| t.number == Some(n))
    })
}

/// Tool dropdowns offer T1 to this.
const TOOL_CHOICES: u32 = 40;

/// The tool types a form's Tool dropdown offers (forms whose Tool is a dropdown of numbers).
fn choice_kinds(entry: &str) -> Option<&'static [ToolKind]> {
    use ToolKind::*;
    // As the engine's Kind::accepts.
    match entry {
        "v-carve" | "v-carve-inlay" | "chamfer" | "prism" | "photo-v-carve" => Some(&[VBit]),
        "profile" | "pocket" => Some(&[EndMill, BullNose]),
        "drilling" => Some(&[Drill, EndMill]),
        "quick-engrave" => Some(&[VBit, EndMill]),
        "fluting" => Some(&[BallNose, VBit, EndMill]),
        "thread-milling" => Some(&[ThreadMill]),
        "3d-roughing" | "3d-finishing" => Some(&[EndMill, BallNose, BullNose, TaperedBallNose]),
        _ => None,
    }
}

/// Dialog defaults for a toolpath form: the named library tool's sizes, speeds and feeds in the
/// form's units (only fields the form has), and a hint saying which tool matched.
pub fn form_defaults(entry: &str, values: &Value, units: setup::JobUnits, out: &mut Value) {
    let has = |f: &str| crate::units_table::PROPS.iter().any(|(e, fs)| *e == entry && fs.contains(&f));
    if !has("tool") {
        return;
    }
    let Some(mem) = remembered() else { return };
    let machine = mem["machine"].as_str().unwrap_or_default().to_string();
    let tools = remembered_tools();
    let find = |key: &str| find_remembered(&tools, key);
    // The library's tools by number, for the hint (kept short).
    let mut listing = String::new();
    for (_, name, t) in &tools {
        let item = match t.number {
            Some(n) => format!("T{n} {name}"),
            None => name.clone(),
        };
        if listing.len() + item.len() > 360 {
            listing.push_str(", …");
            break;
        }
        if !listing.is_empty() {
            listing.push_str(", ");
        }
        listing.push_str(&item);
    }
    // A Tool dropdown of tool numbers: only the numbered tools this toolpath can use.
    let mut chosen: Option<String> = None;
    // The other tools the dropdown offers, named: "T2 - 1/4 in end mill, T5 - 60 deg V-bit".
    let mut offered: Vec<(u32, String)> = Vec::new();
    if let Some(kinds) = choice_kinds(entry) {
        let mut numbers: Vec<u32> = tools.iter().filter(|(_, _, t)| kinds.contains(&t.kind)).filter_map(|(_, _, t)| t.number).filter(|n| (1..=TOOL_CHOICES).contains(n)).collect();
        numbers.sort_unstable();
        numbers.dedup();
        let choices: Vec<String> = numbers.iter().map(|n| format!("T{n}")).collect();
        for n in &numbers {
            if let Some((_, name, _)) = tools.iter().find(|(_, _, t)| kinds.contains(&t.kind) && t.number == Some(*n)) {
                offered.push((*n, name.clone()));
            }
        }
        if choices.is_empty() {
            out["tool"]["choices"] = json!([]);
            out["tool"]["hint"] = json!(format!("No tool on {machine} in the Tool Database can cut this: add one there and give it a tool number, or set the tool below"));
            return;
        }
        // The tool picked in the Tool Database panel, when this toolpath can use it.
        let picked = selected().and_then(|id| tools.iter().find(|(tid, _, _)| *tid == id)).and_then(|(_, _, t)| t.number).map(|n| format!("T{n}"));
        let default = picked.filter(|t| choices.contains(t)).unwrap_or_else(|| choices[0].clone());
        out["tool"]["default"] = json!(default);
        out["tool"]["choices"] = json!(choices);
        chosen = Some(default);
    }
    // The form's tool: as set, else the default just chosen.
    let named = values.get("tool").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).or(chosen);
    let Some(named) = named else {
        out["tool"]["hint"] = json!(format!("Type a tool number or name. On {machine}: {listing}"));
        return;
    };
    let Some((_, tname, tool)) = find(&named).cloned() else {
        out["tool"]["hint"] = json!(format!("No tool '{named}' in the Tool Database. On {machine}: {listing}"));
        return;
    };
    let k = units.mm();
    let len = |v: f64| json!((v / k * 10000.0).round() / 10000.0);
    let feed = |v: f64| json!((v / k * 1000.0).round() / 1000.0);
    let mut set = |f: &str, v: Value| {
        if has(f) {
            out[f] = json!({ "default": v });
        }
    };
    set("tool_diameter", len(tool.diameter));
    if tool.kind == ToolKind::VBit {
        set("bit_angle_deg", json!(tool.angle_deg));
        set("tip_diameter", len(tool.tip_diameter));
    }
    set("pass_depth", len(tool.pass_depth));
    set("stepover", json!(tool.stepover));
    set("feed", feed(tool.feed));
    set("plunge_feed", feed(tool.plunge_feed));
    set("rpm", json!(tool.rpm));
    let kind = carvepath_engine::job::kind_word(tool.kind);
    if crate::units_table::TOOL_TYPES.iter().any(|(e, ks)| *e == entry && ks.contains(&kind)) {
        out["tool_type"] = json!({ "default": kind });
    }
    // The chosen tool as the Tool Database lists it, "T2 - 1/4 in end mill", then the dropdown's
    // other tools by name: the dropdown itself can only show the numbers.
    let mut hint = match tool.number {
        Some(n) => format!("T{n} - {tname}"),
        None => tname.clone(),
    };
    let others: Vec<String> = offered.iter().filter(|(n, _)| Some(*n) != tool.number).map(|(n, name)| format!("T{n} - {name}")).collect();
    if !others.is_empty() {
        hint.push_str(" · also: ");
        let mut first = true;
        for o in others {
            // Hints hold at most 1024 bytes; stop well short.
            if hint.len() + o.len() > 900 {
                hint.push_str(", …");
                break;
            }
            if !first {
                hint.push_str(", ");
            }
            hint.push_str(&o);
            first = false;
        }
    }
    out["tool"]["hint"] = json!(hint);
}

// ------------------------------------------------------------------ panel ----

#[derive(Deserialize)]
struct DeclJson {
    ui_version: u32,
    panels: Vec<PanelJson>,
}
#[derive(Deserialize)]
struct PanelJson {
    id: String,
    title: String,
    zones: Vec<String>,
    layout: LayoutJson,
}
#[derive(Deserialize)]
struct LayoutJson {
    root: u32,
    nodes: Vec<NodeJson>,
}
#[derive(Deserialize)]
struct NodeJson {
    widget: Value,
}

fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}
fn opt(v: &Value, k: &str) -> Option<String> {
    v[k].as_str().map(String::from)
}

fn widget(w: &Value) -> ui::Widget {
    let (kind, body) = w.as_object().and_then(|o| o.iter().next()).map(|(k, v)| (k.as_str(), v)).unwrap_or(("text", &Value::Null));
    match kind {
        "group" => ui::Widget::Group(body.as_array().map(|a| a.iter().filter_map(|n| n.as_u64().map(|n| n as u32)).collect()).unwrap_or_default()),
        "toolbar" => ui::Widget::Toolbar(
            body.as_array().map(|a| a.iter().map(|b| ui::ButtonSpec { label: s(b, "label"), icon: opt(b, "icon"), entry: s(b, "entry") }).collect()).unwrap_or_default(),
        ),
        "form" => ui::Widget::Form(ui::FormSpec {
            bind: s(body, "bind"),
            fields: body["fields"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|f| ui::Field {
                            key: s(f, "key"),
                            label: s(f, "label"),
                            kind: match f["kind"].as_str() {
                                Some("number") => ui::FieldKind::Number,
                                Some("length") => ui::FieldKind::Length,
                                Some("angle") => ui::FieldKind::Angle,
                                Some("toggle") => ui::FieldKind::Toggle,
                                Some("choice") => ui::FieldKind::Choice,
                                _ => ui::FieldKind::Text,
                            },
                            choices: f["choices"].as_array().map(|c| c.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
                            on_change: opt(f, "on_change"),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        }),
        "tabs" => ui::Widget::Tabs(
            body.as_array()
                .map(|a| a.iter().map(|t| ui::Tab { label: s(t, "label"), child: t["child"].as_u64().unwrap_or(0) as u32 }).collect())
                .unwrap_or_default(),
        ),
        "split" => ui::Widget::Split(ui::SplitSpec {
            vertical: body["vertical"].as_bool().unwrap_or(true),
            first: body["first"].as_u64().unwrap_or(0) as u32,
            second: body["second"].as_u64().unwrap_or(0) as u32,
        }),
        "table" => ui::Widget::Table(ui::TableSpec {
            bind: s(body, "bind"),
            row_id: s(body, "row_id"),
            columns: body["columns"]
                .as_array()
                .map(|a| a.iter().map(|c| ui::Column { key: s(c, "key"), label: s(c, "label"), unit: opt(c, "unit") }).collect())
                .unwrap_or_default(),
            select: match body["select"].as_str() {
                Some("multi") => ui::SelectionMode::Multi,
                Some("none") => ui::SelectionMode::None,
                _ => ui::SelectionMode::Single,
            },
            on_select: opt(body, "on_select"),
            on_edit: opt(body, "on_edit"),
        }),
        _ => ui::Widget::Text(body.as_str().unwrap_or_default().to_string()),
    }
}

/// The panel declarations: the same file the manifest's runtime.ui is made from.
pub fn declarations() -> ui::Declarations {
    let d: DeclJson = serde_json::from_str(include_str!("../../../packaging/plugin/ui.json")).unwrap_or(DeclJson { ui_version: 1, panels: Vec::new() });
    ui::Declarations {
        ui_version: d.ui_version,
        panels: d
            .panels
            .into_iter()
            .map(|p| ui::PanelSpec {
                id: p.id,
                title: p.title,
                zones: p
                    .zones
                    .iter()
                    .map(|z| match z.as_str() {
                        "left" => ui::DockZone::Left,
                        "bottom" => ui::DockZone::Bottom,
                        _ => ui::DockZone::Right,
                    })
                    .collect(),
                layout: ui::Layout { root: p.layout.root, nodes: p.layout.nodes.into_iter().map(|n| ui::Node { widget: widget(&n.widget) }).collect() },
            })
            .collect(),
        workspaces: Vec::new(),
    }
}

const KINDS: [(ToolKind, &str); 7] = [
    (ToolKind::EndMill, "End mill"),
    (ToolKind::BallNose, "Ball nose"),
    (ToolKind::BullNose, "Bull nose"),
    (ToolKind::TaperedBallNose, "Tapered ball nose"),
    (ToolKind::VBit, "V-bit"),
    (ToolKind::Drill, "Drill"),
    (ToolKind::ThreadMill, "Thread mill"),
];

fn kind_label(k: ToolKind) -> &'static str {
    KINDS.iter().find(|(x, _)| *x == k).map_or("End mill", |(_, l)| l)
}

fn d(path: String, value: UiValue) -> Datum {
    Datum { path, value }
}

/// Per-user: the groups folded in the panel's list.
const FOLDED_KEY: &str = "folded-groups";
/// Per-user: a counter that changes every redraw (see `refresh`).
const REV_KEY: &str = "panel-rev";
/// Delete moves a tool here first; deleting it from here removes it for good.
const DELETED: &str = "Deleted tools";

fn folded() -> Vec<String> {
    user_storage::get(FOLDED_KEY).ok().flatten().and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
}

fn set_folded(v: &[String]) -> Result<(), PluginError> {
    user_storage::set(FOLDED_KEY, &json!(v).to_string())
}

fn next_rev() -> u64 {
    let r = user_storage::get(REV_KEY).ok().flatten().and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) + 1;
    let _ = user_storage::set(REV_KEY, &r.to_string());
    r
}

/// Per-user: the text in the panel's Find box.
const FIND_KEY: &str = "panel-find";

fn find_text() -> String {
    user_storage::get(FIND_KEY).ok().flatten().and_then(|v| serde_json::from_str::<String>(&v).ok()).unwrap_or_default()
}

/// Words to look for: lower case, with 1/4" read as 1/4 in.
fn find_words(text: &str) -> Vec<String> {
    text.to_lowercase().replace('"', " in ").replace('\u{201d}', " in ").split_whitespace().map(String::from).collect()
}

/// Whether a tool matches every word: in its name, notes, group, type or number (T5).
fn tool_matches(words: &[String], group: &str, t: &LibTool, machine: &str) -> bool {
    let number = t.number_on(machine).map(|n| format!("t{n}")).unwrap_or_default();
    let hay = format!("{} {} {} {} {}", t.name, t.notes, group, kind_label(t.geometry.kind), number).to_lowercase().replace('"', " in ");
    words.iter().all(|w| hay.contains(w.as_str()))
}

/// A row id without its redraw counter.
fn row_key(row: &str) -> &str {
    row.rsplit_once('#').map_or(row, |(k, _)| k)
}

/// The tool being edited: the remembered one while it is in the library, else the first tool.
fn picked(lib: &Library) -> Option<String> {
    selected().filter(|id| lib.tools().any(|(_, t)| &t.id == id)).or_else(|| lib.tools().next().map(|(_, t)| t.id.clone()))
}

/// Drop groups left empty.
fn prune(lib: &mut Library) {
    lib.groups.retain(|g| !g.tools.is_empty());
}

/// Redraw the panel from the library: the tool list and the tool being edited.
///
/// The app keeps the list's row highlight itself and a plugin can't move it, so after New tool or
/// Delete it would mark the wrong tool. Row ids therefore carry a counter that changes on every
/// redraw: the highlight never outlives a redraw, and the tool being edited is marked » instead.
fn refresh(lib: &Library, st: &setup::Setup, sel: Option<&str>) -> Result<(), PluginError> {
    let (material, machine) = context(lib, st);
    let rev = next_rev();
    let folded = folded();
    let find = find_text();
    let words = find_words(&find);
    let mut data = vec![
        d("/context/material".into(), UiValue::Text(material.clone())),
        d("/context/machine".into(), UiValue::Text(machine.clone())),
        d("/find/text".into(), UiValue::Text(find.clone())),
    ];
    let mut i = 0;
    for g in &lib.groups {
        let row = |i: usize, k: &str| format!("/tools/{i}/{k}");
        // While finding: only the matching tools, in every group, unfolded.
        let tools: Vec<&LibTool> = g.tools.iter().filter(|t| words.is_empty() || tool_matches(&words, &g.name, t, &machine)).collect();
        if tools.is_empty() && !words.is_empty() {
            continue;
        }
        let shut = words.is_empty() && folded.iter().any(|f| f == &g.name);
        let label = if shut { format!("+ {} ({})", g.name, g.tools.len()) } else { format!("− {}", g.name) };
        data.push(d(row(i, "id"), UiValue::Text(format!("group:{}#{rev}", g.name))));
        data.push(d(row(i, "name"), UiValue::Text(label)));
        data.push(d(row(i, "indent"), UiValue::Integer(0)));
        // Rows are reused from one redraw to the next: a group row clears what a tool row left.
        data.push(d(row(i, "diameter"), UiValue::Text(String::new())));
        i += 1;
        if shut {
            continue;
        }
        for t in tools {
            let mark = if Some(t.id.as_str()) == sel { "» " } else { "" };
            // The tool number leads the name: the table's columns share its width equally.
            let number = t.number_on(&machine).map(|n| format!("T{n}  ")).unwrap_or_default();
            data.push(d(row(i, "id"), UiValue::Text(format!("{}#{rev}", t.id))));
            data.push(d(row(i, "name"), UiValue::Text(format!("{mark}{number}{}", t.name))));
            data.push(d(row(i, "indent"), UiValue::Integer(1)));
            data.push(d(row(i, "diameter"), UiValue::Text(size_text(t.geometry.diameter, t.units()))));
            i += 1;
        }
    }
    // Clearing first blanks the whole panel for a moment, so only clear when the list got shorter
    // (rows left over from a longer list would otherwise stay).
    const ROWS_KEY: &str = "panel-rows";
    let before = user_storage::get(ROWS_KEY).ok().flatten().and_then(|v| v.parse::<usize>().ok()).unwrap_or(usize::MAX);
    if i < before {
        ui::clear_data(PANEL)?;
    }
    user_storage::set(ROWS_KEY, &i.to_string())?;
    if let Some((g, t)) = sel.and_then(|id| lib.tools().find(|(_, t)| t.id == id)) {
        let c = t.cutting_for(&material, &machine);
        let geo = &t.geometry;
        let f = |k: &str| format!("/tool/{k}");
        // Sizes and feeds in the tool's own units (the library keeps mm).
        let u = t.units();
        let len = |v: f64| UiValue::Text(num_text(shown(v, u, false)));
        let feed = |v: f64| UiValue::Text(num_text(shown(v, u, true)));
        let plain = |v: f64| UiValue::Text(num_text(v));
        data.extend([
            d(f("name"), UiValue::Text(t.name.clone())),
            d(f("notes"), UiValue::Text(t.notes.clone())),
            d(f("group"), UiValue::Text(g.name.clone())),
            d(f("type"), UiValue::Text(kind_label(geo.kind).into())),
            d(f("units"), UiValue::Text(units_label(u).into())),
            d(f("diameter"), len(geo.diameter)),
            d(f("angle"), plain(geo.angle_deg)),
            d(f("tip_diameter"), len(geo.tip_diameter)),
            d(f("tip_radius"), len(geo.tip_radius)),
            d(f("corner_radius"), len(geo.corner_radius)),
            d(f("flutes"), plain(geo.flutes as f64)),
            d(f("flute_length"), len(geo.flute_length)),
            d(f("pass_depth"), len(c.pass_depth)),
            d(f("stepover"), plain(c.stepover)),
            d(f("rpm"), plain(c.rpm)),
            d(f("feed"), feed(c.feed)),
            d(f("plunge_feed"), feed(c.plunge_feed)),
            d(f("chip_load"), UiValue::Number(shown_chip(t.tool_for(&material, &machine).chip_load().unwrap_or(0.0), u))),
            d(f("number"), UiValue::Text(t.number_on(&machine).map(|n| n.to_string()).unwrap_or_default())),
        ]);
    }
    ui::set_data(PANEL, &data)?;
    Ok(())
}

/// A length (or a feed, per minute) in mm as shown in `u`: inches to 4 places (feeds to 1), mm to 3
/// (feeds to whole mm).
fn shown(mm: f64, u: setup::JobUnits, feed: bool) -> f64 {
    let v = mm / u.mm();
    let k = match (u, feed) {
        (setup::JobUnits::In, false) => 10_000.0,
        (setup::JobUnits::In, true) => 10.0,
        (setup::JobUnits::Mm, false) => 1000.0,
        (setup::JobUnits::Mm, true) => 1.0,
    };
    (v * k).round() / k
}

/// A number as the panel shows it: no trailing zeros (6.35, 0.25, 18000).
fn num_text(v: f64) -> String {
    format!("{v}")
}

/// A typed amount: a decimal (0.25, 0,25) or a fraction (1/4, 1 1/4), optionally followed by a
/// unit (mm, in, inch, "). Returns the number and the unit it was given in, if any.
pub fn parse_amount(text: &str) -> Option<(f64, Option<setup::JobUnits>)> {
    let t = text.trim().to_lowercase().replace(',', ".");
    let (num, unit) = if let Some(n) = t.strip_suffix("mm") {
        (n, Some(setup::JobUnits::Mm))
    } else if let Some(n) = t.strip_suffix("inches").or_else(|| t.strip_suffix("inch")).or_else(|| t.strip_suffix("in")).or_else(|| t.strip_suffix('"')) {
        (n, Some(setup::JobUnits::In))
    } else {
        (t.as_str(), None)
    };
    let mut total = 0.0;
    let mut any = false;
    for part in num.split_whitespace() {
        let v = match part.split_once('/') {
            Some((a, b)) => {
                let (a, b) = (a.parse::<f64>().ok()?, b.parse::<f64>().ok()?);
                if b == 0.0 {
                    return None;
                }
                a / b
            }
            None => part.parse::<f64>().ok()?,
        };
        total += v;
        any = true;
    }
    (any && total.is_finite()).then_some((total, unit))
}

/// Chip load per tooth in `u`: 4 places in inches, 3 in mm.
fn shown_chip(mm: f64, u: setup::JobUnits) -> f64 {
    let k = if u == setup::JobUnits::In { 10_000.0 } else { 1000.0 };
    (mm / u.mm() * k).round() / k
}

/// A diameter for the tool list: "0.250 in" or "6.000 mm".
fn size_text(mm: f64, u: setup::JobUnits) -> String {
    match u {
        setup::JobUnits::In => format!("{:.3} in", mm / 25.4),
        setup::JobUnits::Mm => format!("{mm:.3} mm"),
    }
}

fn units_label(u: setup::JobUnits) -> &'static str {
    match u {
        setup::JobUnits::In => "Inches",
        setup::JobUnits::Mm => "Millimetres",
    }
}

/// Open the Tool Database panel. The library file is written the first time, from the starter set.
pub fn open() -> Result<Value, PluginError> {
    // The ribbon's dialog previews this run without folder grants: there is nothing to preview.
    if in_preview() {
        return Ok(json!({ "note": "opens the Tool Database panel" }));
    }
    let lib = read()?;
    if files::read_file(GRANT, library::FILE_NAME).is_err() {
        write(&lib)?;
    }
    let st = crate::read_setup()?;
    remember_for_forms(&lib, &st)?;
    let sel = picked(&lib);
    if let Some(s) = &sel {
        set_selected(s)?;
    }
    refresh(&lib, &st, sel.as_deref())?;
    ui::show_panel(PANEL, true)?;
    Ok(json!({ "library": library::FILE_NAME, "tools": lib.tools().count(), "materials": lib.materials, "machines": lib.machines }))
}

/// The event a panel action passes as the entry's params.
fn event(p: &Value) -> (String, String, Option<String>, Option<Value>) {
    let kind = p["event"].as_str().unwrap_or_default().to_string();
    let path = p["path"].as_str().unwrap_or_default().to_string();
    let row = p["row"].as_str().map(String::from);
    // A typed value: {"number": 6.35}, {"text": "x"}, {"flag": true}, {"integer": 3} or "none".
    let value = p["value"].as_object().and_then(|o| o.values().next().cloned());
    (kind, path, row, value)
}

/// Clicks in the list and edits in the panel's fields.
pub fn on_change(p: &Value) -> Result<Value, PluginError> {
    let (kind, path, row, value) = event(p);
    let mut lib = read()?;
    let mut st = crate::read_setup()?;
    let mut sel = picked(&lib);
    match (kind.as_str(), path.as_str()) {
        ("select", _) => {
            if let Some(r) = row {
                let key = row_key(&r);
                if let Some(g) = key.strip_prefix("group:") {
                    // A group row folds or unfolds the group.
                    let mut f = folded();
                    match f.iter().position(|x| x == g) {
                        Some(i) => {
                            f.remove(i);
                        }
                        None => f.push(g.to_string()),
                    }
                    set_folded(&f)?;
                } else if lib.tools().any(|(_, t)| t.id == key) {
                    set_selected(key)?;
                    sel = Some(key.to_string());
                }
            }
        }
        (_, "/find/text") => {
            let v = value.as_ref().and_then(Value::as_str).unwrap_or_default().to_string();
            user_storage::set(FIND_KEY, &json!(v).to_string())?;
        }
        (_, "/context/material") | (_, "/context/machine") => {
            let v = value.as_ref().and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
            if path.ends_with("material") {
                st.material_name = (!v.is_empty()).then(|| v.clone());
                if !v.is_empty() && !lib.materials.iter().any(|m| m.eq_ignore_ascii_case(&v)) {
                    lib.materials.push(v);
                    write(&lib)?;
                }
            } else {
                st.machine_name = (!v.is_empty()).then(|| v.clone());
                if !v.is_empty() && !lib.machines.iter().any(|m| m.eq_ignore_ascii_case(&v)) {
                    lib.machines.push(v);
                    write(&lib)?;
                }
            }
            crate::write_setup(&st)?;
            remember_for_forms(&lib, &st)?;
        }
        (_, field) if field.starts_with("/tool/") => {
            let id = sel.clone().ok_or_else(|| bad("tool", "the library has no tools yet: use New tool"))?;
            // The panel sends every keystroke. A value not valid yet (0 on the way to 0.25) is not
            // saved, and the field keeps what is being typed; leaving the field shows the saved value.
            let ok = edit_field(&mut lib, &st, &id, &field["/tool/".len()..], value.unwrap_or(Value::Null)).is_ok() && {
                prune(&mut lib);
                lib.check().is_ok()
            };
            if !ok {
                return Ok(json!({ "editing": sel, "kept": "not saved until it is a valid value" }));
            }
            write(&lib)?;
        }
        _ => {}
    }
    refresh(&lib, &st, sel.as_deref())?;
    Ok(json!({ "editing": sel }))
}

fn edit_field(lib: &mut Library, st: &setup::Setup, id: &str, field: &str, v: Value) -> Result<(), PluginError> {
    let (material, machine) = context(lib, st);
    // Numbers arrive as text from the panel (so typing is never interrupted), or as numbers.
    let amount = || v.as_f64().map(|n| (n, None)).or_else(|| v.as_str().and_then(parse_amount)).ok_or_else(|| bad(field, "must be a number"));
    let num = || amount().map(|(n, _)| n);
    let text = || v.as_str().map(|s| s.trim().to_string()).unwrap_or_default();
    if field == "group" {
        let name = text();
        if name.is_empty() {
            return Err(bad("group", "the group needs a name"));
        }
        let Some(t) = take(lib, id) else { return Ok(()) };
        match lib.groups.iter_mut().find(|g| g.name.eq_ignore_ascii_case(&name)) {
            Some(g) => g.tools.push(t),
            None => lib.groups.push(Group { name, tools: vec![t] }),
        }
        return Ok(());
    }
    let t = lib.find_mut(id).ok_or_else(|| bad("tool", "that tool is no longer in the library"))?;
    // Sizes and feeds are typed in the tool's own units; the library keeps mm.
    let k = t.units().mm();
    // A length in the tool's units, or in the unit typed after it (6mm, 1/4").
    let len = || amount().map(|(v, u)| v * u.map_or(k, |u| u.mm()));
    // Cutting data for this material and machine: edited in place, or added for them.
    let cut = |t: &mut LibTool| -> usize {
        let eq = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        match t.cutting.iter().position(|c| eq(&c.material, &material) && eq(&c.machine, &machine)) {
            Some(i) => i,
            None => {
                let base = t.cutting_for(&material, &machine);
                t.cutting.push(Cutting { material: material.clone(), machine: machine.clone(), ..base });
                t.cutting.len() - 1
            }
        }
    };
    match field {
        "units" => t.units = Some(if text().eq_ignore_ascii_case("inches") { setup::JobUnits::In } else { setup::JobUnits::Mm }),
        "name" => t.name = text(),
        "notes" => t.notes = text(),
        "type" => {
            let l = text();
            t.geometry.kind = KINDS.iter().find(|(_, x)| x.eq_ignore_ascii_case(&l)).map(|(k, _)| *k).ok_or_else(|| bad("type", "unknown tool type"))?;
        }
        "diameter" => t.geometry.diameter = len()?,
        "angle" => t.geometry.angle_deg = num()?,
        "tip_diameter" => t.geometry.tip_diameter = len()?,
        "tip_radius" => t.geometry.tip_radius = len()?,
        "corner_radius" => t.geometry.corner_radius = len()?,
        "flutes" => t.geometry.flutes = num()?.round().max(1.0) as u32,
        "flute_length" => t.geometry.flute_length = len()?,
        "pass_depth" => {
            let i = cut(t);
            t.cutting[i].pass_depth = len()?;
        }
        "stepover" => {
            let i = cut(t);
            t.cutting[i].stepover = num()?;
        }
        "rpm" => {
            let i = cut(t);
            t.cutting[i].rpm = num()?;
        }
        "feed" => {
            let i = cut(t);
            t.cutting[i].feed = len()?;
        }
        "plunge_feed" => {
            let i = cut(t);
            t.cutting[i].plunge_feed = len()?;
        }
        "number" => {
            let n = num()?.round();
            t.numbers.retain(|x| !x.machine.eq_ignore_ascii_case(&machine));
            if n >= 1.0 {
                t.numbers.push(Number { machine: machine.clone(), number: n as u32 });
            }
        }
        _ => {}
    }
    Ok(())
}

fn take(lib: &mut Library, id: &str) -> Option<LibTool> {
    for g in &mut lib.groups {
        if let Some(i) = g.tools.iter().position(|t| t.id == id) {
            return Some(g.tools.remove(i));
        }
    }
    None
}

/// The panel's buttons (also on the ribbon): New tool, Copy and Delete, on the tool being edited.
pub fn action(entry: &str) -> Result<Value, PluginError> {
    let mut lib = read()?;
    let st = crate::read_setup()?;
    let (material, machine) = context(&lib, &st);
    let mut sel = picked(&lib);
    let group_of = |lib: &Library, id: &Option<String>| -> Option<String> {
        let id = id.as_deref()?;
        lib.tools().find(|(_, t)| t.id == id).map(|(g, _)| g.name.clone())
    };
    // New tools and copies go in the edited tool's group, unless that is Deleted tools.
    let home = group_of(&lib, &sel)
        .filter(|g| g != DELETED)
        .or_else(|| lib.groups.iter().find(|g| g.name != DELETED).map(|g| g.name.clone()))
        .unwrap_or_else(|| "My tools".into());
    let next_number = |lib: &Library| lib.tools().filter_map(|(_, t)| t.number_on(&machine)).max().unwrap_or(0) + 1;
    let place = |lib: &mut Library, t: LibTool| match lib.groups.iter_mut().find(|g| g.name == home) {
        Some(g) => g.tools.push(t),
        None => lib.groups.insert(0, Group { name: home.clone(), tools: vec![t] }),
    };
    let note = match entry {
        "tool-new" => {
            let name = (1..).map(|k| format!("New tool {k}")).find(|n| lib.find(n, "").is_none()).unwrap_or_default();
            let number = next_number(&lib);
            let t = LibTool {
                id: lib.fresh_id(&name),
                name: name.clone(),
                geometry: Geometry::default(),
                cutting: vec![Cutting { material: material.clone(), machine: machine.clone(), ..Cutting::default() }],
                numbers: vec![Number { machine: machine.clone(), number }],
                ..LibTool::default()
            };
            sel = Some(t.id.clone());
            place(&mut lib, t);
            format!("added {name} (T{number}) to {home}")
        }
        "tool-copy" => {
            let id = sel.clone().ok_or_else(|| bad("tool", "the library has no tools to copy"))?;
            let t = lib.tools().find(|(_, t)| t.id == id).map(|(_, t)| t.clone()).ok_or_else(|| bad("tool", "no such tool"))?;
            let name = (1..).map(|k| if k == 1 { format!("{} copy", t.name) } else { format!("{} copy {k}", t.name) }).find(|n| lib.find(n, "").is_none()).unwrap_or_default();
            let number = next_number(&lib);
            let copy = LibTool { id: lib.fresh_id(&name), name: name.clone(), numbers: vec![Number { machine: machine.clone(), number }], ..t };
            sel = Some(copy.id.clone());
            place(&mut lib, copy);
            format!("copied to {name} (T{number})")
        }
        "tool-delete" => {
            let id = sel.clone().ok_or_else(|| bad("tool", "the library has no tools to delete"))?;
            let order: Vec<String> = lib.tools().map(|(_, t)| t.id.clone()).collect();
            let at = order.iter().position(|x| *x == id).unwrap_or(0);
            let from = group_of(&lib, &sel).unwrap_or_default();
            let t = take(&mut lib, &id).ok_or_else(|| bad("tool", "no such tool"))?;
            // The tool now edited: the next in the list, else the one before.
            sel = order.get(at + 1).or_else(|| at.checked_sub(1).and_then(|i| order.get(i))).cloned();
            if from == DELETED {
                format!("removed {} for good", t.name)
            } else {
                let name = t.name.clone();
                match lib.groups.iter_mut().find(|g| g.name == DELETED) {
                    Some(g) => g.tools.push(t),
                    None => lib.groups.push(Group { name: DELETED.into(), tools: vec![t] }),
                }
                format!("moved {name} to {DELETED}; delete it there to remove it for good")
            }
        }
        _ => return Err(PluginError::Unsupported(format!("unknown action {entry}"))),
    };
    prune(&mut lib);
    write(&lib)?;
    if let Some(s) = &sel {
        set_selected(s)?;
        // Show the edited tool: unfold its group.
        if let Some(g) = group_of(&lib, &sel) {
            let mut f = folded();
            f.retain(|x| *x != g);
            set_folded(&f)?;
        }
    }
    refresh(&lib, &st, sel.as_deref())?;
    ui::show_panel(PANEL, true)?;
    Ok(json!({ "note": note }))
}
