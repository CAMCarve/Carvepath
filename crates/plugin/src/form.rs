//! Reading the forms: what a toolpath or setup form's values mean, as the engine's settings.
//! Nothing here calls SolidCraft, so it is unit-tested natively (`cargo test -p carvepath-plugin`).

use crate::bad;
use crate::craft::plugin::types::PluginError;
use crate::units_table;
use carvepath_engine::Params;
use carvepath_engine::image::{self as img, ImagePlace, ImageRelief, PhotoParams};
use carvepath_engine::job::{self, InlayPart, Kind};
use carvepath_engine::laser::{LaserParams, LaserSetup, PassOrder};
use carvepath_engine::ops::{self, Direction, PocketStyle, Side, TabShape, Tool, ToolKind};
use carvepath_engine::relief::{FinishParams, RasterDir, ReliefSource, RoughParams};
use carvepath_engine::setup::{self, JobUnits};
use serde_json::{Value, json};

// -------------------------------------------------------------- the entries ----

/// What a toolpath is made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// A sketch's closed profiles.
    Profiles,
    /// A sketch's curves, open ones and circles too.
    Curves,
    /// A body, or an image when the form names one.
    Model,
    /// An image.
    Image,
}

/// A toolpath entry: its form's name (the manifest's entry), the name kept for scripts (older
/// entry names that still work) and what it is made from.
#[derive(Debug, PartialEq, Eq)]
pub struct Toolpath {
    pub entry: &'static str,
    pub kind: &'static str,
    pub source: Source,
}

/// Every entry that makes a toolpath. Their forms work in the Job Setup's units.
pub const TOOLPATHS: &[Toolpath] = &[
    Toolpath { entry: "v-carve", kind: "carve", source: Source::Profiles },
    Toolpath { entry: "profile", kind: "profile", source: Source::Profiles },
    Toolpath { entry: "pocket", kind: "pocket", source: Source::Profiles },
    Toolpath { entry: "drilling", kind: "drill", source: Source::Curves },
    Toolpath { entry: "chamfer", kind: "chamfer", source: Source::Profiles },
    Toolpath { entry: "v-carve-inlay", kind: "inlay", source: Source::Profiles },
    Toolpath { entry: "quick-engrave", kind: "quick-engrave", source: Source::Curves },
    Toolpath { entry: "fluting", kind: "fluting", source: Source::Curves },
    Toolpath { entry: "prism", kind: "prism", source: Source::Profiles },
    Toolpath { entry: "thread-milling", kind: "thread-milling", source: Source::Curves },
    Toolpath { entry: "3d-roughing", kind: "3d-roughing", source: Source::Model },
    Toolpath { entry: "3d-finishing", kind: "3d-finishing", source: Source::Model },
    Toolpath { entry: "photo-v-carve", kind: "photo-v-carve", source: Source::Image },
    Toolpath { entry: "laser-profile", kind: "laser-profile", source: Source::Profiles },
];

/// The toolpath entry called `name` (its form's name or its older name), if it is one.
pub fn toolpath(name: &str) -> Option<&'static Toolpath> {
    TOOLPATHS.iter().find(|t| t.entry == name || t.kind == name)
}

/// The tool types a toolpath can cut with (the engine's `Kind::accepts`).
pub fn tools_for(entry: &str) -> Option<&'static [ToolKind]> {
    let t = toolpath(entry)?;
    // The form's defaults make a toolpath of the entry's kind; an image toolpath needs a name.
    let sample = json!({ "image": "sample.png" });
    toolpath_kind_from_form(t, &sample, 1.0).ok().map(|k| k.accepts())
}

/// The word a new toolpath of this entry is named with: "Profile" for "Profile 2".
pub fn label_for(entry: &str) -> Option<&'static str> {
    let t = toolpath(entry)?;
    let sample = json!({ "image": "sample.png" });
    toolpath_kind_from_form(t, &sample, 1.0).ok().map(|k| k.label())
}

/// The Name a toolpath form shows: a name that already belongs to a toolpath as it is (Edit
/// reopens the form with it), else the next free one for the entry, such as "Profile 2". So the
/// field always holds the name the toolpath and its G-code file will have.
pub fn shown_name(entry: &str, values: &Value, existing: &[&str]) -> Option<String> {
    match text(values, "name") {
        Some(n) if existing.contains(&n) => Some(n.to_string()),
        _ => {
            let base = label_for(entry)?;
            (1usize..).map(|i| format!("{base} {i}")).find(|n| !existing.contains(&n.as_str()))
        }
    }
}

