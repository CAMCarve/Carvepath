//! The G-code writer's whole output, compared with files in `tests/data/gcode/`.
//! The job exercises every branch of `job_gcode_post`: arcs, rapids inside a pass, plunges
//! with and without Z2, the same tool at another speed, tool changes (pause and M6, with and
//! without a tool number), the drill dwell, home moves, inches and Z0 on the bed.
//! After a deliberate change of output, run with `CARVEPATH_BLESS=1` to rewrite the files,
//! and review the diff.

use carvepath_engine::ops::{Move, Operation, Pass, Tool, ToolKind, job_gcode, job_gcode_post};
use carvepath_engine::setup::{Comment, Dialect, Dwell, JobSetup, MachineSetup, Pause, Post, Setup, SpindleStart, Syntax, ToolChange, Units, ZZero};

fn cut(pts: impl IntoIterator<Item = [f64; 3]>) -> Vec<Move> {
    pts.into_iter().map(|to| Move { to, rapid: false }).collect()
}

fn job() -> Vec<Operation> {
    let end_mill = Tool { kind: ToolKind::EndMill, diameter: 6.0, number: Some(1), ..Tool::default() };
    // A circle at one depth, fine enough to become arcs (G2/G3), then lines with a rapid hop and a vertical step down.
    let circle = cut((0..=180).map(|i| {
        let a = i as f64 / 180.0 * std::f64::consts::TAU;
        [50.0 + 10.0 * a.cos(), 50.0 + 10.0 * a.sin(), -2.0]
    }));
    let mut lines = cut([[0.0, 0.0, -1.5], [20.0, 0.0, -1.5]]);
    lines.push(Move { to: [20.0, 0.0, 1.0], rapid: true });
    lines.push(Move { to: [20.0, 10.0, 1.0], rapid: true });
    lines.extend(cut([[20.0, 10.0, -3.0], [0.0, 10.0, -3.0]]));
    let profile = Operation {
        name: "Profile (1)".into(),
        tool: end_mill.clone(),
        passes: vec![Pass { moves: circle }, Pass { moves: lines }],
        warnings: Vec::new(),
        dwell_s: 0.0,
    };
    // The same tool at another speed, its pass starting with a rapid.
    let mut start = vec![Move { to: [5.0, 5.0, 0.5], rapid: true }];
    start.extend(cut([[5.0, 5.0, -1.0], [15.0, 5.0, -1.0]]));
    let pocket = Operation {
        name: "Pocket 1".into(),
        tool: Tool { rpm: 16000.0, ..end_mill },
        passes: vec![Pass { moves: start }],
        warnings: Vec::new(),
        dwell_s: 0.0,
    };
    // A drill with a dwell at the bottom of the hole.
    let drill = Operation {
        name: "Drill 1".into(),
        tool: Tool { kind: ToolKind::Drill, diameter: 3.0, number: Some(3), ..Tool::default() },
        passes: vec![Pass { moves: cut([[30.0, 30.0, -1.0], [30.0, 30.0, -4.0]]) }],
        warnings: Vec::new(),
        dwell_s: 0.5,
    };
    // A tool that isn't in the tool database: no number.
    let vcarve = Operation {
        name: "V-carve 1".into(),
        tool: Tool { kind: ToolKind::VBit, angle_deg: 60.0, ..Tool::default() },
        passes: vec![Pass { moves: cut([[0.0, 0.0, -0.5], [10.0, 10.0, -1.25]]) }],
        warnings: Vec::new(),
        dwell_s: 0.0,
    };
    vec![profile, pocket, drill, vcarve]
}

fn post(machine: MachineSetup, z_zero: ZZero) -> Post {
    let job = JobSetup { thickness: 12.0, z_zero, ..JobSetup::default() };
    Post::from_setup(&Setup { job: Some(job), machine: Some(machine), ..Setup::default() }, 5.0)
}

