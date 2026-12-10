use carvepath_engine::{parse_sketch, sketch_paths};

#[test]
fn curves_chain_into_open_and_closed_paths() {
    // An open L of two lines plus an arc continuing it; a closed triangle; a circle;
    // a construction line (ignored); and a T junction (three lines meeting) that stops chains.
    let s = parse_sketch(
        r#"{"curves":[
        {"id":"a","type":"line","start_at":[0,0],"end_at":[10,0]},
        {"id":"b","type":"line","start_at":[10,10],"end_at":[10,0]},
        {"id":"c","type":"arc","center_at":[15,10],"start_at":[20,10],"end_at":[10,10]},
        {"id":"t1","type":"line","start_at":[30,0],"end_at":[40,0]},
        {"id":"t2","type":"line","start_at":[40,0],"end_at":[35,8]},
        {"id":"t3","type":"line","start_at":[35,8],"end_at":[30,0]},
        {"id":"k","type":"circle","center_at":[60,5],"radius":3},
        {"id":"x","type":"line","start_at":[0,20],"end_at":[10,20],"construction":true},
        {"id":"j1","type":"line","start_at":[0,30],"end_at":[10,30]},
        {"id":"j2","type":"line","start_at":[10,30],"end_at":[20,30]},
        {"id":"j3","type":"line","start_at":[10,30],"end_at":[10,40]}
    ],"profiles":[]}"#,
    )
    .unwrap();
    let paths = sketch_paths(&s, 0.2).unwrap();
    let closed: Vec<_> = paths.iter().filter(|p| p.closed).collect();
    let open: Vec<_> = paths.iter().filter(|p| !p.closed).collect();
    assert_eq!(closed.len(), 2, "triangle and circle");
    // L + arc is one open path from (0,0) to (20,10) (or reversed), 10+10+π·5 long.
    let lpath = open.iter().find(|p| p.points.iter().any(|q| q[0] == 0.0 && q[1] == 0.0)).unwrap();
    let len: f64 = lpath.points.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum();
    assert!((len - (20.0 + std::f64::consts::PI * 5.0)).abs() < 0.05, "length {len}");
    let ends = [lpath.points[0], *lpath.points.last().unwrap()];
    assert!(ends.contains(&[0.0, 0.0]) && ends.iter().any(|e| (e[0] - 20.0).abs() < 1e-9 && e[1].abs() - 10.0 < 1e-9));
    // The T junction: three separate open paths.
    let at_junction = open.iter().filter(|p| p.points.iter().any(|q| (q[0] - 10.0).abs() < 1e-9 && (q[1] - 30.0).abs() < 1e-9)).count();
    assert_eq!(at_junction, 3);
    assert_eq!(open.len(), 4);
}
