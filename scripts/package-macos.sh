#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
binary=target/release/kern
if [ "${1:-}" = "--universal" ]; then
    rustup target add aarch64-apple-darwin x86_64-apple-darwin
    cargo build --release --locked --target aarch64-apple-darwin
    cargo build --release --locked --target x86_64-apple-darwin
    binary=target/universal/kern
    mkdir -p target/universal
    lipo -create -output "$binary" \
        target/aarch64-apple-darwin/release/kern \
        target/x86_64-apple-darwin/release/kern
else
    cargo build --release --locked
fi
bundle="target/Kern IDE.app"
rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
install -m 755 "$binary" "$bundle/Contents/MacOS/kern"
install -m 644 assets/kern.icns "$bundle/Contents/Resources/kern.icns"
cat > "$bundle/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>kern</string>
  <key>CFBundleIconFile</key><string>kern</string>
  <key>CFBundleIdentifier</key><string>pl.ferdyrurka.kern</string>
  <key>CFBundleName</key><string>Kern IDE</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --sign - "$bundle"
printf '%s\n' "$bundle"
