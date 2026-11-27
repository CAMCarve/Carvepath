#!/bin/bash
set -e
cd /home/claude/vcarve-gcode
if ! RUSTC_BOOTSTRAP=1 cargo build -q --release --target wasm32-unknown-unknown -Zbuild-std=std,panic_abort > /tmp/build.log 2>&1; then grep -E "^error" -A8 /tmp/build.log | head -40; echo BUILD FAILED; exit 1; fi
mkdir -p /mnt/user-data/outputs/gcode-pkg
wasm-tools component new target/wasm32-unknown-unknown/release/vcarve_gcode.wasm -o /mnt/user-data/outputs/gcode-pkg/vcarve-gcode.wasm
ls -la /mnt/user-data/outputs/gcode-pkg/vcarve-gcode.wasm | awk '{print $5" bytes"}'