fn programs() -> Vec<(&'static str, String)> {
    let ops = job();
    let m6_inch = MachineSetup {
        units: Units::Inch,
        tool_change: ToolChange::M6,
        plunge_gap: Some(2.0),
        spindle_start: Some(SpindleStart::Wait),
        spindle_delay_s: 4.0,
        home_x: 10.0,
        home_y: 20.0,
        ..MachineSetup::default()
    };
    let pause_bed = MachineSetup { return_home: false, spindle_start: Some(SpindleStart::None), ..MachineSetup::default() };
    // The spellings no controller uses yet, for the dialects to come.
    let m6_wait =
        MachineSetup { tool_change: ToolChange::M6, spindle_start: Some(SpindleStart::Wait), spindle_delay_s: 2.5, ..MachineSetup::default() };
    let numbered = Syntax {
        comment: Comment::Semicolon,
        pause: Pause::M117M0,
        dwell: Dwell::PMillis,
        line_numbers: true,
        percent: true,
        end: Some("M2"),
        ..Syntax::GRBL
    };
    let s_dwell = Syntax { dwell: Dwell::SSeconds, ..Syntax::GRBL };
    // Each controller, with its tool changes (M6 where there is one) and a spindle wait.
    let dialect = |d: Dialect| {
        let tool_change = if d.syntax().m6 { ToolChange::M6 } else { ToolChange::Pause };
        let m = MachineSetup { dialect: d, tool_change, spindle_start: Some(SpindleStart::Wait), spindle_delay_s: 2.5, ..MachineSetup::default() };
        job_gcode_post(&ops, "Golden job", &post(m, ZZero::Surface), None)
    };
    // Names with brackets: a design's, a toolpath's and built-in tool names ("(r1)").
    let bracketed = vec![
        Operation {
            name: "Pocket (deep)".into(),
            tool: Tool { kind: ToolKind::BullNose, diameter: 6.0, corner_radius: 1.0, ..Tool::default() },
            ..ops[1].clone()
        },
        Operation { tool: Tool { kind: ToolKind::VBit, angle_deg: 60.0, tip_diameter: 0.2, ..Tool::default() }, ..ops[3].clone() },
    ];
    let m6 = MachineSetup { tool_change: ToolChange::M6, ..MachineSetup::default() };
    vec![
        ("brackets", job_gcode_post(&bracketed, "Sign (draft 2)", &post(m6, ZZero::Surface), None)),
        ("plain", job_gcode(&ops, "Golden job", 5.0, None)),
        ("no-setup", job_gcode_post(&ops, "Golden job", &Post::from_setup(&Setup::default(), 5.0), None)),
        ("m6-inch-wait", job_gcode_post(&ops, "Golden job", &post(m6_inch, ZZero::Surface), None)),
        ("pause-bed", job_gcode_post(&ops, "Golden job", &post(pause_bed, ZZero::Bed), None)),
        ("no-arcs", job_gcode_post(&ops, "Golden job", &Post { arcs: false, ..Post::plain(5.0) }, None)),
        ("only-drill", job_gcode(&ops, "Golden job", 5.0, Some("3 mm drill"))),
        ("semicolon-numbered-ms", job_gcode_post(&ops, "Golden job", &Post { syntax: numbered, ..post(m6_wait, ZZero::Surface) }, None)),
        ("grbl", dialect(Dialect::Grbl)),
        ("mach", dialect(Dialect::Mach)),
        ("masso", dialect(Dialect::Masso)),
        ("linux-cnc", dialect(Dialect::LinuxCnc)),
        ("marlin", dialect(Dialect::Marlin)),
        ("dwell-s", job_gcode_post(&ops, "Golden job", &Post { syntax: s_dwell, ..post(MachineSetup::default(), ZZero::Surface) }, None)),
        ("laser-xtool-d1", laser()),
    ]
}

/// The laser writer: a plate with a hole and a round boss cut out, two passes, bridges, air assist
/// on, with the D1 Pro's defaults (M17, M4, S1000).
fn laser() -> String {
    use carvepath_engine::Region;
    use carvepath_engine::laser::{LaserParams, LaserSetup, laser_gcode, profile};
    let square = |x: f64, y: f64, w: f64, h: f64| vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    let disc: Vec<[f64; 2]> = (0..240)
        .map(|k| {
            let t = k as f64 / 240.0 * std::f64::consts::TAU;
            [90.0 + 12.0 * t.cos(), 30.0 + 12.0 * t.sin()]
        })
        .collect();
    let regions =
        [Region { outer: square(0.0, 0.0, 60.0, 40.0), holes: vec![square(20.0, 10.0, 20.0, 20.0)] }, Region { outer: disc, holes: vec![] }];
    let tool = Tool {
        kind: ToolKind::Laser,
        diameter: 0.1,
        feed: 300.0,
        power_pct: 85.0,
        passes: 2,
        air_assist: true,
        number: Some(90),
        library_name: Some("xTool D1 Pro 10 W laser".into()),
        ..Tool::default()
    };
    let op = profile(&regions, &LaserParams { tool, bridges: 2, bridge_length: 0.6, ..LaserParams::default() }).unwrap();
    laser_gcode(
        &[Operation { name: "Laser Profile 1".into(), ..op }],
        "Golden laser job",
        &LaserSetup { air_assist_codes: true, ..LaserSetup::default() },
        &[],
    )
}

#[test]
fn the_writer_s_output_matches_the_golden_files() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/gcode");
    let bless = std::env::var_os("CARVEPATH_BLESS").is_some();
    let mut wrong = Vec::new();
    for (name, program) in programs() {
        let path = dir.join(format!("{name}.nc"));
        if bless {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&path, &program).unwrap();
            continue;
        }
        let want = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e} (run with CARVEPATH_BLESS=1)", path.display()));
        if program != want {
            let line = program.lines().zip(want.lines()).position(|(a, b)| a != b).unwrap_or(program.lines().count().min(want.lines().count()));
            wrong.push(format!("{name}.nc differs from line {}", line + 1));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}
