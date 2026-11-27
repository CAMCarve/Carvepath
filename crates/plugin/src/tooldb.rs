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
/// Per-user: the tool chosen in the panel for the next toolpaths.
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
    let lib = read()?;
    let (material, machine) = context(&lib, &crate::read_setup()?);
    let t = lib.find(key, &machine).ok_or_else(|| {
        let names: Vec<&str> = lib.tools().map(|(_, t)| t.name.as_str()).collect();
        bad("tool", format!("no tool '{key}' in the library (it has: {})", names.join(", ")))
    })?;
    Ok(Some(t.tool_for(&material, &machine)))
}

/// Dialog defaults for a toolpath form: the tool chosen in the panel, and the named tool's
/// sizes, speeds and feeds in the form's units. Only fields the form has.
pub fn form_defaults(entry: &str, values: &Value, units: setup::JobUnits, out: &mut Value) {
    let has = |f: &str| crate::units_table::PROPS.iter().any(|(e, fs)| *e == entry && fs.contains(&f));
    if !has("tool") {
        return;
    }
    let Some(mem) = remembered() else { return };
    let (material, machine) = (mem["material"].as_str().unwrap_or_default().to_string(), mem["machine"].as_str().unwrap_or_default().to_string());
    let tools: Vec<(String, String, Tool)> = mem["tools"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| Some((v["id"].as_str()?.to_string(), v["name"].as_str()?.to_string(), serde_json::from_value::<Tool>(v["tool"].clone()).ok()?)))
                .collect()
        })
        .unwrap_or_default();
    let find = |key: &str| -> Option<&(String, String, Tool)> {
        let key = key.trim();
        tools.iter().find(|(id, name, _)| id == key || name.eq_ignore_ascii_case(key)).or_else(|| {
            let n = key.trim_start_matches(['T', 't', '#']).parse::<u32>().ok()?;
            tools.iter().find(|(_, _, t)| t.number == Some(n))
        })
    };
    let chosen = selected().and_then(|id| find(&id).map(|t| t.1.clone()));
    if let Some(name) = &chosen {
        out["tool"] = json!({ "default": name });
    }
    let named = values.get("tool").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(String::from).or(chosen);
    let Some((_, tname, tool)) = named.and_then(|n| find(&n).cloned()) else { return };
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
    if let Some(c) = tool.chip_load() {
        out["tool"]["hint"] = json!(format!("{tname}: chip load {c:.3} mm per tooth for {material} on {machine}"));
    }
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

/// Redraw the panel from the library: the context, the tool tree and the selected tool.
fn refresh(lib: &Library, st: &setup::Setup, sel: Option<&str>) -> Result<(), PluginError> {
    let (material, machine) = context(lib, st);
    let mut data = vec![d("/context/material".into(), UiValue::Text(material.clone())), d("/context/machine".into(), UiValue::Text(machine.clone()))];
    let mut i = 0;
    for g in &lib.groups {
        let row = |i: usize, k: &str| format!("/tools/{i}/{k}");
        data.push(d(row(i, "id"), UiValue::Text(format!("group:{}", g.name))));
        data.push(d(row(i, "name"), UiValue::Text(g.name.clone())));
        data.push(d(row(i, "indent"), UiValue::Integer(0)));
        i += 1;
        for t in &g.tools {
            data.push(d(row(i, "id"), UiValue::Text(t.id.clone())));
            data.push(d(row(i, "name"), UiValue::Text(t.name.clone())));
            data.push(d(row(i, "indent"), UiValue::Integer(1)));
            data.push(d(row(i, "diameter"), UiValue::Number(t.geometry.diameter)));
            if let Some(n) = t.number_on(&machine) {
                data.push(d(row(i, "number"), UiValue::Integer(n as i64)));
            }
            i += 1;
        }
    }
    ui::clear_data(PANEL)?;
    data.push(d("/actions/do".into(), UiValue::Text("Choose an action".into())));
    if let Some((g, t)) = sel.and_then(|id| lib.tools().find(|(_, t)| t.id == id)) {
        let c = t.cutting_for(&material, &machine);
        let geo = &t.geometry;
        let f = |k: &str| format!("/tool/{k}");
        data.extend([
            d(f("name"), UiValue::Text(t.name.clone())),
            d(f("notes"), UiValue::Text(t.notes.clone())),
            d(f("group"), UiValue::Text(g.name.clone())),
            d(f("type"), UiValue::Text(kind_label(geo.kind).into())),
            d(f("diameter"), UiValue::Number(geo.diameter)),
            d(f("angle"), UiValue::Number(geo.angle_deg)),
            d(f("tip_diameter"), UiValue::Number(geo.tip_diameter)),
            d(f("tip_radius"), UiValue::Number(geo.tip_radius)),
            d(f("corner_radius"), UiValue::Number(geo.corner_radius)),
            d(f("flutes"), UiValue::Number(geo.flutes as f64)),
            d(f("flute_length"), UiValue::Number(geo.flute_length)),
            d(f("pass_depth"), UiValue::Number(c.pass_depth)),
            d(f("stepover"), UiValue::Number(c.stepover)),
            d(f("rpm"), UiValue::Number(c.rpm)),
            d(f("feed"), UiValue::Number(c.feed)),
            d(f("plunge_feed"), UiValue::Number(c.plunge_feed)),
            d(f("chip_load"), UiValue::Number((t.tool_for(&material, &machine).chip_load().unwrap_or(0.0) * 10000.0).round() / 10000.0)),
            d(f("number"), UiValue::Number(t.number_on(&machine).unwrap_or(0) as f64)),
        ]);
    }
    ui::set_data(PANEL, &data)?;
    Ok(())
}

