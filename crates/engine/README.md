# carvepath-engine

V-carve toolpaths from closed 2D profiles, as the engine for a SolidCraft plugin.

Input is SolidCraft's `sketch.inspect` reply (its `curves` and `profiles`).
Output is G-code (GRBL / LinuxCNC, mm, Z0 = top of stock) and an SVG preview.

## Use

```
cargo build --release -p carvepath-engine
./target/release/carvepath tests/data/ob_sketch.json out/Ob 60 3   # 60° bit, 3 mm max depth
cargo test -p carvepath-engine
```

## How it works

1. Each profile's curves (lines, conics, arcs, circles) are flattened and joined into loops.
   Profiles nested an odd number of times (the counter of an "O") are not carved.
2. The region's boundary is triangulated (constrained Delaunay, `spade`). Joining the
   circumcentres of adjacent interior triangles approximates the medial axis.
3. Depth at each axis point = distance to the nearest edge / tan(bit angle / 2), capped at
   `max_depth`. Short noise spurs are pruned, chains are simplified and ordered, and passes
   that meet end to end are cut without lifting.

## Beyond V-carving

The engine also computes the other toolpaths listed in the top-level README: profiles, pockets,
drilling, chamfers, engraving, fluting, prisms, thread milling, inlays, 3D roughing and finishing
from a height map, image reliefs and photo V-carving, and writes a whole job as one program.
