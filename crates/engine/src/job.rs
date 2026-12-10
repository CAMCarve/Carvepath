//! The toolpath list a design carries: each entry names a toolpath, the
//! sketch it works on and its settings. Toolpaths are computed from the
//! sketch's current geometry whenever they are needed, so they follow edits.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::ops::{self, Operation, Tool, ToolKind};
use crate::{Error, Params, Sketch, err};

/// Where the list lives in the design's metadata.
pub const METADATA_KEY: &str = "org.carvepath.job";
/// Where the V-Carve plugin (before the Carvepath rename) kept the toolpath list.
pub const LEGACY_METADATA_KEY: &str = "org.vcarve-plugin.job";

/// The names of the design's sketches, from `document.inspect`.
pub fn sketch_names(doc: &serde_json::Value) -> Vec<String> {
    doc["sketches"].as_array().map(|a| a.iter().filter_map(|s| s["name"].as_str().map(String::from)).collect()).unwrap_or_default()
}

/// The design's toolpath list from its metadata object: the current key, else the legacy one.
pub fn stored(metadata: &serde_json::Value) -> Option<&serde_json::Value> {
    metadata.get(METADATA_KEY).or_else(|| metadata.get(LEGACY_METADATA_KEY))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum InlayPart {
    #[default]
    Both,
    Female,
    Male,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    Vcarve { params: Params, v_tool: Tool, clear_tool: Option<Tool> },
    Profile(ops::ProfileParams),
    Pocket(ops::PocketParams),
    Drill(ops::DrillParams),
    Chamfer(ops::ChamferParams),
    Inlay { inlay: ops::InlayParams, params: Params, v_tool: Tool, clear_tool: Option<Tool>, part: InlayPart },
    QuickEngrave(ops::EngraveParams),
    Fluting(ops::FluteParams),
    Prism(ops::PrismParams),
    ThreadMill(ops::ThreadParams),
    Roughing3d(crate::relief::RoughParams),
    Finishing3d(crate::relief::FinishParams),
    PhotoVcarve(crate::image::PhotoParams),
    LaserProfile(crate::laser::LaserParams),
}

impl Kind {
    /// The toolpath's main tool (V-carve and inlay: the V-bit).
    pub fn tool_mut(&mut self) -> &mut Tool {
        match self {
            Kind::Vcarve { v_tool, .. } | Kind::Inlay { v_tool, .. } => v_tool,
            Kind::Profile(p) => &mut p.tool,
            Kind::Pocket(p) => &mut p.tool,
            Kind::Drill(p) => &mut p.tool,
            Kind::Chamfer(p) => &mut p.tool,
            Kind::QuickEngrave(p) => &mut p.tool,
            Kind::Fluting(p) => &mut p.tool,
            Kind::Prism(p) => &mut p.tool,
            Kind::ThreadMill(p) => &mut p.tool,
            Kind::Roughing3d(p) => &mut p.tool,
            Kind::Finishing3d(p) => &mut p.tool,
            Kind::PhotoVcarve(p) => &mut p.tool,
            Kind::LaserProfile(p) => &mut p.tool,
        }
    }
    /// The toolpath's main tool (V-carve and inlay: the V-bit).
    pub fn tool(&self) -> &Tool {
        match self {
            Kind::Vcarve { v_tool, .. } | Kind::Inlay { v_tool, .. } => v_tool,
            Kind::Profile(p) => &p.tool,
            Kind::Pocket(p) => &p.tool,
            Kind::Drill(p) => &p.tool,
            Kind::Chamfer(p) => &p.tool,
            Kind::QuickEngrave(p) => &p.tool,
            Kind::Fluting(p) => &p.tool,
            Kind::Prism(p) => &p.tool,
            Kind::ThreadMill(p) => &p.tool,
            Kind::Roughing3d(p) => &p.tool,
            Kind::Finishing3d(p) => &p.tool,
            Kind::PhotoVcarve(p) => &p.tool,
            Kind::LaserProfile(p) => &p.tool,
        }
    }
    /// The depth the toolpath is set to cut, mm, for the kinds that have one setting for it
    /// (V-carve: its deepest). `None` for those whose depth follows the geometry or a model.
    pub fn depth(&self) -> Option<f64> {
        match self {
            Kind::Vcarve { params, .. } => Some(params.max_depth),
            Kind::Profile(p) => Some(p.depth),
            Kind::Pocket(p) => Some(p.depth),
            Kind::Drill(p) => Some(p.depth),
            Kind::QuickEngrave(p) => Some(p.depth),
            Kind::Fluting(p) => Some(p.depth),
            Kind::PhotoVcarve(p) => Some(p.max_depth),
            _ => None,
        }
    }
    /// The tool types this kind of toolpath can cut with.
    pub fn accepts(&self) -> &'static [ToolKind] {
        use ToolKind::*;
        match self {
            Kind::Vcarve { .. } | Kind::Inlay { .. } | Kind::Chamfer(_) | Kind::Prism(_) | Kind::PhotoVcarve(_) => &[VBit],
            Kind::Profile(_) | Kind::Pocket(_) => &[EndMill, BullNose],
            Kind::Drill(_) => &[Drill, EndMill],
            Kind::QuickEngrave(_) => &[VBit, EndMill],
            Kind::Fluting(_) => &[BallNose, VBit, EndMill],
            Kind::ThreadMill(_) => &[ThreadMill],
            Kind::Roughing3d(_) | Kind::Finishing3d(_) => &[EndMill, BallNose, BullNose, TaperedBallNose],
            Kind::LaserProfile(_) => &[Laser],
        }
    }
    /// Use a library tool for this toolpath: its exact shape, flutes, cutting length, tool number
    /// and name. Sizes, angles, speeds and feeds stay as the toolpath has them (the form starts
    /// from the library's, and an edit there is this toolpath's own).
    pub fn use_library_tool(&mut self, lib: &Tool) -> Result<(), Error> {
        if !self.accepts().contains(&lib.kind) {
            let names: Vec<String> = self.accepts().iter().map(|k| format!("{k:?}")).collect();
            return err(format!("{} is a {:?}; {} needs {}", lib.name(), lib.kind, self.label(), names.join(" or ")));
        }
        // V-bit toolpaths whose forms have no diameter field: the bit's diameter can only come
        // from the library (it sets how deep the bit reaches at full width).
        let no_diameter_field = matches!(self, Kind::Vcarve { .. } | Kind::Inlay { .. } | Kind::Chamfer(_) | Kind::Prism(_) | Kind::PhotoVcarve(_));
        let t = self.tool_mut();
        if no_diameter_field {
            t.diameter = lib.diameter;
        }
        if !matches!(t.kind, ToolKind::Drill | ToolKind::ThreadMill) || t.kind != lib.kind {
            t.kind = lib.kind;
        }
        t.flutes = lib.flutes;
        t.flute_length = lib.flute_length;
        t.corner_radius = lib.corner_radius;
        t.tip_radius = lib.tip_radius;
        if lib.kind == ToolKind::TaperedBallNose {
            t.angle_deg = lib.angle_deg;
        }
        t.number = lib.number;
        t.library_name = lib.library_name.clone();
        t.material = lib.material.clone();
        Ok(())
    }
}

