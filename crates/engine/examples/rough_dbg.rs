use carvepath_engine::clearing::inset;
use carvepath_engine::relief::*;
fn main() {
    let raw = std::fs::read("/tmp/tol-zc-flat.hm").unwrap();
    let nl = raw.iter().position(|&b| b == b'\n').unwrap();
    let h: Vec<f64> = String::from_utf8_lossy(&raw[..nl]).split_whitespace().map(|s| s.parse().unwrap()).collect();
    let z: Vec<f64> = raw[nl + 1..].chunks(4).map(|c| f32::from_le_bytes(c.try_into().unwrap()) as f64).collect();
    let zc = Heightmap { nx: h[0] as usize, ny: h[1] as usize, x0: h[2], y0: h[3], d: h[4], floor: -1.927, z };
    let regs = level_regions(&zc, -1.0, 0.005);
    for (o, hs) in &regs {
        let a = signed_area(o);
        if a < 5.0 {
            continue;
        }
        print!("region area {a:.1} pts {} holes {}: ", o.len(), hs.len());
        for k in 0..30 {
            let n = inset(o, hs, k as f64 * 1.27, 0.1).len();
            print!("{n} ");
            if n == 0 {
                break;
            }
        }
        println!();
    }
}
