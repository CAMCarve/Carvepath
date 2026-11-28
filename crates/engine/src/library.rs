//! The tool library: cutters with their exact geometry, organised in groups, with cutting data
//! (pass depth, stepover, speeds and feeds) per material and machine, and tool numbers per
//! machine. Kept as one JSON file shared by every design; a design keeps a copy of each tool its
//! toolpaths use, so it stays complete on its own.

use serde::{Deserialize, Serialize};

use crate::ops::{Tool, ToolKind};

/// The library file's name in its folder.
pub const FILE_NAME: &str = "carvepath-tools.json";
/// The format version written; older files are read and upgraded.
pub const VERSION: u32 = 1;

/// Pass depth, stepover, speeds and feeds for one material on one machine.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Cutting {
    pub material: String,
    pub machine: String,
    /// Deepest cut per pass, mm.
    pub pass_depth: f64,
    /// Stepover, a fraction of the diameter.
    pub stepover: f64,
    pub rpm: f64,
    /// Feed and plunge rates, mm/min.
    pub feed: f64,
    pub plunge_feed: f64,
}

impl Default for Cutting {
    fn default() -> Self {
        Cutting { material: String::new(), machine: String::new(), pass_depth: 1.5, stepover: 0.4, rpm: 18000.0, feed: 1000.0, plunge_feed: 300.0 }
    }
}

/// A tool number on one machine.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Number {
    pub machine: String,
    pub number: u32,
}

/// What a cutter is: its type and exact shape.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Geometry {
    pub kind: ToolKind,
    /// Cutting diameter, mm (V-bit: its widest; tapered ball nose: where the taper ends).
    pub diameter: f64,
    /// V-bit or tapered ball nose: included angle, degrees.
    pub angle_deg: f64,
    /// V-bit flat tip diameter, mm.
    pub tip_diameter: f64,
    /// Tapered ball nose tip radius, mm.
    pub tip_radius: f64,
    /// Bull nose corner radius, mm.
    pub corner_radius: f64,
    pub flutes: u32,
    /// Cutting length, mm (0: not known).
    pub flute_length: f64,
}

