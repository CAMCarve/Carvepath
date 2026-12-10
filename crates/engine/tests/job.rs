use carvepath_engine::job::*;
use carvepath_engine::ops::*;
use carvepath_engine::{Params, parse_sketch};

fn ob() -> carvepath_engine::Sketch {
    parse_sketch(include_str!("data/ob_sketch.json")).unwrap()
}

#[test]
fn job_round_trips_through_json_and_computes() {
    let mut job = Job::default();
    let p = Params { max_depth: 1.0, flat_tool_diameter: 1.0, ..Params::default() };
    job.upsert(ToolpathDef {
        name: "Letters".into(),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        curves: Vec::new(),
        drawn: None,
        form: None,
        kind: Kind::Vcarve { params: p, v_tool: v_tool_for(&p, 1000.0, 300.0, 18000.0), clear_tool: clear_tool_for(&p, 800.0, 200.0, 18000.0) },
    });
    let em = Tool { diameter: 3.0, pass_depth: 2.0, ..Tool::default() };
    job.upsert(ToolpathDef {
        name: job.fresh_name("Profile"),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        curves: Vec::new(),
        drawn: None,
        form: None,
        kind: Kind::Profile(ProfileParams { tool: em, depth: 4.0, ..ProfileParams::default() }),
    });
    job.upsert(ToolpathDef {
        name: "Inlay".into(),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        curves: Vec::new(),
        drawn: None,
        form: None,
        kind: Kind::Inlay {
            inlay: InlayParams { pocket_depth: 3.0, start_depth: 1.5, male_depth: 3.0, margin: 3.0 },
            params: p,
            v_tool: v_tool_for(&p, 1000.0, 300.0, 18000.0),
            clear_tool: None,
            part: InlayPart::Female,
        },
    });
    let json = serde_json::to_string(&job).unwrap();
    assert!(json.contains(r#""type":"profile""#) && json.contains(r#""type":"vcarve""#));
    let back: Job = serde_json::from_str(&json).unwrap();
    assert_eq!(back.toolpaths.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), vec!["Letters", "Profile 1", "Inlay"]);

    let sketch = ob();
    let mut ops = Vec::new();
    for t in &back.toolpaths {
        ops.extend(compute(t, &sketch).unwrap());
    }
    let names: Vec<&str> = ops.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, vec!["Letters (clearing)", "Letters", "Profile 1", "Inlay - pocket"]);
    assert_eq!(job_tools(&ops), vec!["1 mm end mill", "60deg V-bit", "3 mm end mill", "60deg V-bit"]);
}

#[test]
fn partial_settings_fill_from_defaults() {
    // What a plugin form sends: only some fields.
    let def: ToolpathDef = serde_json::from_str(r#"{"name":"P","sketch":"S","type":"pocket","depth":2.5,"tool":{"diameter":6}}"#).unwrap();
    match def.kind {
        Kind::Pocket(p) => {
            assert_eq!(p.depth, 2.5);
            assert_eq!(p.tool.diameter, 6.0);
            assert_eq!(p.tool.kind, ToolKind::EndMill);
            assert_eq!(p.style, PocketStyle::Offset);
        }
        _ => panic!(),
    }
}

#[test]
fn list_editing() {
    let mut job = Job::default();
    for n in ["A", "B", "C"] {
        job.upsert(ToolpathDef {
            name: n.into(),
            sketch: "S".into(),
            profiles: Vec::new(),
            curves: Vec::new(),
            drawn: None,
            form: None,
            kind: Kind::Drill(DrillParams::default()),
        });
    }
    assert!(job.move_to("C", 0));
    assert!(job.remove("B"));
    assert!(!job.remove("nope"));
    assert_eq!(job.toolpaths.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), vec!["C", "A"]);
    assert_eq!(job.fresh_name("A"), "A 1");
}

