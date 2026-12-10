use carvepath_engine::*;

/// A V-carve's G-code as the plugins write it: clearing (tool 1, if any), then the V-bit
/// (tool 2). Straight moves only, so ramps can be measured line by line.
fn vcarve_gcode(tp: &Toolpath, p: &Params) -> String {
    let number = |mut t: ops::Tool, n| {
        t.number = Some(n);
        t
    };
    let v = number(job::v_tool_for(p, p.feed, p.plunge_feed, p.rpm), 2);
    let clear = job::clear_tool_for(p, p.feed, p.plunge_feed, p.rpm).map(|t| number(t, 1));
    let ops = ops::vcarve_operations(tp, p, &v, clear.as_ref(), "Ob");
    let post = setup::Post { arcs: false, ..setup::Post::plain(p.safe_z) };
    ops::job_gcode_post(&ops, "Ob", &post, None)
}

fn ob() -> Sketch {
    parse_sketch(include_str!("data/ob_sketch.json")).unwrap()
}

/// A 20 x 4 mm rectangle: its medial axis is known exactly.
fn rect_sketch() -> Sketch {
    parse_sketch(
        r#"{"name":"rect","curves":[
        {"id":"a","type":"line","start_at":[0,0],"end_at":[20,0]},
        {"id":"b","type":"line","start_at":[20,0],"end_at":[20,4]},
        {"id":"c","type":"line","start_at":[20,4],"end_at":[0,4]},
        {"id":"d","type":"line","start_at":[0,4],"end_at":[0,0]}],
        "profiles":[{"index":0,"curves":["a","b","c","d"],"holes":[]}]}"#,
    )
    .unwrap()
}

#[test]
fn rectangle_centreline_depth_is_exact() {
    // 90° bit: depth = distance to edge. Centre line y = 2 sits 2 mm from the long edges.
    let p = Params { bit_angle_deg: 90.0, max_depth: 10.0, ..Params::default() };
    let tp = vcarve(&rect_sketch(), &p).unwrap();
    let deepest = tp.stats.deepest_mm;
    assert!((deepest - 2.0).abs() < 0.02, "deepest {deepest}");
    // The centre line runs along y = 2 at depth 2 from x = 2 to x = 18
    // (simplification leaves it as one straight segment).
    let centre = tp.passes.iter().flat_map(|p| p.windows(2)).find(|w| (w[0][0] - w[1][0]).abs() > 10.0).expect("a long centre segment");
    for q in centre {
        assert!((q[1] - 2.0).abs() < 0.02, "off centre: {q:?}");
        assert!((q[2] + 2.0).abs() < 0.02, "wrong depth: {q:?}");
    }
    let (xa, xb) = (centre[0][0].min(centre[1][0]), centre[0][0].max(centre[1][0]));
    assert!((xa - 2.0).abs() < 0.05 && (xb - 18.0).abs() < 0.05, "centre spans {xa}..{xb}");
    // The four corner branches reach (nearly) to the corners, at ~zero depth.
    for c in [[0.0, 0.0], [20.0, 0.0], [20.0, 4.0], [0.0, 4.0]] {
        let near = tp
            .passes
            .iter()
            .flatten()
            .map(|q| (((q[0] - c[0]).powi(2) + (q[1] - c[1]).powi(2)).sqrt(), q[2]))
            .fold((f64::MAX, 0.0), |a, b| if b.0 < a.0 { b } else { a });
        assert!(near.0 < 0.3, "corner {c:?} not reached: {near:?}");
        assert!(near.1 > -0.3);
    }
}

#[test]
fn ob_lettering_carves_two_regions_and_skips_counters() {
    let tp = vcarve(&ob(), &Params::default()).unwrap();
    assert_eq!(tp.stats.regions, 2, "O and b");
    assert_eq!(tp.stats.skipped_counters, 2, "the holes of O and b");
    assert!(tp.stats.passes > 0);
}

