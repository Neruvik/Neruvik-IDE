# Upstream VS Code ESLint compatibility

This investigation uses `dbaeumer.vscode-eslint@3.0.24` at commit [`395c7bd36f2a81f3271bf2e303949d4358c231a1`](https://github.com/microsoft/vscode-eslint/tree/395c7bd36f2a81f3271bf2e303949d4358c231a1), Neruvik's version 1 extension host at `bc8a0ec`, and a JavaScript fixture using ESLint 10.16.0. Verification ran on Linux with Node.js 24.22.3.

## Build and try the unmodified VSIX

Build the pinned release in a separate directory.

```sh
git init vscode-eslint
cd vscode-eslint
git fetch --depth 1 https://github.com/microsoft/vscode-eslint.git 395c7bd36f2a81f3271bf2e303949d4358c231a1
git checkout --detach FETCH_HEAD
npm ci
npx --yes @vscode/vsce@3.9.2 package --no-dependencies --out upstream-eslint.vsix
```

Create a JavaScript fixture with the same ESLint version and rule.

```sh
fixture=$(mktemp -d)
(cd "$fixture" && npm init -y && npm install --save-dev --save-exact eslint@10.16.0)
printf '%s\n' "module.exports = [{ rules: { 'no-unused-vars': 'error' } }];" > "$fixture/eslint.config.cjs"
touch "$fixture/index.js"
```

Open the fixture directory in Neruvik. Use **Plugins → VS Code Extensions → Install VSIX…** and select `upstream-eslint.vsix`. In a test using Neruvik's installer, the package was rejected with `Add onLanguage:javascript to activationEvents in the VSIX manifest.` The [manifest](https://github.com/microsoft/vscode-eslint/blob/395c7bd36f2a81f3271bf2e303949d4358c231a1/package.json#L32-L52) declares `onStartupFinished` and `main: "./client/out/extension"`. After supporting that activation event, the [installer](../src/extension_host/vsix.rs) also needs to resolve the extensionless path to the packaged `client/out/extension.js`.

Pass the extracted entry directly to the unmodified [Neruvik host](../src/extension_host/host.cjs) to test module loading. Run the probe from the Neruvik repository root and set `vsix` to the absolute path to `upstream-eslint.vsix`.

```sh
unpacked=$(mktemp -d)
unzip -q "$vsix" -d "$unpacked"
node - "$unpacked/extension" "$fixture" <<'NODE'
const { spawnSync } = require('node:child_process');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { pathToFileURL } = require('node:url');
const root = process.argv[2];
const cwd = process.argv[3];
const frame = message => {
  const body = Buffer.from(JSON.stringify({ jsonrpc: '2.0', ...message }));
  return Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`), body]);
};
const input = Buffer.concat([
  frame({ id: 1, method: 'initialize', params: {
    protocolVersion: 1, projectUri: pathToFileURL(cwd).href,
  } }),
  frame({ method: 'textDocument/didOpen', params: {
    documentId: 'eslint-doc', uri: pathToFileURL(join(cwd, 'index.js')).href,
    languageId: 'javascript', revision: 1, text: 'const unused = 1;',
  } }),
]);
const host = readFileSync('src/extension_host/host.cjs', 'utf8');
const result = spawnSync(process.execPath, [
  '--no-experimental-require-module', '-e', host, '--', root, join(root, 'client/out/extension.js'),
], { cwd, input, timeout: 10000, encoding: 'utf8' });
if (result.error) throw result.error;
console.log(result.stdout.trim());
console.log(result.stderr.split('\n').find(line => line.includes('TypeError:')));
console.log('Host exit:', result.status);
NODE
rm -rf "$unpacked"
```

Protocol initialization succeeded. Opening the JavaScript fixture made the host load the bundle, which exited with status 1 before calling `activate`. The first error was `TypeError: Class extends value undefined is not a constructor or null`. The failing class in the bundle extends `vscode.CompletionItem` during import of `vscode-languageclient@10.0.0-next.18`.

## What reaches the first diagnostic

| Stage | Required behavior for the pinned package |
| --- | --- |
| Load the client | Provide the VS Code types evaluated during the bundled language client's import, starting with `CompletionItem`. Verify subsequent imports before treating activation as supported. |
| Activate and select JavaScript | Provide `workspace.onDidChangeConfiguration`, `workspace.getConfiguration`, workspace folder lookup, and disposable `commands.registerCommand` entries. The extension inspects open documents for a supported language. [Activation path](https://github.com/microsoft/vscode-eslint/blob/395c7bd36f2a81f3271bf2e303949d4358c231a1/client/src/extension.ts#L69-L135) |
| Start the language client | Populate `ExtensionContext.extensionUri` and support `Uri.joinPath`. The client constructs a language status item, output and watcher objects, and starts the bundled Node server over IPC. [Client setup](https://github.com/microsoft/vscode-eslint/blob/395c7bd36f2a81f3271bf2e303949d4358c231a1/client/src/client.ts#L137-L179) · [Server options and watchers](https://github.com/microsoft/vscode-eslint/blob/395c7bd36f2a81f3271bf2e303949d4358c231a1/client/src/client.ts#L398-L449) |
| Resolve ESLint and lint | Reply to the server's scoped `workspace/configuration` request with the settings supplied by the extension's configuration middleware. Send `didOpen` and incremental `didChange`, then request `textDocument/diagnostic` and apply its returned items to the current document. [Client configuration](https://github.com/microsoft/vscode-eslint/blob/395c7bd36f2a81f3271bf2e303949d4358c231a1/client/src/client.ts#L628-L735) · [Server diagnostic provider](https://github.com/microsoft/vscode-eslint/blob/395c7bd36f2a81f3271bf2e303949d4358c231a1/server/src/eslintServer.ts#L214-L269) |

A separate IPC probe forked the bundled `server/out/eslintServer.js` with `--node-ipc` from the same fixture. It sent `initialize` with `workspace.configuration: true`, `textDocument.diagnostic: {}`, and the fixture as its workspace folder. The server advertised `diagnosticProvider.identifier: "eslint"` and `workspaceDiagnostics: false`. After `initialized` and `textDocument/didOpen` with `const unused = 1;`, the probe sent `textDocument/diagnostic` with the file URI and identifier `eslint`. The server requested `workspace/configuration` with that file as `scopeUri` and an empty section.

With the `[null]` reply returned by [Neruvik's native LSP handler](../src/app/lsp.rs), the pull failed with `Cannot read properties of null (reading 'workingDirectory')`. A fresh session succeeded with the reply below. Use the absolute fixture directory URI for `FIXTURE_URI`.

```json
[
  {
    "validate": "on",
    "packageManager": "npm",
    "useFlatConfig": true,
    "nodePath": null,
    "workspaceFolder": { "uri": "FIXTURE_URI", "name": "fixture" },
    "options": {},
    "rulesCustomizations": [],
    "run": "onType",
    "onIgnoredFiles": "off",
    "problems": { "shortenToSingleLine": false }
  }
]
```

The first pull returned a full report with `no-unused-vars` at UTF-16 columns 6–12. A second pull after an incremental change appending `\nconsole.log(unused);` returned a full report with zero items. Both pulls used unsaved text from protocol notifications. Neither run produced a push diagnostic.

## Smallest follow-up for upstream ESLint

1. Accept `onStartupFinished` and resolve a safe extensionless CommonJS `main` within the installed package. Activate when the user explicitly enables the extension and the host is ready. Test both steps with the unchanged VSIX.
2. Add the VS Code APIs the bundled client reaches in a trusted, single-folder JavaScript workspace. Start with load-time types, extension context, workspace settings and events, commands, language status, and the providers the client registers at startup. Verify successful import, activation, and IPC `initialize` before widening support.
3. Exercise the extension-owned IPC client through its configuration middleware and document diagnostic provider. Forward VS Code-compatible incremental edit events derived from the host snapshots. Carry the originating document identity and revision across asynchronous pulls and feed the results into Neruvik's existing diagnostic collections. Verify the rule appears and clears with the unchanged VSIX and unsaved editor changes.

For this package, `vscode-languageclient` owns the IPC connection and sends the pulls. Neruvik's native LSP client would need its own scoped configuration and pull support if it launches the ESLint server directly. Settings migration, tasks enabled by user settings, formatting, and code actions can be verified separately after live JavaScript diagnostics work.