#[test]
fn deleting_a_drawing_deletes_its_toolpath() {
    let mut job = Job::default();
    // Drawn, drawn in an older design (no flag), and saved with Draw the toolpath off.
    for (n, drawn) in [("Drawn", Some(true)), ("Old", None), ("Undrawn", Some(false)), ("Kept", Some(true))] {
        job.upsert(ToolpathDef {
            name: n.into(),
            sketch: "S".into(),
            profiles: Vec::new(),
            curves: Vec::new(),
            drawn,
            form: None,
            kind: Kind::Drill(DrillParams::default()),
        });
    }
    let sketches = vec!["S".to_string(), "Kept toolpath".to_string()];
    assert_eq!(job.drop_undrawn(&sketches), vec!["Drawn", "Old"]);
    assert_eq!(job.toolpaths.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), vec!["Undrawn", "Kept"]);
    // The flag is kept in the design only when known.
    let v = serde_json::to_value(&job.toolpaths[0]).unwrap();
    assert_eq!(v["drawn"], serde_json::json!(false));
}

#[test]
fn to_machine_needs_an_xy_plane() {
    let sketch = ob();
    let def = ToolpathDef {
        name: "P".into(),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        curves: Vec::new(),
        drawn: None,
        form: None,
        kind: Kind::Chamfer(ChamferParams::default()),
    };
    let mut ops = compute(&def, &sketch).unwrap();
    let before = ops[0].passes[0].moves[0].to;
    to_machine(&mut ops, [100.0, 50.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]).unwrap();
    let after = ops[0].passes[0].moves[0].to;
    assert_eq!([after[0] - before[0], after[1] - before[1], after[2] - before[2]], [100.0, 50.0, 0.0]);
    assert!(to_machine(&mut ops, [0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).is_err());
}

#[test]
fn an_inlay_cutting_both_parts_puts_the_plug_beside_the_pocket() {
    let sketch = ob();
    let p = Params { bit_angle_deg: 60.0, flat_tool_diameter: 2.0, ..Params::default() };
    let inlay = InlayParams { pocket_depth: 3.0, start_depth: 1.5, male_depth: 3.0, margin: 3.0 };
    let def = |part| ToolpathDef {
        name: "Inlay".into(),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        curves: Vec::new(),
        drawn: None,
        form: None,
        kind: Kind::Inlay {
            inlay: inlay.clone(),
            params: p,
            v_tool: v_tool_for(&p, 1000.0, 300.0, 18000.0),
            clear_tool: clear_tool_for(&p, 800.0, 200.0, 18000.0),
            part,
        },
    };
    let xs = |ops: &[Operation], what: &str| -> (f64, f64) {
        let pts: Vec<f64> =
            ops.iter().filter(|o| o.name.contains(what)).flat_map(|o| o.passes.iter()).flat_map(|p| p.moves.iter()).map(|m| m.to[0]).collect();
        (pts.iter().copied().fold(f64::MAX, f64::min), pts.iter().copied().fold(f64::MIN, f64::max))
    };
    let both = compute(&def(InlayPart::Both), &sketch).unwrap();
    let alone = compute(&def(InlayPart::Male), &sketch).unwrap();
    let (_, pocket_right) = xs(&both, "pocket");
    let (plug_left, _) = xs(&both, "plug");
    let (alone_left, _) = xs(&alone, "plug");
    // Cut on its own the plug stays where it is drawn; with the pocket it moves clear of it.
    assert!(alone_left < pocket_right, "the plug alone overlaps the pocket's place");
    assert!(plug_left > pocket_right + INLAY_PLUG_GAP - 3.0, "plug from {plug_left}, pocket to {pocket_right}");
}

#[test]
fn a_v_bit_toolpath_takes_its_bit_s_diameter_from_the_library() {
    // V-carve, inlay, chamfer, prism and photo V-carve forms have no diameter field, so the
    // library's diameter is the bit's: a 12.7 mm 90 deg V-bit reaches 6.35 mm, not 1.59.
    let p = Params { bit_angle_deg: 90.0, ..Params::default() };
    let mut kind = Kind::Vcarve { params: p, v_tool: v_tool_for(&p, 1000.0, 300.0, 18000.0), clear_tool: None };
    let lib = Tool { kind: ToolKind::VBit, diameter: 12.7, angle_deg: 90.0, number: Some(9), ..Tool::default() };
    kind.use_library_tool(&lib).unwrap();
    let t = kind.tool();
    assert_eq!(t.diameter, 12.7);
    assert_eq!(t.number, Some(9));
    assert!((t.max_cut_depth().unwrap() - 6.35).abs() < 1e-9);
    // A form with its own diameter field keeps the form's.
    let mut profile = Kind::Profile(ProfileParams { tool: Tool { diameter: 3.0, ..Tool::default() }, ..ProfileParams::default() });
    profile.use_library_tool(&Tool { diameter: 6.35, number: Some(2), ..Tool::default() }).unwrap();
    assert_eq!(profile.tool().diameter, 3.0);
}

#[test]
fn inlay_plug_needs_a_clearing_tool_and_then_clears_its_background() {
    let sketch = ob();
    let p = Params { bit_angle_deg: 60.0, ..Params::default() };
    let inlay = InlayParams { pocket_depth: 3.0, start_depth: 1.5, male_depth: 3.0, margin: 3.0 };
    let def = |params: Params, clear: Option<Tool>| ToolpathDef {
        name: "Plug".into(),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        curves: Vec::new(),
        drawn: None,
        form: None,
        kind: Kind::Inlay {
            inlay: inlay.clone(),
            params,
            v_tool: v_tool_for(&params, 1000.0, 300.0, 18000.0),
            clear_tool: clear,
            part: InlayPart::Male,
        },
    };
    let e = compute(&def(p, None), &sketch).unwrap_err();
    assert!(e.0.contains("needs a flat end mill"), "{}", e.0);

    let pc = Params { flat_tool_diameter: 2.0, ..p };
    let ops = compute(&def(pc, clear_tool_for(&pc, 800.0, 200.0, 18000.0)), &sketch).unwrap();
    let clearing = ops.iter().find(|o| o.name.contains("clearing")).expect("a clearing operation");
    assert_eq!(clearing.tool.name(), "2 mm end mill");
    // The background floor (start depth + male depth) is cleared, and the
    // clearing never cuts into a letter: every clearing point lies outside the
    // mirrored letters by at least the wall offset plus the tool radius.
    let w = 3.0 * (30f64).to_radians().tan();
    let regions = carvepath_engine::sketch_regions(&sketch, 0.15).unwrap().0;
    let male = inlay_male_regions(&regions, 3.0);
    let letters: Vec<Vec<[f64; 2]>> = male[0].holes.clone();
    for pass in &clearing.passes {
        for m in &pass.moves {
            let q = m.to;
            assert!(q[2] >= -4.5 - 1e-9 && q[2] <= -1.5 + 1e-9, "clearing depth {q:?}");
            let d = distance_to_loops([q[0], q[1]], &letters);
            let inside_letter = letters.iter().any(|l| {
                let mut c = false;
                let n = l.len();
                let mut j = n - 1;
                for i in 0..n {
                    let (a, b) = (l[i], l[j]);
                    if (a[1] > q[1]) != (b[1] > q[1]) && q[0] < (b[0] - a[0]) * (q[1] - a[1]) / (b[1] - a[1]) + a[0] {
                        c = !c;
                    }
                    j = i;
                }
                c
            });
            // Counters of the letters are background too; skip points inside letter outlines' holes.
            if inside_letter {
                continue;
            }
            assert!(d >= w + 1.0 - 0.02, "clearing {d:.3} mm from a letter at {q:?}");
        }
    }
    assert!(clearing.deepest() > 4.49, "background cleared to start + male depth");
}

#[test]
fn picked_profiles_pocket_only_those() {
    let sketch = ob();
    let em = Tool { diameter: 1.0, pass_depth: 1.0, ..Tool::default() };
    let def = |profiles: Vec<usize>| ToolpathDef {
        name: "Pocket".into(),
        sketch: "Lettering".into(),
        profiles,
        curves: Vec::new(),
        drawn: None,
        form: None,
        kind: Kind::Pocket(PocketParams { tool: em.clone(), depth: 1.0, ..PocketParams::default() }),
    };
    let all: usize = compute(&def(Vec::new()), &sketch).unwrap().iter().map(|o| o.passes.len()).sum();
    let first = sketch.profiles[0].index;
    let one: usize = compute(&def(vec![first]), &sketch).unwrap().iter().map(|o| o.passes.len()).sum();
    assert!(one > 0 && one < all, "one {one} all {all}");
    let e = compute(&def(vec![999]), &sketch).unwrap_err();
    assert!(e.0.contains("no longer in sketch"), "{}", e.0);
}

/// A board outline drawn around two 25 mm squares, in one sketch.
fn squares_in_a_board() -> carvepath_engine::Sketch {
    let line =
        |id: &str, a: [f64; 2], b: [f64; 2]| format!(r#"{{"id":"{id}","type":"line","start_at":[{},{}],"end_at":[{},{}]}}"#, a[0], a[1], b[0], b[1]);
    let rect = |p: &str, x0: f64, y0: f64, x1: f64, y1: f64| {
        vec![
            line(&format!("{p}1"), [x0, y0], [x1, y0]),
            line(&format!("{p}2"), [x1, y0], [x1, y1]),
            line(&format!("{p}3"), [x1, y1], [x0, y1]),
            line(&format!("{p}4"), [x0, y1], [x0, y0]),
        ]
    };
    let mut curves = rect("b", 0.0, 0.0, 300.0, 250.0);
    curves.extend(rect("s", 25.0, 25.0, 50.0, 50.0));
    curves.extend(rect("t", 75.0, 25.0, 100.0, 50.0));
    let json = format!(
        r#"{{"name":"Sketch1","curves":[{}],"profiles":[
            {{"index":0,"curves":["b1","b2","b3","b4"],"holes":[["s1","s2","s3","s4"],["t1","t2","t3","t4"]]}},
            {{"index":1,"curves":["s1","s2","s3","s4"],"holes":[]}},
            {{"index":2,"curves":["t1","t2","t3","t4"],"holes":[]}}]}}"#,
        curves.join(",")
    );
    parse_sketch(&json).unwrap()
}