impl Kind {
    pub fn label(&self) -> &'static str {
        match self {
            Kind::Vcarve { .. } => "V-carve",
            Kind::Profile(_) => "Profile",
            Kind::Pocket(_) => "Pocket",
            Kind::Drill(_) => "Drilling",
            Kind::Chamfer(_) => "Chamfer",
            Kind::Inlay { .. } => "V-carve inlay",
            Kind::QuickEngrave(_) => "Quick Engrave",
            Kind::Fluting(_) => "Fluting",
            Kind::Prism(_) => "Prism",
            Kind::ThreadMill(_) => "Thread Milling",
            Kind::Roughing3d(_) => "3D Roughing",
            Kind::Finishing3d(_) => "3D Finishing",
            Kind::PhotoVcarve(_) => "Photo V-carve",
            Kind::LaserProfile(_) => "Laser Profile",
        }
    }
}

impl Kind {
    /// For 3D toolpaths: how the model is placed, and the finest tool
    /// diameter the model must be sampled for.
    pub fn relief(&self) -> Option<(&crate::relief::ReliefSource, f64)> {
        match self {
            Kind::Roughing3d(p) if p.image.is_none() => Some((&p.source, p.tool.diameter)),
            Kind::Finishing3d(p) if p.image.is_none() => Some((&p.source, p.tool.diameter)),
            _ => None,
        }
    }
    /// For toolpaths made from an image: where it is placed.
    pub fn image(&self) -> Option<&crate::image::ImagePlace> {
        match self {
            Kind::Roughing3d(p) => p.image.as_ref().map(|i| &i.place),
            Kind::Finishing3d(p) => p.image.as_ref().map(|i| &i.place),
            Kind::PhotoVcarve(p) => Some(&p.place),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ToolpathDef {
    pub name: String,
    /// The sketch whose geometry it cuts (for 3D toolpaths: the body).
    pub sketch: String,
    /// The sketch's profiles picked to cut (`sketch.inspect` profile indices). Empty: every
    /// closed profile of the sketch, counters of letters left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<usize>,
    /// Sketch curves picked to cut, by id (open lines for Fluting and Quick Engrave).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub curves: Vec<String>,
    /// Whether a drawing ("<name> toolpath") was made for it: true, false (Draw the toolpath was
    /// off), or absent in designs saved before this was kept, which drew it by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawn: Option<bool>,
    /// The form it was made with ({entry, params}), to reopen it filled in for editing.
    /// Absent for toolpaths made before this was kept, and for ones made by scripts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<serde_json::Value>,
    #[serde(flatten)]
    pub kind: Kind,
}

impl ToolpathDef {
    /// The sketch as this toolpath sees it: only the picked profiles and curves (with each
    /// profile's holes), or the whole sketch when nothing was picked.
    pub fn picked(&self, sketch: &Sketch) -> Result<Sketch, Error> {
        if self.profiles.is_empty() && self.curves.is_empty() {
            return Ok(sketch.clone());
        }
        let gone = || {
            Error(format!("{}: a picked shape is no longer in sketch '{}' (it was edited): edit the toolpath and pick again", self.name, sketch.name))
        };
        let mut keep: std::collections::BTreeSet<String> = self.curves.iter().cloned().collect();
        let mut profiles = Vec::new();
        for i in &self.profiles {
            let p = sketch.profiles.iter().find(|p| p.index == *i).ok_or_else(gone)?;
            keep.extend(p.curves.iter().cloned());
            keep.extend(p.holes.iter().flatten().cloned());
            profiles.push(p.clone());
        }
        if self.curves.iter().any(|c| !sketch.curves.iter().any(|x| &x.id == c)) {
            return Err(gone());
        }
        let curves = sketch.curves.iter().filter(|c| keep.contains(&c.id)).cloned().collect();
        Ok(Sketch { name: sketch.name.clone(), curves, profiles })
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Job {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub toolpaths: Vec<ToolpathDef>,
    /// How long each toolpath takes, seconds, as a G-code file of its own: worked out when it was
    /// made, with the Machine Setup of then. By toolpath name.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub seconds: std::collections::BTreeMap<String, f64>,
    /// What each toolpath was made from, as `sources_fingerprint` gave it then: its sketch or
    /// body, and the Job and Machine Setup. By toolpath name. A toolpath whose fingerprint now
    /// differs is out of date: its drawing and time no longer match the design.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub sources: std::collections::BTreeMap<String, String>,
}

impl Job {
    /// Add or replace (by name, keeping its place in the list).
    pub fn upsert(&mut self, def: ToolpathDef) {
        match self.toolpaths.iter_mut().find(|t| t.name == def.name) {
            Some(t) => *t = def,
            None => self.toolpaths.push(def),
        }
    }
    /// Drop the toolpaths whose drawing was deleted from the design (deleting the drawing deletes
    /// the toolpath). `sketches`: the names of the design's sketches. Returns the names dropped.
    pub fn drop_undrawn(&mut self, sketches: &[String]) -> Vec<String> {
        let mut gone = Vec::new();
        self.toolpaths.retain(|t| {
            let keep = t.drawn == Some(false) || sketches.iter().any(|s| *s == format!("{} toolpath", t.name));
            if !keep {
                gone.push(t.name.clone());
            }
            keep
        });
        for n in &gone {
            self.seconds.remove(n);
            self.sources.remove(n);
        }
        gone
    }
    pub fn remove(&mut self, name: &str) -> bool {
        let n = self.toolpaths.len();
        self.toolpaths.retain(|t| t.name != name);
        self.seconds.remove(name);
        self.sources.remove(name);
        n != self.toolpaths.len()
    }
    /// How long a toolpath takes as a file of its own, seconds, if that was worked out.
    pub fn time(&self, name: &str) -> Option<f64> {
        self.toolpaths.iter().any(|t| t.name == name).then(|| self.seconds.get(name).copied()).flatten()
    }
    /// Whether a toolpath is out of date, given what its sources' fingerprint is now: None when
    /// it was made before fingerprints were kept.
    pub fn out_of_date(&self, name: &str, now: &str) -> Option<bool> {
        self.sources.get(name).map(|then| then != now)
    }
    /// Move a toolpath to a 0-based position in the list.
    pub fn move_to(&mut self, name: &str, position: usize) -> bool {
        match self.toolpaths.iter().position(|t| t.name == name) {
            Some(i) => {
                let t = self.toolpaths.remove(i);
                let pos = position.min(self.toolpaths.len());
                self.toolpaths.insert(pos, t);
                true
            }
            None => false,
        }
    }
    /// A name not yet used: "Profile 1", "Profile 2", ...
    pub fn fresh_name(&self, base: &str) -> String {
        let mut i = 1usize;
        loop {
            let n = format!("{base} {i}");
            if !self.toolpaths.iter().any(|t| t.name == n) {
                return n;
            }
            i += 1;
        }
    }
}

/// Compute one toolpath's operations from its sketch (sketch-plane mm).
pub fn compute(def: &ToolpathDef, sketch: &Sketch) -> Result<Vec<Operation>, Error> {
    // Only what was picked, for every kind of toolpath.
    let picked = def.picked(sketch)?;
    let sketch = &picked;
    let step = 0.15;
    let named = |mut ops: Vec<Operation>| {
        for o in &mut ops {
            o.name = if o.name.starts_with(def.kind.label()) || o.name == def.kind.label() {
                def.name.clone()
            } else {
                format!("{} - {}", def.name, o.name)
            };
        }
        ops
    };
    let regions = || -> Result<Vec<crate::Region>, Error> {
        let r = if def.profiles.is_empty() { crate::sketch_regions(sketch, step)?.0 } else { crate::picked_regions(sketch, &def.profiles, step)? };
        if r.is_empty() {
            return err(format!("{}: sketch '{}' has no closed profiles", def.name, sketch.name));
        }
        Ok(r)
    };
    match &def.kind {
        Kind::Vcarve { params, v_tool, clear_tool } => {
            let tp = crate::vcarve(sketch, params)?;
            let mut ops = ops::vcarve_operations(&tp, params, v_tool, clear_tool.as_ref(), &def.name);
            for o in &mut ops {
                o.name = o.name.replace(" - clearing", " (clearing)");
            }
            Ok(ops)
        }
        Kind::Profile(p) => Ok(named(vec![ops::profile(&regions()?, p)?])),
        Kind::LaserProfile(p) => Ok(named(vec![crate::laser::profile(&regions()?, p)?])),
        Kind::Pocket(p) => Ok(named(vec![ops::pocket(&regions()?, p)?])),
        Kind::Chamfer(p) => Ok(named(vec![ops::chamfer(&regions()?, p)?])),
        Kind::Drill(p) => {
            let circles = crate::sketch_circles(sketch);
            if circles.is_empty() {
                return err(format!("{}: sketch '{}' has no circles to drill", def.name, sketch.name));
            }
            Ok(named(vec![ops::drill(&circles, p)?]))
        }
        Kind::QuickEngrave(p) => {
            let paths = crate::sketch_paths(sketch, step)?;
            let regions = if p.fill != ops::Fill::None { crate::sketch_regions(sketch, step)?.0 } else { Vec::new() };
            Ok(named(vec![ops::quick_engrave(&paths, &regions, p)?]))
        }
        Kind::Fluting(p) => Ok(named(vec![ops::flute(&crate::sketch_paths(sketch, step)?, p)?])),
        Kind::Prism(p) => Ok(named(vec![ops::prism(&regions()?, p)?])),
        Kind::ThreadMill(p) => {
            let circles = crate::sketch_circles(sketch);
            if circles.is_empty() {
                return err(format!("{}: sketch '{}' has no circles to thread", def.name, sketch.name));
            }
            Ok(named(vec![ops::thread_mill(&circles, p)?]))
        }
        Kind::Roughing3d(_) | Kind::Finishing3d(_) | Kind::PhotoVcarve(_) => {
            err(format!("{}: a 3D toolpath is computed from its model, not a sketch", def.name))
        }
        Kind::Inlay { inlay, params, v_tool, clear_tool, part } => {
            // The plug's background must be cleared flat around it: uncut
            // background would stop the plug from seating in the pocket.
            if *part != InlayPart::Female && clear_tool.is_none() {
                return err(format!(
                    "{}: the plug (male) needs a flat end mill to clear its background (set flat_tool_diameter); \
                     without it the uncut background keeps the plug from seating",
                    def.name
                ));
            }
            let shapes = regions()?;
            let (female, mut male) = ops::inlay(&shapes, inlay, params, v_tool, clear_tool.as_ref())?;
            if *part == InlayPart::Both {
                // Cut in one place, the plug would cut away its own pocket: put it beside it.
                ops::shift_x(&mut male, ops::inlay_plug_shift(&shapes, inlay.margin));
            }
            let tag = |mut v: Vec<Operation>, what: &str| {
                for o in &mut v {
                    let clearing = o.name.contains("clearing");
                    o.name = format!("{} - {what}{}", def.name, if clearing { " (clearing)" } else { "" });
                }
                v
            };
            Ok(match part {
                InlayPart::Female => tag(female, "pocket"),
                InlayPart::Male => tag(male, "plug"),
                InlayPart::Both => {
                    let mut v = tag(female, "pocket");
                    v.extend(tag(male, "plug"));
                    v
                }
            })
        }
    }
}

/// Compute a 3D toolpath from its model's height map (machine coordinates).
pub fn compute_relief(def: &ToolpathDef, hm: &crate::relief::Heightmap) -> Result<Vec<Operation>, Error> {
    // The tool runs past the body's box, so its edge comes down beside the body and cuts the
    // body's sides to the floor. Its reach (radius and allowance) only touches the body's edge;
    // another radius gives roughing a band of floor wide enough to clear round it.
    let border = |tool: &crate::ops::Tool, allowance: f64| hm.with_border(tool.diameter + allowance.max(0.0) + 2.0 * hm.d);
    let mut op = match &def.kind {
        Kind::Roughing3d(p) => crate::relief::roughing(&border(&p.tool, p.allowance), p),
        Kind::Finishing3d(p) => crate::relief::finishing(&border(&p.tool, p.allowance), p),
        _ => return err(format!("{} is not a 3D toolpath", def.name)),
    }
    .map_err(|e| Error(format!("{}: {}", def.name, e.0)))?;
    op.name = def.name.clone();
    Ok(vec![op])
}

impl Job {
    /// The kept-image keys of the images the toolpaths use.
    pub fn image_keys(&self) -> Vec<String> {
        let mut v: Vec<String> = self.toolpaths.iter().filter_map(|t| t.kind.image()).map(|p| crate::image::image_key(&p.image)).collect();
        v.sort();
        v.dedup();
        v
    }
}

/// Compute a toolpath made from an image (machine coordinates).
pub fn compute_image(def: &ToolpathDef, g: &crate::image::Gray) -> Result<Vec<Operation>, Error> {
    let named = |r: Result<Operation, Error>| -> Result<Vec<Operation>, Error> {
        let mut op = r.map_err(|e| Error(format!("{}: {}", def.name, e.0)))?;
        op.name = def.name.clone();
        Ok(vec![op])
    };
    let map = |img: &crate::image::ImageRelief, src: &crate::relief::ReliefSource, d: f64| {
        img.heightmap_detail(g, src.resolution, src.detail, src.top_offset, d).map_err(|e| Error(format!("{}: {}", def.name, e.0)))
    };
    match &def.kind {
        Kind::Roughing3d(p) => match &p.image {
            Some(img) => named(crate::relief::roughing(&map(img, &p.source, p.tool.diameter)?, p)),
            None => err(format!("{} is not made from an image", def.name)),
        },
        Kind::Finishing3d(p) => match &p.image {
            Some(img) => named(crate::relief::finishing(&map(img, &p.source, p.tool.diameter)?, p)),
            None => err(format!("{} is not made from an image", def.name)),
        },
        Kind::PhotoVcarve(p) => named(crate::image::photo_vcarve(g, p)),
        _ => err(format!("{} is not made from an image", def.name)),
    }
}

/// The toolpath with the job's modeling resolution applied to its model sampling (3D only;
/// a toolpath with its own spacing keeps it).
pub fn with_detail(def: &ToolpathDef, detail: f64) -> ToolpathDef {
    let mut d = def.clone();
    match &mut d.kind {
        Kind::Roughing3d(p) => p.source.detail = detail,
        Kind::Finishing3d(p) => p.source.detail = detail,
        _ => {}
    }
    d
}

/// An image-made 3D toolpath placed by the Job Setup's model position (its image depth is
/// the model's thickness). Body toolpaths are placed by lowering their height map instead
/// (`setup::gap_for_map`), so a kept map needn't be read again.
pub fn with_model_gap(def: &ToolpathDef, setup: &crate::setup::Setup) -> ToolpathDef {
    let mut d = def.clone();
    match &mut d.kind {
        Kind::Roughing3d(p) if p.image.is_some() => {
            let depth = p.image.as_ref().map_or(0.0, |i| i.depth);
            p.source.top_offset += setup.model_gap_above(depth + p.source.top_offset).unwrap_or(0.0);
        }
        Kind::Finishing3d(p) if p.image.is_some() => {
            let depth = p.image.as_ref().map_or(0.0, |i| i.depth);
            p.source.top_offset += setup.model_gap_above(depth + p.source.top_offset).unwrap_or(0.0);
        }
        _ => {}
    }
    d
}

/// A sketch's plane in the world, as `sketch.inspect` gives it (`world_plane`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plane {
    pub origin: [f64; 3],
    pub x_dir: [f64; 3],
    pub y_dir: [f64; 3],
}

impl Plane {
    /// The world XY plane, Z0 at `z`.
    pub fn xy(z: f64) -> Plane {
        Plane { origin: [0.0, 0.0, z], x_dir: [1.0, 0.0, 0.0], y_dir: [0.0, 1.0, 0.0] }
    }
    /// From a `sketch.inspect` reply; None without a complete `world_plane`.
    pub fn of_sketch(inspected: &serde_json::Value) -> Option<Plane> {
        let v3 = |v: &serde_json::Value| -> Option<[f64; 3]> {
            let a = v.as_array()?;
            Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?])
        };
        let p = &inspected["world_plane"];
        Some(Plane { origin: v3(&p["origin"])?, x_dir: v3(&p["x_dir"])?, y_dir: v3(&p["y_dir"])? })
    }
    pub fn normal(&self) -> [f64; 3] {
        let (x, y) = (self.x_dir, self.y_dir);
        [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]]
    }
    /// A point in the plane's coordinates (Z along its normal) in the world's.
    pub fn to_world(&self, q: [f64; 3]) -> [f64; 3] {
        let n = self.normal();
        std::array::from_fn(|i| self.origin[i] + q[0] * self.x_dir[i] + q[1] * self.y_dir[i] + q[2] * n[i])
    }
    /// Whether the plane faces down (a sketch on the material's underside, cut from side 2).
    pub fn faces_down(&self) -> bool {
        self.normal()[2] < 0.0
    }
}

/// Map an operation from its sketch plane to machine XY. The sketch must lie
/// parallel to world XY; Z stays relative to the sketch plane (the stock top).
pub fn to_machine(ops: &mut [Operation], origin: [f64; 3], x_dir: [f64; 3], y_dir: [f64; 3]) -> Result<(), Error> {
    if x_dir[2].abs() > 1e-6 || y_dir[2].abs() > 1e-6 {
        return err("the sketch is not parallel to the XY plane");
    }
    for o in ops {
        for p in &mut o.passes {
            for m in &mut p.moves {
                let (x, y) = (m.to[0], m.to[1]);
                m.to[0] = origin[0] + x * x_dir[0] + y * y_dir[0];
                m.to[1] = origin[1] + x * x_dir[1] + y * y_dir[1];
            }
        }
    }
    Ok(())
}

/// A tool type as the forms spell it ("end_mill").
pub fn kind_word(k: ToolKind) -> &'static str {
    match k {
        ToolKind::EndMill => "end_mill",
        ToolKind::BallNose => "ball_nose",
        ToolKind::BullNose => "bull_nose",
        ToolKind::TaperedBallNose => "tapered_ball_nose",
        ToolKind::VBit => "v_bit",
        ToolKind::Drill => "drill",
        ToolKind::ThreadMill => "thread_mill",
        ToolKind::Laser => "laser",
    }
}

