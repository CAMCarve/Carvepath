#!/usr/bin/env bash
# Build the Carvepath plugin and its G-code exporter as WebAssembly components and
# package each as an installable .zip in dist/.
#
# Needs: a Rust toolchain with the wasm32-unknown-unknown target
# (`rustup target add wasm32-unknown-unknown`) and wasm-tools (`cargo install wasm-tools`).
# Without the installed target it falls back to building std from source, which needs
# the rust-src component.
set -euo pipefail
cd "$(dirname "$0")/.."

target=wasm32-unknown-unknown
build=(cargo build --release --target "$target" -p carvepath-plugin -p carvepath-gcode)
if rustup target list --installed 2>/dev/null | grep -qx "$target"; then
  "${build[@]}"
else
  RUSTC_BOOTSTRAP=1 "${build[@]}" -Zbuild-std=std,panic_abort
fi

out=target/$target/release
rm -rf dist && mkdir -p dist/carvepath dist/carvepath-gcode
wasm-tools component new "$out/carvepath_plugin.wasm" -o dist/carvepath/carvepath.wasm
wasm-tools component new "$out/carvepath_gcode.wasm" -o dist/carvepath-gcode/carvepath-gcode.wasm
# The manifest's runtime.ui is the panels file the plugin declares from: they must match.
python3 -c "import json,sys; sys.exit(json.load(open('packaging/plugin/plugin.json'))['runtime']['ui'] != json.load(open('packaging/plugin/ui.json')))" \
  || { echo "packaging/plugin/plugin.json runtime.ui differs from packaging/plugin/ui.json" >&2; exit 1; }
# Packaged manifests are minified: SolidCraft takes at most 64 KiB.
python3 -c "import json,sys; json.dump(json.load(open(sys.argv[1])), open(sys.argv[2], 'w'), separators=(',', ':'), ensure_ascii=False)" packaging/plugin/plugin.json dist/carvepath/plugin.json
test "$(wc -c < dist/carvepath/plugin.json)" -le 65536 || { echo "dist/carvepath/plugin.json is over 64 KiB" >&2; exit 1; }
cp -r packaging/plugin/icons dist/carvepath/
cp packaging/exporter/plugin.json dist/carvepath-gcode/
cp -r packaging/exporter/icons dist/carvepath-gcode/

# The manifest names its component; refuse to package a mismatch.
for p in carvepath carvepath-gcode; do
  module=$(python3 -c "import json,sys; print(json.load(open(sys.argv[1]))['runtime']['module'])" "dist/$p/plugin.json")
  test -f "dist/$p/$module" || { echo "dist/$p/plugin.json names $module, which was not built" >&2; exit 1; }
  extra=(); [ -d "dist/$p/icons" ] && extra=(icons)
  (cd "dist/$p" && zip -qXr "../$p.zip" plugin.json "$module" "${extra[@]}")
done
ls -l dist/*.zip