#[test]
fn ob_groove_never_cuts_past_the_letter_edges() {
    // For every toolpath point the cone footprint (depth * tan(θ/2)) must not
    // exceed the distance to the nearest edge, i.e. the cut stays in the letter.
    let p = Params::default();
    let tp = vcarve(&ob(), &p).unwrap();
    let tan_half = (p.bit_angle_deg.to_radians() / 2.0).tan();
    let segs: Vec<([f64; 2], [f64; 2])> = tp.loops.iter().flat_map(|l| (0..l.len()).map(move |i| (l[i], l[(i + 1) % l.len()]))).collect();
    let seg_dist = |p: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let l2 = dx * dx + dy * dy;
        let t = if l2 == 0.0 { 0.0 } else { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) };
        ((p[0] - a[0] - t * dx).powi(2) + (p[1] - a[1] - t * dy).powi(2)).sqrt()
    };
    let mut worst = 0.0f64;
    for pass in &tp.passes {
        for q in pass {
            let edge = segs.iter().map(|(a, b)| seg_dist([q[0], q[1]], *a, *b)).fold(f64::MAX, f64::min);
            let footprint = -q[2] * tan_half;
            worst = worst.max(footprint - edge);
        }
    }
    // Allow simplification tolerance plus sampling error.
    assert!(worst < 0.03, "groove overshoots an edge by {worst:.4} mm");
}

#[test]
fn ob_depth_matches_stroke_width() {
    // The O's side stroke is 21.22 - 18.45 = 2.77 mm wide, so a 60° bit at its
    // centre goes (2.77/2)/tan(30°) = 2.40 mm deep. The deepest spot overall is
    // where the b's stem meets its bowl (about 3.1 mm across: ~2.7 mm deep).
    let tp = vcarve(&ob(), &Params::default()).unwrap();
    let d = tp.stats.deepest_mm;
    assert!(d > 2.4 && d < 3.0, "deepest {d}");
    let at_o_side =
        tp.passes.iter().flatten().filter(|q| q[0] > 19.0 && q[0] < 21.0 && (q[1] - 10.09).abs() < 0.3).map(|q| -q[2]).fold(0.0, f64::max);
    assert!((at_o_side - 2.40).abs() < 0.05, "depth at the O's right side {at_o_side}");
}

#[test]
fn max_depth_clamps() {
    let p = Params { max_depth: 1.0, ..Params::default() };
    let tp = vcarve(&ob(), &p).unwrap();
    assert!(tp.stats.deepest_mm <= 1.0 + 1e-9);
    assert!(tp.stats.clamped_points > 0);
}

#[test]
fn gcode_is_well_formed() {
    let p = Params::default();
    let tp = vcarve(&ob(), &p).unwrap();
    let g = vcarve_gcode(&tp, &p);
    assert!(g.contains("G21"));
    assert!(g.trim_end().ends_with("M30"));
    // Never below max depth, never a cutting move above the stock.
    for line in g.lines().filter(|l| !l.starts_with('(')) {
        if let Some(z) = line.split_whitespace().find_map(|w| w.strip_prefix('Z')) {
            let z: f64 = z.parse().unwrap();
            assert!(z >= -p.max_depth - 1e-6, "too deep: {line}");
        }
    }
}

// ------------------------------------------------------------ clearing ----

fn seg_d(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 == 0.0 { 0.0 } else { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) };
    ((p[0] - a[0] - t * dx).powi(2) + (p[1] - a[1] - t * dy).powi(2)).sqrt()
}

fn near_pass(p: [f64; 2], passes: &[Vec<[f64; 3]>]) -> f64 {
    passes.iter().flat_map(|ps| ps.windows(2)).map(|w| seg_d(p, [w[0][0], w[0][1]], [w[1][0], w[1][1]])).fold(f64::MAX, f64::min)
}

#[test]
fn no_flat_tool_means_no_clearing() {
    let p = Params { max_depth: 1.0, ..Params::default() };
    let tp = vcarve(&ob(), &p).unwrap();
    assert!(tp.clearing.is_empty());
    assert_eq!(tp.stats.clearing_passes, 0);
}