/// A V-bit tool from V-carve params (its angle).
pub fn v_tool_for(params: &Params, feed: f64, plunge: f64, rpm: f64) -> Tool {
    Tool { kind: ToolKind::VBit, angle_deg: params.bit_angle_deg, feed, plunge_feed: plunge, rpm, ..Tool::default() }
}

/// The flat clearing tool from V-carve params, if any.
pub fn clear_tool_for(params: &Params, feed: f64, plunge: f64, rpm: f64) -> Option<Tool> {
    (params.flat_tool_diameter > 0.0).then(|| Tool {
        kind: ToolKind::EndMill,
        diameter: params.flat_tool_diameter,
        feed,
        plunge_feed: plunge,
        rpm,
        stepover: params.stepover,
        pass_depth: if params.stepdown > 0.0 { params.stepdown } else { params.max_depth },
        ..Tool::default()
    })
}

/// Height maps already read, by body, placement and tool: toolpaths cutting the same body read
/// it once.
pub type Models = std::collections::HashMap<String, crate::relief::Heightmap>;

/// `def` with its Tool Database tool's feeds and speed for the job's material (see
/// [`crate::library::feeds_for_job`]), from the design's copy of its database.
pub fn with_job_feeds(def: &ToolpathDef, meta: &serde_json::Value, setup: &crate::setup::Setup) -> ToolpathDef {
    let mut def = def.clone();
    if let Some(lib) = crate::library::design_library(meta, setup) {
        crate::library::feeds_for_job(def.kind.tool_mut(), &lib, setup);
    }
    def
}

