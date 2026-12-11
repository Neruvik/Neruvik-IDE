'use strict';

const assert = require('node:assert/strict');
const { spawn } = require('node:child_process');
const { once } = require('node:events');
const { mkdtempSync, readFileSync, rmSync, writeFileSync } = require('node:fs');
const { tmpdir } = require('node:os');
const { dirname, join, resolve } = require('node:path');
const { test } = require('node:test');
const { pathToFileURL } = require('node:url');

const script = readFileSync(join(__dirname, '../src/extension_host/host.cjs'), 'utf8');
const fixture = `
const vscode = require('vscode');
exports.activate = ({subscriptions}) => {
  console.log('activated');
  const collection = vscode.languages.createDiagnosticCollection('fixture');
  const lint = doc => {
    const text = doc.getText();
    if (text.includes('unused')) {
      const col = text.indexOf('unused');
      const diagnostic = new vscode.Diagnostic(new vscode.Range(0, col, 0, col + 6), doc.fileName, 1);
      diagnostic.source = 'Fixture';
      collection.set(doc.uri, [diagnostic]);
      if (doc.version === 1) setTimeout(() => collection.set(doc.uri, [diagnostic]), 100);
    } else {
      collection.set(doc.uri, []);
    }
  };
  subscriptions.push(collection,
    { dispose: () => console.log('disposed') },
    vscode.workspace.onDidOpenTextDocument(() => console.log('opened')),
    vscode.workspace.onDidCloseTextDocument(doc => console.log('closed', doc.isClosed)),
    vscode.workspace.onDidChangeTextDocument(({document, contentChanges}) => {
      if (contentChanges[0].text !== document.getText()) throw Error('missing unsaved text');
      lint(document);
    }));
  for (const doc of vscode.workspace.textDocuments) lint(doc);
};
exports.deactivate = () => console.log('deactivated');
`;

