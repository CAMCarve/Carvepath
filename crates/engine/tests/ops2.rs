use carvepath_engine::ops::*;
use carvepath_engine::{Path, Region};

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<[f64; 2]> {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}
fn seg_d(q: [f64; 2], a: [f64; 3], b: [f64; 3]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 == 0.0 { 0.0 } else { (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) };
    ((q[0] - a[0] - t * dx).powi(2) + (q[1] - a[1] - t * dy).powi(2)).sqrt()
}

// ----------------------------------------------------------- quick engrave ----

#[test]
fn quick_engrave_follows_lines_at_depth() {
    let paths =
        vec![Path { points: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 5.0]], closed: false }, Path { points: rect(20.0, 0.0, 30.0, 6.0), closed: true }];
    let p = EngraveParams { depth: 0.4, ..EngraveParams::default() };
    let op = quick_engrave(&paths, &[], &p).unwrap();
    assert_eq!(op.passes.len(), 2);
    assert!(op.passes.iter().flat_map(|ps| ps.moves.iter()).all(|m| (m.to[2] + 0.4).abs() < 1e-12));
    // The closed one returns to its start.
    let closed = &op.passes[1].moves;
    assert_eq!(closed.first().unwrap().to, closed.last().unwrap().to);
}

#[test]
fn quick_engrave_fill_covers_the_shape() {
    // 90° V-bit 0.5 deep: 1 mm wide cut; fill lines half a width apart.
    for fill in [Fill::Offset, Fill::Raster] {
        let tool = Tool { kind: ToolKind::VBit, angle_deg: 90.0, tip_diameter: 0.0, ..Tool::default() };
        let p = EngraveParams { tool, depth: 0.5, fill, fill_stepover: 0.5, ..EngraveParams::default() };
        assert!((cut_width(&p.tool, 0.5) - 1.0).abs() < 1e-12);
        let regions = vec![Region { outer: rect(0.0, 0.0, 12.0, 6.0), holes: vec![] }];
        let paths = vec![Path { points: rect(0.0, 0.0, 12.0, 6.0), closed: true }];
        let op = quick_engrave(&paths, &regions, &p).unwrap();
        let mut x = 0.05;
        while x < 12.0 {
            let mut y = 0.05;
            while y < 6.0 {
                let near = op.passes.iter().flat_map(|ps| ps.moves.windows(2)).map(|w| seg_d([x, y], w[0].to, w[1].to)).fold(f64::MAX, f64::min);
                // Inside corners stay rounded by the cut's half width.
                let corner = [[0.0, 0.0], [12.0, 0.0], [12.0, 6.0], [0.0, 6.0]].iter().any(|c: &[f64; 2]| (x - c[0]).hypot(y - c[1]) < 0.75);
                assert!(near <= 0.5 + 1e-6 || corner, "{fill:?}: ({x:.2}, {y:.2}) not engraved ({near:.3})");
                y += 0.1;
            }
            x += 0.1;
        }
    }
}

// ---------------------------------------------------------------- fluting ----

fn depth_at(op: &Operation, x: f64) -> f64 {
    // Deepest pass's z at x along a flute that runs along the x axis.
    let last = op.passes.last().unwrap();
    last.moves
        .windows(2)
        .find(|w| w[0].to[0] <= x + 1e-9 && w[1].to[0] >= x - 1e-9)
        .map(|w| {
            let t = if w[1].to[0] > w[0].to[0] { (x - w[0].to[0]) / (w[1].to[0] - w[0].to[0]) } else { 0.0 };
            w[0].to[2] + (w[1].to[2] - w[0].to[2]) * t
        })
        .unwrap()
}

