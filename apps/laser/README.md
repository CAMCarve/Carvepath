# Carvepath Laser

A small macOS app that sends a G-code file to a GRBL laser over USB, with no LightBurn or XCS
needed. Written for the xTool D1 Pro first. The protocol, the checks and the connection loop
live in [`crates/sender`](../../crates/sender), which is tested against a simulated laser.

```sh
bash tools/bundle-laser.sh          # builds dist/Carvepath Laser.app
cargo run --manifest-path apps/laser/Cargo.toml -- --sim some-file.gcode   # try it without a laser
```

- **Open** a file, or drop one on the window. The app shows its size, position, highest power
  and a rough run time, and draws it on the work area.
- **Checks:** a file that looks like a router program (an `S` above full power, tool changes)
  is marked in red, and Start stays off until you tick that you have checked it. A router program
  on a laser fires it at full power on every cutting move.
- **Frame** traces the job's box with the laser off (or at a low power you set).
- **Pause** is GRBL's feed hold; **STOP** (or Esc) resets the controller, which turns the laser
  off at once.
- **Home**, **Unlock** (`$X`), **Laser off** (`M5`), jogging (`$J=`), and a console for typing
  lines such as `$I` or `$$`.
- **Streaming:** one line at a time by default, waiting for each `ok`. Settings › "Fill the
  controller's buffer" switches to GRBL's character counting (smoother on many short moves);
  try it on the machine before relying on it.

It sends the file as it is: it doesn't add `M17`, change power or move the origin.

Not yet checked on a D1 Pro: the baud rate (115200 assumed), whether the firmware answers every
line with `ok` like GRBL, its status report format, `$J=` jogging and `$H` homing.