// -------------------------------------------------------------- form values ----

pub fn num(p: &Value, key: &str, default: f64) -> Result<f64, PluginError> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_f64().filter(|x| x.is_finite()).ok_or_else(|| bad(key, "must be a number")),
    }
}

/// A length field in mm: a number in the form's units (`k` mm each), or text the person typed:
/// a decimal, a fraction or mixed number ("3/4", "1 1/2"), optionally with its unit ("19 mm",
/// "3/4 in", `3/4"`), which then wins over the form's units.
pub fn length_mm(p: &Value, key: &str, default_mm: f64, k: f64) -> Result<f64, PluginError> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default_mm),
        Some(Value::String(t)) if t.trim().is_empty() => Ok(default_mm),
        Some(Value::String(t)) => match crate::tooldb::parse_amount(t) {
            Some((v, Some(u))) => Ok(v * u.mm()),
            Some((v, None)) => Ok(v * k),
            None => Err(bad(key, format!("can't read \"{}\": type a number, a fraction such as 3/4, or add a unit (19 mm, 3/4 in)", t.trim()))),
        },
        Some(v) => v.as_f64().filter(|x| x.is_finite()).map(|x| x * k).ok_or_else(|| bad(key, "must be a number")),
    }
}

/// A length for a text field, in `units`, with the unit written: "18 mm", "3/4 in", "1 1/2 in"
/// (inches as a fraction when the value is a whole number of 64ths), else up to 4 decimals.
pub fn length_text(mm: f64, units: JobUnits) -> String {
    let v = mm / units.mm();
    let dec = |v: f64| {
        let s = format!("{:.4}", (v * 10000.0).round() / 10000.0);
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    match units {
        JobUnits::Mm => format!("{} mm", dec(v)),
        JobUnits::In => {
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

pub fn text<'a>(p: &'a Value, key: &str) -> Option<&'a str> {
    p.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

pub fn flag(p: &Value, key: &str, default: bool) -> bool {
    p.get(key).and_then(Value::as_bool).unwrap_or(default)
}

pub fn choice<T: serde::de::DeserializeOwned>(p: &Value, key: &str, default: &str, allowed: &str) -> Result<T, PluginError> {
    let v = text(p, key).unwrap_or(default).to_ascii_lowercase();
    serde_json::from_value(json!(v)).map_err(|_| bad(key, format!("must be one of {allowed}")))
}

fn one_of(p: &Value, key: &str, default: &str, allowed: &[&str]) -> Result<String, PluginError> {
    let v = text(p, key).unwrap_or(default).to_ascii_lowercase();
    if allowed.contains(&v.as_str()) { Ok(v) } else { Err(bad(key, format!("must be one of {}", allowed.join(", ")))) }
}

/// An enum's name as the forms spell it.
pub fn word<T: serde::Serialize>(v: T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
}

/// The form's tool type (`tool_type`), one of those its form offers; the first of them by default.
fn tool_type(p: &Value, entry: &str) -> Result<ToolKind, PluginError> {
    let offered = units_table::TOOL_TYPES.iter().find(|(e, _)| *e == entry).map_or(&[][..], |(_, k)| *k);
    let default = offered.first().copied().unwrap_or("end_mill");
    let name = text(p, "tool_type").unwrap_or(default).to_ascii_lowercase().replace(['-', ' '], "_");
    let wrong = || bad("tool_type", format!("must be one of {}", offered.join(", ")));
    if !offered.contains(&name.as_str()) {
        return Err(wrong());
    }
    serde_json::from_value(json!(name)).map_err(|_| wrong())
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

// ------------------------------------------------------------------- units ----

/// A toolpath form's lengths and feeds, typed in inches, in mm (as the rest of the plugin works).
pub fn to_mm(entry: &str, p: &mut Value) {
    if text(p, "units") == Some("in") {
        scale_lengths(entry, p, JobUnits::In.mm(), None);
    }
}

/// A kept toolpath form's lengths and feeds in `to` units, for reopening it in a job now in those
/// units. The form says which units it was filled in (`units`; without it, already `to`).
pub fn in_units(entry: &str, p: &mut Value, to: JobUnits) {
    let from: JobUnits = choice(p, "units", &word(to), "mm, in").unwrap_or(to);
    if from != to {
        // Shown to 4 decimals of an inch, or 3 of a mm, as the forms show them.
        let places = if to == JobUnits::In { 1e4 } else { 1e3 };
        scale_lengths(entry, p, from.mm() / to.mm(), Some(places));
    }
    if let Some(o) = p.as_object_mut() {
        o.insert("units".into(), json!(word(to)));
    }
}

/// Multiply the entry's length and feed fields (numbers only) by `k`, rounded to 1/`places`.
fn scale_lengths(entry: &str, p: &mut Value, k: f64, places: Option<f64>) {
    let Some(o) = p.as_object_mut() else { return };
    let entry = toolpath(entry).map_or(entry, |t| t.entry);
    for (_, field, _, _) in units_table::FIELDS.iter().filter(|f| f.0 == entry) {
        if let Some(v) = o.get(*field).and_then(Value::as_f64) {
            let v = v * k;
            o.insert((*field).into(), json!(places.map_or(v, |n| (v * n).round() / n)));
        }
    }
}

// --------------------------------------------------------------- toolpaths ----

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

/// The toolpath's settings from its form (values in mm). `detail`: the Job Setup's modeling
/// resolution, for 3D toolpaths.
pub fn toolpath_kind_from_form(t: &Toolpath, p: &Value, detail: f64) -> Result<Kind, PluginError> {
    let em = Tool::default();
    Ok(match t.kind {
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
            // Spaced: the spacing (0 there would mean no tabs, so it must be positive). By count:
            // the count, and no spacing. Forms from before the choice have only a count.
            let by_spacing = one_of(p, "tab_placement", "count", &["count", "spacing"])? == "spacing";
            let tab_spacing = if by_spacing { num(p, "tab_spacing", 150.0)? } else { 0.0 };
            if by_spacing && (tab_spacing.is_nan() || tab_spacing <= 0.0) {
                return Err(bad("tab_spacing", "must be more than 0"));
            }
            Kind::Profile(ops::ProfileParams {
                tool: tool_from(p, ToolKind::EndMill, &em)?,
                depth: num(p, "depth", d.depth)?,
                side: choice::<Side>(p, "side", "outside", "outside, inside, on")?,
                direction: choice::<Direction>(p, "direction", "climb", "climb, conventional")?,
                allowance: num(p, "allowance", d.allowance)?,
                ramp_angle_deg: num(p, "ramp_angle_deg", d.ramp_angle_deg)?,
                tabs: if by_spacing { 0 } else { num(p, "tabs", 0.0)?.max(0.0).round() as usize },
                tab_spacing,
                tab_shape: choice::<TabShape>(p, "tab_shape", "flat", "flat, ramped")?,
                // Forms from before the setting keep their tabs where they were; new ones have it on.
                tab_avoid_corners: flag(p, "tab_avoid_corners", false),
                tab_length: num(p, "tab_length", d.tab_length)?,
                tab_thickness: num(p, "tab_thickness", d.tab_thickness)?,
                final_pass: num(p, "final_pass", d.final_pass)?,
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
                final_pass: num(p, "final_pass", d.final_pass)?,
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
            Kind::QuickEngrave(ops::EngraveParams {
                tool: tool_from(p, tool_type(p, t.entry)?, &d.tool)?,
                depth: num(p, "depth", d.depth)?,
                fill: choice::<ops::Fill>(p, "fill", "none", "none, offset, raster")?,
                fill_stepover: num(p, "fill_stepover", d.fill_stepover)?,
                raster_angle_deg: num(p, "raster_angle_deg", d.raster_angle_deg)?,
                step: d.step,
            })
        }
        "fluting" => {
            let d = ops::FluteParams::default();
            Kind::Fluting(ops::FluteParams {
                tool: tool_from(p, tool_type(p, t.entry)?, &d.tool)?,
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
            Kind::Roughing3d(RoughParams {
                tool: tool_from(p, tool_type(p, t.entry)?, &d.tool)?,
                allowance: num(p, "allowance", d.allowance)?,
                ramp_angle_deg: num(p, "ramp_angle_deg", d.ramp_angle_deg)?,
                source: relief_source(p, detail)?,
                image: image_relief(p)?,
            })
        }
        "3d-finishing" => {
            let d = FinishParams::default();
            Kind::Finishing3d(FinishParams {
                tool: tool_from(p, tool_type(p, t.entry)?, &d.tool)?,
                direction: choice::<RasterDir>(p, "direction", "x", "x, y, xy")?,
                allowance: num(p, "allowance", d.allowance)?,
                tolerance: num(p, "tolerance", d.tolerance)?,
                source: relief_source(p, detail)?,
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
        "laser-profile" => {
            let d = LaserParams::default();
            let by_spacing = one_of(p, "bridge_placement", "count", &["count", "spacing"])? == "spacing";
            let bridge_spacing = if by_spacing { num(p, "bridge_spacing", 100.0)? } else { 0.0 };
            if by_spacing && (bridge_spacing.is_nan() || bridge_spacing <= 0.0) {
                return Err(bad("bridge_spacing", "must be more than 0"));
            }
            let passes = num(p, "passes", f64::from(d.tool.passes))?;
            if !(1.0..=100.0).contains(&passes) {
                return Err(bad("passes", "must be 1 to 100"));
            }
            let power = num(p, "power", d.tool.power_pct)?;
            if !(power > 0.0 && power <= 100.0) {
                return Err(bad("power", "must be above 0 and at most 100"));
            }
            Kind::LaserProfile(LaserParams {
                tool: Tool {
                    diameter: num(p, "tool_diameter", d.tool.diameter)?,
                    feed: num(p, "feed", d.tool.feed)?,
                    power_pct: power,
                    passes: passes.round() as u32,
                    air_assist: flag(p, "air_assist", true),
                    ..d.tool.clone()
                },
                side: choice::<Side>(p, "side", "outside", "outside, inside, on")?,
                allowance: num(p, "allowance", d.allowance)?,
                order: choice::<PassOrder>(p, "pass_order", "each_pass", "each_pass, each_shape")?,
                bridges: if by_spacing { 0 } else { num(p, "bridges", 0.0)?.max(0.0).round() as usize },
                bridge_spacing,
                bridge_length: num(p, "bridge_length", d.bridge_length)?,
                bridge_avoid_corners: flag(p, "bridge_avoid_corners", true),
                step: d.step,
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

fn relief_source(p: &Value, detail: f64) -> Result<ReliefSource, PluginError> {
    let d = ReliefSource::default();
    let s = ReliefSource {
        scale: num(p, "scale", d.scale)?,
        z_scale: num(p, "z_scale", d.z_scale)?,
        top_offset: num(p, "top_offset", d.top_offset)?,
        resolution: num(p, "resolution", d.resolution)?,
        // The Job Setup's modeling resolution (export applies the current one again).
        detail,
    };
    s.check().map_err(|e| bad("scale", e.0))?;
    Ok(s)
}

// ------------------------------------------------------------------- setup ----

pub fn job_setup_from_form(p: &Value, base: &setup::JobSetup) -> Result<setup::JobSetup, PluginError> {
    let units: JobUnits = choice(p, "units", &word(base.units), "mm, in")?;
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

/// Machine Setup › Laser: how laser programs are written.
pub fn laser_setup_from_form(p: &Value, base: &LaserSetup) -> Result<LaserSetup, PluginError> {
    let l = LaserSetup {
        s_max: num(p, "laser_s_max", base.s_max)?,
        dynamic_power: one_of(p, "laser_power_mode", if base.dynamic_power { "m4" } else { "m3" }, &["m4", "m3"])? == "m4",
        enable_steppers: flag(p, "laser_enable_steppers", base.enable_steppers),
        air_assist_codes: flag(p, "laser_air_assist", base.air_assist_codes),
        return_home: flag(p, "laser_return_home", base.return_home),
    };
    l.check().map_err(|e| bad("laser_s_max", e))?;
    Ok(l)
}

/// The Machine Setup form: heights, home and how the G-code is written. Lengths come in the
/// job's units (the form's hidden `units`).
pub fn machine_setup_from_form(p: &Value, job: &setup::JobSetup, base: &setup::MachineSetup) -> Result<setup::MachineSetup, PluginError> {
    let units: JobUnits = choice(p, "units", &word(job.units), "mm, in")?;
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
        dialect: choice(p, "post", &word(base.dialect), "grbl, mach, masso, linux_cnc, marlin")?,
        ..*base
    };
    m.check().map_err(|e| bad("machine", e))?;
    Ok(m)
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_name_field_always_shows_the_toolpath_s_name() {
        let existing = ["Profile 1", "Profile 2", "Pocket 1"];
        assert_eq!(shown_name("profile", &json!({}), &existing).as_deref(), Some("Profile 3"));
        assert_eq!(shown_name("pocket", &json!({ "name": "" }), &existing).as_deref(), Some("Pocket 2"));
        // Edit reopens a toolpath's form with its own name: kept, so Apply replaces it.
        assert_eq!(shown_name("profile", &json!({ "name": "Profile 1" }), &existing).as_deref(), Some("Profile 1"));
        // A name typed for a new toolpath is the user's: the shown default is the next free one.
        assert_eq!(shown_name("profile", &json!({ "name": "Outline" }), &existing).as_deref(), Some("Profile 3"));
        for t in TOOLPATHS {
            assert!(label_for(t.entry).is_some(), "{}", t.entry);
        }
    }
    use super::*;
    use JobUnits::{In, Mm};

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

    #[test]
    fn the_entry_table_matches_the_manifest() {
        // units_table.rs is made from the manifest's toolpath forms: the same entries, in its order.
        let forms: Vec<&str> = units_table::PROPS.iter().map(|(e, _)| *e).collect();
        let table: Vec<&str> = TOOLPATHS.iter().map(|t| t.entry).collect();
        assert_eq!(forms, table);
        for (e, _, _, _) in units_table::FIELDS {
            assert!(toolpath(e).is_some(), "{e}");
        }
        assert_eq!(toolpath("carve").map(|t| t.entry), Some("v-carve"), "older names still work");
        assert_eq!(toolpath("drilling").map(|t| t.kind), Some("drill"));
        assert!(toolpath("job-setup").is_none());
    }

    #[test]
    fn every_toolpath_form_makes_its_toolpath_from_its_defaults() {
        for t in TOOLPATHS {
            let p = if t.source == Source::Image { json!({ "image": "a.png" }) } else { json!({}) };
            assert!(toolpath_kind_from_form(t, &p, 1.0).is_ok(), "{}", t.entry);
            assert!(tools_for(t.entry).is_some_and(|k| !k.is_empty()), "{}", t.entry);
        }
        assert_eq!(tools_for("profile"), Some(&[ToolKind::EndMill, ToolKind::BullNose][..]));
        assert_eq!(tools_for("drilling"), Some(&[ToolKind::Drill, ToolKind::EndMill][..]));
        assert_eq!(tools_for("job-setup"), None);
    }

    #[test]
    fn the_laser_form_makes_a_laser_toolpath() {
        let t = toolpath("laser-profile").unwrap();
        let k = toolpath_kind_from_form(t, &json!({ "power": 60, "passes": 3, "feed": 450, "tool_diameter": 0.15, "side": "inside", "bridge_placement": "spacing", "bridge_spacing": 80, "air_assist": false }), 1.0).unwrap();
        let Kind::LaserProfile(p) = &k else { panic!("{k:?}") };
        assert_eq!(
            (p.tool.kind, p.tool.power_pct, p.tool.passes, p.tool.feed, p.tool.diameter, p.tool.air_assist),
            (ToolKind::Laser, 60.0, 3, 450.0, 0.15, false)
        );
        assert_eq!((p.side, p.bridges, p.bridge_spacing), (Side::Inside, 0, 80.0));
        assert_eq!(tools_for("laser-profile"), Some(&[ToolKind::Laser][..]));
        // Router toolpaths never take a laser.
        assert!(TOOLPATHS.iter().filter(|t| t.entry != "laser-profile").all(|t| !tools_for(t.entry).unwrap_or(&[]).contains(&ToolKind::Laser)));
        assert!(toolpath_kind_from_form(t, &json!({ "power": 120 }), 1.0).is_err());
        assert!(toolpath_kind_from_form(t, &json!({ "passes": 0 }), 1.0).is_err());
    }

    #[test]
    fn machine_setup_reads_the_laser_section() {
        let base = LaserSetup::default();
        let l = laser_setup_from_form(&json!({ "laser_s_max": 255, "laser_power_mode": "m3", "laser_enable_steppers": false }), &base).unwrap();
        assert_eq!((l.s_max, l.dynamic_power, l.enable_steppers, l.air_assist_codes), (255.0, false, false, false));
        assert_eq!(laser_setup_from_form(&json!({}), &base).unwrap(), base);
        assert!(laser_setup_from_form(&json!({ "laser_s_max": 0 }), &base).is_err());
    }

    #[test]
    fn tool_types_are_those_the_form_offers() {
        let fluting = toolpath("fluting").unwrap();
        let tool = |p: Value| toolpath_kind_from_form(fluting, &p, 1.0).map(|k| k.tool().kind);
        assert_eq!(tool(json!({})).unwrap(), ToolKind::BallNose, "the form's first type by default");
        assert_eq!(tool(json!({ "tool_type": "V-bit" })).unwrap(), ToolKind::VBit);
        assert!(tool(json!({ "tool_type": "drill" })).is_err(), "fluting offers no drill");
        let rough = toolpath("3d-roughing").unwrap();
        assert_eq!(toolpath_kind_from_form(rough, &json!({}), 1.0).unwrap().tool().kind, ToolKind::EndMill);
    }

    #[test]
    fn inch_forms_are_read_in_mm() {
        let mut p = json!({ "units": "in", "depth": 0.25, "feed": 60.0, "tabs": 4, "stepover": 0.4 });
        to_mm("profile", &mut p);
        assert!((p["depth"].as_f64().unwrap() - 6.35).abs() < 1e-9);
        assert!((p["feed"].as_f64().unwrap() - 1524.0).abs() < 1e-9, "feeds per minute too");
        assert_eq!(p["tabs"], 4, "counts stay");
        assert_eq!(p["stepover"], 0.4, "fractions of the tool stay");
        let mut mm = json!({ "units": "mm", "depth": 6.0 });
        to_mm("profile", &mut mm);
        assert_eq!(mm["depth"], 6.0);
    }

    #[test]
    fn a_kept_form_reopens_in_the_jobs_units_now() {
        // Made in inches; the job is in mm now: the same cut, written in mm.
        let mut p = json!({ "units": "in", "depth": 0.25, "feed": 60.0, "stepover": 0.4 });
        in_units("profile", &mut p, Mm);
        assert_eq!(p, json!({ "units": "mm", "depth": 6.35, "feed": 1524.0, "stepover": 0.4 }));
        // And back to inches.
        in_units("pocket", &mut p, In);
        assert_eq!(p["depth"], 0.25);
        assert_eq!(p["units"], "in");
        // Already in the job's units, or kept without units: unchanged.
        let mut q = json!({ "units": "mm", "depth": 6.0 });
        in_units("profile", &mut q, Mm);
        assert_eq!(q["depth"], 6.0);
        let mut r = json!({ "depth": 6.0 });
        in_units("drill", &mut r, In);
        assert_eq!(r, json!({ "units": "in", "depth": 6.0 }), "no units kept: taken as the job's");
    }

    #[test]
    fn machine_setup_reads_the_controller_and_refuses_m6_on_marlin() {
        let job = setup::JobSetup::default();
        let base = setup::MachineSetup::default();
        assert_eq!(machine_setup_from_form(&json!({}), &job, &base).unwrap().dialect, setup::Dialect::Grbl, "unset: the saved one");
        // Every controller the form offers is one the engine knows.
        let manifest: Value = serde_json::from_str(include_str!("../../../packaging/plugin/plugin.json")).unwrap();
        let entries = manifest["runtime"]["entries"].as_array().unwrap();
        let form = entries.iter().find(|c| c["name"] == "material-setup").unwrap();
        let offered: Vec<&str> =
            form["input_schema"]["properties"]["post"]["oneOf"].as_array().unwrap().iter().map(|o| o["const"].as_str().unwrap()).collect();
        assert_eq!(offered.len(), setup::Dialect::ALL.len());
        for (c, d) in offered.iter().zip(setup::Dialect::ALL) {
            assert_eq!(*c, word(d));
            let tool_change = if d.syntax().m6 { "m6" } else { "pause" };
            assert_eq!(machine_setup_from_form(&json!({ "post": c, "tool_change": tool_change }), &job, &base).unwrap().dialect, d);
        }
        assert!(machine_setup_from_form(&json!({ "post": "marlin", "tool_change": "m6" }), &job, &base).is_err());
    }
}
