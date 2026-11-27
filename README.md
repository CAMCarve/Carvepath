# Carvepath

CNC router toolpaths for [SolidCraft](https://github.com/tangency-labs/solidcraft), as a plugin.
Carvepath keeps a list of toolpaths in the design and writes them out as one G-code program.

Carvepath is an independent project. It is not part of SolidCraft and is not endorsed by
Tangency Labs or by any CAM vendor.

## Toolpaths

| From | Toolpath | What it cuts |
| --- | --- | --- |
| Sketch | V-carve | Letters and shapes with a V-bit, depth from the shape's width; optional flat-floor clearing with an end mill |
| Sketch | Inlay | A V-carved pocket and its mirrored plug, sized to fit each other |
| Sketch | Profile | Around a shape (outside, inside or on the line), with ramps and holding tabs |
| Sketch | Pocket | The inside of a shape, in offset loops or raster lines |
| Sketch | Drilling | Circles, with pecks and dwell |
| Sketch | Chamfer | A bevel along an edge with a V-bit |
| Sketch | Quick Engrave | Along the lines, with an optional fill |
| Sketch | Fluting | Along open lines, ramped in and out |
| Sketch | Prism | Bevelled, faceted letters and shapes |
| Sketch | Thread Milling | Internal or external threads on circles |
| Body | 3D Roughing | Z-level clearing down to a mesh or solid, leaving an allowance |
| Body | 3D Finishing | Raster passes over the surface |
| Image | 3D Roughing and Finishing | A grayscale image as a relief: white high, black deep |
| Image | Photo V-carve | V-bit grooves whose width shades a photo |

The G-code is for GRBL and LinuxCNC style controllers: millimetres, Z0 at the top of the stock.

## Install

Carvepath is two plugins: `carvepath` (the toolpath commands) and `carvepath-gcode` (the
G-code exporter). Build them (below), or take the .zip files from a release.

Install each .zip with SolidCraft's `plugin.install` command (from the command search or over MCP):
first with `"dry_run": true` to review it, then again with the `approval` and `archive` hashes
that dry run returns. Image toolpaths read images from one folder you grant at install, named
`images`.

The commands appear as buttons in the Model tab's Plugins group. Export the program with
**File › Export › Carvepath G-code**.

## Job and machine setup

The **Setup** family holds what every toolpath shares. Job Setup and Material Setup are separate
forms, as in Vectric. Both are kept in the design and used by File › Export, and reopening either
shows the design's current values.

**Job Setup**, in the same sections as Vectric's:

- **Job type**: single or double sided (rotary is planned).
- **Job size**: width, height and thickness, in mm or inches. Every Carvepath form then takes the
  job's units (each form also has its own Units choice).
- **Z zero**: the material surface or the machine bed; for double-sided jobs, whether to zero off
  the same side for both.
- **XY datum**: any corner or the centre, with an optional offset.
- **Flip direction** (double sided): end over end or side over side.
- **Material position in the design**: where the material's corner sits in the design.
- **Modeling resolution**: how finely 3D toolpaths sample their model.

Double-sided jobs need no side switching: a toolpath whose sketch faces up cuts side 1, and one
whose sketch is on the underside (facing down) cuts side 2. Export writes one side per file,
with side 2 mirrored for the flip. Export also warns when a toolpath cuts into the bed or runs off
the material.

Toolpaths are always defined in design coordinates with Z0 on the face they cut, so changing the
setup never means redoing them.

**Machine Setup** (to become Material Setup): safe Z, the home position and whether to return
there, mm or inch output, tool changes as a pause (M0, for GRBL) or T.. M6, and a wait after the
spindle starts.

## Build

```
rustup target add wasm32-unknown-unknown
cargo install wasm-tools
./tools/package.sh          # writes dist/carvepath.zip and dist/carvepath-gcode.zip
cargo test -p carvepath-engine
```

| Folder | What it is |
| --- | --- |
| `crates/engine` | The toolpath engine, plain Rust with no SolidCraft dependency |
| `crates/plugin` | The SolidCraft command plugin |
| `crates/exporter` | The SolidCraft G-code exporter |
| `packaging` | The two plugin manifests |
| `tools` | Packaging, and a Python checker that simulates a program against a height map |

## Status

Carvepath works with SolidCraft 0.49.1 today. Next, in this order:

1. Move to SolidCraft's official plugin interface and keep toolpaths in the design's own plugin
   storage, which ends today's size limits on kept images.
2. A docked toolpath panel, then a Carvepath workspace with its own ribbon tabs once SolidCraft
   ships plugin workspaces.
3. Toolpaths drawn in the 3D view instead of as 3D sketches.

Designs made with the earlier V-Carve plugin still open: Carvepath reads their toolpath list and kept
images, and saves the list under its own name the next time it changes.

Always check a program before you run it on a machine.

## License

MIT OR Apache-2.0, at your option. See [LICENSE-MIT](LICENSE-MIT) and
[LICENSE-APACHE](LICENSE-APACHE).