/// One toolpath's operations, rebuilt from the design as it is now, as the exporter writes them:
/// from its sketch (`sketch.inspect` through `run`), its body (read through `run`, or the map kept
/// in `meta`) or its image kept in `meta`. Sketch toolpaths are turned to the machine's axes.
/// Returns them with the side they cut (a sketch facing down cuts side 2). A Tool Database tool
/// cuts at the job material's feeds and speed (see [`with_job_feeds`]).
pub fn rebuild(
    def: &ToolpathDef,
    meta: &serde_json::Value,
    setup: &crate::setup::Setup,
    models: &mut Models,
    mut run: impl FnMut(&str, serde_json::Value) -> Result<serde_json::Value, Error>,
) -> Result<(Vec<Operation>, crate::setup::Side), Error> {
    use crate::setup::Side;
    let detail = setup.job.map_or(1.0, |j| j.resolution.detail());
    let def = &with_model_gap(&with_detail(&with_job_feeds(def, meta, setup), detail), setup);
    if let Some(place) = def.kind.image() {
        let key = crate::image::image_key(&place.image);
        let Some(g) = crate::image::kept_image(meta, &key) else {
            return err(format!("{}: the image '{}' isn't kept in the design; run the toolpath's command again to read it", def.name, place.image));
        };
        return Ok((compute_image(def, &g)?, Side::One));
    }
    if let Some((src, tool_d)) = def.kind.relief() {
        let key = format!("{}|{}|{}", def.sketch, serde_json::to_string(src).unwrap_or_default(), tool_d);
        let mut hm = match models.get(&key) {
            Some(hm) => hm.clone(),
            None => {
                let hm = crate::relief::read_body(src, &def.sketch, tool_d, meta, &mut run)
                    .map_err(|e| Error(format!("{} ({}): {}", def.name, def.sketch, e.0)))?
                    .map;
                models.insert(key, hm.clone());
                hm
            }
        };
        // The Job Setup's model position lowers the model in the material.
        let gap = crate::setup::gap_for_map(&hm, src.top_offset, setup);
        crate::setup::lower_model(&mut hm, gap);
        return Ok((compute_relief(def, &hm)?, Side::One));
    }
    let inspected = run("sketch.inspect", serde_json::json!({ "sketch": def.sketch }))?;
    let sketch = crate::parse_sketch(&inspected.to_string()).map_err(|e| Error(format!("{}: {e}", def.name)))?;
    let mut o = compute(def, &sketch)?;
    let Some(plane) = Plane::of_sketch(&inspected) else {
        return err(format!("{}: no world plane", def.sketch));
    };
    to_machine(&mut o, plane.origin, plane.x_dir, plane.y_dir).map_err(|e| Error(format!("{} ({}): {e}", def.name, def.sketch)))?;
    Ok((o, if plane.faces_down() { Side::Two } else { Side::One }))
}