impl Default for Geometry {
    fn default() -> Self {
        Geometry { kind: ToolKind::EndMill, diameter: 6.35, angle_deg: 90.0, tip_diameter: 0.0, tip_radius: 0.0, corner_radius: 0.0, flutes: 2, flute_length: 0.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct LibTool {
    /// Stable id: toolpaths refer to it.
    pub id: String,
    pub name: String,
    pub notes: String,
    pub geometry: Geometry,
    pub cutting: Vec<Cutting>,
    pub numbers: Vec<Number>,
    /// The units its sizes and feeds are shown and typed in (the library keeps mm). Absent: worked
    /// out from its name, so a "1/4 in" tool is in inches.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub units: Option<crate::setup::JobUnits>,
}

impl Default for LibTool {
    fn default() -> Self {
        LibTool { id: String::new(), name: String::new(), notes: String::new(), geometry: Geometry::default(), cutting: Vec::new(), numbers: Vec::new(), units: None }
    }
}

impl LibTool {
    /// The units its sizes and feeds are shown in: its own, else inches when its name says so.
    pub fn units(&self) -> crate::setup::JobUnits {
        self.units.unwrap_or_else(|| {
            let n = format!(" {} ", self.name.to_lowercase());
            if n.contains(" in ") || n.contains('"') || n.contains("inch") {
                crate::setup::JobUnits::In
            } else {
                crate::setup::JobUnits::Mm
            }
        })
    }

    /// The cutting data for a material on a machine: that pair, else that material on any machine,
    /// else the first entry, else defaults.
    pub fn cutting_for(&self, material: &str, machine: &str) -> Cutting {
        let eq = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        self.cutting
            .iter()
            .find(|c| eq(&c.material, material) && eq(&c.machine, machine))
            .or_else(|| self.cutting.iter().find(|c| eq(&c.material, material)))
            .or_else(|| self.cutting.first())
            .cloned()
            .unwrap_or_default()
    }
    pub fn number_on(&self, machine: &str) -> Option<u32> {
        self.numbers.iter().find(|n| n.machine.eq_ignore_ascii_case(machine)).map(|n| n.number)
    }
    /// The engine's tool: this geometry with the cutting data for a material and machine.
    pub fn tool_for(&self, material: &str, machine: &str) -> Tool {
        let g = &self.geometry;
        let c = self.cutting_for(material, machine);
        Tool {
            kind: g.kind,
            diameter: g.diameter,
            angle_deg: g.angle_deg,
            tip_diameter: g.tip_diameter,
            tip_radius: g.tip_radius,
            corner_radius: g.corner_radius,
            flutes: g.flutes,
            flute_length: g.flute_length,
            feed: c.feed,
            plunge_feed: c.plunge_feed,
            rpm: c.rpm,
            pass_depth: c.pass_depth,
            stepover: c.stepover,
            number: self.number_on(machine),
            library_name: Some(self.name.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Group {
    pub name: String,
    pub tools: Vec<LibTool>,
}

impl Default for Group {
    fn default() -> Self {
        Group { name: String::new(), tools: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Library {
    pub version: u32,
    pub materials: Vec<String>,
    pub machines: Vec<String>,
    pub groups: Vec<Group>,
}

impl Default for Library {
    fn default() -> Self {
        Library { version: VERSION, materials: Vec::new(), machines: Vec::new(), groups: Vec::new() }
    }
}

impl Library {
    pub fn tools(&self) -> impl Iterator<Item = (&Group, &LibTool)> {
        self.groups.iter().flat_map(|g| g.tools.iter().map(move |t| (g, t)))
    }
    /// A tool by id, by name (any case), or by its number on `machine`.
    pub fn find(&self, key: &str, machine: &str) -> Option<&LibTool> {
        let key = key.trim();
        let by = |f: &dyn Fn(&LibTool) -> bool| self.tools().map(|(_, t)| t).find(|t| f(t));
        by(&|t| t.id == key)
            .or_else(|| by(&|t| t.name.eq_ignore_ascii_case(key)))
            .or_else(|| key.trim_start_matches(['T', 't', '#']).parse::<u32>().ok().and_then(|n| by(&|t| t.number_on(machine) == Some(n))))
    }
    pub fn find_mut(&mut self, id: &str) -> Option<&mut LibTool> {
        self.groups.iter_mut().flat_map(|g| g.tools.iter_mut()).find(|t| t.id == id)
    }
    /// An id not yet used, from a name: "6-35-mm-end-mill", then "-2", ...
    pub fn fresh_id(&self, name: &str) -> String {
        let base: String = name.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let base = base.split('-').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-");
        let base = if base.is_empty() { "tool".to_string() } else { base };
        let taken = |id: &str| self.tools().any(|(_, t)| t.id == id);
        if !taken(&base) {
            return base;
        }
        (2..).map(|k| format!("{base}-{k}")).find(|id| !taken(id)).unwrap_or(base)
    }
    /// Read a library file; an empty or missing file is an empty library.
    pub fn parse(text: &str) -> Result<Library, String> {
        if text.trim().is_empty() {
            return Ok(Library::default());
        }
        let mut lib: Library = serde_json::from_str(text).map_err(|e| format!("the tool library can't be read: {e}"))?;
        if lib.version > VERSION {
            return Err(format!("the tool library is format {}, newer than this Carvepath reads ({VERSION})", lib.version));
        }
        lib.version = VERSION;
        Ok(lib)
    }
    pub fn to_text(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
    pub fn check(&self) -> Result<(), String> {
        let mut ids = std::collections::BTreeSet::new();
        for (_, t) in self.tools() {
            if t.name.trim().is_empty() {
                return Err("every tool needs a name".into());
            }
            if !ids.insert(t.id.as_str()) {
                return Err(format!("two tools share the id '{}'", t.id));
            }
            let g = &t.geometry;
            if !(g.diameter > 0.0) {
                return Err(format!("{}: the diameter must be above 0", t.name));
            }
            if g.flutes == 0 {
                return Err(format!("{}: it needs at least one flute", t.name));
            }
            for c in &t.cutting {
                if !(c.feed > 0.0 && c.plunge_feed > 0.0 && c.rpm > 0.0 && c.pass_depth > 0.0) {
                    return Err(format!("{} ({}, {}): feeds, speed and pass depth must be above 0", t.name, c.material, c.machine));
                }
            }
        }
        Ok(())
    }
}

/// Starting values: a common set of router bits, with cutting data for a few materials on one
/// machine. They are conservative starting points; check them against the bit maker's figures.
pub fn starter() -> Library {
    const MACHINE: &str = "My router";
    // (material, chip load per tooth at 6.35 mm, pass depth as a fraction of the diameter)
    let materials: [(&str, f64, f64); 5] =
        [("Softwood", 0.08, 0.5), ("Hardwood", 0.06, 0.35), ("MDF", 0.09, 0.5), ("Acrylic", 0.05, 0.3), ("Aluminium", 0.025, 0.15)];
    let rpm = 18000.0;
    let cutting = |g: &Geometry, stepover: f64| -> Vec<Cutting> {
        materials
            .iter()
            .map(|(m, chip, depth)| {
                // Chip load scales with the diameter; tiny tools are held to a floor.
                let size = match g.kind {
                    ToolKind::VBit | ToolKind::TaperedBallNose => 6.35,
                    _ => g.diameter,
                };
                let chip = chip * (size / 6.35).clamp(0.4, 2.0);
                let feed = (rpm * g.flutes as f64 * chip / 10.0).round() * 10.0;
                let pd = match g.kind {
                    ToolKind::VBit | ToolKind::TaperedBallNose => (depth * 6.35).max(0.5),
                    _ => (depth * g.diameter).max(0.3),
                };
                Cutting {
                    material: m.to_string(),
                    machine: MACHINE.to_string(),
                    pass_depth: (pd * 100.0).round() / 100.0,
                    stepover,
                    rpm,
                    feed,
                    plunge_feed: (feed * 0.3 / 10.0).round() * 10.0,
                }
            })
            .collect()
    };
    let mut lib = Library { version: VERSION, materials: materials.iter().map(|m| m.0.to_string()).collect(), machines: vec![MACHINE.to_string()], groups: Vec::new() };
    let mut number = 0;
    let mut tool = |name: &str, g: Geometry, stepover: f64, notes: &str| {
        number += 1;
        LibTool {
            id: String::new(),
            name: name.to_string(),
            notes: notes.to_string(),
            cutting: cutting(&g, stepover),
            geometry: g,
            numbers: vec![Number { machine: MACHINE.to_string(), number }],
            units: None,
        }
    };
    let em = |d: f64, fl: f64| Geometry { kind: ToolKind::EndMill, diameter: d, flutes: 2, flute_length: fl, ..Geometry::default() };
    let groups = vec![
        ("End Mills", vec![
            tool("1/8 in end mill", em(3.175, 12.7), 0.4, "2-flute upcut"),
            tool("1/4 in end mill", em(6.35, 25.4), 0.4, "2-flute upcut"),
            tool("6 mm end mill", em(6.0, 22.0), 0.4, "2-flute upcut"),
        ]),
        ("Ball Nose", vec![
            tool("1/8 in ball nose", Geometry { kind: ToolKind::BallNose, diameter: 3.175, flutes: 2, flute_length: 12.7, ..Geometry::default() }, 0.1, ""),
            tool("1/4 in ball nose", Geometry { kind: ToolKind::BallNose, diameter: 6.35, flutes: 2, flute_length: 25.4, ..Geometry::default() }, 0.1, ""),
            tool("1/4 in bull nose r1", Geometry { kind: ToolKind::BullNose, diameter: 6.35, corner_radius: 1.0, flutes: 2, flute_length: 19.0, ..Geometry::default() }, 0.2, "corner radius 1 mm"),
        ]),
        ("Tapered Ball Nose", vec![tool(
            "1/16 in tapered ball nose",
            Geometry { kind: ToolKind::TaperedBallNose, diameter: 6.35, angle_deg: 7.2, tip_radius: 0.79375, flutes: 2, flute_length: 25.4, ..Geometry::default() },
            0.08,
            "1/32 in tip radius, 3.6 degrees per side, 1/4 in shank",
        )]),
        ("V-Bits", vec![
            tool("60 deg V-bit", Geometry { kind: ToolKind::VBit, diameter: 12.7, angle_deg: 60.0, flutes: 2, flute_length: 11.0, ..Geometry::default() }, 0.2, "1/2 in"),
            tool("90 deg V-bit", Geometry { kind: ToolKind::VBit, diameter: 12.7, angle_deg: 90.0, flutes: 2, flute_length: 6.35, ..Geometry::default() }, 0.2, "1/2 in"),
        ]),
        ("Engraving", vec![tool(
            "30 deg engraver 0.2 mm tip",
            Geometry { kind: ToolKind::VBit, diameter: 3.175, angle_deg: 30.0, tip_diameter: 0.2, flutes: 1, flute_length: 5.5, ..Geometry::default() },
            0.2,
            "",
        )]),
        ("Drills", vec![
            tool("3 mm drill", Geometry { kind: ToolKind::Drill, diameter: 3.0, angle_deg: 118.0, flutes: 2, flute_length: 30.0, ..Geometry::default() }, 0.4, ""),
            tool("6 mm drill", Geometry { kind: ToolKind::Drill, diameter: 6.0, angle_deg: 118.0, flutes: 2, flute_length: 50.0, ..Geometry::default() }, 0.4, ""),
        ]),
    ];
    for (name, tools) in groups {
        let mut g = Group { name: name.to_string(), tools: Vec::new() };
        for mut t in tools {
            t.id = lib.fresh_id(&t.name);
            g.tools.push(t);
            // Ids must be unique as tools are added.
            lib.groups.retain(|x| x.name != name);
            lib.groups.push(g.clone());
        }
    }
    lib
}
