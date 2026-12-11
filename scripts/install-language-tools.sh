#!/bin/sh
set -eu

tools="$HOME/.local/share/neruvik/tools"
mkdir -p "$tools/bin"
node="$(command -v node)"
if [ "$node" != "$tools/bin/node" ]; then
    ln -sf "$node" "$tools/bin/node"
fi
if codex="$(command -v codex)" && [ "$codex" != "$tools/bin/codex" ]; then
    ln -sf "$codex" "$tools/bin/codex"
fi
# Remove the previous PHP server from the managed npm manifest on upgrades.
if [ -f "$tools/package.json" ]; then
    npm pkg delete --prefix "$tools" dependencies.intelephense
fi
npm install --prefix "$tools" --no-fund --save-exact typescript@5.9 typescript-language-server vscode-langservers-extracted @vue/language-server svelte-language-server
GOBIN="$tools/bin" go install golang.org/x/tools/gopls@latest
rustup component add rust-analyzer rust-src

if ! command -v php >/dev/null ||
    ! php -r 'exit(PHP_VERSION_ID >= 80200 && extension_loaded("mbstring") && extension_loaded("posix") && extension_loaded("tokenizer") && extension_loaded("phar") ? 0 : 1);'
then
    printf '%s\n' 'Skipping Phpactor. Install PHP CLI 8.2+ with mbstring, posix, tokenizer and phar, then rerun this script.' >&2
    exit 0
fi

phpactor_version=2026.11.22.0
phpactor_sha256=1ae84e18348754a94ad28b14d3ec341aded0d2c082be61e155bc33fc42690659
phpactor_download="$(mktemp "$tools/bin/.phpactor.XXXXXX")"
trap 'rm -f "$phpactor_download"' EXIT
trap 'exit 1' HUP INT TERM
curl -fsSL "https://github.com/phpactor/phpactor/releases/download/$phpactor_version/phpactor.phar" -o "$phpactor_download"
if [ "$(php -r 'echo hash_file("sha256", $argv[1]);' "$phpactor_download")" != "$phpactor_sha256" ]; then
    printf '%s\n' 'Phpactor download failed SHA-256 verification.' >&2
    exit 1
fi
php "$phpactor_download" --version
chmod 755 "$phpactor_download"
mv -f "$phpactor_download" "$tools/bin/phpactor"