/// FNV-1a of `text`, as 16 hex digits: stable across runs and builds, unlike std's hasher (and
/// text, since design metadata would round a u64 kept as a number).
pub fn fnv_hex(text: &str) -> String {
    let h = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{h:016x}")
}

/// A JSON value with its numbers rounded to 0.1 µm and the keys in `drop` left out, at any
/// depth: what a source's fingerprint is taken of, so solver noise and flags don't count.
fn settled(v: &serde_json::Value, drop: &[&str]) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::Number(n) => n.as_f64().map_or(Value::Null, |f| {
            let r = (f * 1e4).round() / 1e4;
            // -0 and 0 alike.
            serde_json::json!(if r == 0.0 { 0.0 } else { r })
        }),
        Value::Array(a) => Value::Array(a.iter().map(|x| settled(x, drop)).collect()),
        Value::Object(o) => {
            Value::Object(o.iter().filter(|(k, _)| !drop.contains(&k.as_str())).map(|(k, x)| (k.clone(), settled(x, drop))).collect())
        }
        other => other.clone(),
    }
}

/// The sketch's geometry as `sketch.inspect` gives it: its curves, profiles, 3D wires and world
/// plane. Constraints, solver state and flags are left out: they don't move the toolpath.
pub fn sketch_source(inspected: &serde_json::Value) -> String {
    let keep = ["curves", "profiles", "profiles_3d", "wires", "world_plane"];
    let picked: serde_json::Map<String, serde_json::Value> =
        keep.iter().map(|k| (k.to_string(), settled(&inspected[*k], &["fixed", "fully_constrained"]))).collect();
    serde_json::Value::Object(picked).to_string()
}

