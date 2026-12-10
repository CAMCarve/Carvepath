//! Sample an STL from above (as view.pick does), then rough and finish it.
//! cargo run --release --example relief_stl -- model.stl out-prefix [scale] [rough_d] [finish_d]
use carvepath_engine::ops::{Operation, Tool, ToolKind, job_gcode};
use carvepath_engine::relief::*;
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let data = std::fs::read(&a[1]).unwrap();
    let out = &a[2];
    let scale: f64 = a.get(3).map_or(1.0, |s| s.parse().unwrap());
    let rough_d: f64 = a.get(4).map_or(3.175, |s| s.parse().unwrap());
    let finish_d: f64 = a.get(5).map_or(1.0, |s| s.parse().unwrap());
    let n = u32::from_le_bytes(data[80..84].try_into().unwrap()) as usize;
    let f = |o: usize| f32::from_le_bytes(data[o..o + 4].try_into().unwrap()) as f64;
    let tris: Vec<[[f64; 3]; 3]> = (0..n)
        .map(|t| {
            let b = 84 + 50 * t + 12;
            [0, 1, 2].map(|v| [f(b + 12 * v), f(b + 12 * v + 4), f(b + 12 * v + 8)])
        })
        .collect();
    let (mut min, mut max) = ([f64::MAX; 3], [f64::MIN; 3]);
    for t in &tris {
        for v in t {
            for k in 0..3 {
                min[k] = min[k].min(v[k]);
                max[k] = max[k].max(v[k]);
            }
        }
    }
    let src = ReliefSource { scale, ..Default::default() };
    let g = src.grid(min, max, finish_d).unwrap();
    let sample = |g: &GridSpec| -> Vec<Option<f64>> {
        println!("grid {}x{} d={:.4} ({} rays)", g.nx, g.ny, g.d, g.count());
        let mut s: Vec<Option<f64>> = vec![None; g.count()];
        for t in &tris {
            let (x, y) = (t.map(|v| v[0]), t.map(|v| v[1]));
            let det = (y[1] - y[2]) * (x[0] - x[2]) + (x[2] - x[1]) * (y[0] - y[2]);
            if det.abs() < 1e-15 {
                continue;
            }
            let i0 = ((x.iter().cloned().fold(f64::MAX, f64::min) - g.x0) / g.d).ceil().max(0.0) as usize;
            let i1 = (((x.iter().cloned().fold(f64::MIN, f64::max) - g.x0) / g.d).floor() as i64).min(g.nx as i64 - 1);
            let j0 = ((y.iter().cloned().fold(f64::MAX, f64::min) - g.y0) / g.d).ceil().max(0.0) as usize;
            let j1 = (((y.iter().cloned().fold(f64::MIN, f64::max) - g.y0) / g.d).floor() as i64).min(g.ny as i64 - 1);
            if i1 < 0 || j1 < 0 {
                continue;
            }
            for j in j0..=j1 as usize {
                for i in i0..=i1 as usize {
                    let (px, py) = (g.x0 + i as f64 * g.d, g.y0 + j as f64 * g.d);
                    let l0 = ((y[1] - y[2]) * (px - x[2]) + (x[2] - x[1]) * (py - y[2])) / det;
                    let l1 = ((y[2] - y[0]) * (px - x[2]) + (x[0] - x[2]) * (py - y[2])) / det;
                    let l2 = 1.0 - l0 - l1;
                    if l0 < -1e-9 || l1 < -1e-9 || l2 < -1e-9 {
                        continue;
                    }
                    let z = l0 * t[0][2] + l1 * t[1][2] + l2 * t[2][2];
                    let c = &mut s[j * g.nx + i];
                    *c = Some(c.map_or(z, |o: f64| o.max(z)));
                }
            }
        }
        s
    };
    let s = sample(&g);
    let hm = src.heightmap(&g, min, max, &s).unwrap();
    println!("floor {:.3}", hm.floor);
    let rp = RoughParams {
        tool: Tool { kind: ToolKind::EndMill, diameter: rough_d, stepover: 0.4, pass_depth: 1.0, ..Tool::default() },
        ..Default::default()
    };
    let rg = src.grid(min, max, rough_d).unwrap();
    let t1 = Instant::now();
    let rhm = src.heightmap(&rg, min, max, &sample(&rg)).unwrap();
    println!("rough grid {}x{} d={:.4}", rg.nx, rg.ny, rg.d);
    let rough = roughing(&rhm, &rp).unwrap();
    println!(
        "roughing {:?}: {} passes, {} points, cut {:.0} mm",
        t1.elapsed(),
        rough.passes.len(),
        rough.passes.iter().map(|p| p.moves.len()).sum::<usize>(),
        rough.cut_length()
    );
    let t2 = Instant::now();
    let fp = FinishParams { tool: Tool { kind: ToolKind::BallNose, diameter: finish_d, stepover: 0.1, ..Tool::default() }, ..Default::default() };
    let fin = finishing(&hm, &fp).unwrap();
    println!("finishing {:?}: {} points, cut {:.0} mm", t2.elapsed(), fin.passes.iter().map(|p| p.moves.len()).sum::<usize>(), fin.cut_length());
    // Truth at 3x the resolution: how deep do the moves go below it?
    let fine_src = ReliefSource { resolution: g.d * scale / 3.0, ..src.clone() };
    let fg = fine_src.grid(min, max, finish_d).unwrap();
    let fine = fine_src.heightmap(&fg, min, max, &sample(&fg)).unwrap();
    for (op, allow) in [(&rough, rp.allowance), (&fin, 0.0)] {
        let truth = fine.compensate(&op.tool, 0.0);
        let mut g: Vec<f64> = Vec::new();
        let mut worst = (f64::MIN, [0.0; 3]);
        for p in &op.passes {
            for w in p.moves.windows(2) {
                let (a, b) = (w[0].to, w[1].to);
                let n = (((b[0] - a[0]).hypot(b[1] - a[1])) / (fine.d * 0.5)).ceil().max(1.0) as usize;
                for k in 0..=n {
                    let t = k as f64 / n as f64;
                    let q = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
                    // Skip the box's edge: the STL has zero-width sliver walls there.
                    let m = op.tool.radius() + 0.3;
                    if q[0] < min[0] + m || q[1] < min[1] + m || q[0] > max[0] - m || q[1] > max[1] - m {
                        continue;
                    }
                    let h = truth.d;
                    let gx = (truth.sample(q[0] + h, q[1]) - truth.sample(q[0] - h, q[1])) / (2.0 * h);
                    let gy = (truth.sample(q[0], q[1] + h) - truth.sample(q[0], q[1] - h)) / (2.0 * h);
                    // Distance into the material along the surface normal, not straight down.
                    let e = (truth.sample(q[0], q[1]) - q[2]) / (1.0 + gx * gx + gy * gy).sqrt();
                    if e > worst.0 {
                        worst = (e, q);
                    }
                    g.push(e);
                }
            }
        }
        g.sort_by(|a, b| b.total_cmp(a));
        let q = worst.1;
        let coarse = hm.compensate(&op.tool, 0.0);
        println!(
            "  worst at {:?}: fine comp {:.4}, coarse comp {:.4}, fine model {:.4}, coarse model {:.4}",
            q,
            truth.sample(q[0], q[1]),
            coarse.sample(q[0], q[1]),
            fine.sample(q[0], q[1]),
            hm.sample(q[0], q[1])
        );
        println!("  points more than 0.05 below: {}", g.iter().filter(|&&e| e > 0.05 + allow).count());
        println!(
            "{}: below the fine surface by at most {:.4} mm (allowance {allow}); 99.9%: {:.4}, 99%: {:.4}; points {}",
            op.name,
            g[0],
            g[g.len() / 1000],
            g[g.len() / 100],
            g.len()
        );
    }
    let ops: Vec<Operation> = vec![rough, fin];
    let (rp, fp) = (rp, fp);
    std::fs::write(format!("{out}.nc"), job_gcode(&ops, "relief", 5.0, None)).unwrap();
    // Height maps for checking: the model and the two compensated maps.
    let dump = |name: &str, m: &Heightmap| {
        let mut b = format!("{} {} {} {} {}\n", m.nx, m.ny, m.x0, m.y0, m.d).into_bytes();
        for z in &m.z {
            b.extend_from_slice(&(*z as f32).to_le_bytes());
        }
        std::fs::write(format!("{out}-{name}.hm"), b).unwrap();
    };
    dump("model", &hm);
    dump("zc-ball", &hm.compensate(&fp.tool, 0.0));
    dump("zc-flat", &hm.compensate(&rp.tool, rp.allowance));
}
