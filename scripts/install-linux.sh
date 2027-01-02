#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --release --locked -p neruvik
cargo build --release --locked -p neruvik-http-script -p neruvik-database -p neruvik-http -p neruvik-framework -p neruvik-watch -p neruvik-debugger -p neruvik-docker -p neruvik-ssh -p neruvik-wsl -p neruvik-debug-go -p neruvik-debug-python -p neruvik-debug-rust -p neruvik-debug-php --features neruvik-database/workers,neruvik-http/worker,neruvik-framework/worker,neruvik-watch/worker,neruvik-debugger/worker
bin="${HOME}/.local/bin"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
sh scripts/stage-licenses.sh "$data/doc/neruvik"
install -Dm755 target/release/neruvik "$bin/neruvik"
install -Dm755 target/release/neruvik-http-script "$bin/neruvik-http-script"
for worker in neruvik-framework neruvik-watch neruvik-debugger neruvik-docker neruvik-docker-compose neruvik-ssh neruvik-wsl neruvik-debug-go neruvik-debug-python neruvik-debug-rust neruvik-debug-php neruvik-http-client neruvik-sqlite neruvik-postgres neruvik-mysql; do
    install -Dm755 "target/release/$worker" "$bin/$worker"
done
sh scripts/stage-optional-plugins.sh "$bin"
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
