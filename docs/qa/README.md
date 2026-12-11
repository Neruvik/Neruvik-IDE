# QA scenarios

QA scenarios check the editor as a person uses it: they open a project, press keys, type, and check what the app shows. Each scenario is a JSON file under `qa/scenarios/`, and the same file runs in two ways:

- **Headless**, inside `cargo test`: the real `App` is drawn frame by frame by `egui_kittest`, without a window. This runs on every pull request on Linux, macOS and Windows.
- **Live**, in the real binary and a real window: `neruvik --qa-script <file or folder>... [--qa-report report.json]`. Input goes in through eframe's raw input hook, so the native clipboard, windowing and file system take part. This runs nightly.

No scenario calls a language model. The QA agent, which lives in the private `Neruvik/LLM` repository and runs on each person's own subscription, reads this folder to write new scenarios and to check for regressions. See [catalog.md](catalog.md) for the features and the scenarios that cover them.

## Running

```sh
cargo test --bin neruvik qa_scenarios                          # every headless scenario
NERUVIK_QA_FILTER=goto cargo test --bin neruvik qa_scenarios   # paths containing "goto"
NERUVIK_QA_OS=mac cargo test --bin neruvik qa_scenarios        # simulate macOS shortcuts
cargo build && ./target/debug/neruvik --qa-script qa/scenarios --qa-report qa-live.json
```

A failed headless run prints a report for each failed scenario: the step that failed, every way the app differed from the expectation, and a snapshot of its state (open tabs, active tab, cursor, line under the cursor, carets, status). The live run exits with 0 when every scenario gave the result it should and 1 otherwise. On Linux without a display, run it under `xvfb-run -a`. Under WSLg, unset `WAYLAND_DISPLAY` so the window uses X11.

`NERUVIK_QA_OS` changes only the shortcuts the headless run sends and what `ctx.os()` returns. Code that checks the platform with `cfg!` still follows the host, so the nightly run on each real platform remains the reference.

## Isolation

Every run starts from a fresh copy of the fixture in a temporary folder, with:

- default preferences, the interface in English, and no recent projects. The live run points `NERUVIK_CONFIG_DIR` at a temporary folder, so the person's own settings are never read or written;
- no language servers, so results do not depend on what is installed;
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
| `{"click": "Save"}` | Click the widget whose accessible label is exactly this text. Headless only. |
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
| `visible` | A widget with this accessible label is on screen. Headless only. |
| `timeout_ms` | How long to wait for the state. |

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
