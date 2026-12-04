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
npm install --prefix "$tools" --no-fund --save-exact typescript@5.9 typescript-language-server intelephense vscode-langservers-extracted @vue/language-server svelte-language-server
GOBIN="$tools/bin" go install golang.org/x/tools/gopls@latest
rustup component add rust-analyzer rust-src
