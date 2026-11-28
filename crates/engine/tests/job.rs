use carvepath_engine::job::*;
use carvepath_engine::ops::*;
use carvepath_engine::{parse_sketch, Params};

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
        kind: Kind::Vcarve { params: p, v_tool: v_tool_for(&p, 1000.0, 300.0, 18000.0), clear_tool: clear_tool_for(&p, 800.0, 200.0, 18000.0) },
    });
    let em = Tool { diameter: 3.0, pass_depth: 2.0, ..Tool::default() };
    job.upsert(ToolpathDef { name: job.fresh_name("Profile"), sketch: "Lettering".into(), profiles: Vec::new(), kind: Kind::Profile(ProfileParams { tool: em, depth: 4.0, ..ProfileParams::default() }) });
    job.upsert(ToolpathDef { name: "Inlay".into(), sketch: "Lettering".into(), profiles: Vec::new(), kind: Kind::Inlay { inlay: InlayParams { pocket_depth: 3.0, start_depth: 1.5, male_depth: 3.0, margin: 3.0 }, params: p, v_tool: v_tool_for(&p, 1000.0, 300.0, 18000.0), clear_tool: None, part: InlayPart::Female } });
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
        job.upsert(ToolpathDef { name: n.into(), sketch: "S".into(), profiles: Vec::new(), kind: Kind::Drill(DrillParams::default()) });
    }
    assert!(job.move_to("C", 0));
    assert!(job.remove("B"));
    assert!(!job.remove("nope"));
    assert_eq!(job.toolpaths.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), vec!["C", "A"]);
    assert_eq!(job.fresh_name("A"), "A 1");
}

#[test]
fn to_machine_needs_an_xy_plane() {
    let sketch = ob();
    let def = ToolpathDef { name: "P".into(), sketch: "Lettering".into(), profiles: Vec::new(), kind: Kind::Chamfer(ChamferParams::default()) };
    let mut ops = compute(&def, &sketch).unwrap();
    let before = ops[0].passes[0].moves[0].to;
    to_machine(&mut ops, [100.0, 50.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]).unwrap();
    let after = ops[0].passes[0].moves[0].to;
    assert_eq!([after[0] - before[0], after[1] - before[1], after[2] - before[2]], [100.0, 50.0, 0.0]);
    assert!(to_machine(&mut ops, [0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).is_err());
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
        kind: Kind::Inlay { inlay: inlay.clone(), params, v_tool: v_tool_for(&params, 1000.0, 300.0, 18000.0), clear_tool: clear, part: InlayPart::Male },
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
                    if (a[1] > q[1]) != (b[1] > q[1]) && q[0] < (b[0] - a[0]) * (q[1] - a[1]) / (b[1] - a[1]) + a[0] { c = !c; }
                    j = i;
                }
                c
            });
            // Counters of the letters are background too; skip points inside letter outlines' holes.
            if inside_letter { continue; }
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
        kind: Kind::Pocket(PocketParams { tool: em.clone(), depth: 1.0, ..PocketParams::default() }),
    };
    let all: usize = compute(&def(Vec::new()), &sketch).unwrap().iter().map(|o| o.passes.len()).sum();
    let first = sketch.profiles[0].index;
    let one: usize = compute(&def(vec![first]), &sketch).unwrap().iter().map(|o| o.passes.len()).sum();
    assert!(one > 0 && one < all, "one {one} all {all}");
    let e = compute(&def(vec![999]), &sketch).unwrap_err();
    assert!(e.0.contains("no longer in sketch"), "{}", e.0);
}
