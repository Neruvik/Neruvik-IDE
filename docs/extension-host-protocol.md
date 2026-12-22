# Extension host protocol for live diagnostics

## Compatibility in PR #252

Local and Marketplace VSIX activation use the same project-scoped Node.js
adapter and diagnostic pipeline. The adapter shares bounded framing and the
graceful shutdown sequence with the native plugin host. A Marketplace package
stays available during deactivation and is removed after the process is reaped.
Its diagnostics disappear immediately when the session stops, while findings
from language servers remain available.

The adapter accepts explicit activation of a CommonJS extension declaring
`onLanguage:javascript`. Neruvik supplies the editor's existing language IDs,
full document snapshots and events, and the diagnostic collections described
below. Installable language definitions and editor capabilities from
`contributes.languages`, grammars or language configurations are tracked in
[#169](https://github.com/Neruvik/Neruvik-IDE/issues/169). Broader VS Code
compatibility, including the upstream ESLint package, is tracked in
[#270](https://github.com/Neruvik/Neruvik-IDE/issues/270) and described in
[the ESLint compatibility investigation](upstream-eslint-compatibility.md).

## Transport

Neruvik speaks [JSON-RPC 2.0](https://www.jsonrpc.org/specification) to a local Node.js extension host over the host's stdin and stdout. Neruvik writes to stdin and the host writes replies and notifications to stdout. The host writes logs, including extension console output, to stderr.

Each frame consists of an ASCII header `Content-Length: <byte count>\r\n\r\n` followed by one UTF-8 JSON object. The count covers only the body and uses bytes. A receiver must handle frames split across reads and multiple frames in one read. The examples below show only the JSON bodies.

## Initialize

Neruvik sends `initialize` as its first request, with the integer `protocolVersion` and the absolute `file:` URI of the project root. It waits for the matching response before sending document notifications. The host publishes diagnostics only after a successful response.

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"projectUri":"file:///projects/example"}}
```

The host echoes the accepted version in its result. Version 1 requires an exact match.

```json
{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}
```

When the requested version is unsupported, the host returns JSON-RPC error `-32001` with the requested version, the versions it supports, and a message that explains how to recover. This request is an alternative to the successful exchange above.

```json
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":2,"projectUri":"file:///projects/example"}}
```

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "error": {
    "code": -32001,
    "message": "Protocol version 2 is unsupported. Install an extension host that supports version 2 or use a Neruvik build that supports version 1.",
    "data": {"requestedVersion": 2, "supportedVersions": [1]}
  }
}
```

Neruvik surfaces the error, ends the host session, and sends no document notifications. A mismatched version in a success response, an invalid reply to initialization, or an initialization timeout also ends the session and is reported to the user.

## Document lifecycle

Neruvik sends the following notifications in editor order. JSON-RPC notifications have no `id` and receive no response.

| Method | Required params | When sent |
| --- | --- | --- |
| `textDocument/didOpen` | `documentId`, `uri`, `languageId`, `revision`, `text` | Once per open document after initialization or when a document opens. |
| `textDocument/didChange` | `documentId`, `revision`, `text` | When the buffer changes, including unsaved edits. |
| `textDocument/didClose` | `documentId` | When the document closes. |

`documentId` is an opaque nonempty string assigned by Neruvik. It stays fixed for one open instance. Reopening the same URI gets a fresh ID that has never been used in the project session. `uri` is the absolute document `file:` URI and `languageId` identifies the document language, for example `javascript`. Both stay fixed for that ID.

`revision` is a positive JavaScript safe integer. Each open instance starts at 1 and advances to a strictly greater revision after a buffer change. The host may receive skipped revisions. When Neruvik replays an already open document to a replacement host, `didOpen` carries the current revision. Each `text` is a full snapshot of the editor buffer, including unsaved content. Hosts replace the previous snapshot on change and discard it on close.

```json
{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"documentId":"doc-1","uri":"file:///projects/example/index.js","languageId":"javascript","revision":1,"text":"const label = \"😀\"; const unused = 1;\nconsole.log(label, unused);\n"}}
```

This edit removes the reference to `unused`.

```json
{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"documentId":"doc-1","revision":2,"text":"const label = \"😀\"; const unused = 1;\nconsole.log(label);\n"}}
```

## Publish diagnostics

The host sends `textDocument/publishDiagnostics` with the required `documentId`, `revision`, `collectionId`, and `diagnostics` array. The ID and revision come from the snapshot that was analyzed. A collection ID is a nonempty string stable for the lifetime of the collection and unique within that host session. The session identifies the extension producer for the pilot, which runs one extension per host.

Each diagnostic requires a `range`, a string `message`, and a numeric `severity`. As in LSP, use `1` for error, `2` for warning, `3` for information, and `4` for hint. Optional `source` is a display label. Optional `code` is a string or a JavaScript safe integer identifying the rule.

A range has `start` and `end` positions with zero-based integer `line` and `character` fields. The end is exclusive and may equal the start. Use the published snapshot to calculate positions. Lines advance at LF and columns count UTF-16 code units within each line, as in Neruvik's language server client. Range endpoints must land on character boundaries within the snapshot, including the end of a line or document.

In revision 2, `unused` starts at UTF-16 column 26 because the emoji occupies two code units.

```json
{
  "jsonrpc": "2.0",
  "method": "textDocument/publishDiagnostics",
  "params": {
    "documentId": "doc-1",
    "revision": 2,
    "collectionId": "eslint",
    "diagnostics": [
      {
        "range": {"start": {"line": 0, "character": 26}, "end": {"line": 0, "character": 32}},
        "message": "'unused' is assigned a value but never used.",
        "severity": 1,
        "source": "ESLint",
        "code": "no-unused-vars"
      }
    ]
  }
}
```

For the same document, revision, and collection, a new publication replaces the previous list. An empty list clears only that collection.

```json
{"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"documentId":"doc-1","revision":2,"collectionId":"eslint","diagnostics":[]}}
```

## Close and reopen

Neruvik invalidates the old document ID as soon as the editor closes it. A later open of the same URI starts a new instance and restarts the revision at 1.

```json
{"jsonrpc":"2.0","method":"textDocument/didClose","params":{"documentId":"doc-1"}}
```

```json
{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"documentId":"doc-2","uri":"file:///projects/example/index.js","languageId":"javascript","revision":1,"text":"const label = \"😀\"; const unused = 1;\nconsole.log(label, unused);\n"}}
```

## Shut down

When the user disables the extension or leaves the project, Neruvik sends a `shutdown` request with an ID and no parameters. The host stops taking document notifications, awaits the extension's optional `deactivate()`, and disposes its subscriptions and collections before replying with `result: null`. Neruvik then sends the `exit` notification and waits for the host to leave. If it stops responding, Neruvik terminates it after a bounded wait.

## Receiving diagnostics and recovering from failure

- **Stale results.** Apply a publication only when it comes from the active host session and its document ID and revision match the open editor buffer. Invalidate extension diagnostics when the editor advances the revision or closes the document. Ignore late results, including results for earlier instances of a reopened URI. This also applies to empty publications.
- **Malformed messages.** Once initialized, log and discard invalid JSON, invalid notifications, and malformed diagnostic publications if the frame boundary is known. Discard a malformed publication in full so it cannot partially replace a collection or clear existing findings. Ignore unknown notifications and return JSON-RPC `-32601` for unknown requests with a valid ID. A malformed length header or incomplete frame at EOF ends the session because the receiver cannot continue reading frames.
- **Host disconnect.** On process exit, stdout EOF, or an unrecoverable pipe or framing error, mark the session inactive, stop sending messages, and remove diagnostics from that host only. Keep other producers' findings and keep the editor responsive. Report unexpected disconnects and point the user to the host's stderr log. If a replacement host starts, initialize it and replay the current snapshots of open documents with their current IDs and revisions.
