#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --release --locked
bin="${HOME}/.local/bin"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
install -Dm755 target/release/kern "$bin/kern"
install -Dm644 assets/kern.svg "$data/icons/hicolor/scalable/apps/kern-ide.svg"
install -Dm644 assets/kern-icon.png "$data/icons/hicolor/256x256/apps/kern-ide.png"
mkdir -p "$data/applications"
sed "s|@BIN@|$bin/kern|" assets/linux/kern-ide.desktop > "$data/applications/kern-ide.desktop"
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$data/applications" || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$data/icons/hicolor" >/dev/null 2>&1 || true
fi
printf 'Zainstalowano %s i skrót Kern IDE w menu aplikacji.\n' "$bin/kern"
