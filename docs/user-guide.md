# User guide

Neruvik is evolving quickly. The interface is in English by default. Polish is available under Settings → Appearance → Language, where System follows the language of your operating system. See the [README](../README.md) for setup and external dependencies.

## Editing and navigation

Open a project directory from the project menu. Open files from its tree or the command palette (`Cmd/Ctrl+K` or `Cmd/Ctrl+P`). `Cmd/Ctrl+F` searches the current file, `Cmd/Ctrl+Shift+F` searches the project, and `Cmd/Ctrl+S` saves. Use `Cmd/Ctrl+W` to close a tab, `Ctrl+Tab` and `Ctrl+Shift+Tab` to switch tabs, or `Cmd/Ctrl+1` through `9` to select one.

`Cmd/Ctrl+/` toggles line comments for supported languages; `Cmd/Ctrl+D` duplicates lines; `Alt+Up/Down` moves them; and `Cmd/Ctrl+Shift+K` deletes them. Use `Cmd/Ctrl+L` to go to a line or column. In the editor, `Ctrl+G` selects the next occurrence on macOS and opens Go to Line on Windows and Linux. `Cmd/Ctrl+[` and `Cmd/Ctrl+]` navigate jump history. The editor outlines the bracket at the caret and the one it pairs with; `Cmd/Ctrl+Shift+\` (VS Code) or `Ctrl+Shift+M` (IntelliJ) jumps to the match and back. Brackets inside strings and comments pair only with each other. F2 requests a language-server rename; renames that create or move files are not supported.

Project search supports code or file names, open tabs or the whole project, file masks, case, whole words, and regular expressions. There is a limit of 1,000 matches. Replace All updates files on disk and updates unsaved tabs in the editor. `$1` refers to a capture group. Double Shift opens search everywhere.

F12 goes to a definition and Shift+F12 finds usages when the language server supports them. Completion is available while typing or via `Ctrl+Space`. The call hierarchy view can show callers or callees for supported servers. The data-flow and before/after tabs use Neruvik's own text analysis rather than the language server.

Multiple cursors include Alt+Shift+click, rectangular selection with Alt+drag, and Alt+J to select successive occurrences (platform shortcuts differ on macOS). Typing, clipboard operations, undo, and redo work with multiple cursors. Completion is unavailable with multiple cursors. Line edits and external edits such as formatting, rename, or agent changes leave a single cursor.

Open **Settings → Shortcuts** to see the bindings for your operating system. Settings (`Cmd/Ctrl+,`) include themes, font size, indentation, line numbers, minimap, and wrapping of long lines. Shelves save open tabs, unsaved edits, and cursor positions under `.neruvik/shelves/`; conflicting restored versions open as separate copies. Scratch files are stored under `.neruvik/scratches/`.

## PHPDoc

In a PHP file, type `/**` on a line of its own above a declaration and press Enter. Neruvik writes the block from the code below, without a language server, lines it up with that code even if `/**` was typed at another column, and puts the cursor on the summary line:

```php
/**
 * 
 *
 * @param mixed $id
 * @return mixed
 * @throws NotFound
 */
