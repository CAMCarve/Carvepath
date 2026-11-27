//! vcarve: sketch JSON (SolidCraft `sketch.inspect` reply) -> G-code + SVG preview.
//! Usage: vcarve <sketch.json> <out-prefix> [bit_angle_deg] [max_depth_mm] [flat_tool_mm]

use carvepath_engine::{gcode, parse_sketch, svg, vcarve, Params};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 {
        eprintln!("usage: vcarve <sketch.json> <out-prefix> [bit_angle_deg] [max_depth_mm] [flat_tool_mm]");
        std::process::exit(2);
    }
    let mut p = Params::default();
    if let Some(v) = a.get(3) {
        p.bit_angle_deg = v.parse().expect("bit angle");
    }
    if let Some(v) = a.get(4) {
        p.max_depth = v.parse().expect("max depth");
    }
    if let Some(v) = a.get(5) {
        p.flat_tool_diameter = v.parse().expect("flat tool diameter");
    }
    let sketch = parse_sketch(&std::fs::read_to_string(&a[1]).expect("read sketch")).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1)
    });
    let tp = vcarve(&sketch, &p).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1)
    });
    std::fs::write(format!("{}.nc", a[2]), gcode(&tp, &p, &sketch.name)).unwrap();
    std::fs::write(format!("{}.svg", a[2]), svg(&tp, &p)).unwrap();
    println!("{}", serde_json::to_string_pretty(&tp.stats).unwrap());
}
