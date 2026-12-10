#!/bin/sh
# Builds Neruvik as an AppImage for Linux (x86_64 and aarch64).
# The resulting *.AppImage is intended for upload to GitHub Releases.
set -eu
cd "$(dirname "$0")/.."

version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
arch="$(uname -m)"

# Packaging tools are pinned by version and SHA-256: they run in the release job
# and the runtime ends up inside the published AppImage. Update both together.
tool_version="1.9.1"
runtime_version="20251108"
case "$arch" in
  x86_64)
    tool_sha="ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0"
    runtime_sha="2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d"
    ;;
  aarch64)
    tool_sha="f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158"
    runtime_sha="00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444"
    ;;
  *) echo "unsupported architecture: $arch" >&2; exit 1 ;;
esac

verify() {
  printf '%s  %s\n' "$2" "$1" | sha256sum -c - >/dev/null 2>&1
}

# download URL DESTINATION SHA256: keeps a cached file only while it still matches.
download() {
  if [ -f "$2" ] && verify "$2" "$3"; then
    return 0
  fi
  curl --fail --silent --show-error -L -o "$2.part" "$1"
  if ! verify "$2.part" "$3"; then
    rm -f "$2.part"
    echo "checksum mismatch for $1" >&2
    exit 1
  fi
  mv -f "$2.part" "$2"
}

appdir="target/appdir-$arch"
rm -rf "$appdir"
mkdir -p "$appdir/usr/bin" \
         "$appdir/usr/share/applications" \
         "$appdir/usr/share/icons/hicolor/256x256/apps"

# Staged before the build so an outdated license report fails fast.
sh scripts/stage-licenses.sh "$appdir/usr/share/doc/neruvik"
# The embedded runtime is not a Cargo dependency, so its notices are kept by hand.
runtime_notices="licenses/appimage-runtime-notices.txt"
if ! grep -q "type2-runtime $runtime_version" "$runtime_notices"; then
  echo "$runtime_notices does not describe type2-runtime $runtime_version; update it with the new libraries and licenses." >&2
  exit 1
fi
install -m 644 "$runtime_notices" "$appdir/usr/share/doc/neruvik/"

cargo build --release --locked

install -m 755 target/release/neruvik "$appdir/usr/bin/neruvik"
sed "s|@BIN@|neruvik|" assets/linux/neruvik-ide.desktop \
    > "$appdir/usr/share/applications/neruvik-ide.desktop"
ln -s usr/share/applications/neruvik-ide.desktop "$appdir/neruvik-ide.desktop"
install -m 644 assets/neruvik-icon.png \
    "$appdir/usr/share/icons/hicolor/256x256/apps/neruvik-ide.png"
# appimagetool looks for the icon named in the desktop file at the AppDir root.
install -m 644 assets/neruvik-icon.png "$appdir/neruvik-ide.png"
ln -s neruvik-ide.png "$appdir/.DirIcon"

cat > "$appdir/AppRun" <<'APPRUN'
#!/bin/sh
exec "$(dirname "$(readlink -f "$0")")/usr/bin/neruvik" "$@"
APPRUN
chmod +x "$appdir/AppRun"

tool="target/appimagetool-$tool_version-$arch"
download "https://github.com/AppImage/appimagetool/releases/download/$tool_version/appimagetool-$arch.AppImage" \
    "$tool" "$tool_sha"
chmod +x "$tool"
runtime="target/appimage-runtime-$runtime_version-$arch"
download "https://github.com/AppImage/type2-runtime/releases/download/$runtime_version/runtime-$arch" \
    "$runtime" "$runtime_sha"

out="neruvik-${version}-${arch}.AppImage"
rm -f "$out"
# Extract-and-run lets appimagetool work on build machines without FUSE.
ARCH="$arch" APPIMAGE_EXTRACT_AND_RUN=1 "$tool" --runtime-file "$runtime" "$appdir" "$out"

printf '%s\n' "$out"