function start(t, entrySource = fixture, { packageEntry, project } = {}) {
  const root = mkdtempSync(join(tmpdir(), 'neruvik-extension-'));
  project ??= root;
  const entry = packageEntry ? resolve(packageEntry) : join(root, 'index.cjs');
  if (!packageEntry) writeFileSync(entry, entrySource);
  const child = spawn(process.execPath, ['--no-experimental-require-module', '-e', script, '--', dirname(entry), entry], { cwd: project });
  const exit = once(child, 'close');
  t.after(async () => {
    if (child.exitCode === null) child.kill();
    await exit;
    rmSync(root, { force: true, recursive: true });
  });

  let stderr = '';
  child.stderr.setEncoding('utf8').on('data', chunk => { stderr += chunk; });
  let buffer = Buffer.alloc(0);
  const pending = [];
  const messages = [];
  child.stdout.on('data', chunk => {
    buffer = Buffer.concat([buffer, chunk]);
    for (;;) {
      const separator = buffer.indexOf('\r\n\r\n');
      if (separator < 0) break;
      const header = /^Content-Length: (\d+)$/.exec(buffer.subarray(0, separator).toString());
      assert.ok(header, 'stdout contains only protocol frames');
      const end = separator + 4 + Number(header[1]);
      if (buffer.length < end) break;
      const message = JSON.parse(buffer.subarray(separator + 4, end));
      buffer = buffer.subarray(end);
      if (pending.length) pending.shift()(message);
      else messages.push(message);
    }
  });
  const projectUri = pathToFileURL(project).href;
  return {
    send(message, fragmented = false) {
      const body = Buffer.from(JSON.stringify({ jsonrpc: '2.0', ...message }));
      const frame = Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`), body]);
      if (fragmented) child.stdin.write(frame.subarray(0, 5));
      child.stdin.write(fragmented ? frame.subarray(5) : frame);
    },
    next: () => messages.length ? Promise.resolve(messages.shift()) : Promise.race([
      new Promise(resolve => pending.push(resolve)),
      exit.then(([code, signal]) => { throw Error(`Host closed (${code ?? signal}): ${stderr}`); }),
    ]),
    get stderr() { return stderr; },
    exit,
    projectUri,
    uri: pathToFileURL(join(project, packageEntry ? 'index.js' : 'test.js')).href,
  };
}

const eslintSample = process.env.NERUVIK_ESLINT_SAMPLE;

test('packed ESLint sample reports and clears diagnostics for unsaved JavaScript', {
  skip: !eslintSample && 'Set NERUVIK_ESLINT_SAMPLE to the extracted VSIX entry point.',
  timeout: 10000,
}, async t => {
  const project = join(__dirname, '../examples/eslint-vsix/fixture');
  const host = start(t, undefined, { packageEntry: eslintSample, project });
  host.send({ id: 1, method: 'initialize', params: { protocolVersion: 1, projectUri: host.projectUri } });
  assert.equal((await host.next()).result.protocolVersion, 1);
  const documentId = 'eslint-doc';
  host.send({ method: 'textDocument/didOpen', params: {
    documentId, uri: host.uri, languageId: 'javascript', revision: 1, text: 'const unused = 1;',
  } });
  const { params } = await host.next();
  assert.equal(params.revision, 1);
  assert.deepEqual(params.diagnostics.map(({ code, range }) => ({ code, range })), [{
    code: 'no-unused-vars',
    range: { start: { line: 0, character: 6 }, end: { line: 0, character: 12 } },
  }]);

  const clean = 'const unused = 1;\nconsole.log(unused);';
  for (const [revision, text] of [[2, clean], [3, 'const unused = 1;'], [4, clean]]) {
    host.send({ method: 'textDocument/didChange', params: { documentId, revision, text } });
  }
  assert.deepEqual((await host.next()).params, {
    documentId, revision: 4, collectionId: params.collectionId, diagnostics: [],
  });
});

test('packed ESLint sample explains how to install missing local ESLint', {
  skip: !eslintSample && 'Set NERUVIK_ESLINT_SAMPLE to the extracted VSIX entry point.',
  timeout: 10000,
}, async t => {
  const host = start(t, undefined, { packageEntry: eslintSample });
  host.send({ id: 1, method: 'initialize', params: { protocolVersion: 1, projectUri: host.projectUri } });
  assert.equal((await host.next()).result.protocolVersion, 1);
  host.send({ method: 'textDocument/didOpen', params: {
    documentId: 'eslint-doc', uri: host.uri, languageId: 'javascript', revision: 1, text: 'const unused = 1;',
  } });
  const { params } = await host.next();
  assert.match(params.diagnostics[0].message, /Local ESLint is missing.*npm ci/);
});

test('activates once, publishes snapshot diagnostics and disposes on shutdown', { timeout: 5000 }, async t => {
  const host = start(t);
  host.send({ id: 1, method: 'initialize', params: { protocolVersion: 1, projectUri: host.projectUri } }, true);
  assert.deepEqual((await host.next()).result, { protocolVersion: 1 });
  host.send({ method: 'textDocument/didOpen', params: {
    documentId: 'old', uri: host.uri, languageId: 'javascript', revision: 1, text: '"😀"; const unused = 1;',
  } });
  const { params } = await host.next();
  assert.equal(params.documentId, 'old');
  assert.equal(params.revision, 1);
  assert.equal(params.diagnostics[0].range.start.character, 12);
  assert.equal(params.diagnostics[0].severity, 2);
  assert.equal(params.diagnostics[0].source, 'Fixture');
  host.send({ method: 'textDocument/didChange', params: {
    documentId: 'old', revision: 2, text: 'const edited = 1;',
  } });
  assert.deepEqual((await host.next()).params, {
    documentId: 'old', revision: 2, collectionId: params.collectionId, diagnostics: [],
  });
  host.send({ method: 'textDocument/didClose', params: { documentId: 'old' } });
  host.send({ method: 'textDocument/didOpen', params: {
    documentId: 'new', uri: host.uri, languageId: 'javascript', revision: 1, text: '',
  } });
  await new Promise(resolve => setTimeout(resolve, 175));
  host.send({ id: 2, method: 'shutdown' });
  assert.deepEqual(await host.next(), { jsonrpc: '2.0', id: 2, result: null });
  host.send({ method: 'exit' });
  assert.equal((await host.exit)[0], 0);
  assert.equal(host.stderr.match(/^activated$/gm)?.length, 1);
  assert.match(host.stderr, /closed true/);
  assert.match(host.stderr, /deactivated\r?\ndisposed/);
});

test('rejects an unsupported protocol version', { timeout: 5000 }, async t => {
  const host = start(t);
  host.send({ id: 1, method: 'initialize', params: { protocolVersion: 2, projectUri: host.projectUri } });
  const { error } = await host.next();
  assert.equal(error.code, -32001);
  assert.deepEqual(error.data, { requestedVersion: 2, supportedVersions: [1] });
  assert.match(error.message, /Install an extension host/);
});

test('reports activation failure on stderr and exits', { timeout: 5000 }, async t => {
  const host = start(t, 'exports.activate = () => { throw Error("fixture activation failed"); };');
  host.send({ id: 1, method: 'initialize', params: { protocolVersion: 1, projectUri: host.projectUri } });
  assert.equal((await host.next()).result.protocolVersion, 1);
  host.send({ method: 'textDocument/didOpen', params: {
    documentId: 'doc', uri: host.uri, languageId: 'javascript', revision: 1, text: '',
  } });
  assert.equal((await host.exit)[0], 1);
  assert.match(host.stderr, /fixture activation failed/);
});

test('dispose clears the latest publication even from an older callback', { timeout: 5000 }, async t => {
  const host = start(t, `
    const vscode = require('vscode');
    exports.activate = ({subscriptions}) => {
      const collection = vscode.languages.createDiagnosticCollection();
      let release;
      const changed = new Promise(resolve => { release = resolve; });
      const publish = doc => collection.set(doc.uri, [
        new vscode.Diagnostic(new vscode.Range(0, 0, 0, 1), 'diagnostic'),
      ]);
      subscriptions.push(
        vscode.workspace.onDidOpenTextDocument(async doc => {
          publish(doc);
          await changed;
          collection.dispose();
        }),
        vscode.workspace.onDidChangeTextDocument(({ document }) => {
          publish(document);
          release();
        }),
      );
    };
  `);
  host.send({ id: 1, method: 'initialize', params: { protocolVersion: 1, projectUri: host.projectUri } });
  assert.equal((await host.next()).result.protocolVersion, 1);
  host.send({ method: 'textDocument/didOpen', params: {
    documentId: 'doc', uri: host.uri, languageId: 'javascript', revision: 1, text: 'a',
  } });
  assert.equal((await host.next()).params.revision, 1);
  host.send({ method: 'textDocument/didChange', params: {
    documentId: 'doc', revision: 2, text: 'b',
  } });
  const { params } = await host.next();
  assert.equal(params.revision, 2);
  assert.equal(params.diagnostics.length, 1);
  assert.deepEqual((await host.next()).params, { ...params, diagnostics: [] });
});
