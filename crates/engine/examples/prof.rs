use carvepath_engine::ops::{Tool, ToolKind};
use carvepath_engine::relief::*;
use std::time::Instant;
fn main() {
    let raw = std::fs::read("/tmp/tol-model.hm").unwrap();
    let nl = raw.iter().position(|&b| b == b'\n').unwrap();
    let h: Vec<f64> = String::from_utf8_lossy(&raw[..nl]).split_whitespace().map(|s| s.parse().unwrap()).collect();
    let z: Vec<f64> = raw[nl + 1..].chunks(4).map(|c| f32::from_le_bytes(c.try_into().unwrap()) as f64).collect();
    let floor = z.iter().cloned().fold(f64::MAX, f64::min);
    let hm = Heightmap { nx: h[0] as usize, ny: h[1] as usize, x0: h[2], y0: h[3], d: h[4], floor, z };
    let t = Tool { kind: ToolKind::EndMill, diameter: 3.175, stepover: 0.4, pass_depth: 1.0, ..Tool::default() };
    let t0 = Instant::now();
    let zc = hm.compensate(&t, 0.3);
    println!("comp flat {:?}", t0.elapsed());
    let t0 = Instant::now();
    let zc = zc.dilated();
    println!("dilate {:?}", t0.elapsed());
    for l in [-1.0, -1.9] {
        let t0 = Instant::now();
        let r = level_regions(&zc, l, 0.005);
        println!(
            "regions {l} {:?} n={} pts={}",
            t0.elapsed(),
            r.len(),
            r.iter().map(|x| x.0.len() + x.1.iter().map(|h| h.len()).sum::<usize>()).sum::<usize>()
        );
        let t0 = Instant::now();
        let mut rings = 0;
        for (o, hs) in &r {
            rings += carvepath_engine::clearing::pocket(o, hs, -1.5875, 1.5875, 1.27, 0.1).len();
        }
        println!("  rings {rings} {:?}", t0.elapsed());
    }
    let b = Tool { kind: ToolKind::BallNose, diameter: 1.0, ..Tool::default() };
    let t0 = Instant::now();
    let _ = hm.compensate(&b, 0.0);
    println!("comp ball1 {:?}", t0.elapsed());
}
