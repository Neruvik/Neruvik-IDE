# HTTP client: what exists today (brief for design)

Purpose: give a designer everything the `.http` support does now, so the design for the next stages (#208 multi-request runs, cookies, multipart, history browsing; #209 scripting and OAuth; #210 WebSocket, GraphQL, streaming; #211 response view and saving) extends it instead of redoing it. Everything below is implemented on `main`. Source: `src/http/`; the only file that touches the app is `src/http/ui.rs`.

## Where it appears

| Place | What is there |
| --- | --- |
| Editor tab of a `*.http` file | The code editor with its own highlighting, a gutter with a green play mark on each request line, and a **bar above the editor**. |
| Bar above the editor | Environment selector, **Send** button (`⌘/Ctrl+Enter` sends the request at the caret), then optional lines of notices (see "Notices"). |
| Sidebar, **HTTP** panel | List of requests of every `.http` file (project files and `.neruvik/http/`), the variables of the open file, a form for secrets, **New Request File**. |
| Bottom dock, **HTTP** tab | The result of the last send as plain text rows, a spinner while sending. |
| Preferences, **Project** page | The project's own environment selector (Local/Staging...), which feeds run configurations and other tools, not the HTTP selector. |
| Editor popup | Completions while typing in a `.http` file. |

## The file format

Plain text, requests separated by `###` (the text after `###` is the request name). Above the request line: `# @name`, `# @no-redirect`, `# @no-log`, `# @timeout 30`, `# @connection-timeout 5`, `# @capture token = body.$.access_token`. Then the request line (`GET url`, a lone URL means GET, also `POST PUT PATCH DELETE HEAD OPTIONS QUERY TRACE`), headers, a blank line, the body (or `< ./file.json` to read it from a file), and `>> out.json` / `>>! out.json` to save the response body. `@name = value` lines define variables. `{{name}}` references variables (letters, digits, `_ - .`); `{{$uuid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}`, `{{$randomInt}}`, `{{$random.integer(1, 9)}}`, `{{$env.NAME}}` are dynamic. `Authorization: Basic user pass` is encoded for the person. Scripts (`> {% %}`, `.js`) are recognised and refused with a message, not run.

## Sending

- One request at a time; the Send button is disabled while one runs. Limits: 2 MiB response, 60 s default timeout, redirects followed unless `@no-redirect`.
- Result in the dock: status line (`HTTP 200 OK · 12 ms · 340 B`), headers, a pretty-printed body (JSON is indented), then notes: what was captured, where `>>` saved the body, where the history entry was written. Errors (unresolved variable, bad URL, connection) appear in the same place as text.
- **History**: every send (unless `@no-log`) is written as a HAR 1.2 file under `.neruvik/http/history/`. There is no screen to browse it yet (#208). Values that came from private sources, secrets, or responses are replaced by `***` in these files.

## Environments and variables

**Selector** (above the editor, per file, remembered): `No environment`, one entry per environment name, `Select environment before run` (every send first asks which environment in a small centered dialog). Names come from `http-client.env.json` (committed), `http-client.private.env.json` (not committed), and `.env.<name>` files.

**Where a value comes from**, first match wins: 1 values captured from responses; 2 `@name` lines of the file; 3 secrets in the system keychain; 4 `http-client.private.env.json`; 5 `http-client.env.json`; 6 `.env` files (`.env`, `.env.local`, `.env.<env>`, `.env.<env>.local`, later wins; a file nearer the `.http` file wins); 7 the project's own environment variables; 8 dynamic variables. JSON files are searched from the `.http` file's folder up to the project root (nearest wins); nested objects become dotted names (`{{client.host.url}}`).

Every value knows its source, and the UI can show it: "this file", "environment file http-client.env.json", "private file ...", ".env file .env.dev.local", "secret in the system keychain", "captured from the response of Login", "project environment".

## Notices under the bar

Plain text lines, each with at most one small button:

- Red: a file that could not be read, or a `.env` line that could not be parsed: `file:line: message`.
- Amber, per unresolved variable (up to 3): `{{name}} has no value in this environment` with an **Add @name** button (inserts `@name = ` at the top of the file with the caret after it). Choosing another environment in the selector is the other way out. Variables that a request of the same file captures are not flagged.
- Amber: `Private values in <files> are not ignored by Git` with **Add to .gitignore...**; it then asks "Add <patterns> to .gitignore?" with **Add** / **Cancel**. Nothing is written without that answer.
- In the editor text itself, an unresolved `{{name}}` is underlined (amber) with the message on hover.

## Variables list (sidebar, below the request list)

Shows the open `.http` file's variables, one row each: name, value, and a hover with the source. Private values and secrets are shown as `••••••`; a checkbox **Show private values** reveals private ones but never secrets. Row buttons: `✕` clears a captured value; **Make secret** moves the value into the keychain; **Remove from keychain** deletes a secret. **Clear captured values** clears all captured ones. Below: **Add secret** with a name field, a masked value field and **Save to keychain**.

Captured values (`# @capture`) live in memory for the session only. Secrets live in the OS credential store (Keychain, Credential Manager, Secret Service), per environment; only their names are stored in `.neruvik/http/secrets.json`. A secret needs at least 4 characters.

Known layout problem on `main`: the request list is a scroll area that takes all the remaining height of the panel, so the variables and secrets controls can be pushed out of view. The design should give this panel a proper structure (request list, variables, secrets as separate sections).

## Editor help

- Completions: methods at line start, header names, header values (media types, `Bearer`/`Basic`), directives after `# @`, and variables after `{{` (file variables, the environment's, captured names, dynamic ones), each with a detail line saying where the value comes from.
- Format document: normalises request lines, headers, spacing and indents JSON bodies.
- Highlighting by the `HTTP Request` grammar.

## What does not exist yet (do not design around it as if it did)

Response view beyond plain text (tabs for headers/body/raw, search, images, big bodies; #211), history browser (#208), running several requests, cookies jar, multipart forms, converters (#208), scripts and OAuth (#209), WebSocket, GraphQL, SSE/streaming (#210), request cancellation, copying a request as curl.

## Constraints for the design

- Desktop IDE (egui), dark and light themes, English and Polish text (every string is a translation key).
- Controls are small and dense (11.5-12 pt text in panels); the bar above the editor is a single row plus notice lines.
- Anything with secrets must never show a value by default and must never write a value to a file that can be committed.
- The HTTP code stays a separable module; the design should treat "HTTP" as one feature area (bar, panel, dock tab) that could become a plugin.