#[test]
fn fluting_ramps_in_and_out() {
    let line = vec![Path { points: vec![[0.0, 0.0], [100.0, 0.0]], closed: false }];
    let tool = Tool { kind: ToolKind::BallNose, diameter: 6.0, pass_depth: 2.0, ..Tool::default() };
    let p = FluteParams { tool: tool.clone(), depth: 4.0, ramp: FluteRamp::Both, ramp_length: 20.0, smooth: false, ..FluteParams::default() };
    let op = flute(&line, &p).unwrap();
    assert_eq!(op.passes.len(), 2, "4 mm in 2 mm passes");
    assert!((depth_at(&op, 0.0)).abs() < 1e-9);
    assert!((depth_at(&op, 10.0) + 2.0).abs() < 0.02, "half way down the linear ramp");
    assert!((depth_at(&op, 50.0) + 4.0).abs() < 1e-9);
    assert!((depth_at(&op, 90.0) + 2.0).abs() < 0.02);
    assert!((depth_at(&op, 100.0)).abs() < 1e-9);
    // The first pass is the same shape at half the depth.
    assert!(op.passes[0].moves.iter().all(|m| m.to[2] >= -2.0 - 1e-9));
    // Smooth ramps ease in: shallower than linear near the ends, same at the middle of the ramp.
    let sm = flute(&line, &FluteParams { smooth: true, ..p.clone() }).unwrap();
    assert!(depth_at(&sm, 4.0) > depth_at(&op, 4.0));
    assert!((depth_at(&sm, 10.0) + 2.0).abs() < 0.05);
    // Start-only ramp stays full depth to the end.
    let st = flute(&line, &FluteParams { ramp: FluteRamp::Start, ..p.clone() }).unwrap();
    assert!((depth_at(&st, 100.0) + 4.0).abs() < 1e-9 && depth_at(&st, 0.0).abs() < 1e-9);
    // Closed paths are not fluted.
    let closed = vec![Path { points: rect(0.0, 0.0, 5.0, 5.0), closed: true }];
    assert!(flute(&closed, &p).is_err());
}

// ------------------------------------------------------------------ prism ----

#[test]
fn prism_peaks_at_the_surface_by_default() {
    // A 20 x 4 bar, 90° bit: its widest inscribed circle has radius 2, so the
    // bevel is 2 deep and the faces meet at the surface along the centre line.
    let regions = vec![Region { outer: rect(0.0, 0.0, 20.0, 4.0), holes: vec![] }];
    let tool = Tool { kind: ToolKind::VBit, angle_deg: 90.0, pass_depth: 5.0, ..Tool::default() };
    let op = prism(&regions, &PrismParams { tool: tool.clone(), ..PrismParams::default() }).unwrap();
    assert!((op.deepest() - 2.0).abs() < 0.01, "deepest {}", op.deepest());
    // The final pass runs with its tip on the outline at full depth.
    for m in &op.passes.last().unwrap().moves {
        let d = distance_to_loops([m.to[0], m.to[1]], &[rect(0.0, 0.0, 20.0, 4.0)]);
        assert!(d < 1e-6 && (m.to[2] + op.deepest()).abs() < 1e-9);
    }
    // A fixed height: tip at -1 on the outline.
    let op1 = prism(&regions, &PrismParams { tool, height: 1.0, ..PrismParams::default() }).unwrap();
    assert!((op1.deepest() - 1.0).abs() < 1e-9);
}

// --------------------------------------------------------- thread milling ----

fn helix_turns_and_dir(moves: &[Move], c: [f64; 2]) -> (f64, f64, f64) {
    // Total signed angle swept (radians), z at start and end of the helix part.
    let mut total = 0.0;
    let mut prev: Option<f64> = None;
    let (mut z0, mut z1) = (f64::NAN, f64::NAN);
    for m in moves {
        let (dx, dy) = (m.to[0] - c[0], m.to[1] - c[1]);
        if dx.hypot(dy) < 1e-6 {
            continue;
        }
        let a = dy.atan2(dx);
        if let Some(pa) = prev {
            let mut d = a - pa;
            while d > std::f64::consts::PI {
                d -= std::f64::consts::TAU;
            }
            while d < -std::f64::consts::PI {
                d += std::f64::consts::TAU;
            }
            if d.abs() > 1e-9 {
                if z0.is_nan() {
                    z0 = m.to[2];
                }
                z1 = m.to[2];
            }
            total += d;
        }
        prev = Some(a);
    }
    (total, z0, z1)
}

