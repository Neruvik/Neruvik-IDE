#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
binary=target/release/neruvik
if [ "${1:-}" = "--universal" ]; then
    rustup target add aarch64-apple-darwin x86_64-apple-darwin
    cargo build --release --locked --target aarch64-apple-darwin
    cargo build --release --locked --target x86_64-apple-darwin
    binary=target/universal/neruvik
    mkdir -p target/universal
    lipo -create -output "$binary" \
        target/aarch64-apple-darwin/release/neruvik \
        target/x86_64-apple-darwin/release/neruvik
else
    cargo build --release --locked
fi
bundle="target/Neruvik.app"
rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
install -m 755 "$binary" "$bundle/Contents/MacOS/neruvik"
install -m 644 assets/neruvik.icns "$bundle/Contents/Resources/neruvik.icns"
sh scripts/stage-licenses.sh "$bundle/Contents/Resources/licenses"
cat > "$bundle/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>neruvik</string>
  <key>CFBundleIconFile</key><string>neruvik</string>
  <key>CFBundleIdentifier</key><string>com.neruvik.ide</string>
  <key>CFBundleName</key><string>Neruvik</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --sign - "$bundle"
printf '%s\n' "$bundle"
