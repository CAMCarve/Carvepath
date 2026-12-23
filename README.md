# Carvepath

> **Deprecated.** Carvepath is no longer developed: CNC routing for SolidCraft has moved to
> **Routing**, a specialty tab built into SolidCraft. See [Routing's README](https://github.com/CAMCarve/routing#install) to install it, and for how to bring a
> design's Carvepath toolpaths across. No new features, fixes or releases will follow 0.5.0, and
> existing installs keep working as they are. The code stays here under its licence.

Cut your [SolidCraft](https://github.com/tangency-labs/solidcraft) designs on a CNC router: set up
the job and tools, add toolpaths, and export G-code. Carvepath is a pair of SolidCraft plugins; the
toolpaths are kept in the design and written out as G-code files, each named after its toolpaths.

> **Alpha software.** Carvepath is new and still changing. It comes with no warranty and no
> guarantee that it is fit for any purpose, and you use it at your own risk. A CNC machine can
> damage itself, your work and you: check every program before you run it. See
> [Disclaimer](#disclaimer).

Carvepath is an independent project. It is not part of SolidCraft and is not endorsed by
Tangency Labs or by any CAM vendor.

## Install

Carvepath is two SolidCraft plugins, released from two repositories:

| Plugin | What it does | Install from |
| --- | --- | --- |
| **Carvepath** (`carvepath`) | The toolpath commands, Job and Machine Setup, the Tool Database and Toolpaths panels | `CAMCarve/Carvepath` |
| **Export G-code** (`carvepath-exporter`) | The Export G-code button (also File › Export) | `CAMCarve/carvepath-exporter` |

SolidCraft allows one kind of entry per plugin, so the exporter can't live inside Carvepath.
Install both:

1. In SolidCraft, open **Preferences › Plugins** and choose **Install from URL…**.
2. Paste `CAMCarve/Carvepath` and choose **Review package**.
3. The review screen asks for two folders. Choose them with **Browse…**:
   - **images** (read): where Photo V-carve and image reliefs read their pictures from.
   - **library** (read and write): where tool databases are kept, one `.json` file each.
4. Choose **Install**.
5. Repeat with `CAMCarve/carvepath-exporter`. It asks for no folders.

SolidCraft then offers each plugin's new versions on its card in Preferences › Plugins.

Carvepath needs SolidCraft 0.62.0 or newer: its Tool dropdowns list the tools by name (0.61.0),
and its buttons without settings run without an empty dialog (0.62.0). Older releases refuse to
install it. The Export G-code plugin still runs on 0.59.0 and newer.

To install a .zip you built or downloaded instead, use **Install plugin…** in the same place,
or the `plugin.install` command (with `"dry_run": true` first, then again with the `approval`
and `archive` hashes it returns).

## Where the commands are

In SolidCraft's **Model** tab, the **Plugins** group holds Carvepath's five families and two buttons:

| Family | Commands |
| --- | --- |
| **Setup** | [Job Setup, Machine Setup](#job-and-machine-setup), [Tool Database](#tool-database) |
| **Cut** | [Toolpaths](#toolpaths): Profile, Pocket, Drilling, Chamfer, Thread Milling |
| **Carve** | [Toolpaths](#toolpaths): V-carve, Inlay, Quick Engrave, Fluting, Prism, Photo V-carve |
| **Relief** | [Toolpaths](#toolpaths): 3D Roughing, 3D Finishing |
| **Laser** | [Laser Profile](#laser-cutting-experimental) (experimental) |
| **Toolpaths** (button) | The [Toolpaths panel](#toolpaths-panel) |
| **Export G-code** (button) | [Export](#export): writes the G-code files |

Every command is also in the **Plugins** menu, and Export G-code is also in **File › Export**.

## Job and machine setup

The **Setup** family holds what every toolpath shares, in two forms with no setting in both:
**Job Setup** is the material and where it is; **Machine Setup** is the machine and the G-code.
Both are kept in the design and used by Export G-code, and reopening either shows the design's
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
whose sketch is on the underside (facing down) cuts side 2. Export writes a set of files for each
side, with side 2 mirrored for the flip. It also warns, at the top of a side's first file, when a
toolpath cuts into the bed or runs off the material.

Toolpaths are always defined in design coordinates with Z0 on the face they cut, so changing the
setup never means redoing them.

**Machine Setup** (lengths in the job's units):

- **Rapid Z gaps**: clearance (Z1) for rapid moves, and plunge (Z2): rapid down to Z2, then feed.
- **Home / start position**: X, Y and the Z gap above the material, and whether to return there.
- **Post processor**: the G-code's units (mm or inch, whatever the job's units), M0 or T.. M6
  tool changes, and the spindle start: pause for Continue, wait a set time, or go on.

Every choice in both forms shows a small picture of each option.

## Tool Database

Tool databases hold exact tool geometry and cutting data. Each is a `.json` file in the
**library** folder you chose at install, so it can be backed up, shared and edited outside
SolidCraft. Each design records which database it uses.

**Setup › Tool Database** loads one for the design:

- **Open** a database in the library folder by name. The hint lists the ones loaded before.
- **New**, from the starter set of end mills, ball noses, V-bits, engravers and drills.
- **Import** one from another folder: pick the folder with **Browse…** and name the file.
  Carvepath copies it into the library folder (it won't overwrite a different file of that name).

The **Tool Database** panel then shows that database. It stays hidden until one is loaded:

- **The tool list**, in groups (End Mills, Ball Nose, Tapered Ball Nose, V-Bits, Engraving,
  Drills), with each tool's number and diameter. Click a group to fold it. **Find** narrows the
  list as you type: every word must appear in a tool's name, notes, group, type or number
  (`1/4" compression`, `T5`).
- **New tool**, **Edit**, **Copy** and **Delete**. New tools and copies take the next free tool
  number. Delete moves a tool to *Deleted tools*; deleting it from there removes it for good.
- **Material** and **Machine**: which cutting data the toolpath forms use. Type a new name to add
  one; the choice is kept in the design.

**Edit** (or double-clicking a tool) opens the **Edit Tool** dialog:

- **Tool**: name, type, units, group (type a new group name to start a group) and tool number.
  Each tool's sizes and feeds are shown and typed in its own units: millimetres or inches (a
  tool named "1/4 in ..." starts in inches). Type decimals or fractions, with a unit to override
  the tool's: `0.25`, `1/4`, `1 1/4`, `1/4"`, `6mm`.
- **Geometry**: diameter, angle, tip diameter, tip radius, corner radius, flutes and flute length.
  End mill, ball nose, bull nose, tapered ball nose, V-bit, drill and thread mill shapes are
  modelled exactly, so 3D finishing and V-carving use the real cutter profile.
- **Cutting data** for the material and machine: pass depth, stepover, spindle rpm, feed and
  plunge, with the chip load worked out (feed / (rpm × flutes)).

Apply saves only the fields you changed, so a size shown rounded keeps its exact value.

## Toolpaths

The **Cut**, **Carve** and **Relief** families each make a toolpath from a sketch, a body or an
image. The toolpath is kept in the design and drawn as a 3D sketch.

| Family | Toolpath | From | What it cuts |
| --- | --- | --- | --- |
| Cut | Profile | Sketch | Around a shape (outside, inside or on the line), with ramps, holding tabs and a final pass |
| Cut | Pocket | Sketch | The inside of a shape, in offset loops or raster lines, with a final pass on the walls |
| Cut | Drilling | Sketch | Circles, with pecks and dwell |
| Cut | Chamfer | Sketch | A bevel along an edge with a V-bit |
| Cut | Thread Milling | Sketch | Internal or external threads on circles |
| Carve | V-carve | Sketch | Letters and shapes with a V-bit, depth from the shape's width; optional flat-floor clearing with an end mill |
| Carve | Inlay | Sketch | A V-carved pocket and its mirrored plug, sized to fit each other |
| Carve | Quick Engrave | Sketch | Along the lines, with an optional fill |
| Carve | Fluting | Sketch | Along open lines, ramped in and out |
| Carve | Prism | Sketch | Bevelled, faceted letters and shapes |
| Carve | Photo V-carve | Image | V-bit grooves whose width shades a photo |
| Relief | 3D Roughing | Body or image | Z-level clearing down to a mesh, solid or grayscale relief, leaving an allowance |
| Relief | 3D Finishing | Body or image | Raster passes over the surface; an image is a relief, white high and black deep |

Every toolpath form is laid out the same way:

1. **Name** of the toolpath, and of its G-code file. It shows the next free name (Profile 2)
   until you type another; an existing toolpath's name replaces that toolpath.
2. **What to cut**, picked in the view: closed profiles (Profile, Pocket, V-carve, Inlay, Chamfer,
   Prism), circles (Drilling, Thread Milling), lines (Fluting), or both (Quick Engrave); a body for
   3D toolpaths. Only what is picked is cut, each shape with its own holes, whatever else is in the
   sketch.
3. **Tool**: a dropdown of the Tool Database's tools this toolpath can use, by number and name
   ("T2 - 1/4 in end mill"), starting with the tool picked in the Tool Database panel. Only tools
   with a tool number are listed; **None** uses the settings below as they are.
4. The toolpath's own settings.
5. **Customizable Tool Settings**: the tool's sizes, speeds and feeds, filled from the library;
   change one to override it for this toolpath. Click the heading to fold it away.

Lengths and feeds are in the Job Setup's units. G-code uses the library's tool number in
`T.. M6` changes and names the tool in its comments. A Vectric `.vtdb` importer is planned.

## Laser cutting (experimental)

> **Experimental.** Laser cutting is new and hasn't been run on a real laser yet. Its settings,
> files and behaviour may change between releases. Check every file in a preview, frame it, try it
> on scrap, and never leave the laser unwatched.

**Laser Profile** (the **Laser** family) cuts round closed shapes with a diode laser such as the
xTool D1 Pro. It is a profile, not engraving. The cut runs outside, inside or on the line, offset by
half the tool's **kerf**. Holes are cut before the outline round them, so a part never drops out
before its holes. Each shape gets **Passes** at **Power** (%) and **Speed**, either each pass round
every shape in turn or every pass on one shape before the next. **Bridges** (a number per shape, or
spaced along the cut) leave short uncut lengths that hold parts in the sheet.

Pick a **Laser** tool from the Tool Database (the starter database has the D1 Pro as T90, with
settings for softwood, hardwood and MDF), or set the values on the form. Laser programs have no Z
moves, so set the focus by hand. Machine Setup › Laser sets how they are written:

- the S value for full power (1000 on the D1 Pro)
- M4 dynamic or M3 constant power
- M17 at the start, which the D1 Pro needs to run a file offline
- M8/M9 for air assist (off by default: on some D1 Pro firmware M8 changes the power)
- the return to X0 Y0 at the end

Export never mixes laser and router moves in one file. Laser files are `.gcode`. A whole-job export
of a job that uses both machines gets one file for each run of one machine, the laser's named
"<name> laser". **Name the laser file tmp.gcode** names it for the D1 Pro's offline mode (TF card
or Wi-Fi). A laser file says where the material is (`( Material: … )`), so a sender can show the
job on it.

To send a laser file over USB, **Carvepath Laser** (`apps/laser`, also experimental) is a small
macOS app built from source with `bash tools/bundle-laser.sh`; see
[its README](apps/laser/README.md).

## Toolpaths panel

The **Toolpaths** button opens a panel (it stays out of the way until then): the design's
toolpaths in cutting order (the order Export G-code writes them), each with its type, tool and
depth. Double-click a toolpath (or click it, then **Edit**) to reopen its form filled in as it was
made; **Apply** replaces it, keeping its place in the list (a new name makes a copy instead). Click
a toolpath, then **Move up**, **Move down** or **Delete** (which also removes its drawing).
Deleting a toolpath's drawing ("<name> toolpath") from the browser deletes the toolpath too, and
undoing that brings it back; the panel shows it at the next Carvepath command. Scripts can list,
move, remove and clear toolpaths through the `toolpaths-manage` entry.

Its **Time** column is each toolpath's cut time, and the **Total** row the whole job's. **Status**
says whether a toolpath still matches the design: **Changed: Redraw** once its sketch or body, or
the Job or Machine Setup, has changed since it was made. Click it, then **Redraw**, to make it
again from its settings, or press **Redraw changed** for all of them. Exported G-code
is always made from the design as it is; only the drawing and time go stale. The status is checked
whenever a Carvepath command runs (press **Toolpaths** to check now), and is blank for toolpaths
made before 0.2.4 until they are redrawn.

## Export

Export the program with the **Export G-code** button (or **File › Export**), into a folder or a
.zip. Each file is named after its toolpaths, as named when they were made ("Profile 1", unless
you gave another name). The dialog's **Files** choice says how the toolpaths are split:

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

Machine Setup › Controller picks the G-code's dialect:

| Controller | Files | What differs |
| --- | --- | --- |
| GRBL, grblHAL, FluidNC, Buildbotics | `.nc` | The default, and what earlier versions wrote |
| Mach3, Mach4, UCCNC | `.tap` | `G43 H..` after `T.. M6`. Dwells (`G4 P`) are in seconds, so set the General Config to read them in seconds |
| Masso | `.nc` | Dwells written in milliseconds (the Wait is still typed in seconds); `T.. M6` lets Masso measure the tool |
| LinuxCNC | `.ngc` | `G43 H..` after `T.. M6`; ends with `M2` |
| Marlin (MPCNC, LowRider) | `.gcode` | `;` comments, one command a line, `M117` messages, no `M6` (tool changes pause) and no `M30`. Arcs need Marlin's `ARC_SUPPORT`, and `M3` its spindle feature |

Only GRBL output has been run on a machine (a Onefinity with the Buildbotics controller). The
others follow each controller's documentation: check a program in the air before cutting, and
please report what you find.

The G-code is in millimetres or inches (Machine Setup),
with Z0 on the material's top or the machine bed (Job Setup). Curves such as rounded profile
corners are written as arcs (G2/G3, helical when the tool ramps down), not as many short lines.
After each spindle start the program pauses (M0) with a message until you press Continue, since the
controller can't tell when the spindle is up to speed; Machine Setup › Spindle start can wait a set
time (G4) instead, or go straight on.

## Build

```
rustup target add wasm32-unknown-unknown
cargo install wasm-tools
./tools/package.sh          # writes dist/carvepath.zip and dist/carvepath-exporter.zip
cargo test -p carvepath-engine -p carvepath-plugin -p carvepath-exporter
```

A native `cargo build` of the two plugin crates fails at link time; only their wasm build (which
`package.sh` makes) is meant to link.

**Releasing.** Both plugins share one version. Set it in `packaging/plugin/plugin.json` and
`packaging/exporter/plugin.json`, give CHANGELOG.md a `## X.Y.Z` section, then push a tag `vX.Y.Z`.
The Release workflow checks the three agree, tests and packages, and publishes `carvepath.zip`
here and `carvepath-exporter.zip` in `CAMCarve/carvepath-exporter`, each with the changelog's
section as its notes.

| Folder | What it is |
| --- | --- |
| `crates/engine` | The toolpath engine, plain Rust with no SolidCraft dependency |
| `crates/plugin` | The Carvepath plugin: commands, forms, setup and panels |
| `crates/exporter` | The Export G-code plugin |
| `packaging` | The two plugins' manifests, icons, and the panel layouts (`plugin/ui.json`) |
| `tools` | Packaging, and a Python checker that simulates a program against a height map |

## Known limitations

These come from what SolidCraft's plugin interface allows today:

- **Toolpaths are drawn as 3D sketches** in the browser ("Profile 1 toolpath"), not as an overlay
  in the 3D view: plugins can't draw in the view yet.
- **Dropdowns can't list the design's own names**, such as its toolpaths, so the export dialog
  takes toolpath names as typed text.
- **Panels open 320 px tall** and don't grow to fit their content; drag them taller.
- **Panels refresh only when a Carvepath command runs**, not after other edits to the design.
- **Form sections always start unfolded.**
- **A ribbon command always opens a dialog**, even one with no fields (Toolpaths).
- **A design's toolpath forms can't remember a toolpath by anything but its name**: renaming a
  toolpath in its form makes a copy.
- **Rotary jobs** and a Vectric `.vtdb` tool importer are planned, not built.

Designs made with the earlier V-Carve plugin still open: Carvepath reads their toolpath list and
kept images, and saves the list under its own name the next time it changes.

## Disclaimer

Carvepath is **alpha software**: an early release, still being tested and changed. Expect bugs,
and expect files and settings to change between versions.

It is provided **"as is", without warranty of any kind**, express or implied, including any
warranty of merchantability, fitness for a particular purpose or non-infringement, as the Apache
License 2.0 below says in full. **You use it entirely at your own risk.** The authors are
not liable for any damage or loss that comes from using it, including damage to your machine,
tools, material or workplace, and injury.

CNC routers are dangerous machines. G-code from Carvepath, as from any CAM software, can be wrong:
a wrong depth, feed, tool or position, or a move through a clamp. Before you run a program:

- Check the setup it was made with: units, Z zero, XY datum, material size and the tools.
- Preview the G-code in your controller or a G-code viewer, and check its depths and extents.
- Run the first pass of a new job in the air or in scrap, at a low feed override.
- Wear eye and hearing protection, keep clear of the cutter, and stay at the machine with a hand
  near the stop.

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE). `wit/plugin.wit` is SolidCraft's
plugin interface, copyright the SolidCraft maintainers, used under the same licence.
