# Neruvik ESLint live sample

This CommonJS extension lints the current JavaScript buffer using the project's local ESLint and flat config. Use a fixture you trust because ESLint loads the project's configuration as executable code.

## Build the VSIX

From this directory, with Node.js 20.19 or later on PATH:

```sh
npm ci --prefix fixture
cp ../../LICENSE LICENSE
npx --yes @vscode/vsce@3.9.2 package --no-dependencies --out eslint-live-sample.vsix
```

Open the `fixture` directory as a project in either editor. In Neruvik, use **Plugins → VS Code Extensions → Install VSIX…** and enable the extension in the same panel. In VS Code, use **Extensions: Install from VSIX…** in the Command Palette and enable the extension for the fixture workspace.

## Verify live diagnostics

1. Open `index.js` and type `const unused = 1;` on a new line. Before saving, check that `unused` is underlined and **Problems** shows ESLint's `no-unused-vars`.
2. Add `console.log(unused);` on the next line. The diagnostic should clear without a save. Toggle that line rapidly and check that the final result matches the buffer.
3. Close and reopen the project with `fixture/node_modules` temporarily moved out of the project. Open `index.js` and check for the message explaining how to install local ESLint. Restore the directory or rerun `npm ci --prefix fixture` afterwards.

On Linux or macOS, run the same edit sequence against the Neruvik host protocol using the unpacked VSIX. The test uses the installed fixture dependencies:

```sh
unpacked=$(mktemp -d)
unzip -q eslint-live-sample.vsix -d "$unpacked"
NERUVIK_ESLINT_SAMPLE="$unpacked/extension/extension.cjs" node --test ../../tests/extension_host.cjs
rm -rf "$unpacked"
```