#[test]
fn an_outside_profile_of_a_picked_square_runs_outside_it() {
    let sketch = squares_in_a_board();
    let em = Tool { diameter: 6.35, pass_depth: 6.0, ..Tool::default() };
    let def = ToolpathDef {
        name: "Square".into(),
        sketch: "Sketch1".into(),
        profiles: vec![1],
        curves: Vec::new(),
        drawn: None,
        form: None,
        kind: Kind::Profile(ProfileParams { tool: em, depth: 6.0, side: Side::Outside, ..ProfileParams::default() }),
    };
    let ops = compute(&def, &sketch).unwrap();
    let cuts: Vec<[f64; 3]> =
        ops.iter().flat_map(|o| o.passes.iter()).flat_map(|p| p.moves.iter()).filter(|m| !m.rapid && m.to[2] < -0.01).map(|m| m.to).collect();
    assert!(!cuts.is_empty());
    for p in &cuts {
        // The cutter's centre is a radius outside the square, and nowhere near the board's edge
        // or the other square.
        let dx = (25.0 - p[0]).max(p[0] - 50.0).max(0.0);
        let dy = (25.0 - p[1]).max(p[1] - 50.0).max(0.0);
        assert!(dx.hypot(dy) > 3.1, "cut closer than the cutter's radius to the square at {p:?}");
        assert!(p[0] > 15.0 && p[0] < 60.0 && p[1] > 15.0 && p[1] < 60.0, "cut away from the picked square at {p:?}");
    }
}