/// A body's shape as `inspect.measure` gives it: volume, area, box, centre of mass and faces.
/// "missing" when the reply has no body of that name.
pub fn body_source(measured: &serde_json::Value, body: &str) -> String {
    let found = measured["bodies"].as_array().and_then(|a| a.iter().find(|b| b["name"].as_str() == Some(body)));
    match found {
        Some(b) => {
            let keep = ["volume_mm3", "area_mm2", "bbox", "center_of_mass", "faces"];
            let picked: serde_json::Map<String, serde_json::Value> = keep.iter().map(|k| (k.to_string(), settled(&b[*k], &[]))).collect();
            serde_json::Value::Object(picked).to_string()
        }
        None => "missing".into(),
    }
}

/// What `def` is made from, as a fingerprint: its sketch's geometry, its body's shape (an
/// image is kept in the design, and changes only when the toolpath is made again), and the Job
/// and Machine Setup. A sketch or body that is gone counts as "missing"; any other failed read
/// is an error (the toolpath's state is then unknown, not changed). `seen` keeps each sketch's
/// and body's source for the toolpaths after, so each is read once.
pub fn sources_fingerprint(
    def: &ToolpathDef,
    setup: &crate::setup::Setup,
    seen: &mut HashMap<String, String>,
    mut run: impl FnMut(&str, serde_json::Value) -> Result<serde_json::Value, Error>,
) -> Result<String, Error> {
    let gone = |e: Error| if is_gone(&e.0) { Ok("missing".to_string()) } else { Err(e) };
    let source = if def.kind.image().is_some() {
        "image".to_string()
    } else {
        let body = def.kind.relief().is_some();
        let key = format!("{}|{}", if body { "body" } else { "sketch" }, def.sketch);
        match seen.get(&key) {
            Some(s) => s.clone(),
            None => {
                let s = if body {
                    run("inspect.measure", serde_json::json!({ "bodies": [def.sketch] })).map(|m| body_source(&m, &def.sketch)).or_else(gone)?
                } else {
                    run("sketch.inspect", serde_json::json!({ "sketch": def.sketch })).map(|s| sketch_source(&s)).or_else(gone)?
                };
                seen.insert(key, s.clone());
                s
            }
        }
    };
    let st = serde_json::json!({ "job": setup.job, "machine": setup.machine });
    Ok(fnv_hex(&format!("{source}|{st}")))
}

/// Whether a failed read says the sketch or body isn't in the design.
fn is_gone(reason: &str) -> bool {
    let r = reason.to_ascii_lowercase();
    ["no sketch", "no body", "unknown body", "unknown sketch", "not found"].iter().any(|k| r.contains(k))
}
