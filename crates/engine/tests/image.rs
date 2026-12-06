use carvepath_engine::image::*;
use carvepath_engine::ops::{Tool, ToolKind};

fn png_bytes(w: u32, h: u32, sixteen: bool, f: impl Fn(u32, u32) -> f64) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(png::ColorType::Grayscale);
        e.set_depth(if sixteen { png::BitDepth::Sixteen } else { png::BitDepth::Eight });
        let mut wr = e.write_header().unwrap();
        let mut data = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = f(x, y).clamp(0.0, 1.0);
                if sixteen {
                    data.extend_from_slice(&((v * 65535.0).round() as u16).to_be_bytes());
                } else {
                    data.push((v * 255.0).round() as u8);
                }
            }
        }
        wr.write_image_data(&data).unwrap();
    }
    out
}

#[test]
fn png_images_decode_and_keep() {
    // A 16-bit ramp keeps its 16 bits through keeping.
    let g = Gray::decode(&png_bytes(300, 200, true, |x, _| x as f64 / 299.0)).unwrap();
    assert_eq!((g.w, g.h, g.deep), (300, 200, true));
    assert_eq!(Gray::decode_kept(&g.encode()).unwrap(), g);
    // 8 bits: kept within one step.
    let g8 = Gray::decode(&png_bytes(64, 64, false, |x, y| ((x * y) % 256) as f64 / 255.0)).unwrap();
    let back = Gray::decode_kept(&g8.encode()).unwrap();
    assert!(back.px.iter().zip(&g8.px).all(|(a, b)| (*a as i32 - *b as i32).abs() <= 257));
    assert!(Gray::decode(b"GIF89a....").is_err());
}

#[test]
fn shrinking_a_relief_keeps_thin_ridges() {
    // A one-pixel white line on black, 2000 pixels wide, shrunk to 1024.
    let g = Gray { w: 2000, h: 10, px: (0..20000).map(|k| if k % 2000 == 1001 { 65535 } else { 0 }).collect(), deep: false };
    let max = g.shrink_max(1024);
    let avg = g.shrink_to(1024);
    assert_eq!(max.px.iter().copied().max(), Some(65535));
    assert!(avg.px.iter().copied().max().unwrap() < 65535);
}

#[test]
fn image_reliefs_map_white_to_the_top() {
    // Left half white, right half black: 40 x 20 mm, 3 mm deep.
    let g = Gray { w: 200, h: 100, px: (0..20000).map(|k| if k % 200 < 100 { 65535 } else { 0 }).collect(), deep: false };
    let r = ImageRelief { place: ImagePlace { image: "x.png".into(), width: 40.0, x: 10.0, y: 5.0, invert: false }, depth: 3.0 };
    let hm = r.heightmap(&g, 0.5, 0.0, 3.0).unwrap();
    assert!((hm.sample(15.0, 15.0) - 0.0).abs() < 1e-9);
    assert!((hm.sample(45.0, 15.0) + 3.0).abs() < 1e-9);
    assert!((hm.floor + 3.0).abs() < 1e-9);
    // Inverted: the other way round.
    let inv = ImageRelief { place: ImagePlace { invert: true, ..r.place.clone() }, ..r.clone() };
    let hi = inv.heightmap(&g, 0.5, 0.0, 3.0).unwrap();
    assert!((hi.sample(15.0, 15.0) + 3.0).abs() < 1e-9 && hi.sample(45.0, 15.0).abs() < 1e-9);
}

#[test]
fn photo_grooves_follow_darkness() {
    // A ramp from black (left) to white (right).
    let g = Gray { w: 100, h: 50, px: (0..5000).map(|k| ((k % 100) as f64 / 99.0 * 65535.0) as u16).collect(), deep: false };
    let p = PhotoParams {
        tool: Tool { kind: ToolKind::VBit, angle_deg: 90.0, ..Tool::default() },
        place: ImagePlace { image: "p.png".into(), width: 50.0, x: 0.0, y: 0.0, invert: false },
        line_spacing: 1.0,
        ..Default::default()
    };
    // Black depth: grooves 1 mm apart just meet, 0.5 mm deep with a 90 degree bit.
    assert!((p.black_depth() - 0.5).abs() < 1e-9);
    let op = photo_vcarve(&g, &p).unwrap();
    let cuts: Vec<[f64; 3]> = op.passes[0].moves.iter().filter(|m| !m.rapid && m.to[2] < 0.0).map(|m| m.to).collect();
    assert!(cuts.iter().all(|q| q[2] >= -0.5 - 1e-9));
    // Deeper on the left (dark) than on the right.
    let depth_at = |x: f64| cuts.iter().filter(|q| (q[0] - x).abs() < 1.0).map(|q| -q[2]).fold(0.0, f64::max);
    assert!(depth_at(0.5) > 0.45 && depth_at(48.0) < 0.05, "{} {}", depth_at(0.5), depth_at(48.0));
    // 25 lines across 25 mm... rapids stay above the stock.
    assert!(op.passes[0].moves.iter().filter(|m| m.rapid).all(|m| m.to[2] > 0.0));
    let ys: std::collections::BTreeSet<i64> = cuts.iter().map(|q| (q[1] * 100.0).round() as i64).collect();
    assert_eq!(ys.len(), 25);
}

