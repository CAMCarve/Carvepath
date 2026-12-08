#!/usr/bin/env bash
# Build Carvepath Laser for macOS: dist/Carvepath Laser.app (unsigned; for this Mac).
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release --manifest-path apps/laser/Cargo.toml
version=$(sed -n 's/^version = "\(.*\)"/\1/p' apps/laser/Cargo.toml | head -1)
app="dist/Carvepath Laser.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp apps/laser/target/release/carvepath-laser "$app/Contents/MacOS/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Carvepath Laser</string>
  <key>CFBundleDisplayName</key><string>Carvepath Laser</string>
  <key>CFBundleIdentifier</key><string>org.camcarve.laser</string>
  <key>CFBundleExecutable</key><string>carvepath-laser</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${version}</string>
  <key>CFBundleVersion</key><string>${version}</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDocumentTypes</key>
  <array><dict>
    <key>CFBundleTypeName</key><string>G-code</string>
    <key>CFBundleTypeRole</key><string>Viewer</string>
    <key>CFBundleTypeExtensions</key><array><string>gcode</string><string>nc</string></array>
  </dict></array>
</dict>
</plist>
PLIST
echo "$app"
