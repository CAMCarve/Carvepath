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
build=(cargo build --release --target "$target" -p carvepath-plugin -p carvepath-exporter)
if rustup target list --installed 2>/dev/null | grep -qx "$target"; then
  "${build[@]}"
else
  RUSTC_BOOTSTRAP=1 "${build[@]}" -Zbuild-std=std,panic_abort
fi

out=target/$target/release
rm -rf dist && mkdir -p dist/carvepath dist/carvepath-exporter
wasm-tools component new "$out/carvepath_plugin.wasm" -o dist/carvepath/carvepath.wasm
wasm-tools component new "$out/carvepath_exporter.wasm" -o dist/carvepath-exporter/carvepath-exporter.wasm
# ui.json holds the panels the plugin declares, layouts included. The manifest's runtime.ui names
# the same panels with each layout in its own file (layouts/<panel id>.json, outside the 128 KiB),
# written here from ui.json, so the two can't drift.
python3 - <<'PY' || exit 1
import json, os, sys
ui = json.load(open("packaging/plugin/ui.json"))
manifest = json.load(open("packaging/plugin/plugin.json"))["runtime"]["ui"]
strip = lambda p: {k: v for k, v in p.items() if k != "layout"}
files = [{**strip(p), "layout": {"file": f"layouts/{p['id']}.json"}} for p in ui["panels"]]
if manifest != {**ui, "panels": files}:
    sys.exit("packaging/plugin/plugin.json runtime.ui doesn't match packaging/plugin/ui.json: "
             "the same panels, each with \"layout\": {\"file\": \"layouts/<panel id>.json\"}")
os.makedirs("dist/carvepath/layouts")
for p in ui["panels"]:
    json.dump(p["layout"], open(f"dist/carvepath/layouts/{p['id']}.json", "w"), separators=(",", ":"), ensure_ascii=False)
PY
# Every $ref must resolve (SolidCraft refuses the install otherwise), and every shared definition
# must be used (an unused one only costs manifest bytes).
python3 -B tools/manifest.py --check || exit 1
# Packaged manifests are minified: SolidCraft takes at most 128 KiB (64 KiB before 0.59.0),
# checked before it inlines the shared field definitions (`$defs`, see tools/manifest.py).
python3 -c "import json,sys; json.dump(json.load(open(sys.argv[1])), open(sys.argv[2], 'w'), separators=(',', ':'), ensure_ascii=False)" packaging/plugin/plugin.json dist/carvepath/plugin.json
test "$(wc -c < dist/carvepath/plugin.json)" -le 131072 || { echo "dist/carvepath/plugin.json is over 128 KiB" >&2; exit 1; }
echo "dist/carvepath/plugin.json: $(wc -c < dist/carvepath/plugin.json | tr -d ' ') of 131072 bytes"
cp -r packaging/plugin/icons dist/carvepath/
cp packaging/exporter/plugin.json dist/carvepath-exporter/
cp -r packaging/exporter/icons dist/carvepath-exporter/

# The manifest names its component; refuse to package a mismatch.
for p in carvepath carvepath-exporter; do
  module=$(python3 -c "import json,sys; print(json.load(open(sys.argv[1]))['runtime']['module'])" "dist/$p/plugin.json")
  test -f "dist/$p/$module" || { echo "dist/$p/plugin.json names $module, which was not built" >&2; exit 1; }
  extra=(); for d in icons layouts; do [ -d "dist/$p/$d" ] && extra+=("$d"); done
  (cd "dist/$p" && zip -qXr "../$p.zip" plugin.json "$module" "${extra[@]}")
done
ls -l dist/*.zip