public function load($id, int $limit = 10)
{
    return $this->find($id, $limit) ?? throw new NotFound();
}
```

A tag is written only where the signature does not say the type precisely: a missing type (written as `mixed`), or one that includes `mixed`, `array`, `iterable`, `object`, `callable` or `Closure`. Scalars such as `int` and class names get no tag. Without a return type, `@return` is `mixed` when the body returns a value or yields, or when there is no body, and `void` otherwise; a constructor or destructor without a return type gets no `@return`. Each class in a `throw new` written directly in the body gets `@throws`. Above a property or an assignment to a local variable the tag is `@var`. Above a class, interface, trait or enum the block has only the summary line.

Enter inside a doc block starts the next line with ` * `. With several cursors Enter only starts a new line. One undo removes a block just written. In doc comments completion opens by itself only while a tag such as `@pa` is being typed; `Ctrl+Space` works as elsewhere. `@param`, `@return`, `@var`, `@throws` and `@deprecated` are suggested without a language server. Tags are highlighted in every `/** */` comment, one-line ones included.

Types are not inferred from elsewhere. With Phpactor running, quick fixes (`Cmd/Ctrl+.`) offer "Add missing @param tags", which changes and saves the whole file, not only the declaration at the cursor.

Limitations of Phpactor's documentation:

- the description of a one-line `/** @var Type[] Description */` is not shown;
- members declared with `@property` or `@method` show the description of the class;
- some bold text loses part of its markers;
- hovering a type inside a doc comment can show an internal name instead of documentation.

## Documentation from language servers

**Type and Documentation** in the editor's context menu shows what the server says about the symbol at the cursor, and the completion list shows the documentation of the selected suggestion beside it, or below it in a narrow window. Markdown is formatted and the text can be selected. Only `http` and `https` links open, and images appear as their alternative text.

## Projects, tasks, terminal, and Git

Project configuration lives in `.neruvik/config.json`, and tab state in `.neruvik/session.json`. Environments are defined by the `environments` object; their variables are passed to tasks and terminal commands. Values are stored in plain text and must not contain secrets. Run configurations can specify a program, arguments, working directory, variables, and an optional Make target to run first. Templates include Cargo, Go, npm, Pytest, PHPUnit, Symfony Console, and Make.

Choose **Settings → Project → Terminal and agent → Shell for new terminals** to override the system default on this computer. The choice applies to new interactive sessions across projects. To restart an existing session, type `exit` and press Enter again after the shell exits. Command mode runs individual commands independently. The Make panel lists and runs targets. The Git panel shows status and diffs and supports staging, fast-forward pulls, and pushes. The **History** tab of the bottom panel (next to Terminal and Problems) lists the commits as a graph with branch and tag chips, the short hash, subject, author and age; filter them by branch (or all branches), author and date, or search by message, author or hash, and press **Load Older Commits** to page through a large repository. Select a commit to read its message and its changed files on the right, as a list or a tree, with line counts; click a file to open its diff in the editor area, or **Compare with working dir** to start a comparison. **File history** in the editor toolbar opens the History tab for the current file: a `File: path` chip (the × removes it), **Follow renames** (renamed commits are marked), the lines each commit added and removed in that file, and on the right the commit's change to the file, with **Compare with working copy** and **Open at this revision**. Git authentication must work without a password prompt. Open tabs' unsaved edits are reflected in their displayed diff. A diff opens in a tab inline or side by side; **Whitespace** chooses what counts as a change (hunks that only change whitespace are collapsed, and a project can remember the choice), the arrows jump between changes and files, changed words are marked inside modified lines, and a hunk can be staged, unstaged or reverted from its header. **Diff with HEAD** in the editor toolbar compares the file with HEAD, the index, the previous commit, a branch, a tag or any commit; the working copy side is editable and the » arrow in the gutter moves a change into it. The **Compare** tab of the Git panel lists the files that differ between a base (a commit, branch or tag chosen from a picker) and the working directory or another commit, with A, M, D and R marks, line counts and a flat or tree view; **Include untracked files** adds new files, the swap button exchanges the two sides, and a file opens as a diff headed `base → Working directory`. In a comparison with the working directory (and in a stash's diff) single changes can be moved into the working directory: click the arrow next to a change (the `»` in the gutter side by side), press **Move hunk** (**Apply hunk** for a stash) on a hunk header, or click lines to pick them and press **Move selected lines**. **Undo move** takes back the last move. A file with unsaved changes must be saved first, and the working copy is edited in the file's own tab or in **Diff with HEAD**. Right-click a commit in the history, or use **vs** in the branch menu, to start a comparison from it; **Export differences** copies or saves the patch. When a merge, rebase, cherry-pick or revert stops on conflicts, the Git panel shows what is in progress with **Continue**, **Skip** and **Abort** (a merge has nothing to skip), the conflicted files, the ones already resolved and the progress. A conflicted file opens in a 3-way merge editor: **Local** and **Incoming** are read-only, **Result** is a text box you can type in. The `»` and `«` buttons between the columns apply a change from the left or the right; in a conflict both can be applied, one below the other in the order clicked, and a cross takes a change back. **Apply non-conflicting changes** takes all of them, or only those from the left or the right; **Show base** adds the common ancestor, **Whitespace** chooses what counts as a change, the arrows next to **Conflict n / m** jump between conflicts, **Accept left** or **Accept right** takes one side's whole file, and **Apply** writes the result and stages the file once every conflict is decided. What the Result column shows is what is written: changes you did not apply stay out. A file deleted on one side and changed on the other shows a choice instead of columns: **Delete file** or **Keep modified file**, each with the deleting commit or the changes since the base; the choice is staged with **Apply**. Binary conflicts are not supported in the editor.

The PR panel uses the authenticated GitHub CLI (`gh`) or GitLab CLI (`glab`) depending on `origin`. It can display diffs, checks, discussions, and review actions. Review actions operate through the corresponding CLI as the signed-in user. Local agent actions use the currently checked-out code; verify the branch before applying them.

### VS Code extensions

With a project open and Node.js 20.19 or later on your PATH, open **Plugins → VS Code Extensions → Install VSIX…** and select a local package. Enable the installed extension in the same panel and open a JavaScript file. Installed packages stay in `.neruvik/extensions/`. The pilot runs one extension at a time and requires you to enable it for each project session. Enabled extensions run with your local permissions.

The pilot supports CommonJS extensions that declare `onLanguage:javascript`. It provides open document snapshots, document events, and diagnostic collections. If activation fails, the status message points to the host log in `.neruvik/logs/`.

The **Problems** panel lists findings from the active extension and language servers together with their sources. In the editor, hover over an underline to see its messages and rule codes. Editing a file clears extensions' findings from the previous revision until the extension publishes results for the current text.

## Agent workflows

The agent panel uses a locally installed, authenticated Claude Code or Codex CLI. Ask and Plan are read-only; Propose requests file content for review; Execute allows edits and selected build/test commands. Before Execute, Neruvik creates a Git snapshot without changing the index or HEAD. It requires a Git repository and saved tabs. Review changes and keep or revert them afterwards.

Project-provided Claude settings and MCP configuration are loaded only after explicitly trusting the project. Edits to sensitive configuration such as `.git`, `.claude`, `.neruvik`, and `.mcp.json` require approval. Agent-proposed edits are not applied if the target has changed since the proposal was prepared. Secrets and dangerous changes are checked by the guard, but review remains necessary.

Recipes are Markdown files under `.neruvik/prompts`; they can be invoked with `/name` and support `{input}`, `{file}`, `{selection}`, and `{diff}`. Run usage and an optional daily agent budget are stored in `.neruvik/usage.json` and project configuration respectively. Availability and cost information depend on the CLI.

## Data tools

Database sources are configured per environment. Neruvik connects to PostgreSQL, MySQL/MariaDB, and SQLite itself, without `psql`, `mysql`, or `sqlite3`: SQLite is built in and servers are reached through Rust drivers. Each source keeps its connection open on its own thread until its settings change. The **Encryption** field matches `sslmode` in `psql`: by default the connection is encrypted when the server allows it, without checking the certificate; the verifying option checks the certificate against public authorities and the host name. Environment variables of libpq, such as `PGHOST` or `PGSSLROOTCERT`, are not read. A PostgreSQL or MySQL source saved before the **Encryption** field existed is not connected while `PGSSLROOTCERT`, `~/.postgresql/root.crt`, or a MySQL option file that sets SSL would have decided how the server is verified: choose **Encryption** and save the source first. Otherwise, a PostgreSQL source follows `PGSSLMODE` until it is saved again; `verify-ca` is treated as the verifying option, so a certificate from a private authority is refused rather than accepted unchecked. Passwords are kept in the system credential store; `~/.pgpass` and `~/.my.cnf` are not read. Results arrive in pages of 500 rows from an open cursor; **Load Next 500** and **Load All** read further without running the query again, and the preview holds up to 100,000 rows. The result view tells `NULL` apart from empty text and says whether the result is complete, still open, or closed with rows left unread. **Export to CSV** writes the loaded rows and streams the rest of the result from the server into the file, in `psql --csv` format; when the result has been closed with rows left unread, only the loaded rows are written, so the file is not the complete result. Values are written as they are: a value that starts with `=`, `+`, `-`, or `@` is not neutralized, and a spreadsheet may evaluate it as a formula when the file is opened. **Cancel** stops a query, a page load, or an export on the server. Values of MySQL binary columns are shown in hex (`0x…`), and `LOAD DATA LOCAL INFILE` is refused because Neruvik does not send local files to the server. There is no fixed time limit on queries. When a script has several statements, the result of the first one that returns columns is shown. For SQLite, a later statement runs only after the shown result has been read to its end. Stopping the result, or starting another query on the same source while it is open, skips the remaining statements.

The HTTP client reads `.http` files in the project and `.neruvik/http/`. Separate requests with `###`, use `@name = value` for variables, and reference them as `{{name}}` (letters, digits, `_`, `-` and `.`; `{{client.host}}` reads a nested JSON value).

