#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
binary_dir=target/release
if [ "${1:-}" = "--universal" ]; then
    rustup target add aarch64-apple-darwin x86_64-apple-darwin
    cargo build --release --locked -p neruvik --target aarch64-apple-darwin
    cargo build --release --locked -p neruvik-http-script -p neruvik-database -p neruvik-http -p neruvik-framework -p neruvik-watch -p neruvik-debugger -p neruvik-docker -p neruvik-ssh -p neruvik-wsl -p neruvik-debug-go -p neruvik-debug-python -p neruvik-debug-rust -p neruvik-debug-php --features neruvik-database/workers,neruvik-http/worker,neruvik-framework/worker,neruvik-watch/worker,neruvik-debugger/worker --target aarch64-apple-darwin
    cargo build --release --locked -p neruvik --target x86_64-apple-darwin
    cargo build --release --locked -p neruvik-http-script -p neruvik-database -p neruvik-http -p neruvik-framework -p neruvik-watch -p neruvik-debugger -p neruvik-docker -p neruvik-ssh -p neruvik-wsl -p neruvik-debug-go -p neruvik-debug-python -p neruvik-debug-rust -p neruvik-debug-php --features neruvik-database/workers,neruvik-http/worker,neruvik-framework/worker,neruvik-watch/worker,neruvik-debugger/worker --target x86_64-apple-darwin
    binary_dir=target/universal
    mkdir -p "$binary_dir"
    for executable in neruvik neruvik-http-script neruvik-http-client neruvik-framework neruvik-watch neruvik-debugger neruvik-docker neruvik-docker-compose neruvik-ssh neruvik-wsl neruvik-debug-go neruvik-debug-python neruvik-debug-rust neruvik-debug-php neruvik-sqlite neruvik-postgres neruvik-mysql; do
        lipo -create -output "$binary_dir/$executable" \
            "target/aarch64-apple-darwin/release/$executable" \
            "target/x86_64-apple-darwin/release/$executable"
    done
else
    cargo build --release --locked -p neruvik
    cargo build --release --locked -p neruvik-http-script -p neruvik-database -p neruvik-http -p neruvik-framework -p neruvik-watch -p neruvik-debugger -p neruvik-docker -p neruvik-ssh -p neruvik-wsl -p neruvik-debug-go -p neruvik-debug-python -p neruvik-debug-rust -p neruvik-debug-php --features neruvik-database/workers,neruvik-http/worker,neruvik-framework/worker,neruvik-watch/worker,neruvik-debugger/worker
fi
bundle="target/Neruvik.app"
rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"
for executable in neruvik neruvik-http-script neruvik-http-client neruvik-framework neruvik-watch neruvik-debugger neruvik-docker neruvik-docker-compose neruvik-ssh neruvik-wsl neruvik-debug-go neruvik-debug-python neruvik-debug-rust neruvik-debug-php neruvik-sqlite neruvik-postgres neruvik-mysql; do
    install -m 755 "$binary_dir/$executable" "$bundle/Contents/MacOS/$executable"
done
sh scripts/stage-optional-plugins.sh "$bundle/Contents/MacOS"
mv "$bundle/Contents/MacOS/"*.json "$bundle/Contents/Resources/"
for executable in neruvik-http-script neruvik-http-client neruvik-framework neruvik-watch neruvik-debugger neruvik-docker neruvik-docker-compose neruvik-ssh neruvik-wsl neruvik-debug-go neruvik-debug-python neruvik-debug-rust neruvik-debug-php neruvik-sqlite neruvik-postgres neruvik-mysql; do
    codesign --force --sign - "$bundle/Contents/MacOS/$executable"
done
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
