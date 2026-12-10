//! cargo run --release --example image_job -- image out-prefix width depth
use carvepath_engine::image::*;
use carvepath_engine::ops::{Tool, ToolKind, job_gcode};
use carvepath_engine::relief::*;
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&a[1]).unwrap();
    let out = &a[2];
    let width: f64 = a[3].parse().unwrap();
    let depth: f64 = a[4].parse().unwrap();
    let t = Instant::now();
    let full = Gray::decode(&bytes).unwrap();
    let g = for_keeping(&full, KEEP_BYTES);
    let gp = g.clone();
    let kept = g.encode();
    println!("decoded {}x{} -> kept {}x{}, {} bytes kept ({:?})", full.w, full.h, g.w, g.h, kept["z"].as_str().unwrap().len(), t.elapsed());
    let back = Gray::decode_kept(&kept).unwrap();
    let worst = back.px.iter().zip(&g.px).map(|(a, b)| (*a as i64 - *b as i64).abs()).max().unwrap();
    println!("kept round trip: worst {} / 65535", worst);
    let g = back;
    let place = ImagePlace { image: a[1].clone(), width, x: 0.0, y: 0.0, invert: false };
    let rel = ImageRelief { place: place.clone(), depth };
    let rough_tool = Tool { kind: ToolKind::EndMill, diameter: 6.35, stepover: 0.4, pass_depth: 2.0, ..Tool::default() };
    let fin_tool = Tool { kind: ToolKind::BallNose, diameter: 1.5, stepover: 0.1, ..Tool::default() };
    let t = Instant::now();
    let hr = rel.heightmap(&g, 0.0, 0.0, rough_tool.diameter).unwrap();
    let rough = roughing(&hr, &RoughParams { tool: rough_tool, ..Default::default() }).unwrap();
    println!("rough grid {}x{} d={:.3}: {} passes, cut {:.0} mm ({:?})", hr.nx, hr.ny, hr.d, rough.passes.len(), rough.cut_length(), t.elapsed());
    let t = Instant::now();
    let hf = rel.heightmap(&g, 0.0, 0.0, fin_tool.diameter).unwrap();
    let fin = finishing(&hf, &FinishParams { tool: fin_tool, ..Default::default() }).unwrap();
    println!(
        "finish grid {}x{} d={:.3}: {} points, cut {:.0} mm ({:?})",
        hf.nx,
        hf.ny,
        hf.d,
        fin.passes[0].moves.len(),
        fin.cut_length(),
        t.elapsed()
    );
    let t = Instant::now();
    let photo = photo_vcarve(&gp, &PhotoParams { place, line_spacing: 0.8, ..Default::default() }).unwrap();
    println!("photo: {} moves, cut {:.0} mm, deepest {:.3} ({:?})", photo.passes[0].moves.len(), photo.cut_length(), photo.deepest(), t.elapsed());
    // Check against the full-resolution image (3x finer than the 1024 kept).
    let truth_map = rel.heightmap(&full, width / full.w as f64, 0.0, 0.0).unwrap();
    for (op, allow) in [(&rough, 0.3), (&fin, 0.0)] {
        let tc = truth_map.compensate(&op.tool, 0.0);
        let (mut worst, mut n_bad, mut n) = (f64::MIN, 0, 0);
        for p in &op.passes {
            for w in p.moves.windows(2) {
                let (a, b) = (w[0].to, w[1].to);
                let k = (((b[0] - a[0]).hypot(b[1] - a[1])) / (tc.d * 0.5)).ceil().max(1.0) as usize;
                for i in 0..=k {
                    let t = i as f64 / k as f64;
                    let q = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];
                    let h = tc.d;
                    let gx = (tc.sample(q[0] + h, q[1]) - tc.sample(q[0] - h, q[1])) / (2.0 * h);
                    let gy = (tc.sample(q[0], q[1] + h) - tc.sample(q[0], q[1] - h)) / (2.0 * h);
                    let e = (tc.sample(q[0], q[1]) - q[2]) / (1.0 + gx * gx + gy * gy).sqrt() - allow;
                    worst = worst.max(e);
                    n += 1;
                    if e > 0.02 {
                        n_bad += 1;
                    }
                }
            }
        }
        println!(
            "{}: deepest into the full-resolution model (beyond allowance, along the normal) {:.4} mm; {} of {} points more than 0.02",
            op.name, worst, n_bad, n
        );
    }
    std::fs::write(format!("{out}-relief.nc"), job_gcode(&[rough, fin], "relief", 5.0, None)).unwrap();
    std::fs::write(format!("{out}-photo.nc"), job_gcode(&[photo], "photo", 5.0, None)).unwrap();
    // The full-resolution model for checking.
    let truth = rel.heightmap(&full, width / full.w as f64, 0.0, 0.0).unwrap();
    let mut b = format!("{} {} {} {} {}\n", truth.nx, truth.ny, truth.x0, truth.y0, truth.d).into_bytes();
    for z in &truth.z {
        b.extend_from_slice(&(*z as f32).to_le_bytes());
    }
    std::fs::write(format!("{out}-model.hm"), b).unwrap();
}