Pick an environment above the editor: "No environment", a name, or "Select environment before run". The choice is remembered per file. Names come from `http-client.env.json` (`{"dev": {"host": "localhost"}}`), found next to the `.http` file or in a parent folder up to the project root (the nearest wins), from `http-client.private.env.json` (same structure, overrides the public file), and from `.env.<name>` files. For the environment `dev` the `.env` files are read in the order `.env`, `.env.local`, `.env.dev`, `.env.dev.local`, each overriding the one before; with no environment only `.env` and `.env.local`. A `.env` file nearer to the `.http` file wins over one in a parent folder. Lines are `KEY=value` with optional `export`, `#` comments, quotes (double quotes allow `\n`, `\t`, `\"`), empty values and `${OTHER}` references; a bad line is reported with its file and line number.

A variable is looked up in this order, the first match winning: values captured from responses, `@name` lines of the file, the private JSON file, the public JSON file, the `.env` files, the variables of the project environment from the project settings, and last dynamic variables such as `{{$uuid}}`. A reference without a value is underlined, with a button that adds `@name = ` to the file. The sidebar's HTTP panel lists the variables of the open file with where each came from; private values are hidden until you ask to show them.

Keep a part of a response with `# @capture name = source` above the request line, where the source is `body.$.json.path`, `body` (the whole body), `header.Name` or `status`, for example `# @capture token = body.$.access_token`. Later requests use `{{token}}`. Captured values live in memory until the application closes or you clear them in the HTTP panel.

