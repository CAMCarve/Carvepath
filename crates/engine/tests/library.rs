use carvepath_engine::library::{self, Library};
use carvepath_engine::ops::{Tool, ToolKind};

#[test]
fn starter_library_is_valid_and_round_trips() {
    let lib = library::starter();
    lib.check().unwrap();
    assert!(lib.tools().count() >= 10);
    let again = Library::parse(&lib.to_text()).unwrap();
    assert_eq!(again, lib);
    assert_eq!(Library::parse("").unwrap(), Library::default());
    assert!(Library::parse(r#"{"version": 99}"#).is_err());
}

#[test]
fn tools_are_found_by_id_name_or_number() {
    let lib = library::starter();
    let t = lib.find("1/4 in end mill", "My router").unwrap();
    assert_eq!(lib.find(&t.id, "x").unwrap().name, t.name);
    let n = t.number_on("My router").unwrap();
    assert_eq!(lib.find(&format!("T{n}"), "My router").unwrap().id, t.id);
    assert!(lib.find("T999", "My router").is_none());
    // Cutting data follows the material, falling back to the first.
    let hard = t.tool_for("Hardwood", "My router");
    let soft = t.tool_for("softwood", "Other machine");
    assert!(hard.feed < soft.feed, "{} {}", hard.feed, soft.feed);
    assert_eq!(hard.number, Some(n));
    assert_eq!(hard.name(), "1/4 in end mill");
    // Chip load: feed / (rpm x flutes).
    let cl = hard.chip_load().unwrap();
    assert!((cl - hard.feed / (hard.rpm * 2.0)).abs() < 1e-12);
}

#[test]
fn exact_profiles() {
    let ball = Tool { kind: ToolKind::BallNose, diameter: 6.0, ..Tool::default() };
    assert!((ball.profile_height(3.0) - 3.0).abs() < 1e-9);
    let bull = Tool { kind: ToolKind::BullNose, diameter: 6.0, corner_radius: 1.0, ..Tool::default() };
    assert_eq!(bull.profile_height(1.9), 0.0);
    assert!((bull.profile_height(3.0) - 1.0).abs() < 1e-9);
    let v = Tool { kind: ToolKind::VBit, diameter: 12.0, angle_deg: 90.0, tip_diameter: 1.0, ..Tool::default() };
    assert_eq!(v.profile_height(0.4), 0.0);
    assert!((v.profile_height(2.5) - 2.0).abs() < 1e-9);
    // A V-bit is full width at (D - tip) / (2 tan(a/2)); the flute length can be shorter.
    assert!((v.max_cut_depth().unwrap() - 5.5).abs() < 1e-9);
    assert_eq!(Tool { flute_length: 4.0, ..v.clone() }.max_cut_depth(), Some(4.0));
    // Tapered ball nose: a ball to the tangent point, then the cone, continuous there.
    let t = Tool { kind: ToolKind::TaperedBallNose, diameter: 6.35, angle_deg: 7.2, tip_radius: 0.8, ..Tool::default() };
    let half = 3.6f64.to_radians();
    let r0 = 0.8 * half.cos();
    let (a, b) = (t.profile_height(r0 - 1e-7), t.profile_height(r0 + 1e-7));
    assert!((a - b).abs() < 1e-5, "{a} {b}");
    assert!((t.profile_height(0.3) - (0.8 - (0.64f64 - 0.09).sqrt())).abs() < 1e-9);
    let far = t.profile_height(2.0);
    assert!((far - (0.8 - 0.8 * half.sin() + (2.0 - r0) / half.tan())).abs() < 1e-9);
}

#[test]
fn a_tapered_ball_nose_leaves_less_in_a_narrow_valley_than_a_wide_ball() {
    use carvepath_engine::relief::Heightmap;
    // A V-shaped valley 1 mm wide at the top, 2 mm deep.
    let hm = Heightmap::from_fn(61, 61, -3.0, -3.0, 0.1, |x, _| (x.abs() * 4.0 - 2.0).min(0.0));
    let at_bottom = |t: &Tool| {
        let c = hm.compensate(t, 0.0);
        c.z[30 * 61 + 30]
    };
    let ball = Tool { kind: ToolKind::BallNose, diameter: 3.175, ..Tool::default() };
    let tapered = Tool { kind: ToolKind::TaperedBallNose, diameter: 3.175, angle_deg: 7.2, tip_radius: 0.2, ..Tool::default() };
    let (b, t) = (at_bottom(&ball), at_bottom(&tapered));
    assert!(t < b - 0.5, "tapered {t} should reach deeper than the ball {b}");
    assert!(t >= -2.0 - 1e-6, "{t}");
}

#[test]
fn cuts_deeper_than_the_tool_reaches_are_flagged() {
    use carvepath_engine::ops::{Move, Operation, Pass};
    let op = |tool: Tool, z: f64| Operation {
        name: "P".into(),
        tool,
        passes: vec![Pass { moves: vec![Move { to: [0.0, 0.0, z], rapid: false }] }],
        warnings: Vec::new(),
        dwell_s: 0.0,
    };
    let em = Tool { kind: ToolKind::EndMill, diameter: 6.0, flute_length: 10.0, ..Tool::default() };
    let notes = carvepath_engine::setup::check_tools(&[op(em.clone(), -12.0), op(em.clone(), -9.0), op(Tool { flute_length: 0.0, ..em }, -40.0)]);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("cuts 12.00 mm deep"), "{notes:?}");
}

#[test]
fn a_tool_shows_its_own_units() {
    use carvepath_engine::setup::JobUnits;
    let lib = carvepath_engine::library::starter();
    let quarter = lib.tools().find(|(_, t)| t.name == "1/4 in end mill").map(|(_, t)| t.clone()).unwrap();
    assert_eq!(quarter.units(), JobUnits::In);
    let six = lib.tools().find(|(_, t)| t.name == "6 mm end mill").map(|(_, t)| t.clone()).unwrap();
    assert_eq!(six.units(), JobUnits::Mm);
    let set = carvepath_engine::library::LibTool { units: Some(JobUnits::Mm), ..quarter };
    assert_eq!(set.units(), JobUnits::Mm);
}

#[test]
fn a_tapered_ball_nose_steps_over_a_fraction_of_its_tip() {
    use carvepath_engine::relief::{FinishParams, Heightmap, finishing};
    let tapered = Tool { kind: ToolKind::TaperedBallNose, diameter: 6.35, angle_deg: 7.2, tip_radius: 0.8, stepover: 0.1, ..Tool::default() };
    assert!((tapered.stepover_width() - 0.16).abs() < 1e-12);
    let ball = Tool { kind: ToolKind::BallNose, diameter: 6.35, stepover: 0.1, ..Tool::default() };
    assert!((ball.stepover_width() - 0.635).abs() < 1e-12);
    // Raster lines on a dished surface come 0.16 mm apart, not 0.635.
    let hm = Heightmap::from_fn(41, 41, -2.0, -2.0, 0.1, |x, y| -(4.0 - x * x - y * y).max(0.0) * 0.1);
    let op = finishing(&hm, &FinishParams { tool: tapered, ..FinishParams::default() }).unwrap();
    let mut ys: Vec<f64> = op.passes.iter().flat_map(|p| p.moves.iter().filter(|m| !m.rapid).map(|m| m.to[1])).collect();
    ys.sort_by(f64::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    let gaps: Vec<f64> = ys.windows(2).map(|w| w[1] - w[0]).collect();
    assert!(gaps.len() > 10, "{} lines", ys.len());
    assert!(gaps.iter().all(|g| *g <= 0.16 + 1e-6), "{gaps:?}");
}

#[test]
fn the_starter_set_has_its_own_speeds_per_tool_and_material() {
    let lib = library::starter();
    let row = |tool: &str, material: &str| lib.find(tool, "My router").unwrap().cutting_for(material, "My router");
    // Drills run at a spindle's lowest speed, not a router's 18,000 rpm.
    assert_eq!(row("3 mm drill", "Hardwood").rpm, 8000.0);
    assert_eq!(row("6 mm drill", "MDF").plunge_feed, 1220.0);
    for (_, t) in lib.tools().filter(|(_, t)| t.geometry.kind != ToolKind::Laser) {
        let soft = row(&t.name, "Softwood");
        let al = row(&t.name, "Aluminium");
        assert!(al.feed < soft.feed && al.pass_depth < soft.pass_depth, "{}: aluminium is cut gently", t.name);
        assert!(row(&t.name, "Acrylic").rpm <= soft.rpm, "{}", t.name);
    }
    // Speeds differ: the old formula ran everything at 18,000 rpm.
    let speeds: std::collections::BTreeSet<u64> = lib.tools().flat_map(|(_, t)| t.cutting.iter().map(|c| c.rpm as u64)).collect();
    assert!(speeds.len() >= 4, "{speeds:?}");
}

#[test]
fn an_export_for_another_material_takes_its_feeds_and_speed() {
    use carvepath_engine::library::{copy_in, copy_value, feeds_for_job};
    use carvepath_engine::setup::Setup;
    let lib = carvepath_engine::library::starter();
    let machine = lib.machines[0].clone();
    let lt = lib
        .tools()
        .map(|(_, t)| t)
        .find(|t| t.cutting.iter().any(|c| c.material == "MDF") && t.cutting.iter().any(|c| c.material == "Hardwood"))
        .unwrap();
    let made = lt.tool_for("MDF", &machine);
    assert_eq!(made.material.as_deref(), Some("MDF"));
    let hard = lt.cutting_for("Hardwood", &machine);
    let setup = |m: &str| Setup { material_name: Some(m.into()), library: Some("shop".into()), ..Setup::default() };

    // Another material: its feeds, plunge and speed; the shape stays.
    let mut t = made.clone();
    assert!(feeds_for_job(&mut t, &lib, &setup("hardwood")));
    assert_eq!((t.feed, t.plunge_feed, t.rpm), (hard.feed, hard.plunge_feed, hard.rpm));
    assert_eq!((t.pass_depth, t.diameter), (made.pass_depth, made.diameter));
    assert_eq!(t.material.as_deref(), Some("Hardwood"));

    // The same material: the toolpath's own values, edits and all.
    let mut edited = made.clone();
    edited.feed = 1234.0;
    assert!(!feeds_for_job(&mut edited, &lib, &setup("mdf")));
    assert_eq!(edited.feed, 1234.0);

    // A tool not from the database, or from before tools recorded their material, is left alone.
    let mut own = made.clone();
    own.material = None;
    assert!(!feeds_for_job(&mut own, &lib, &setup("Hardwood")));
    assert_eq!(own.feed, made.feed);

    // The design's copy of its database round-trips through its metadata.
    let meta = serde_json::json!({ carvepath_engine::library::DESIGN_KEY: copy_value("shop", &lib) });
    assert_eq!(copy_in(&meta, "shop").map(|l| l.to_text()), Some(lib.to_text()));
    assert!(copy_in(&meta, "other").is_none());
}
