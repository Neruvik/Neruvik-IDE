#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --release --locked -p neruvik -p neruvik-elastic -p neruvik-http-script
bin="${HOME}/.local/bin"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
sh scripts/stage-licenses.sh "$data/doc/neruvik"
install -Dm755 target/release/neruvik "$bin/neruvik"
install -Dm755 target/release/neruvik-elastic "$bin/neruvik-elastic"
install -Dm755 target/release/neruvik-http-script "$bin/neruvik-http-script"
sh scripts/stage-elastic-plugin.sh "$bin"
install -Dm644 assets/neruvik.svg "$data/icons/hicolor/scalable/apps/neruvik-ide.svg"
install -Dm644 assets/neruvik-icon.png "$data/icons/hicolor/256x256/apps/neruvik-ide.png"
mkdir -p "$data/applications"
sed "s|@BIN@|$bin/neruvik|" assets/linux/neruvik-ide.desktop > "$data/applications/neruvik-ide.desktop"
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$data/applications" || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$data/icons/hicolor" >/dev/null 2>&1 || true
fi
printf 'Zainstalowano %s i skrót Neruvik w menu aplikacji.\n' "$bin/neruvik"