The private JSON file, `.env.local` and `.env.*.local` hold values that must not be committed. Neruvik offers to add them to `.gitignore` (and asks first), and the history leaves out values that came from them or from responses. It never writes secrets to a file you might commit.

Secrets live in the system's credential store (macOS Keychain, Windows Credential Manager, or the Secret Service on Linux, for example KDE Wallet or GNOME Keyring). In the HTTP panel, **Make secret** moves a variable's value there (a captured value too, so it survives a restart), and **Add secret** stores a new one. A secret is per environment, hidden in the panel, in the history and in saved HAR files, and only its name is kept in `.neruvik/http/secrets.json`. Secrets need at least 4 characters. Requests have a 60-second limit (`# @timeout` changes it) and a 2 MiB response limit, and follow up to 10 redirects unless `# @no-redirect` says otherwise.

**Run all** above the editor sends every request of the file in order, and the HTTP panel lists what came of each one: status, time, and the values a request captured. A run stops at the first connection error and marks the rest as skipped; an answer with an error status does not stop it. `run ./other.http` runs every request of another file, and `import ./other.http` followed by `run #name` runs the request with that name, from the file itself or from an imported one. Variables for what is run go in parentheses: `run #login (@host=example.org, @user=ada)`. `# @foreach id in {{ids}}` above a request sends it once for each element of a JSON array or comma-separated list (a variable, or the list written out), with the element in `{{id}}` and its position, from 0, in `{{$index}}`. The gutter's play button also works on a `run` line.

Cookies received from responses, redirects included, go into a cookie jar in `.neruvik/http/cookies.json` (at most 500 cookies, the oldest go first) and are sent back to the hosts, paths and schemes they match. An explicit `Cookie:` header adds to them and wins for the names it sets. `# @no-cookie-jar` above a request keeps the cookies of that response out of the jar. **Clear cookie jar** is in the editor's context menu and in Settings › HTTP.

