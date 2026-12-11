'use strict';

const { AsyncLocalStorage } = require('node:async_hooks');
const { Console } = require('node:console');
const { realpathSync } = require('node:fs');
const { createRequire, Module } = require('node:module');
const { isAbsolute, relative, sep } = require('node:path');
const { fileURLToPath, pathToFileURL } = require('node:url');

const protocolWrite = process.stdout.write.bind(process.stdout);
process.stdout.write = process.stderr.write.bind(process.stderr);
global.console = new Console(process.stderr);
const session = new AsyncLocalStorage();
const documents = new Map();
const collections = new Set();
const openEvent = event();
const changeEvent = event();
const closeEvent = event();
const subscriptions = [];
const extensionRoot = process.argv[1];
const entry = process.argv[2];
let extension;
let activation;
let initialized = false;
let stopping = false;
let nextCollection = 0;

function send(message) {
  const body = Buffer.from(JSON.stringify({ jsonrpc: '2.0', ...message }));
  protocolWrite(Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`), body]));
}

function report(error) {
  console.error(error);
}

// Keep the identity and revision the callback received across asynchronous linting.
function withDocuments(callback) {
  const snapshot = new Map(Array.from(documents.values(), document => [
    document.uri.toString(), { documentId: document.id, revision: document.version },
  ]));
  return session.run(snapshot, callback);
}

function event() {
  const listeners = new Set();
  return {
    subscribe(listener, thisArg, disposables) {
      const bound = value => listener.call(thisArg, value);
      listeners.add(bound);
      const disposable = { dispose: () => listeners.delete(bound) };
      disposables?.push(disposable);
      return disposable;
    },
    fire(value) {
      for (const listener of listeners) {
        try {
          Promise.resolve(withDocuments(() => listener(value))).catch(report);
        } catch (error) {
          report(error);
        }
      }
    },
  };
}

class Uri {
  #url;

  constructor(url) {
    this.#url = new URL(url);
  }

  static parse(value) { return new Uri(value); }
  static file(path) { return new Uri(pathToFileURL(path)); }
  get scheme() { return this.#url.protocol.slice(0, -1); }
  get path() { return decodeURIComponent(this.#url.pathname); }
  get fsPath() { return fileURLToPath(this.#url); }
  toString() { return this.#url.href; }
  toJSON() { return this.toString(); }
}

class Position {
  constructor(line, character) {
    this.line = line;
    this.character = character;
  }
}

function compare(a, b) {
  return a.line - b.line || a.character - b.character;
}

class Range {
  constructor(start, end, endLine, endCharacter) {
    if (typeof start === 'number') {
      [start, end] = [new Position(start, end), new Position(endLine, endCharacter)];
    }
    [this.start, this.end] = compare(start, end) <= 0 ? [start, end] : [end, start];
  }
}

const DiagnosticSeverity = Object.freeze({ Error: 0, Warning: 1, Information: 2, Hint: 3 });

class Diagnostic {
  constructor(range, message, severity = DiagnosticSeverity.Error) {
    Object.assign(this, { range, message, severity });
  }
}

class TextDocument {
  #text;

  constructor({ documentId, uri, languageId, revision, text }) {
    Object.assign(this, { id: documentId, uri: Uri.parse(uri), languageId, version: revision, isClosed: false });
    this.#text = text;
  }

  get fileName() { return this.uri.fsPath; }

  getText(range) {
    if (!range) return this.#text;
    const lines = this.#text.split('\n');
    const offset = ({ line, character }) =>
      lines.slice(0, line).reduce((length, part) => length + part.length + 1, 0) + character;
    return this.#text.slice(offset(range.start), offset(range.end));
  }

  update(revision, text) {
    const lines = this.#text.split('\n');
    const range = new Range(0, 0, lines.length - 1, lines.at(-1).length);
    const rangeLength = this.#text.length;
    this.#text = text;
    this.version = revision;
    return { range, rangeLength, rangeOffset: 0, text };
  }
}

class DiagnosticCollection {
  #id;
  #entries = new Map();
  #disposed = false;

  constructor(name = '') {
    this.name = name;
    this.#id = `collection-${++nextCollection}`;
    collections.add(this);
  }

  #publish(uri, diagnostics) {
    if (this.#disposed || stopping) return;
    const key = uri.toString();
    const document = Array.from(documents.values()).find(item => item.uri.toString() === key);
    if (!document) return;
    const current = { documentId: document.id, revision: document.version };
    const scope = session.getStore();
    const analyzed = scope ? scope.get(key) : current;
    if (!analyzed || analyzed.documentId !== current.documentId || analyzed.revision !== current.revision) return;
    const entries = (diagnostics ?? []).map(({ range, message, severity, source, code }) => ({
      range, message, severity: severity + 1, source, code,
    }));
    if (entries.length) this.#entries.set(key, analyzed);
    else this.#entries.delete(key);
    this.#send(analyzed, entries);
  }

  #send(snapshot, diagnostics) {
    send({ method: 'textDocument/publishDiagnostics', params: {
      ...snapshot, collectionId: this.#id, diagnostics,
    } });
  }

  set(uri, diagnostics) {
    if (Array.isArray(uri)) {
      for (const [file, entries] of uri) this.#publish(file, entries);
    } else {
      this.#publish(uri, diagnostics);
    }
  }

  delete(uri) { this.#publish(uri, []); }
  forget(uri) { this.#entries.delete(uri.toString()); }

  clear() {
    for (const uri of this.#entries.keys()) this.delete(uri);
  }

  dispose() {
    if (this.#disposed) return;
    this.#disposed = true;
    if (!stopping) {
      // Disposal ends the whole collection, even from a callback for an older revision.
      for (const snapshot of this.#entries.values()) this.#send(snapshot, []);
    }
    this.#entries.clear();
    collections.delete(this);
  }
}

const vscode = {
  Uri, Position, Range, Diagnostic, DiagnosticSeverity,
  workspace: {
    get textDocuments() { return Array.from(documents.values()); },
    onDidOpenTextDocument: openEvent.subscribe,
    onDidChangeTextDocument: changeEvent.subscribe,
    onDidCloseTextDocument: closeEvent.subscribe,
  },
  languages: {
    createDiagnosticCollection: name => new DiagnosticCollection(name),
  },
};

function activate() {
  activation ??= withDocuments(async () => {
    const actualRoot = realpathSync(extensionRoot);
    const actualEntry = realpathSync(entry);
    const path = relative(actualRoot, actualEntry);
    if (!path || path === '..' || path.startsWith(`..${sep}`) || isAbsolute(path)) {
      throw new Error('Extension entry point must be inside the installed package.');
    }
    const originalLoad = Module._load;
    Module._load = function load(request, ...args) {
      if (request === 'vscode') return vscode;
      return originalLoad.call(this, request, ...args);
    };
    extension = createRequire(actualEntry)(actualEntry);
    if (typeof extension.activate !== 'function') {
      throw new Error('The CommonJS entry point must export activate(context).');
    }
    await extension.activate({ subscriptions });
  });
  return activation;
}

async function stop() {
  if (stopping) return;
  stopping = true;
  try {
    await extension?.deactivate?.();
  } catch (error) {
    report(error);
  }
  for (const disposable of [...subscriptions, ...collections]) {
    try {
      disposable.dispose();
    } catch (error) {
      report(error);
    }
  }
  subscriptions.length = 0;
  documents.clear();
}

function validSnapshot(params) {
  return typeof params?.documentId === 'string' && params.documentId.length > 0
    && Number.isSafeInteger(params.revision) && params.revision > 0 && typeof params.text === 'string';
}

function errorReply(id, code, message, data) {
  send({ id, error: { code, message, data } });
}

async function dispatch(message) {
  if (message?.jsonrpc !== '2.0' || typeof message.method !== 'string') {
    report('Ignored an invalid JSON-RPC message.');
    return;
  }
  const { id, method, params } = message;
  if (method === 'initialize' && id !== undefined) {
    initialize(id, params);
    return;
  }
  if (method === 'shutdown' && id !== undefined) {
    await stop();
    send({ id, result: null });
    return;
  }
  if (id !== undefined) {
    errorReply(id, -32601, 'Unknown method');
    return;
  }
  if (method === 'exit') {
    await stop();
    process.exit(0);
  }
  if (initialized && !stopping) await documentNotification(method, params);
}

function initialize(id, params) {
  if (initialized || !Number.isSafeInteger(params?.protocolVersion)
      || typeof params.projectUri !== 'string' || !URL.canParse(params.projectUri)
      || new URL(params.projectUri).protocol !== 'file:') {
    errorReply(id, -32602, 'Expected one initialize request with a protocol version and project file URI.');
    return;
  }
  if (params.protocolVersion !== 1) {
    errorReply(id, -32001, `Protocol version ${params.protocolVersion} is unsupported. Install an extension host that supports that version or use a Neruvik build that supports version 1.`, {
      requestedVersion: params.protocolVersion, supportedVersions: [1],
    });
    return;
  }
  initialized = true;
  send({ id, result: { protocolVersion: 1 } });
}

async function documentNotification(method, params) {
  const document = documents.get(params?.documentId);
  switch (method) {
    case 'textDocument/didOpen': {
      if (!validSnapshot(params) || document || typeof params.languageId !== 'string'
          || typeof params.uri !== 'string' || !URL.canParse(params.uri)
          || new URL(params.uri).protocol !== 'file:') {
        report('Ignored an invalid didOpen notification.');
        return;
      }
      const opened = new TextDocument(params);
      documents.set(params.documentId, opened);
      if (opened.languageId === 'javascript') await activate();
      if (activation) openEvent.fire(opened);
      break;
    }
    case 'textDocument/didChange':
      if (!validSnapshot(params) || !document || params.revision <= document.version) {
        report('Ignored an invalid didChange notification.');
        return;
      }
      changeEvent.fire({ document, contentChanges: [document.update(params.revision, params.text)] });
      break;
    case 'textDocument/didClose':
      if (!document) {
        report('Ignored an invalid didClose notification.');
        return;
      }
      documents.delete(document.id);
      document.isClosed = true;
      for (const collection of collections) collection.forget(document.uri);
      closeEvent.fire(document);
      break;
    default:
      break;
  }
}

async function run() {
  const maxBody = 32 * 1024 * 1024;
  let frames = Buffer.alloc(0);
  let length;
  for await (const chunk of process.stdin) {
    frames = Buffer.concat([frames, chunk]);
    for (;;) {
      if (length === undefined) {
        const separator = frames.indexOf('\r\n\r\n');
        if (separator < 0 && frames.length < 128) break;
        const header = /^Content-Length: (\d+)$/i.exec(frames.subarray(0, separator).toString('ascii'));
        if (separator < 0 || !header || Number(header[1]) > maxBody) {
          throw new Error('Invalid Content-Length in extension host input.');
        }
        length = Number(header[1]);
        frames = frames.subarray(separator + 4);
      }
      if (frames.length < length) break;
      const body = frames.subarray(0, length);
      frames = frames.subarray(length);
      length = undefined;
      let message;
      try {
        message = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(body));
      } catch (error) {
        report(error);
        continue;
      }
      await dispatch(message);
    }
  }
  if (length !== undefined || frames.length) throw new Error('Incomplete extension host input frame.');
}

run().then(stop).catch(async error => {
  report(error);
  await stop();
  process.exit(1);
});
