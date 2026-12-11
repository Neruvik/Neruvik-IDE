# Feature catalog

The editor's features, the source files behind them, and the QA scenarios that cover them. The QA agent uses this table to decide what to check when files change, and updates it when it adds scenarios. Feature ids match the `feature` field of the scenarios in `qa/scenarios/`.

Coverage values:

- **covered**: scenarios check the main path and the edge cases that matter.
- **partial**: some paths are checked, others are not.
- **none**: no scenario yet; unit tests may still exist.
- **manual**: cannot run without outside tools or services. Check by hand.

| Feature | What a person does | Source | Scenarios | Coverage |
| --- | --- | --- | --- | --- |
| `editing.typing` | Type text, including Polish letters and emoji | `ui/editor.rs`, `text_edit/`, `carets.rs` | `editing/type-marks-dirty`, `editing/polish-text-typing` | partial |
| `editing.undo` | Undo and redo | `undo.rs`, `ui/editor.rs` | `editing/undo-typing` | partial |
| `editing.clipboard` | Copy, cut and paste | `ui/editor.rs`, `carets.rs` | `editing/copy-and-paste-line` | partial |
| `editing.line-commands` | Duplicate, move and delete lines | `editing.rs` | `editing/duplicate-line`, `editing/move-line-down`, `editing/delete-line` | covered |
| `editing.comments` | Toggle line comments | `editing.rs` | `editing/toggle-line-comment` | partial |
| `editing.multi-cursor` | Alt+Shift+click, Alt+drag, Alt+J | `carets.rs`, `ui/editor.rs` | `editing/select-next-occurrence` | partial |
| `editing.folding` | Fold and unfold code | `folding.rs`, `foldview.rs`, `ui/line_rows.rs` | | none |
| `editing.brackets` | Bracket matching and line wrapping | `brackets.rs`, `ui/editor.rs` | | none |
| `editing.completion` | Completion while typing or Ctrl+Space | `language.rs`, `ui/editor.rs` | | manual (language server) |
| `editing.formatting` | Format the file | `formatting.rs` | | manual (formatter) |
| `navigation.goto-line` | Go to a line or line:column | `editing.rs` | `navigation/goto-line-only`, `navigation/goto-line-emoji-column`, `navigation/goto-column-past-line-end`, `navigation/goto-line-focus-on-first-open` (known issue) | covered |
| `navigation.find-in-file` | Find in the current file | `ui/editor.rs`, `main.rs` (`find_next`) | `navigation/find-in-file` (known issue) | partial |
| `navigation.tabs` | Close, switch and pick tabs by number | `main.rs`, `ui.rs` | `navigation/close-tab`, `navigation/select-tab-by-number`, `navigation/next-tab` | covered |
| `navigation.palette` | Command palette and double Shift | `ui.rs`, `search.rs` | | none |
| `navigation.jump-history` | Back and forward between jumps | `main.rs`, `editing.rs` | | none |
| `navigation.definition` | Go to definition, find usages, rename, call hierarchy | `language.rs`, `ui/references.rs` | | manual (language server) |
| `search.project` | Search and replace across the project | `search.rs` | | none |
| `files.save` | Save, autosave | `save.rs`, `autosave.rs` | `editing/save-writes-file` | partial |
| `files.line-endings` | CRLF files stay CRLF | `save.rs`, `main.rs` | `files/crlf-kept-on-save` | partial |
| `files.reload` | Open tabs follow changes on disk | `main.rs`, `git.rs` | | none: clean tabs reload only after a Git pull, Replace All or an agent run, not on any change on disk |
| `files.shelves` | Shelve and restore tabs | `shelves.rs` | | none |
| `files.scratch` | Scratch files | `main.rs` | | none |
| `files.drop` | Drop files on the window | `drop.rs` | | none |
| `project.open` | Open a project or a single file, welcome screen | `workspace.rs`, `welcome.rs`, `single.rs` | | none |
| `project.preferences` | Theme, font size, indentation, minimap, language | `preferences.rs`, `theme.rs`, `i18n.rs` | | none |
| `run.tasks` | Run configurations, environments, Make | `runs.rs`, `execution.rs`, `make.rs` | | none |
| `run.terminal` | Terminal and command mode | `pty.rs`, `ui/dock.rs` | | none (live only) |
| `run.tests` | Test explorer | `testing.rs`, `ui/tests_panel.rs` | | none |
| `run.debugger` | Breakpoints and debugging | `debugger.rs`, `ui/debug_panel.rs` | | manual (debugger) |
| `git.panel` | Status, diff, stage, commit, pull, push, history | `git.rs`, `history.rs`, `hunks.rs`, `commit.rs` | | none |
| `git.conflicts` | Resolve merge conflicts | `conflicts.rs` | | none |
| `review.pull-requests` | PR panel with `gh` or `glab` | `review.rs`, `gitlab.rs`, `review/` | | manual (GitHub, GitLab) |
| `agent.panel` | Ask, Plan, Propose, Execute | `agent.rs`, `ui/agent_panel.rs`, `proposal.rs`, `guard.rs`, `permission.rs` | | manual (agent CLI) |
| `agent.tasks` | Parallel tasks in worktrees | `tasks.rs`, `worktree.rs`, `ui/tasks_panel.rs` | | manual (agent CLI) |
| `agent.recipes` | Prompt recipes | `recipes.rs` | | none |
| `data.database` | Database queries | `database.rs`, `database/` | | manual (database clients) |
| `data.http` | HTTP client for `.http` files | `http.rs` | | none |
| `data.elasticsearch` | Elasticsearch views | `elasticsearch.rs`, `elastic_workspace/` | | manual (cluster) |
| `extensions` | VS Code extensions | `extension_host.rs`, `extension_host/` | | manual (Node.js) |

## Known issues found by QA

| Scenario | Issue |
| --- | --- |
| `navigation/goto-line-focus-on-first-open` | #125: The first Go to Line dialog of a session opens without focus in its input, so typed text goes nowhere. Reopening it works. Seen headless and in the real window. |
| `navigation/find-in-file` | #126: Mod+F opens the find bar without focusing its input, so the search text is typed into the file. |