#[test]
fn rectangle_floor_is_pocketed_and_walls_traced() {
    // 20 x 4 rectangle, 90° bit capped at 1 mm: the floor is x 1..19, y 1..3.
    // A 1 mm end mill (r 0.5) pockets it: first loop inset 1.5 (y 1.5..2.5),
    // then 1.9 (y 1.9..2.1), then nothing.
    let p = Params { bit_angle_deg: 90.0, max_depth: 1.0, flat_tool_diameter: 1.0, stepover: 0.4, ..Params::default() };
    let tp = vcarve(&rect_sketch(), &p).unwrap();
    assert_eq!(tp.stats.clearing_passes, 2, "{:?}", tp.stats);
    for pass in &tp.clearing {
        for q in pass {
            assert!((q[2] + 1.0).abs() < 1e-9, "clearing at depth 1");
            assert!(q[0] >= 1.5 - 1e-6 && q[0] <= 18.5 + 1e-6 && q[1] >= 1.5 - 1e-6 && q[1] <= 2.5 + 1e-6, "end mill too close to a wall: {q:?}");
        }
    }
    // The V-bit traces the floor's edge (the rectangle x 1..19, y 1..3) at depth 1.
    let edge_pts: Vec<_> = tp.passes.iter().flatten().filter(|q| (q[2] + 1.0).abs() < 1e-6).collect();
    assert!(edge_pts.iter().any(|q| (q[0] - 1.0).abs() < 1e-3 && (q[1] - 1.0).abs() < 1e-3), "floor corner traced");
    assert!(edge_pts.iter().any(|q| (q[0] - 19.0).abs() < 1e-3 && (q[1] - 3.0).abs() < 1e-3), "floor corner traced");
    // No V-bit centreline left in the middle of the pocketed floor.
    assert!(!tp.passes.iter().flatten().any(|q| q[0] > 3.0 && q[0] < 17.0 && (q[1] - 2.0).abs() < 0.3), "centreline should be trimmed");
    // Every floor point is cleared by the end mill, except small cusps in the
    // floor's corners (within r·√2 of a corner) that the V-bit's edge pass touches.
    let r = 0.5;
    let corners = [[1.0, 1.0], [19.0, 1.0], [19.0, 3.0], [1.0, 3.0]];
    let mut x = 1.0;
    while x <= 19.0 {
        let mut y = 1.0;
        while y <= 3.0 {
            let covered = near_pass([x, y], &tp.clearing) <= r + 1e-6;
            let cusp = corners.iter().any(|c| ((x - c[0]).powi(2) + (y - c[1]).powi(2)).sqrt() <= r * 2f64.sqrt() + 1e-6);
            assert!(covered || cusp, "floor point ({x:.2}, {y:.2}) left uncut");
            y += 0.1;
        }
        x += 0.1;
    }
}

#[test]
fn ob_clearing_stays_off_the_walls() {
    // 60° bit capped at 1 mm: walls meet the floor w = tan(30°) = 0.577 mm in from
    // the outline; a 1 mm end mill's centre must stay at least w + r from it.
    let p = Params { max_depth: 1.0, flat_tool_diameter: 1.0, ..Params::default() };
    let tp = vcarve(&ob(), &p).unwrap();
    assert!(tp.stats.clearing_passes > 0, "the O and b strokes are wide enough to pocket");
    let w = (30f64).to_radians().tan();
    let segs: Vec<([f64; 2], [f64; 2])> = tp.loops.iter().flat_map(|l| (0..l.len()).map(move |i| (l[i], l[(i + 1) % l.len()]))).collect();
    let mut closest = f64::MAX;
    for q in tp.clearing.iter().flatten() {
        let d = segs.iter().map(|(a, b)| seg_d([q[0], q[1]], *a, *b)).fold(f64::MAX, f64::min);
        closest = closest.min(d);
    }
    assert!(closest >= w + 0.5 - 0.01, "end mill centre {closest:.4} mm from an edge (needs ≥ {:.4})", w + 0.5);
    // The V-bit still never cuts past an edge.
    let tan_half = w;
    for q in tp.passes.iter().flatten() {
        let d = segs.iter().map(|(a, b)| seg_d([q[0], q[1]], *a, *b)).fold(f64::MAX, f64::min);
        assert!(-q[2] * tan_half <= d + 0.03, "V-bit overshoots at {q:?}");
    }
}

