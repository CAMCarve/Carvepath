# Carvepath

Cut your [SolidCraft](https://github.com/tangency-labs/solidcraft) designs on a CNC router: set up
the job and tools, add toolpaths, and export G-code. Carvepath is a SolidCraft plugin; the toolpaths
are kept in the design and written out as one G-code program.

Carvepath is an independent project. It is not part of SolidCraft and is not endorsed by
Tangency Labs or by any CAM vendor.

## Toolpaths

The **Toolpaths** button opens a panel: the design's toolpaths in cutting order (the order File ›
Export writes them), each with its type, tool and depth. Double-click a toolpath (or click it, then **Edit**) to reopen
its form filled in as it was made; **Apply** replaces it, keeping its place in the list (a new name
makes a copy instead). Click a toolpath, then **Move up**, **Move down** or **Delete** (which also removes its
drawing). Deleting a toolpath's drawing ("<name> toolpath") from the browser deletes the
toolpath too, and undoing that brings it back. The panel follows every change to the toolpaths. Scripts can still list,
move, remove and clear toolpaths through the `toolpaths-manage` entry.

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

The G-code is for GRBL and LinuxCNC style controllers: millimetres, Z0 at the top of the stock. Curves
such as rounded profile corners are written as arcs (G2/G3, helical when the tool ramps down), not
as many short lines.
After each spindle start the program pauses (M0) with a message until you press Continue, since the
controller can't tell when the spindle is up to speed; Machine Setup › Spindle start can wait a set
time (G4) instead, or go straight on.

## Install

Carvepath is two plugins: `carvepath` (the toolpath commands) and `carvepath-gcode` (the
G-code exporter). Build them (below), or take the .zip files from a release.

Install each .zip with SolidCraft's `plugin.install` command (from the command search or over MCP):
first with `"dry_run": true` to review it, then again with the `approval` and `archive` hashes
that dry run returns. Image toolpaths read images from one folder you grant at install, named
`images`.

The commands appear as buttons in the Model tab's Plugins group. Export the program with
**File › Export › Export G-code**, into a folder or a .zip. Each file is named after its
toolpaths, as named when they were made ("Profile 1", unless you gave another name). The dialog's
**Files** choice says how the toolpaths are split:

- **One per toolpath** (the default): `1 Profile 1.nc`, `2 Pocket 1.nc`, ...
- **One per tool change**: a file for each run of one tool in cutting order, named after the
  toolpaths in it: `1 Profile 1 + Pocket 1.nc`, `2 Profile 2.nc`.
