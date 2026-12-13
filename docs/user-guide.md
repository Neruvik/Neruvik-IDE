# User guide

Neruvik is evolving quickly. The interface is in English by default. Polish is available under Preferences → Appearance → Language, where System follows the language of your operating system. See the [README](../README.md) for setup and external dependencies.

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

Choose **Preferences → Project → Shell for new terminals** to override the system default on this computer. The choice applies to new interactive sessions across projects. To restart an existing session, type `exit` and press Enter again after the shell exits. Command mode runs individual commands independently. The Make panel lists and runs targets. The Git panel shows status, diffs, and history, and supports staging, fast-forward pulls, and pushes. Git authentication must work without a password prompt. Open tabs' unsaved edits are reflected in their displayed diff.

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

Pasting a cURL command into a `.http` file converts it into a request and keeps the command above it as a comment. Method, headers, `-d`, `--data-urlencode`, `-F` fields, `-u` with `--basic` or `--digest`, `-b`, `-L`, `-G`, `-m`, `-o` and the URL are understood; a command without `-L` gets `# @no-redirect`. **Copy as cURL** in the context menu copies the request under the caret, and **Import Postman collection…** in the HTTP panel converts a v2.x collection file into a `.http` file: folders become separators with the folder in each request name, and collection variables become `@name = value`.

Settings › HTTP sets the proxy (the system's, none, or a host and port with an optional user whose password is kept in the credential store) and how many requests the history keeps. Client certificates and skipping the check of the host's certificate belong to an environment, in an `SSLConfiguration` object of `http-client.private.env.json`: `{"dev": {"SSLConfiguration": {"verifyHostCertificate": false, "clientCertificate": "certs/client.p12", "clientCertificateKey": "certs/client.key", "clientCertificatePassphrase": "…"}}}`. The certificate can be PEM, DER or PKCS#12 (`.p12`, `.pfx`, which holds its own key); paths are relative to that file.

**History** above the editor opens the saved HAR files of `.neruvik/http/history` as a tab: time, method, address, status and duration, filtered by text, file and status. A selected entry shows the request and the response; **Run again** sends it from the file it came from, **To .http file** adds it to that file, and **As cURL** copies a command (values from secrets are `***`, as in the file). Check two entries and **Compare** to see their headers and bodies side by side, with what changed marked. A request that got no response is saved too, with the error.

The Elasticsearch view supports cluster overview, indices, aliases, documents, and REST requests. `.es` files contain a method and path followed by an optional body. Authentication supports no credentials, username/password, or an API key. Credentials are stored in the system credential store; authenticated remote connections require HTTPS. For a private HTTPS cluster, enter the absolute path to a trusted PEM certificate or bundle in **Additional CA file**, test the connection and save it. Keep the file outside the checkout. The path is stored locally for this project, environment and server origin. Public roots and hostname checks remain enabled. Clear the field to use only the standard roots. The visual search displays up to 10,000 results. Administrative features outside the visual client can be accessed through REST.