A body with `Content-Type: multipart/form-data; boundary=B` is written as parts: lines `--B`, then the headers of the part (`Content-Disposition: form-data; name="title"`, add `filename="a.pdf"` for an upload), an empty line, and the content. A part whose content is `< ./file` reads that file as it is (`<@ ./file` also fills in variables). Formatting the file lays out the parts, and the editor colors them. With `Content-Type: application/x-www-form-urlencoded` write `name=value` pairs on one line or one per line starting with `&`; reserved characters are escaped, and what is already escaped (`%20`) stays. `Authorization: Digest user password` answers the server's digest challenge.

A `GRAPHQL` request sends a query: `GRAPHQL {{base_url}}/graphql`, the headers, a blank line and the query. A JSON object after one more blank line holds the variables, and `{{name}}` works in both. It goes out as a `POST` with a JSON body (`{"query": …, "variables": …}`) and `Content-Type: application/json` unless you set one; a file with `< query.graphql` holds the query and, after a blank line, its variables. A response with `errors` shows them on a red band under a banner with their count and the first message. The history lists the request as `GQL`, and **To .http file** writes it back as a `GRAPHQL` request. Subscriptions are refused with a message: they need the `graphql-transport-ws` protocol, which a `WEBSOCKET` request does not speak (it sends plain messages).

**Server-sent events.** A response with `Content-Type: text/event-stream` is a stream, whatever the request looked like, so write it as an ordinary `GET` (with `Accept: text/event-stream` if the server wants it). The HTTP panel follows it while it arrives: the status row says `Receiving stream · 12 events · 4.1 KB · 00:18` with a **Stop** button, and each event is a row with its time, a pill with its type (`event:`, `message` when the server names none), its data (several `data:` lines are joined with `⏎`) and its `id`. Before the first event it says `Connected, waiting for events`. A stream has no total timeout and no size limit; `# @timeout` does not end it, and `# @connection-timeout` still applies to connecting. The panel keeps the newest 5,000 events in memory and says how many it dropped, and the history entry keeps the newest 2 MiB of lines. While a stream is open another request cannot be sent: press **Stop** first. **Stop** (also in the bar above the file) ends the session at once and keeps what was received. The connection itself is closed when the thread that reads it wakes up: at the server's next event, or, for a server that stays silent, when the request's timeout (60 s by default) runs out. `>>` saves the lines received.

When the stream ends (or is stopped) it is saved as one history entry, listed as `SSE` with its duration as `mm:ss`: `response.content.text` holds the lines received, `_neruvik.kind` is `sse`, and `_neruvik.events` and `_neruvik.durationMs` hold the event count and the duration. Private values are masked as in every other entry.

A **response handler** (`> {% … %}`) of a stream runs once, when the stream has ended or was stopped, not while it runs: the lines reach the script worker as one job, which keeps the worker free for other scripts and keeps one slow handler from stalling the connection. `response.body` is then an object with `lines` (every line, as text), `events` (a list of `{event, data, id, json()}`, where `json()` parses `data`), `text` (all of it), and two functions that call you for each item in the order it arrived: `response.body.onEachLine((line, unsubscribe) => …)` and `response.body.onEachEvent((event, unsubscribe) => …)`. Calling `unsubscribe()` ends the calls. They can use `client.global`, `client.log`, `client.test` and everything else a handler can; what they set in `client.global` is available to the requests after the stream. For example:

```http
### Events
GET {{base_url}}/events

> {%
  let last = null
  response.body.onEachEvent((event) => { last = event.json().percent })
  client.global.set("percent", String(last))
  client.test("Finished", () => client.assert(last === 100))
%}
```

What a stream does not do: `# @capture` is skipped with a note (use a handler), the server's `retry:` is reported and the stream is not reconnected, and no `Last-Event-ID` is sent. In **Run all** (and in `run` lines and `# @foreach`) a stream is sent and recognised from its response, so it is listed as sent with a note that its events are not followed; the connection is closed, its capture and handlers are skipped, and the run goes on. Send the request on its own to follow it.

