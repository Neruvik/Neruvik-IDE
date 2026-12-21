# QA scenarios

QA scenarios check the editor as a person uses it: they open a project, press keys, type, and check what the app shows. Each scenario is a JSON file under `qa/scenarios/`, and the same file runs in two ways:

- **Headless**, inside `cargo test`: the real `App` is drawn frame by frame by `egui_kittest`, without a window. This runs on every pull request on Linux, macOS and Windows.
- **Live**, in the real binary and a real window: `neruvik --qa-script <file or folder>... [--qa-report report.json]`. Input goes in through eframe's raw input hook, so the native clipboard, windowing and file system take part. This runs nightly.

No scenario calls a language model. The QA agent, which lives in the private `Neruvik/LLM` repository and runs on each person's own subscription, reads this folder to write new scenarios and to check for regressions. See [catalog.md](catalog.md) for the features and the scenarios that cover them.

## Running

```sh
cargo build --locked -p neruvik-elastic -p neruvik-http-script -p neruvik-http -p neruvik-database -p neruvik-framework \
  --features neruvik-http/worker,neruvik-database/workers,neruvik-framework/worker
sh scripts/stage-elastic-plugin.sh target/debug
sh scripts/stage-optional-plugins.sh target/debug
export NERUVIK_QA_ELASTIC_PLUGIN_DIR="$PWD/target/debug"
export NERUVIK_QA_HTTP_PLUGIN_DIR="$PWD/target/debug"
export NERUVIK_QA_DATABASE_PLUGIN_DIR="$PWD/target/debug"
export NERUVIK_QA_FRAMEWORK_PLUGIN_DIR="$PWD/target/debug"
cargo test --bin neruvik qa_scenarios                          # every headless scenario
NERUVIK_QA_FILTER=goto cargo test --bin neruvik qa_scenarios   # paths containing "goto"
NERUVIK_QA_OS=mac cargo test --bin neruvik qa_scenarios        # simulate macOS shortcuts
cargo build && ./target/debug/neruvik --qa-script qa/scenarios --qa-report qa-live.json
```

Build and stage the native workers before running the integration scenarios. The headless runner takes trusted installation paths from the variables above. The live IDE resolves workers beside its executable. On Windows, use Git Bash for the commands above.

A failed headless run prints a report for each failed scenario: the step that failed, every way the app differed from the expectation, and a snapshot of its state (open tabs, active tab, cursor, line under the cursor, carets, status, the names of the widgets on screen). The live run exits with 0 when every scenario gave the result it should and 1 otherwise. On Linux without a display, run it under `xvfb-run -a`. Under WSLg, unset `WAYLAND_DISPLAY` so the window uses X11.

`NERUVIK_QA_OS` changes only the shortcuts the headless run sends and what `ctx.os()` returns. Code that checks the platform with `cfg!` still follows the host, so the nightly run on each real platform remains the reference.

## Isolation

Every run starts from a fresh copy of the fixture in a temporary folder, with:

- default preferences, the interface in English, and no recent projects. The live run points `NERUVIK_CONFIG_DIR` at a temporary folder, so the person's own settings are never read or written;
- no language servers and no agent, so results do not depend on what is installed and no run spends anyone's tokens. A scenario can bring [stand-ins](#stand-ins) for them;
- a fresh egui memory (focus, window positions, widget state) for each scenario in a live run.

## Format

```json
{
  "name": "Go to line counts emoji as one column",
  "feature": "navigation.goto-line",
  "fixture": "unicode",
  "steps": [
    {"open": "emoji.txt"},
    {"keys": "Mod+L"},
    {"type": "2:3"},
    {"keys": "Enter"},
    {"expect": {"cursor": [2, 3]}}
  ]
}
```