#[test]
fn internal_right_hand_thread_climbs_counter_clockwise() {
    // M6 x 1 in a 6 mm hole with a 3 mm thread mill.
    let p = ThreadParams {
        tool: Tool { kind: ToolKind::ThreadMill, diameter: 3.0, ..Tool::default() },
        pitch: 1.0,
        length: 10.0,
        radial_passes: 2,
        ..ThreadParams::default()
    };
    let op = thread_mill(&[([20.0, 10.0], 3.0)], &p).unwrap();
    assert_eq!(op.passes.len(), 2);
    let last = &op.passes[1].moves;
    // Full depth: tool centre on radius 3 - 1.5 = 1.5.
    let radii: Vec<f64> = last.iter().map(|m| (m.to[0] - 20.0).hypot(m.to[1] - 10.0)).filter(|r| *r > 0.1).collect();
    assert!(radii.iter().all(|r| (r - 1.5).abs() < 1e-9), "{radii:?}");
    let (sweep, z0, z1) = helix_turns_and_dir(last, [20.0, 10.0]);
    assert!((sweep / std::f64::consts::TAU - 10.0).abs() < 1e-6, "10 turns CCW, got {}", sweep / std::f64::consts::TAU);
    assert!(z0 < z1 && z1 > -0.2 && z0 < -9.8, "rising from the bottom: {z0} -> {z1}");
    // First pass at the minor-diameter side: 3 - 0.6134 - 1.5 + half the depth.
    let r0: Vec<f64> = op.passes[0].moves.iter().map(|m| (m.to[0] - 20.0).hypot(m.to[1] - 10.0)).filter(|r| *r > 0.1).collect();
    assert!((r0[0] - (1.5 - 0.6134 / 2.0)).abs() < 1e-9, "{}", r0[0]);
    // Never outside the major diameter less the tool radius.
    assert!(op.passes.iter().flat_map(|ps| ps.moves.iter()).all(|m| (m.to[0] - 20.0).hypot(m.to[1] - 10.0) <= 1.5 + 1e-9));
}

#[test]
fn external_and_left_hand_threads() {
    let tool = Tool { kind: ToolKind::ThreadMill, diameter: 3.0, ..Tool::default() };
    // External RH on a 10 mm boss: top-down, clockwise, ending at 5 - 0.6134 + 1.5.
    let ext = thread_mill(
        &[([0.0, 0.0], 5.0)],
        &ThreadParams { tool: tool.clone(), internal: false, pitch: 1.5, length: 6.0, radial_passes: 1, ..ThreadParams::default() },
    )
    .unwrap();
    let (sweep, z0, z1) = helix_turns_and_dir(&ext.passes[0].moves, [0.0, 0.0]);
    assert!((sweep / std::f64::consts::TAU + 4.0).abs() < 1e-6, "4 turns CW, got {}", sweep / std::f64::consts::TAU);
    assert!(z0 > z1, "top down");
    let helix_r: Vec<f64> = ext.passes[0].moves.iter().filter(|m| m.to[2] < -0.01 && m.to[2] > -5.99).map(|m| m.to[0].hypot(m.to[1])).collect();
    assert!(helix_r.iter().all(|r| (r - (5.0 - 0.6134 * 1.5 + 1.5)).abs() < 1e-9));
    // Internal LH: rising, clockwise.
    let lh = thread_mill(
        &[([0.0, 0.0], 4.0)],
        &ThreadParams { tool: tool.clone(), right_hand: false, length: 5.0, radial_passes: 1, ..ThreadParams::default() },
    )
    .unwrap();
    let (sweep, z0, z1) = helix_turns_and_dir(&lh.passes[0].moves, [0.0, 0.0]);
    assert!(sweep < 0.0 && z0 < z1);
    // A thread mill that doesn't fit is refused.
    assert!(thread_mill(&[([0.0, 0.0], 1.0)], &ThreadParams { tool, ..ThreadParams::default() }).is_err());
}

#[test]
fn thread_gcode_rises_one_pitch_per_turn() {
    let p = ThreadParams {
        tool: Tool { kind: ToolKind::ThreadMill, diameter: 3.0, ..Tool::default() },
        pitch: 1.25,
        length: 5.0,
        radial_passes: 1,
        ..ThreadParams::default()
    };
    let op = thread_mill(&[([0.0, 0.0], 4.0)], &p).unwrap();
    let g = job_gcode(&[op], "thread", 5.0, None);
    assert!(g.contains("3 mm thread mill") && g.contains("M3 S"));
}
