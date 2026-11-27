# vcarve-core

V-carve toolpaths from closed 2D profiles, as the engine for a SolidCraft plugin.

Input is SolidCraft's `sketch.inspect` reply (its `curves` and `profiles`).
Output is G-code (GRBL / LinuxCNC, mm, Z0 = top of stock) and an SVG preview.

## Use

```
cargo build --release
./target/release/vcarve tests/data/ob_sketch.json out/Ob 60 3   # 60° bit, 3 mm max depth
cargo test --release
```

## How it works

1. Each profile's curves (lines, conics, arcs, circles) are flattened and joined into loops.
   Profiles nested an odd number of times (the counter of an "O") are not carved.
2. The region's boundary is triangulated (constrained Delaunay, `spade`). Joining the
   circumcentres of adjacent interior triangles approximates the medial axis.
3. Depth at each axis point = distance to the nearest edge / tan(bit angle / 2), capped at
   `max_depth`. Short noise spurs are pruned, chains are simplified and ordered, and passes
   that meet end to end are cut without lifting.

## Not done yet

- Flat-bottom clearing where `max_depth` caps the cut (the cap is applied, but the wide area
  is not pocketed with a flat end mill).
- Start depth (for inlays), ramped entries, and post-processors other than GRBL-style.
- The SolidCraft plugin wrapper (needs the plugin WIT interface from the app).