- **One for the whole job**, pausing at each tool change, named by **File name** (empty: the
  design's name).

**Number in cutting order** (on by default) starts each name with its place in the order, so a
folder lists the files in running order. **Toolpaths** (names, comma-separated; empty: all) limits
what is written. A double-sided job gets a set of files for each side (`side 1 - ...`,
`side 2 - ...`). Each file starts the spindle and pauses for you to confirm. Clearances, feeds and
the post come from the Job and Machine Setup and each toolpath; a design with no toolpaths can't
be exported.

## Job and machine setup

The **Setup** family holds what every toolpath shares, in two forms with no setting in both:
**Job Setup** is the material and where it is; **Machine Setup** is the machine and the G-code.
Both are kept in the design and used by File › Export, and reopening either shows the design's
current values.

**Job Setup**, in the same sections as Vectric's:

- **Job type**: single or double sided (rotary is planned).
- **Job size**: width, height and thickness, in mm or inches; sizes take fractions (3/4, 1 1/2)
  and a unit of their own (19 mm). Every Carvepath form then takes the job's units.
- **Z zero**: the material surface or the machine bed; for double-sided jobs, whether to zero off
  the same side for both.
- **XY datum**: any corner or the centre, with an optional offset.
- **Flip direction** (double sided): end over end or side over side.
- **Material position in the design**: where the material's corner sits in the design.
- **Model position in material**: the gap above or below 3D models, which places every 3D
  toolpath's model in the material.
- **Modeling resolution**: how finely 3D toolpaths sample their model.

Double-sided jobs need no side switching: a toolpath whose sketch faces up cuts side 1, and one
whose sketch is on the underside (facing down) cuts side 2. Export writes one side per file,
with side 2 mirrored for the flip; pick the side in the export dialog. Export also warns when a toolpath cuts into the bed or runs off
the material.

Toolpaths are always defined in design coordinates with Z0 on the face they cut, so changing the
setup never means redoing them.

**Machine Setup** (lengths in the job's units):

- **Rapid Z gaps**: clearance (Z1) for rapid moves, and plunge (Z2): rapid down to Z2, then feed.
- **Home / start position**: X, Y and the Z gap above the material, and whether to return there.
- **Post processor**: the G-code's units (mm or inch, whatever the job's units), M0 or T.. M6
  tool changes, and the spindle start: pause for Continue, wait a set time, or go on.

Every choice in both forms shows a small picture of each option.

## Tool Database

**Tool Database** (in the **Setup** family) opens a panel holding exact tool geometry and cutting
data. It is stored as `carvepath-tools.json` in a folder you grant at install (`library`), so it can
be backed up, shared and edited outside SolidCraft. A starter library is written the first time.

The panel docks along the bottom, in four columns side by side:

- **The tool list**, in groups (End Mills, Ball Nose, Tapered Ball Nose, V-Bits, Engraving,
  Drills), with each tool's number and diameter. Click a tool to edit it: it is marked » in the
  list. Click a group to fold it. **Find** narrows the list as you type: every word must appear in
  a tool's name, notes, group, type or number (`1/4" compression`, `T5`). **New tool**, **Copy** and **Delete** work on the tool being
  edited. New tools and copies take the next free
  tool number. Delete moves a tool to *Deleted tools*; deleting it from there removes it for good.
- **Tool**: name, type, units, group (type a new group name to start a group) and tool number.
  Each tool's sizes and feeds are shown and typed in its own units: millimetres or inches (a
  tool named "1/4 in ..." starts in inches). Type decimals or fractions, with a unit to override
  the tool's: `0.25`, `1/4`, `1 1/4`, `1/4"`, `6mm`.
- **Geometry**: diameter, angle, tip diameter, tip radius, corner radius, flutes and flute length.
  End mill, ball nose, bull nose, tapered ball nose, V-bit, drill and thread mill shapes are
  modelled exactly, so 3D finishing and V-carving use the real cutter profile.
- **Cutting data** for a material and machine: pass depth, stepover, spindle rpm, feed and plunge,
  with the chip load worked out (feed / (rpm × flutes)). Type a new material or machine name to
  add one; the choice is kept in the design.

Every toolpath form is laid out the same way:

1. **Name** of the toolpath (empty: a new one, such as Profile 2; an existing name replaces it).
2. **What to cut**, picked in the view: closed profiles (Profile, Pocket, V-carve, Inlay, Chamfer,
   Prism), circles (Drilling, Thread Milling), lines (Fluting), or both (Quick Engrave); a body for
   3D toolpaths. Only what is picked is cut, each shape with its own holes, whatever else is in the
   sketch.
3. **Tool**: a dropdown of tool numbers, only the Tool Database's tools this toolpath can use,
   starting with the tool picked in the Tool Database panel. Its hint names the tool.
4. The toolpath's own settings.
5. **Customizable Tool Settings**: the tool's sizes, speeds and feeds, filled from the library; change
   one to override it for this toolpath. The heading folds away.

Lengths and feeds are in the Job Setup's units. G-code uses the library's tool number in `T.. M6` changes and
names the tool in its comments. A Vectric `.vtdb` importer is planned.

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

Carvepath needs SolidCraft 0.51.1 or later. Next, in this order:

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