**WebSocket.** A `WEBSOCKET` request opens a connection and keeps it open: `WEBSOCKET {{base_url}}/chat` (the address must be `ws://` or `wss://`), the headers, a blank line and the messages to send. Separate several messages with a line that holds only `===`. A separator written `=== wait-for-server` makes the message after it wait until the server has sent a message that no earlier wait has used, so a greeting that came before your first message also counts. `{{name}}` works in the headers and in the messages, and a message is sent as one text message exactly as written (a JSON message may span lines). A request with no message, a separator followed by anything else, or a `wait-for-server` with no message after it is an error. For example:

```http
### Chat
WEBSOCKET {{base_url}}/chat
Authorization: Bearer {{token}}

{"type": "hello", "user": "{{user}}"}
=== wait-for-server
{"type": "join", "room": "neruvik"}
===
{"type": "message", "text": "hi"}
```

Send it with the play button next to its line, like any request. The HTTP panel shows the live session: the status row says `Connected · ws://host/chat · 00:42 · 6 messages` with a **Close connection** button, and each message is a row with its time (to the millisecond), an arrow (up for what you sent, down for what came), its text on one line and its size. While a message waits for the server the row says `Waiting for the server · message 2 of 3 waits for the server to answer`. The field under the list sends one more message (**Send**, or Enter); it works while the connection is open. **Close connection** (also **Stop** in the bar above the file) sends a close frame with code 1000 and waits up to two seconds for the server's. When the connection ends the row says `Disconnected · closed (code 1000)`, or says that the server closed it, with the code and the reason it gave; a connection that breaks without a close frame is code 1006. **Reconnect** starts the same request again from its file. A connection that cannot be made (refused, a certificate that is not accepted, a server that answers with something other than `101`) shows `Connection error` with the reason and **Try again**; it is kept in the history like any failed request. A connection cannot be cancelled while it is being made: `# @connection-timeout` (60 s by default) ends the wait.

The panel keeps the newest 5,000 rows in memory and says how many it dropped; the history keeps the newest 2 MiB of message data and cuts a single message to 256 KiB, with a note when it does. A message larger than 16 MiB closes the connection. Binary messages are shown as hex with their size and cannot be edited or sent from here. A ping is shown with the pong that answers it (the client answers automatically), and a close frame as a row with its code and reason.

The connection uses what other requests use: the proxy of Settings › HTTP, the client certificate and `verifyHostCertificate` of the environment's `SSLConfiguration`, the headers, and the cookies of the jar (a cookie the server sets with the `101` answer is kept unless `# @no-cookie-jar`). Not everything carries over, and what does not is reported, never skipped quietly: a tunnel is opened only through an `http://` proxy (a SOCKS proxy or a proxy reached over TLS is an error that names it); the proxy of the system is read from `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY` (loopback addresses are never proxied), and the network settings of the operating system are not read; `Authorization: Digest` is not sent; redirects are not followed; `# @capture`, `>>` and response handlers have nothing to work on and are skipped with a note. `Upgrade`, `Connection` and `Sec-WebSocket-Key`/`-Version` are written by the client and cannot be replaced.

A session is saved as one history entry when it ends, listed as `WS`: the handshake is the request and the answer (`101`), the messages are in Chrome's `_webSocketMessages` extension (`type` `send` or `receive`, `time` in seconds, `opcode` 1 for text, 2 for binary, 8, 9 and 10 for close, ping and pong, `data` as text, or base64 for the rest), and `_neruvik` holds `kind` `websocket`, `messages`, `durationMs`, `closeCode`, `closeReason` and `closedBy`. The file is named `…-websocket.har`. Private values are masked in the headers, the request body and every message, so a secret the server sends back is hidden too (in a binary message too, before it is encoded). The detail view has the tabs **Messages** and **Headers**, and the buttons **Reconnect**, **To .http file** (writes `WEBSOCKET url`, the headers and the messages with `===`, as the request was written) and **Export HAR** (copies the masked file). **Run all** does not start live sessions: a `WEBSOCKET` request is listed as skipped, with a line under the list saying so, and the run goes on; start it with its own play button.