| Field | Meaning |
| --- | --- |
| `name` | What the scenario shows, as a sentence. |
| `feature` | The [catalog](catalog.md) entry it covers. |
| `fixture` | A folder under `qa/fixtures/`, copied for each run. |
| `git` | `true` makes the copy a Git repository with one commit of every file. |
| `modes` | `["headless"]`, `["live"]` or both (the default). |
| `os` | `mac`, `windows` or `linux`: the scenario runs headless with that platform's shortcuts, and live only on that platform. |
| `known_issue` | A known bug the scenario reproduces. See [Known issues](#known-issues). |
| `notes` | Anything a reader should know, such as a workaround in the steps. |

### Steps

| Step | Effect |
| --- | --- |
| `{"open": "src/main.rs"}` | Open a project file in a tab, as clicking it in the tree does. |
| `{"keys": "Mod+Shift+K Enter"}` | Press key chords, separated by spaces. `Mod` is Cmd on macOS and Ctrl elsewhere; `Ctrl`, `Cmd` (macOS only), `Alt` and `Shift` are literal. Keys use egui names: `A`–`Z`, `Num0`–`Num9`, `Enter`, `Escape`, `Tab`, `ArrowUp`, `Home`, `F2`, `Slash` and so on. `Mod+C`, `Mod+X` and `Mod+V` become copy, cut and paste as a native window sends them. |
| `{"type": "text\nmore"}` | Type text. A newline presses Enter. |
| `{"paste": "text"}` | Paste text. |
| `{"click": "Save"}` | Click the widget with exactly this name: its accessible label, the hint of an empty text field, or the text of a list to choose from. Waits up to 3 seconds until there is exactly one, enabled and no longer moving. Headless only. |
| `{"middle_click": "lib.rs"}` | Like `click`, with the middle button: it closes a tab. Headless only. |
| `{"right_click": "src"}` | Like `click`, with the right button: it opens a context menu, whose entries `click` then picks. Headless only. |
| `{"click_text": {"at": [line, column]}}` | Click in the editor's text. `"clicks": 2` selects a word, and `"modifiers": "Alt+Shift"` holds keys. Lines hidden in a fold do not count. |
| `{"drag_text": {"from": [1, 1], "to": [3, 4]}}` | Drag over the editor's text, also with `modifiers`. |
| `{"drop_files": ["src/lib.rs"]}` | Drop files of the project on the window. |
| `{"git": ["checkout", "-b", "other"]}` | Run `git` in the project. It must succeed, or fail when the first item is `"!"`, as in `["!", "merge", "other"]`. |
| `{"caret": [line, column]}` | Put the caret at a 1-based line and character column. |
| `{"write_file": {"path": "a.txt", "text": "…"}}` | Change a file on disk behind the editor's back. |
| `{"window_focus": false}` | The window loses or regains the system's focus. |
| `{"frames": 5}` | Let frames pass without input. |
| `{"expect": {…}}` | Wait until the app shows the state, up to `timeout_ms` (3000 by default). |

### Expectations

Every field that is set must hold at once. Lines and columns start at 1, and columns count characters, so an emoji is one column.

| Field | Holds when |
| --- | --- |
| `active` | The active tab is this project path, with `/` separators. |
| `tabs` | These tabs are open, in this order. |
| `text`, `text_contains`, `text_lacks` | The active tab's text, with `\n` line ends, is, contains or lacks this. |
| `line` | `[number, "text"]`: this line of the active tab is exactly this text. |
| `cursor` | `[line, column]` of the primary caret. |
| `carets` | The number of carets. |
| `dirty` | Whether the active tab has unsaved changes. |
| `status_contains` | The status bar's message contains this. |
| `files` | `{"path": "text"}`: files on disk have exactly this text, line endings included. |
| `clipboard` | The text last copied. In a live run, the real clipboard. |
| `visible`, `hidden` | A widget with this name, as for `click`, is or is not on screen. Headless only. |
| `shown_contains`, `shown_lacks` | The editor draws, or does not draw, this text. Unlike `text`, it leaves out the lines hidden in a fold. |
| `blame_contains` | The Git blame of the line the caret is on, as `author hash subject`, contains this. |
| `answer_contains` | The agent's last answer contains this. |
| `git` | What Git says: `branch`, `subject` of the last commit, and the sorted file lists `staged`, `unstaged`, `untracked` and `conflicted`. |
| `timeout_ms` | How long to wait for the state. |

## Stand-ins

A scenario can replace what it would otherwise need installed or running. All of it is in the scenario file, next to `steps`:

```json
"preferences": {"auto_save": "after_delay"},
"files": {"api.http": "GET ${HTTP}/users\n"},
"http": {"GET /users": {"status": 200, "body": [{"name": "Ada"}]}},
"language_servers": {
  "rust-analyzer": {
    "initialize": {"capabilities": {"definitionProvider": true}},
    "textDocument/definition": {"uri": "${ROOT}/src/lib.rs", "range": {}}
  }
},
"agent": [
  {"prompt_contains": "notes", "asks": {"tool": "Bash", "input": {"command": "make notes"}},
   "writes": {"notes.txt": "made\n"}, "answer": "Finished."}
]
```

- `preferences` change the defaults, with the names and values of the preferences file.
- `files` are added to the fixture's copy, before the Git commit. `${HTTP}` is the address of the HTTP server and `${WS}` the same address as `ws://`.
- `setup` takes `git` and `write_file` steps that prepare the project before the app opens it, such as a merge conflict.
- `http` starts a server on a free local port. Other paths answer 404. Each connection is served on its own thread. A reply is a `status` and a `body`, with an optional `content_type`; `repeat` sends the text of the body that many times, for a body of several megabytes, and `base64` sends bytes instead, such as an image. A reply can also be a server-sent event stream: `"GET /events": {"stay_open": true, "stream": [{"event": "progress", "data": "{\"percent\": 20}", "id": "8", "delay_ms": 100}]}` sends each event after its `delay_ms` (`event`, `id` and `delay_ms` are optional; a `data` with several lines becomes several `data:` lines). With `stay_open` the connection stays open after the last event, sending a comment now and then, until the client hangs up or the run ends, so that only Stop can end the stream. A reply with `websocket` accepts a WebSocket upgrade on its path and keeps the connection open: `"GET /chat": {"websocket": {"greeting": ["hi"], "replies": {"hello": ["welcome"]}, "echo": true, "close_after": 3}}` sends the `greeting` texts at once, answers a message with the texts `replies` lists for it (and `echo: <text>` for the others when `echo` is set), and, with `close_after`, closes with code 1000 and the reason `bye` after that many messages. `${WS}` in `files` is the address of the server as `ws://`.
- `language_servers` names a server's program and the result of each method. `${ROOT}` is the project's URI. `textDocument/publishDiagnostics` is sent when a file is opened. Other requests answer `null`.
- `agent` plays Claude Code: one entry for each run of the CLI. With `asks` it first asks for permission, and changes no files when that is denied. `answer` is a text, or JSON for the modes that expect it.

The programs are one small Rust file, `qa/fakes/program.rs`, which a run compiles with `rustc` the first time it needs it. Stand-ins check how the editor talks to a program, not whether a real version of that program still answers the same way.

## Writing reliable scenarios

- Use `expect`, never `frames`, to wait for something. An `expect` waits until the state appears, so a slow machine only takes longer. `frames` is for letting a dialog settle between keys, as a person's typing would.
- Check the result a person sees, such as the text, cursor, tabs or files on disk. Do not check how the code got there.
- A scenario for a new feature must fail on the commit before the feature. If it passes there, it does not test the feature.
- Keep the steps to what a person does. When a step works around a bug, say so in `notes` and add a separate scenario with `known_issue` for the bug.
- Put new fixtures under `qa/fixtures/`. They are stored byte for byte (`-text` in `.gitattributes`), so CRLF and encodings survive checkouts.
- Run a new scenario several times and in both modes before relying on it. A scenario that sometimes fails is a bug in the scenario or in the app; quarantine is not an option.

## Known issues

A scenario with `known_issue` reproduces a bug that is not fixed yet. Its run must fail. When it passes, the run fails and asks to remove the marker. A fixed bug thus turns into a regression test, and the scenario never goes quiet.

## Nightly run

`.github/workflows/qa-nightly.yml` runs every night, and on demand. It runs:

- the headless scenarios three times on Linux, macOS and Windows, so a scenario whose result changes between runs is reported as unstable;
- the live scenarios in the real binary on each platform, under `xvfb-run` on Linux;
- on Sundays, `cargo mutants` over the editing modules, to measure how many deliberate bugs the tests catch.

The results are posted to the `#qa-reports` Discord channel.