#[test]
fn stepdown_makes_layers() {
    let p = Params { max_depth: 1.0, flat_tool_diameter: 1.0, stepdown: 0.4, ..Params::default() };
    let tp = vcarve(&ob(), &p).unwrap();
    let mut depths: Vec<i64> = tp.clearing.iter().map(|ps| (ps[0][2] * 1000.0).round() as i64).collect();
    depths.sort();
    depths.dedup();
    assert_eq!(depths, vec![-1000, -667, -333], "three layers of 1/3 mm");
}

#[test]
fn two_tool_gcode_orders_clearing_first_with_a_pause() {
    let p = Params { max_depth: 1.0, flat_tool_diameter: 1.0, ..Params::default() };
    let tp = vcarve(&ob(), &p).unwrap();
    let g = vcarve_gcode(&tp, &p);
    let (c, m0, v) = (g.find("tool 1:").unwrap(), g.rfind("\nM0").unwrap(), g.find("tool 2:").unwrap());
    assert!(c < m0 && m0 < v, "{g}");
}

#[test]
fn narrow_floor_gets_vbit_floor_passes_with_low_ridges() {
    // 20 x 4 rectangle, 90° bit capped at 1 mm: floor y 1..3 (2 mm wide).
    // A 3 mm end mill (r 1.5) can't fit (needs inset 2.5 > half-width 2), so
    // the V-bit covers the floor. With floor_ridge 0.1 the passes are ≤ 0.2 mm
    // apart: every floor point is within 0.1 mm of a tip pass at depth 1,
    // so ridges stay ≤ 0.1 mm (tan 45° = 1).
    let p = Params { bit_angle_deg: 90.0, max_depth: 1.0, flat_tool_diameter: 3.0, floor_ridge: 0.1, ..Params::default() };
    let tp = vcarve(&rect_sketch(), &p).unwrap();
    assert!(tp.clearing.is_empty(), "end mill does not fit");
    let floor_passes: Vec<Vec<[f64; 3]>> = tp
        .passes
        .iter()
        .map(|ps| ps.iter().copied().filter(|q| (q[2] + 1.0).abs() < 1e-6).collect::<Vec<_>>())
        .filter(|ps: &Vec<[f64; 3]>| ps.len() >= 2)
        .collect();
    let mut worst = 0.0f64;
    let mut x = 1.2; // keep clear of the floor's corners (diagonal branches)
    while x <= 18.8 {
        let mut y = 1.0;
        while y <= 3.0 {
            worst = worst.max(near_pass([x, y], &floor_passes));
            y += 0.05;
        }
        x += 0.1;
    }
    assert!(worst <= 0.1 + 0.02, "floor point {worst:.3} mm from the nearest tip pass");
}

#[test]
fn floor_passes_skip_what_the_end_mill_cleared() {
    // With a 1 mm end mill that fits, the extra V-bit floor passes add nothing
    // inside the pocketed area of the rectangle.
    let p = Params { bit_angle_deg: 90.0, max_depth: 1.0, flat_tool_diameter: 1.0, ..Params::default() };
    let tp = vcarve(&rect_sketch(), &p).unwrap();
    for q in tp.passes.iter().flatten() {
        let inner = q[0] > 1.6 && q[0] < 18.4 && q[1] > 1.6 && q[1] < 2.4;
        assert!(!inner, "V-bit pass inside the pocketed floor at {q:?}");
    }
}

// ---------------------------------------------------------------- ramps ----

fn parse_moves(g: &str, section_start: &str, section_end: &str) -> Vec<(bool, [f64; 3])> {
    // (is_feed, position) for every move in a section, tracking modal G0/G1.
    let body = &g[g.find(section_start).unwrap()..];
    let body = match body.find(section_end) {
        Some(e) => &body[..e],
        None => body,
    };
    let (mut pos, mut feed) = ([0.0, 0.0, 0.0], false);
    let mut out = Vec::new();
    for line in body.lines() {
        if line.starts_with('(') || line.trim().is_empty() {
            continue;
        }
        let mut moved = false;
        for w in line.split_whitespace() {
            let (k, v) = w.split_at(1);
            match k {
                "G" if v == "0" => feed = false,
                "G" if v == "1" => feed = true,
                "X" => {
                    pos[0] = v.parse().unwrap();
                    moved = true;
                }
                "Y" => {
                    pos[1] = v.parse().unwrap();
                    moved = true;
                }
                "Z" => {
                    pos[2] = v.parse().unwrap();
                    moved = true;
                }
                _ => {}
            }
        }
        if moved {
            out.push((feed, pos));
        }
    }
    out
}