Pasting a cURL command into a `.http` file converts it into a request and keeps the command above it as a comment. Method, headers, `-d`, `--data-urlencode`, `-F` fields, `-u` with `--basic` or `--digest`, `-b`, `-L`, `-G`, `-m`, `-o` and the URL are understood; a command without `-L` gets `# @no-redirect`. **Copy as cURL** in the context menu copies the request under the caret, and **Import Postman collection…** in the HTTP panel converts a v2.x collection file into a `.http` file: folders become separators with the folder in each request name, and collection variables become `@name = value`.

**Scripts.** A request can run JavaScript before it is sent and after the response arrives. Put `< {% … %}` above the request line, or `< scripts/prepare.js` to take the code from a file, and `> {% … %}` or `> scripts/check.js` below the request; inline code may span lines up to `%}`. A response handler is written where the response target `>> file` goes, after the body.

```http
### Login
< {% request.variables.set("ts", Date.now()) %}
POST {{base_url}}/api/login
Content-Type: application/json

{ "user": "{{user}}", "password": "{{password}}" }

> {%
  client.global.set("token", response.body.token)
  client.test("Status 200", () => client.assert(response.status === 200))
%}
```

What scripts can use:

- `request.variables.get/set/clear/clearAll` read and set the variables of this request; a variable set before the request wins over every other one in `{{name}}`. `request.iteration` holds `variable`, `value` and `index` for a `# @foreach` request.
- `response.status`, `response.body` (parsed when the content type is JSON), `response.headers.valueOf(name)` and `response.headers.valuesOf(name)` (every value of a header), `response.contentType.mimeType`.
- `client.global.set/get/clear/clearAll/isEmpty` are variables that live until the application closes and are read as `{{name}}` by later requests. `client.log(…)`, `client.test(name, fn)` with `client.assert(condition, message)`, and `client.sleep(ms)`. The results of the tests are in the **Tests** tab next to the response; the output and errors of each script have their own tabs.
- `jsonPath(object, "$.a.b[0]")` (keys and indexes), `xpath(xml, expression)` (a list of strings for nodes, otherwise a string, number or boolean), `crypto.md5/sha1/sha256/sha384/sha512(text, "hex" | "base64")`, `crypto.hmac.sha256(key, text)` and the same for the other hashes, `crypto.base64.encode/decode`, `$env.NAME` (the selected environment's variables only; the application's own environment is not exposed), `$uuid`, `$timestamp`, `$isoTimestamp`, `$randomInt`, `$random.uuid` and `$random.integer(from, to)`.
- `setTimeout(fn, ms)` and top-level `await`. A script with `import { x } from "./lib.js"` is a module: only relative paths to `.js` or `.mjs` files inside the project are followed.

Scripts run in QuickJS inside a separate worker process that exists only while scripts are being run: it is started by the first script, ends by itself after a minute of nothing to do, and is ended if it does not answer. A script has no file system or network of its own, a heap of 64 MiB, and as much processor time as **Settings › HTTP › Script time limit** allows (5 s by default); time spent in `client.sleep` or `setTimeout` does not count, but all delays together are limited to 30 s. A script that fails or runs out of its limits is reported in its tab, with the line and column in the file and a **Go to line** button, and the run goes on with the next request. A failed pre-request script means the request is not sent. Scripts run code that comes with the project, so they stay off until you trust it: sending a request that has scripts asks **Trust and run** or **Don't run** first, the HTTP panel shows **Trust project scripts** for a file that has scripts, and the choice is remembered per project; until then nothing with scripts is sent.

**OAuth 2.0.** Describe a way to get a token in `http-client.env.json` or `http-client.private.env.json` under `Security` › `Auth`, and use it as `{{$auth.token("example-api")}}`:

```json
{"dev": {"Security": {"Auth": {"example-api": {
  "Grant Type": "Authorization Code",
  "Auth URL": "https://auth.example.com/authorize",
  "Token URL": "https://auth.example.com/oauth/token",
  "Client ID": "kern-ide",
  "Client Secret": "{{client_secret}}",
  "Scope": "repo read:user",
  "PKCE": true
}}}}}
```

