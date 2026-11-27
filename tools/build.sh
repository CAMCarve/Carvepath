#!/bin/bash
set -e
cd /home/claude/vcarve-plugin
if ! RUSTC_BOOTSTRAP=1 cargo build -q --release --target wasm32-unknown-unknown -Zbuild-std=std,panic_abort > /tmp/build.log 2>&1; then grep -E "^error" -A8 /tmp/build.log | head -40; echo BUILD FAILED; exit 1; fi
wasm-tools component new target/wasm32-unknown-unknown/release/vcarve_plugin.wasm -o /mnt/user-data/outputs/vcarve-pkg/vcarve.wasm
ls -la /mnt/user-data/outputs/vcarve-pkg/vcarve.wasm | awk '{print $5" bytes"}'