#[test]
fn end_mill_ramps_in_and_cuts_every_loop_fully_at_depth() {
    let p = Params { max_depth: 1.0, flat_tool_diameter: 1.0, stepdown: 0.5, ramp_angle_deg: 3.0, ..Params::default() };
    let tp = vcarve(&ob(), &p).unwrap();
    let g = vcarve_gcode(&tp, &p);
    let moves = parse_moves(&g, "tool 1:", "tool 2:");
    let slope = 3f64.to_radians().tan();
    // No feed move goes down faster than the ramp, except straight feeds down to
    // the depth the layer above already cleared (at most one layer: 0.5 mm, and
    // the first layer starts at the stock top).
    let mut prev = moves[0].1;
    for &(feed, q) in &moves[1..] {
        let horiz = (q[0] - prev[0]).hypot(q[1] - prev[1]);
        let drop = prev[2] - q[2];
        if feed && drop > 1e-6 {
            if horiz < 1e-6 {
                assert!(q[2] >= -0.5 - 1e-6, "straight plunge below the cleared layer to Z{}", q[2]);
            } else {
                assert!(drop <= horiz * slope + 1e-4, "ramp too steep: {prev:?} -> {q:?}");
            }
        }
        prev = q;
    }
    // Each loop is cut over its full length at its final depth.
    for pass in &tp.clearing {
        let (_, mv) = ramp_loop(pass, &p);
        let z = pass[0][2];
        let at_depth: f64 = mv
            .windows(2)
            .filter(|w| (w[0][2] - z).abs() < 1e-9 && (w[1][2] - z).abs() < 1e-9)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum();
        let perimeter: f64 = pass.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum();
        assert!(at_depth >= perimeter - 1e-6, "loop at Z{z}: {at_depth:.3} of {perimeter:.3} mm cut at depth");
    }
}

#[test]
fn short_loops_lap_around_while_ramping() {
    // A 2 mm square loop, 1 mm deep at 3°: the ramp is 19 mm long, so it laps ~2.4 times.
    let sq = vec![[0.0, 0.0, -1.0], [2.0, 0.0, -1.0], [2.0, 2.0, -1.0], [0.0, 2.0, -1.0], [0.0, 0.0, -1.0]];
    let p = Params { max_depth: 1.0, ramp_angle_deg: 3.0, ..Params::default() };
    let (start, mv) = ramp_loop(&sq, &p);
    assert_eq!(start[2], 0.0, "first layer ramps from the stock top");
    let ramp_len: f64 = std::iter::once(start)
        .chain(mv.iter().copied())
        .collect::<Vec<_>>()
        .windows(2)
        .take_while(|w| w[0][2] > -1.0 + 1e-9)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum();
    let expected = 1.0 / 3f64.to_radians().tan();
    assert!((ramp_len - expected).abs() < 1e-6, "ramp {ramp_len:.4} mm, expected {expected:.4}");
    assert!(mv.iter().all(|q| q[0] >= -1e-9 && q[0] <= 2.0 + 1e-9 && q[1] >= -1e-9 && q[1] <= 2.0 + 1e-9), "stays on the loop");
}

#[test]
fn zero_ramp_angle_plunges() {
    let p = Params { max_depth: 1.0, flat_tool_diameter: 1.0, ramp_angle_deg: 0.0, ..Params::default() };
    let tp = vcarve(&ob(), &p).unwrap();
    let (start, mv) = ramp_loop(&tp.clearing[0], &p);
    assert!((start[2] + 1.0).abs() < 1e-9, "plunge straight to depth");
    assert!(mv.iter().all(|q| (q[2] + 1.0).abs() < 1e-9));
}

#[test]
fn an_empty_region_contains_nothing() {
    let empty = Region { outer: vec![], holes: vec![] };
    assert!(!empty.contains([0.0, 0.0]));
}
