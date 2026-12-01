#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --release --locked
bundle="target/Kern IDE.app"
mkdir -p "$bundle/Contents/MacOS"
install -m 755 target/release/kern "$bundle/Contents/MacOS/kern"
cat > "$bundle/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>kern</string>
  <key>CFBundleIdentifier</key><string>pl.ferdyrurka.kern</string>
  <key>CFBundleName</key><string>Kern IDE</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --sign - "$bundle"
printf '%s\n' "$bundle"