#[test]
fn kept_images_are_only_those_in_use() {
    let g = Gray { w: 10, h: 10, px: vec![1000; 100], deep: false };
    let mut kept = serde_json::Value::Null;
    for k in 0..4 {
        // Toolpaths use i0 and the newest image.
        let key = image_key(&format!("i{k}.png"));
        let v = keep_image(&kept, &key, &g, &[image_key("i0.png")]);
        carvepath_engine::store::apply(&mut kept, &v);
    }
    let keys: Vec<&str> = kept[IMAGES_KEY]["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    assert_eq!(keys, vec!["img:i3.png", "img:i0.png"]);
    assert_eq!(kept.as_object().unwrap().len(), 1 + 2);
    assert!(kept.as_object().unwrap().values().all(|v| v.to_string().len() < 65536));
    assert_eq!(kept_image(&kept, "img:i0.png"), Some(Gray::decode_kept(&g.encode()).unwrap()));
    assert!(kept_image(&kept, "img:i1.png").is_none());
    // A big image is shrunk to fit what is left of the budget.
    let big = Gray { w: 2000, h: 2000, px: (0..4_000_000u32).map(|k| (k.wrapping_mul(2654435761) >> 16) as u16).collect(), deep: true };
    let budget = budget_for(&kept, &[image_key("i0.png")]);
    let small = for_keeping(&big, budget);
    assert!(small.encode()["z"].as_str().unwrap().len() <= budget && small.w < 2000);
}

#[test]
fn big_blobs_are_split_and_rejoined() {
    let mut meta = serde_json::json!({ "other.tool": { "a": 1 } });
    let big: String = (0..200_000).map(|i| (b'a' + (i % 26) as u8) as char).collect();
    let v = carvepath_engine::store::put(&meta, "org.x.blobs", "one", &big, 3, 1_000_000);
    carvepath_engine::store::apply(&mut meta, &v);
    assert!(meta.as_object().unwrap().values().all(|v| v.to_string().len() < 65536));
    assert_eq!(carvepath_engine::store::get(&meta, "org.x.blobs", "one").as_deref(), Some(big.as_str()));
    // Replaced by a shorter one: the extra chunks go.
    let v = carvepath_engine::store::put(&meta, "org.x.blobs", "one", "short", 3, 1_000_000);
    carvepath_engine::store::apply(&mut meta, &v);
    assert_eq!(carvepath_engine::store::get(&meta, "org.x.blobs", "one").as_deref(), Some("short"));
    assert_eq!(meta.as_object().unwrap().len(), 3);
    assert_eq!(meta["other.tool"]["a"], 1);
}

#[test]
fn legacy_images_move_to_the_new_key_in_one_step() {
    use carvepath_engine::image::LEGACY_IMAGES_KEY;
    let g = Gray { w: 10, h: 10, px: vec![1000; 100], deep: false };
    // A design from before the rename keeps two images under the legacy key.
    let mut meta = serde_json::Value::Null;
    for k in 0..2 {
        let key = image_key(&format!("i{k}.png"));
        let v = carvepath_engine::store::put(&meta, LEGACY_IMAGES_KEY, &key, &g.encode().to_string(), usize::MAX, usize::MAX);
        carvepath_engine::store::apply(&mut meta, &v);
    }
    let before = meta.to_string().len();
    let (after, values) = carvepath_engine::store::migrate(&meta, LEGACY_IMAGES_KEY, IMAGES_KEY);
    let mut applied = meta.clone();
    carvepath_engine::store::apply(&mut applied, &values);
    assert_eq!(applied, after);
    assert!(after.get(LEGACY_IMAGES_KEY).is_none());
    assert!(after.as_object().unwrap().keys().all(|k| !k.starts_with(LEGACY_IMAGES_KEY)));
    for k in 0..2 {
        assert!(kept_image(&after, &image_key(&format!("i{k}.png"))).is_some());
    }
    // Moved, not copied: about the same size as before.
    assert!(after.to_string().len() < before + 200);
    // Nothing to move: no values.
    assert!(carvepath_engine::store::migrate(&after, LEGACY_IMAGES_KEY, IMAGES_KEY).1.is_empty());
}

#[test]
fn names_whose_hashes_meet_keep_their_own_chunks() {
    use carvepath_engine::store::{apply, get, put};
    let key = "org.x.blobs";
    let mut meta = serde_json::Value::Null;
    let v = put(&meta, key, "two", "first data", 3, 1_000_000);
    apply(&mut meta, &v);
    // Another name now holds the slot "two" hashes to, as a hash collision would leave it.
    meta[key]["entries"][0]["name"] = "other".into();
    let v = put(&meta, key, "two", "second data", 3, 1_000_000);
    apply(&mut meta, &v);
    assert_eq!(get(&meta, key, "other").as_deref(), Some("first data"));
    assert_eq!(get(&meta, key, "two").as_deref(), Some("second data"));
    // Kept again, "two" stays in its own slot.
    let slot = |m: &serde_json::Value| m[key]["entries"].as_array().unwrap().iter().find(|e| e["name"] == "two").unwrap()["slot"].clone();
    let before = slot(&meta);
    let v = put(&meta, key, "two", "third", 3, 1_000_000);
    apply(&mut meta, &v);
    assert_eq!(slot(&meta), before);
    assert_eq!(get(&meta, key, "other").as_deref(), Some("first data"));
    assert_eq!(get(&meta, key, "two").as_deref(), Some("third"));
}