`Grant Type` is `Authorization Code` (with `"PKCE": true`, or `"Code Challenge Method": "S256"` or `"Plain"`), `Client Credentials`, `Device Authorization` (also needs `Device Auth URL`), `Implicit` or `Password` (with `Username` and `Password`). `"Client Credentials": "in body"` sends the client id and secret in the form instead of as Basic authentication. `Redirect URL` defaults to `http://localhost:8765/callback` and must point to localhost with a port. `Custom Request Parameters` adds parameters to the requests: `{"audience": "api"}` goes to both, and `{"prompt": {"Auth Request": "consent"}}` or `"Token Request"` to one. Values may use `{{variables}}`.

A flow that needs a person opens the browser and receives the redirect on the local port; Neruvik waits up to five minutes. The token is kept in the system's credential store (for the session only where there is none), used while it works, refreshed with its refresh token when it expires, and asked for again when that fails. The **Authentication** tab under a response shows the tokens the request used, how long each works, and a log of every step with secrets as `***`; its buttons get a token again, refresh it and delete it. The HTTP panel lists the tokens of the environment, and **Get OAuth token** and **Refresh OAuth token** in the editor's context menu act on the request under the caret.

Settings › HTTP sets the proxy (the system's, none, or a host and port with an optional user whose password is kept in the credential store) and how many requests, and how many megabytes, the history keeps; the oldest exchanges go first together with their files. **Clear history** in the history tab and in the HTTP menu removes them all. Client certificates and skipping the check of the host's certificate belong to an environment, in an `SSLConfiguration` object of `http-client.private.env.json`: `{"dev": {"SSLConfiguration": {"verifyHostCertificate": false, "clientCertificate": "certs/client.p12", "clientCertificateKey": "certs/client.key", "clientCertificatePassphrase": "…"}}}`. The certificate can be PEM, DER or PKCS#12 (`.p12`, `.pfx`, which holds its own key); paths are relative to that file.

Every response is saved as a file. The body is streamed to disk while it arrives, so its size is not limited by memory: up to 1 GiB is saved, and a longer body is cut and says so. Each exchange has a folder, `.neruvik/http/history/<time>-<method>/`, with `request.http`, `exchange.har` and `response.<ext>`, where the extension follows the `Content-Type` (`.json`, `.xml`, `.html`, `.txt`, `.png`, `.jpg`… and `.bin` when the type is unknown). In the HAR file `response.content._file` names the body file next to it, with `size` and `mimeType`; a text body up to 256 KiB is also kept in `content.text`, so other HAR tools can read the entry. `>>` and `>>!` write an extra copy where the request says. A request with `# @no-log` keeps only its last body, in `.neruvik/http/last/`.

The response view shows the status line, the headers and the body as sections. The body is colored by the type of its file and JSON and XML are indented for reading (the saved file is not changed). PNG, JPEG, GIF and WebP responses show a preview. A body over 256 KiB shows only its first 64 KB, with its size and buttons that open the file (an editor holds files up to 512 KiB, so from a larger body the start is opened) or show it in the file manager. **Copy** copies the body, **Open in editor** opens its file, **Show file** shows it in the file manager, and **Find** searches the text that is shown.

**History** above the editor opens the saved exchanges of `.neruvik/http/history` as a tab: time, method, address, status and duration, filtered by text, file and status. A selected entry shows the request and the response; **Run again** sends it from the file it came from, **To .http file** adds it to that file, and **As cURL** copies a command (values from secrets are `***`, as in the file). Check two entries and **Compare** to see their headers and bodies side by side, with what changed marked. A request that got no response is saved too, with the error.

The Elasticsearch view supports cluster overview, indices, aliases, documents, and REST requests. `.es` files contain a method and path followed by an optional body. Authentication supports no credentials, username/password, or an API key. Credentials are stored in the system credential store; authenticated remote connections require HTTPS. For a private HTTPS cluster, enter the absolute path to a trusted PEM certificate or bundle in **Additional CA file**, test the connection and save it. Keep the file outside the checkout. The path is stored locally for this project, environment and server origin. Public roots and hostname checks remain enabled. Clear the field to use only the standard roots. The visual search displays up to 10,000 results. Administrative features outside the visual client can be accessed through REST.
