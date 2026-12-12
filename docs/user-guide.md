# User guide

Neruvik is evolving quickly. The interface is in English by default. Polish is available under Preferences → Appearance → Language, where System follows the language of your operating system. See the [README](../README.md) for setup and external dependencies.

## Editing and navigation

Open a project directory from the project menu. Open files from its tree or the command palette (`Cmd/Ctrl+K` or `Cmd/Ctrl+P`). `Cmd/Ctrl+F` searches the current file, `Cmd/Ctrl+Shift+F` searches the project, and `Cmd/Ctrl+S` saves. Use `Cmd/Ctrl+W` to close a tab, `Ctrl+Tab` and `Ctrl+Shift+Tab` to switch tabs, or `Cmd/Ctrl+1` through `9` to select one.

`Cmd/Ctrl+/` toggles line comments for supported languages; `Cmd/Ctrl+D` duplicates lines; `Alt+Up/Down` moves them; and `Cmd/Ctrl+Shift+K` deletes them. `Ctrl+G` or `Cmd/Ctrl+L` goes to a line or line and column. `Cmd/Ctrl+[` and `Cmd/Ctrl+]` navigate jump history. The editor outlines the bracket at the caret and the one it pairs with; `Cmd/Ctrl+Shift+\` (VS Code) or `Ctrl+Shift+M` (IntelliJ) jumps to the match and back. Brackets inside strings and comments pair only with each other. F2 requests a language-server rename; renames that create or move files are not supported.

Project search supports code or file names, open tabs or the whole project, file masks, case, whole words, and regular expressions. There is a limit of 1,000 matches. Replace All updates files on disk and updates unsaved tabs in the editor. `$1` refers to a capture group. Double Shift opens search everywhere.

F12 goes to a definition and Shift+F12 finds usages when the language server supports them. Completion is available while typing or via `Ctrl+Space`. The call hierarchy view can show callers or callees for supported servers. The data-flow and before/after tabs use Neruvik's own text analysis rather than the language server.

Multiple cursors include Alt+Shift+click, rectangular selection with Alt+drag, and Alt+J to select successive occurrences (platform shortcuts differ on macOS). Typing, clipboard operations, undo, and redo work with multiple cursors. Completion is unavailable with multiple cursors. Line edits and external edits such as formatting, rename, or agent changes leave a single cursor.

Settings (`Cmd/Ctrl+,`) include themes, font size, indentation, line numbers, minimap, and wrapping of long lines. Shelves save open tabs, unsaved edits, and cursor positions under `.neruvik/shelves/`; conflicting restored versions open as separate copies. Scratch files are stored under `.neruvik/scratches/`.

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

The HTTP client reads `.http` files in the project and `.neruvik/http/`. Separate requests with `###`, use `@name = value` for variables, and reference them as `{{name}}`; selected environment values take precedence. Requests have a 30-second limit and a 2 MiB response limit and do not follow redirects.

The Elasticsearch view supports cluster overview, indices, aliases, documents, and REST requests. `.es` files contain a method and path followed by an optional body. Authentication supports no credentials, username/password, or an API key. Credentials are stored in the system credential store; authenticated remote connections require HTTPS. Custom CA certificates are not currently supported. The visual search displays up to 10,000 results. Administrative features outside the visual client can be accessed through REST.
