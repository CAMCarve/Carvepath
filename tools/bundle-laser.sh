#!/usr/bin/env bash
# Build Carvepath Laser for macOS and install it in /Applications (ad-hoc signed; for this Mac).
#   tools/bundle-laser.sh              build and install into /Applications
#   tools/bundle-laser.sh --no-install build only: target/laser/Carvepath Laser.app
# CARVEPATH_LASER_APPS=<folder> installs somewhere else (~/Applications, say).
set -euo pipefail
cd "$(dirname "$0")/.."
install=1
case "${1:-}" in
  --no-install) install=0 ;;
  "") ;;
  *) echo "usage: $0 [--no-install]" >&2; exit 2 ;;
esac
apps="${CARVEPATH_LASER_APPS:-/Applications}"
cargo build --release --manifest-path apps/laser/Cargo.toml
version=$(sed -n 's/^version = "\(.*\)"/\1/p' apps/laser/Cargo.toml | head -1)
# Built outside dist/, which tools/package.sh empties.
app="target/laser/Carvepath Laser.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp apps/laser/target/release/carvepath-laser "$app/Contents/MacOS/"
# The icon, made by tools/make_laser_icon.py.
cp apps/laser/icon/AppIcon.icns "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Carvepath Laser</string>
  <key>CFBundleDisplayName</key><string>Carvepath Laser</string>
  <key>CFBundleIdentifier</key><string>org.camcarve.laser</string>
  <key>CFBundleExecutable</key><string>carvepath-laser</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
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
codesign --force --sign - "$app" >/dev/null 2>&1 || echo "warning: couldn't sign the app ad hoc" >&2
if [ "$install" = 0 ]; then
  echo "$app"
  exit 0
fi
if pgrep -xq carvepath-laser; then
  echo "Carvepath Laser is running: quit it, then run this again" >&2
  exit 1
fi
dest="$apps/Carvepath Laser.app"
mkdir -p "$apps"
rm -rf "$dest"
ditto "$app" "$dest"
# Built here, not downloaded: nothing to quarantine, but clear it in case.
xattr -dr com.apple.quarantine "$dest" 2>/dev/null || true
echo "$dest"