#[test]
fn a_sketch_plane_maps_to_the_world_and_knows_its_side() {
    use carvepath_engine::job::Plane;
    let up =
        Plane::of_sketch(&serde_json::json!({ "world_plane": { "origin": [10.0, 20.0, 0.0], "x_dir": [1.0, 0.0, 0.0], "y_dir": [0.0, 1.0, 0.0] } }))
            .unwrap();
    assert_eq!(up.to_world([1.0, 2.0, -3.0]), [11.0, 22.0, -3.0]);
    assert!(!up.faces_down());
    // The underside: X flipped, the normal pointing down, so a depth goes up in the world.
    let down = Plane { origin: [0.0, 0.0, -18.0], x_dir: [-1.0, 0.0, 0.0], y_dir: [0.0, 1.0, 0.0] };
    assert!(down.faces_down());
    assert_eq!(down.to_world([5.0, 0.0, -2.0]), [-5.0, 0.0, -16.0]);
    assert_eq!(Plane::xy(4.0).to_world([0.0, 0.0, -1.0]), [0.0, 0.0, 3.0]);
    assert!(Plane::of_sketch(&serde_json::json!({ "world_plane": { "origin": [0.0, 0.0] } })).is_none());
}

#[test]
fn each_toolpath_keeps_its_time_until_it_goes() {
    use carvepath_engine::setup::{Setup, Side, estimate_ops};
    let em = Tool { diameter: 3.0, pass_depth: 2.0, ..Tool::default() };
    let def = |name: &str| ToolpathDef {
        name: name.into(),
        sketch: "Lettering".into(),
        profiles: Vec::new(),
        curves: Vec::new(),
        drawn: Some(true),
        form: None,
        kind: Kind::Profile(ProfileParams { tool: em.clone(), depth: 4.0, ..ProfileParams::default() }),
    };
    let ops = compute(&def("A"), &ob()).unwrap();
    // At least the cutting at the feed rate.
    let fast = estimate_ops(&ops, &Setup::default(), Side::One).seconds;
    let cut: f64 = ops
        .iter()
        .flat_map(|o| o.passes.iter())
        .flat_map(|p| p.moves.windows(2))
        .filter(|w| !w[1].rapid)
        .map(|w| {
            let d = [w[1].to[0] - w[0].to[0], w[1].to[1] - w[0].to[1], w[1].to[2] - w[0].to[2]];
            d[0].hypot(d[1]).hypot(d[2])
        })
        .sum::<f64>()
        / em.feed.max(1.0)
        * 60.0;
    assert!(fast > 1.0 && fast >= cut * 0.9, "{fast} {cut}");

    let mut job = Job::default();
    for n in ["A", "B", "C"] {
        job.upsert(def(n));
        job.seconds.insert(n.into(), fast);
    }
    let back: Job = serde_json::from_str(&serde_json::to_string(&job).unwrap()).unwrap();
    assert_eq!(back.time("B"), Some(fast));
    job.remove("A");
    assert_eq!(job.drop_undrawn(&["C toolpath".into()]), vec!["B".to_string()]);
    assert_eq!((job.time("A"), job.time("B"), job.time("C")), (None, None, Some(fast)));
    assert_eq!(job.seconds.len(), 1);
    // Designs saved before times were kept read as having none.
    let old: Job = serde_json::from_str(r#"{"version":1,"toolpaths":[]}"#).unwrap();
    assert!(old.seconds.is_empty());
}

#[test]
fn a_toolpath_is_out_of_date_when_its_sketch_body_or_setup_changes() {
    use carvepath_engine::job::{Job, sources_fingerprint};
    use carvepath_engine::setup::{JobSetup, Setup};
    use serde_json::{Value, json};
    use std::collections::HashMap;
    let sketch = |x: f64, solved: bool| {
        json!({
            "curves": [{"type": "line", "start_at": [0.0, 0.0], "end_at": [x, 0.0], "fixed": solved, "fully_constrained": solved}],
            "profiles": [{"index": 0, "curves": ["l1"]}], "world_plane": {"origin": [0.0, 0.0, 0.0]},
            "dof": if solved { 0 } else { 4 }, "status": "solved"
        })
    };
    let def = ToolpathDef {
        name: "Profile 1".into(),
        sketch: "Part".into(),
        profiles: Vec::new(),
        curves: Vec::new(),
        drawn: Some(true),
        form: None,
        kind: Kind::Profile(ProfileParams::default()),
    };
    let st = Setup::default();
    let print = |reply: Value, st: &Setup| {
        let mut calls = 0;
        let f = sources_fingerprint(&def, st, &mut HashMap::new(), |cmd, _| {
            calls += 1;
            assert_eq!(cmd, "sketch.inspect");
            Ok(reply.clone())
        })
        .unwrap();
        (f, calls)
    };
    let (made, calls) = print(sketch(100.0, false), &st);
    assert_eq!(calls, 1);
    let mut job = Job::default();
    job.toolpaths.push(def.clone());
    job.sources.insert(def.name.clone(), made.clone());
    assert_eq!(job.out_of_date("Profile 1", &made), Some(false));
    // Constraints and solver state don't count, nor noise far below a micron.
    assert_eq!(print(sketch(100.0 + 1e-9, true), &st).0, made);
    // Moving a line does, and so does the setup.
    assert_eq!(job.out_of_date("Profile 1", &print(sketch(101.0, false), &st).0), Some(true));
    let thick = Setup { job: Some(JobSetup { thickness: 12.0, ..JobSetup::default() }), ..Setup::default() };
    assert_eq!(job.out_of_date("Profile 1", &print(sketch(100.0, false), &thick).0), Some(true));
    // A sketch that is gone is a change; a read that failed for another reason is not known.
    let gone = sources_fingerprint(&def, &st, &mut HashMap::new(), |_, _| {
        Err(carvepath_engine::Error("invalid parameters for `sketch.inspect`: no sketch `Part`".into()))
    })
    .unwrap();
    assert_eq!(job.out_of_date("Profile 1", &gone), Some(true));
    assert!(sources_fingerprint(&def, &st, &mut HashMap::new(), |_, _| Err(carvepath_engine::Error("host call budget used up".into()))).is_err());
    // Each sketch is read once for all its toolpaths.
    let mut seen = HashMap::new();
    let mut calls = 0;
    for _ in 0..3 {
        sources_fingerprint(&def, &st, &mut seen, |_, _| {
            calls += 1;
            Ok(sketch(100.0, false))
        })
        .unwrap();
    }
    assert_eq!(calls, 1);
    // Made before fingerprints were kept: not known. Deleting a toolpath drops its fingerprint.
    assert_eq!(job.out_of_date("Profile 2", &made), None);
    job.remove("Profile 1");
    assert!(job.sources.is_empty());
}

#[test]
fn a_body_s_source_is_its_shape() {
    use carvepath_engine::job::body_source;
    use serde_json::json;
    let m = |v: f64| json!({"bodies": [{"name": "Body1", "volume_mm3": v, "area_mm2": 1700.0, "bbox": {"min": [0.0, 0.0, 0.0], "max": [30.0, 20.0, 5.0]}, "faces": 6, "mass_g": 3.87, "material": "Default"}]});
    assert_eq!(body_source(&m(3000.0), "Body1"), body_source(&m(3000.0), "Body1"));
    assert_ne!(body_source(&m(3000.0), "Body1"), body_source(&m(2990.0), "Body1"));
    assert_eq!(body_source(&m(3000.0), "Body2"), "missing");
}