/// Open the Tool Database panel. The library file is written the first time, from the starter set.
pub fn open() -> Result<Value, PluginError> {
    let lib = read()?;
    if files::read_file(GRANT, library::FILE_NAME).is_err() {
        write(&lib)?;
    }
    let st = crate::read_setup()?;
    remember_for_forms(&lib, &st)?;
    let sel = selected();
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

/// Selection and edits in the panel.
pub fn on_change(p: &Value) -> Result<Value, PluginError> {
    let (kind, path, row, value) = event(p);
    let mut lib = read()?;
    let mut st = crate::read_setup()?;
    let mut sel = selected();
    match (kind.as_str(), path.as_str()) {
        (_, "/actions/do") => {
            let act = match value.as_ref().and_then(Value::as_str).unwrap_or_default() {
                "New tool" => "tool-new",
                "New group" => "tool-new-group",
                "Copy tool" => "tool-copy",
                "Delete" => "tool-delete",
                "Use for toolpaths" => "tool-use",
                _ => return Ok(json!({})),
            };
            return action(act, &json!({ "row": sel }));
        }
        ("select", _) => {
            if let Some(r) = row.filter(|r| !r.starts_with("group:")) {
                set_selected(&r)?;
                sel = Some(r);
            }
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
            let id = sel.clone().ok_or_else(|| bad("tool", "select a tool first"))?;
            edit_field(&mut lib, &st, &id, &field["/tool/".len()..], value.unwrap_or(Value::Null))?;
            write(&lib)?;
        }
        _ => {}
    }
    refresh(&lib, &st, sel.as_deref())?;
    Ok(json!({ "selected": sel }))
}

fn edit_field(lib: &mut Library, st: &setup::Setup, id: &str, field: &str, v: Value) -> Result<(), PluginError> {
    let (material, machine) = context(lib, st);
    let num = || v.as_f64().ok_or_else(|| bad(field, "must be a number"));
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
        "name" => t.name = text(),
        "notes" => t.notes = text(),
        "type" => {
            let l = text();
            t.geometry.kind = KINDS.iter().find(|(_, x)| x.eq_ignore_ascii_case(&l)).map(|(k, _)| *k).ok_or_else(|| bad("type", "unknown tool type"))?;
        }
        "diameter" => t.geometry.diameter = num()?,
        "angle" => t.geometry.angle_deg = num()?,
        "tip_diameter" => t.geometry.tip_diameter = num()?,
        "tip_radius" => t.geometry.tip_radius = num()?,
        "corner_radius" => t.geometry.corner_radius = num()?,
        "flutes" => t.geometry.flutes = num()?.round().max(1.0) as u32,
        "flute_length" => t.geometry.flute_length = num()?,
        "pass_depth" => {
            let i = cut(t);
            t.cutting[i].pass_depth = num()?;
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
            t.cutting[i].feed = num()?;
        }
        "plunge_feed" => {
            let i = cut(t);
            t.cutting[i].plunge_feed = num()?;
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

/// The toolbar's actions. `row` is the panel's selected row.
pub fn action(entry: &str, p: &Value) -> Result<Value, PluginError> {
    let (_, _, row, _) = event(p);
    let mut lib = read()?;
    let st = crate::read_setup()?;
    let (material, machine) = context(&lib, &st);
    let mut sel = selected();
    let row = row.or_else(|| sel.clone());
    // The group of the selected row (a group row, or a tool's group).
    let group_of = |lib: &Library, r: &Option<String>| -> Option<String> {
        let r = r.as_deref()?;
        r.strip_prefix("group:").map(String::from).or_else(|| lib.tools().find(|(_, t)| t.id == r).map(|(g, _)| g.name.clone()))
    };
    let note;
    match entry {
        "tool-new" => {
            let group = group_of(&lib, &row).or_else(|| lib.groups.first().map(|g| g.name.clone())).unwrap_or_else(|| "Tools".into());
            let name = (1..).map(|k| format!("New tool {k}")).find(|n| lib.find(n, "").is_none()).unwrap_or_default();
            let t = LibTool {
                id: lib.fresh_id(&name),
                name: name.clone(),
                geometry: Geometry::default(),
                cutting: vec![Cutting { material: material.clone(), machine: machine.clone(), ..Cutting::default() }],
                ..LibTool::default()
            };
            sel = Some(t.id.clone());
            match lib.groups.iter_mut().find(|g| g.name == group) {
                Some(g) => g.tools.push(t),
                None => lib.groups.push(Group { name: group, tools: vec![t] }),
            }
            note = format!("added {name}");
        }
        "tool-new-group" => {
            let name = (1..).map(|k| format!("New group {k}")).find(|n| !lib.groups.iter().any(|g| &g.name == n)).unwrap_or_default();
            lib.groups.push(Group { name: name.clone(), tools: Vec::new() });
            note = format!("added the group {name}; rename it by editing a tool's Group");
        }
        "tool-copy" => {
            let id = row.filter(|r| !r.starts_with("group:")).ok_or_else(|| bad("tool", "select a tool to copy"))?;
            let (g, t) = lib.tools().find(|(_, t)| t.id == id).map(|(g, t)| (g.name.clone(), t.clone())).ok_or_else(|| bad("tool", "no such tool"))?;
            let name = (1..).map(|k| if k == 1 { format!("{} copy", t.name) } else { format!("{} copy {k}", t.name) }).find(|n| lib.find(n, "").is_none()).unwrap_or_default();
            let copy = LibTool { id: lib.fresh_id(&name), name: name.clone(), numbers: Vec::new(), ..t };
            sel = Some(copy.id.clone());
            if let Some(gr) = lib.groups.iter_mut().find(|x| x.name == g) {
                gr.tools.push(copy);
            }
            note = format!("copied to {name}");
        }
        "tool-delete" => {
            let r = row.ok_or_else(|| bad("tool", "select a tool or group to delete"))?;
            if let Some(g) = r.strip_prefix("group:") {
                let n = lib.groups.iter().find(|x| x.name == g).map_or(0, |x| x.tools.len());
                if n > 0 {
                    return Err(bad("group", format!("{g} still has {n} tools; delete or move them first")));
                }
                lib.groups.retain(|x| x.name != g);
                note = format!("deleted the group {g}");
            } else {
                let t = take(&mut lib, &r).ok_or_else(|| bad("tool", "no such tool"))?;
                note = format!("deleted {}", t.name);
                sel = None;
            }
        }
        "tool-use" => {
            let id = row.filter(|r| !r.starts_with("group:")).ok_or_else(|| bad("tool", "select a tool"))?;
            let t = lib.tools().find(|(_, t)| t.id == id).map(|(_, t)| t.name.clone()).ok_or_else(|| bad("tool", "no such tool"))?;
            set_selected(&id)?;
            refresh(&lib, &st, Some(&id))?;
            return Ok(json!({ "note": format!("new toolpaths start with {t}") }));
        }
        _ => return Err(PluginError::Unsupported(format!("unknown action {entry}"))),
    }
    write(&lib)?;
    if let Some(s) = &sel {
        set_selected(s)?;
    }
    refresh(&lib, &st, sel.as_deref())?;
    Ok(json!({ "note": note }))
}
