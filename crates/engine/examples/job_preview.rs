// Renders a sample job's toolpaths (top view) to out/job.svg.
use carvepath_engine::Region;
use carvepath_engine::ops::*;

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<[f64; 2]> {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

fn main() {
    let plate = vec![Region { outer: rect(0.0, 0.0, 80.0, 50.0), holes: vec![] }];
    let pocket_area = vec![Region { outer: rect(10.0, 10.0, 50.0, 40.0), holes: vec![rect(25.0, 20.0, 35.0, 30.0)] }];
    let em = Tool { kind: ToolKind::EndMill, diameter: 6.0, pass_depth: 3.0, ..Tool::default() };
    let ops = vec![
        pocket(
            &pocket_area,
            &PocketParams { tool: em.clone(), depth: 4.0, style: PocketStyle::Raster, raster_angle_deg: 0.0, ..PocketParams::default() },
        )
        .unwrap(),
        drill(&[([65.0, 15.0], 2.0), ([65.0, 35.0], 2.0)], &DrillParams::default()).unwrap(),
        chamfer(&plate, &ChamferParams { width: 1.5, ..ChamferParams::default() }).unwrap(),
        profile(&plate, &ProfileParams { tool: em, depth: 12.0, tabs: 4, tab_length: 8.0, tab_thickness: 3.0, ..ProfileParams::default() }).unwrap(),
    ];
    let colours = ["#22d3ee", "#f472b6", "#fde047", "#a3e635"];
    let (m, w, h) = (8.0, 96.0, 66.0);
    let mut s = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" width="{}" height="{}"><rect width="100%" height="100%" fill="#1f2430"/>"##,
        w * 14.0,
        h * 14.0
    );
    let tx = |x: f64| x + m;
    let ty = |y: f64| h - (y + m);
    for poly in [rect(0.0, 0.0, 80.0, 50.0), rect(10.0, 10.0, 50.0, 40.0), rect(25.0, 20.0, 35.0, 30.0)] {
        let p: Vec<String> = poly.iter().map(|q| format!("{:.3},{:.3}", tx(q[0]), ty(q[1]))).collect();
        s += &format!(r##"<polygon points="{}" fill="none" stroke="#94a3b8" stroke-width="0.25" stroke-dasharray="1 0.6"/>"##, p.join(" "));
    }
    for (o, c) in ops.iter().zip(colours) {
        for pass in &o.passes {
            let p: Vec<String> = pass.moves.iter().map(|mv| format!("{:.3},{:.3}", tx(mv.to[0]), ty(mv.to[1]))).collect();
            let deep = pass.moves.iter().map(|mv| -mv.to[2]).fold(0.0, f64::max);
            let width = if o.tool.kind == ToolKind::Drill { 1.2 } else { 0.18 + 0.02 * deep };
            s += &format!(r##"<polyline points="{}" fill="none" stroke="{c}" stroke-width="{width:.3}" stroke-opacity="0.9"/>"##, p.join(" "));
            if o.tool.kind == ToolKind::Drill {
                let q = pass.moves[0].to;
                s += &format!(r##"<circle cx="{:.3}" cy="{:.3}" r="2" fill="none" stroke="{c}" stroke-width="0.4"/>"##, tx(q[0]), ty(q[1]));
            }
        }
        // Tab markers: final profile pass held up.
        if o.name == "Profile" {
            let last = o.passes.last().unwrap();
            for w2 in last.moves.windows(2) {
                if (w2[0].to[2] + 9.0).abs() < 1e-6 && (w2[1].to[2] + 9.0).abs() < 1e-6 {
                    s += &format!(
                        r##"<line x1="{:.3}" y1="{:.3}" x2="{:.3}" y2="{:.3}" stroke="#ef4444" stroke-width="1.4"/>"##,
                        tx(w2[0].to[0]),
                        ty(w2[0].to[1]),
                        tx(w2[1].to[0]),
                        ty(w2[1].to[1])
                    );
                }
            }
        }
    }
    s += "</svg>";
    std::fs::create_dir_all("out").unwrap();
    std::fs::write("out/job.svg", s).unwrap();
    let g = job_gcode(&ops, "sample job", 5.0, None);
    std::fs::write("out/job.nc", &g).unwrap();
    for o in &ops {
        println!("{:<10} {:<18} passes {:>3}  deepest {:>5.2}  cut {:>7.1} mm", o.name, o.tool.name(), o.passes.len(), o.deepest(), o.cut_length());
    }
    println!("tools in order: {:?}", job_tools(&ops));
}
