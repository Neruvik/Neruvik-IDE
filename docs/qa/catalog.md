# Feature catalog

The editor's features, the source files behind them, and the QA scenarios that cover them. The QA agent uses this table to decide what to check when files change, and updates it when it adds scenarios. Feature ids match the `feature` field of the scenarios in `qa/scenarios/`.

Coverage values:

- **covered**: scenarios check the main path and the edge cases that matter.
- **partial**: some paths are checked, others are not.
- **none**: no scenario yet; unit tests may still exist.
- **manual**: cannot run without outside tools or services. Check by hand.

| Feature | What a person does | Source | Scenarios | Coverage |
| --- | --- | --- | --- | --- |
| `editing.typing` | Type text, including Polish letters and emoji | `ui/editor.rs`, `text_edit/`, `carets.rs` | `editing/double-click-selects-word`, `editing/drag-selects-text`, `editing/polish-text-typing`, `editing/type-marks-dirty` | covered |
| `editing.undo` | Undo and redo | `undo.rs`, `ui/editor.rs` | `editing/redo-typing`, `editing/undo-typing` | covered |
| `editing.clipboard` | Copy, cut and paste | `ui/editor.rs`, `carets.rs` | `editing/copy-and-paste-line`, `editing/cut-and-paste-line` | partial |
| `editing.line-commands` | Duplicate, move and delete lines | `editing.rs` | `editing/delete-line`, `editing/duplicate-line`, `editing/move-line-down` | covered |
| `editing.comments` | Toggle line comments | `editing.rs` | `editing/toggle-line-comment`, `editing/uncomment-line` | covered |
| `editing.multi-cursor` | Alt+Shift+click, Alt+drag, Alt+J | `carets.rs`, `ui/editor.rs` | `editing/click-adds-caret`, `editing/column-selection`, `editing/select-next-occurrence` | partial |
| `editing.folding` | Fold and unfold code | `folding.rs`, `foldview.rs`, `ui/line_rows.rs` | `editing/fold-all-keeps-text-on-save`, `editing/fold-and-unfold` | covered |
| `editing.brackets` | Bracket matching and line wrapping | `brackets.rs`, `ui/editor.rs` | | none |
| `editing.completion` | Completion while typing or Ctrl+Space | `language.rs`, `ui/editor.rs` | `language/complete-word`, `language/phpdoc` | partial |
| `editing.suggestions` | Code suggested by Claude Code while typing, Tab to accept | `suggest.rs`, `ui/editor.rs` | `editing/suggest-while-typing` | partial |
| `editing.formatting` | Format the file | `formatting.rs` | `language/format-on-save` | covered |
| `navigation.goto-line` | Go to a line or line:column | `editing.rs` | `navigation/goto-column-past-line-end`, `navigation/goto-line-emoji-column`, `navigation/goto-line-focus-on-first-open`, `navigation/goto-line-only` | covered |
| `navigation.find-in-file` | Find in the current file | `ui/editor.rs`, `main.rs` (`find_next`) | `navigation/find-enter-keeps-going`, `navigation/find-in-file`, `navigation/find-next-wraps` | covered |
| `navigation.tabs` | Close (also with the middle button), switch and pick tabs by number | `main.rs`, `ui.rs` | `files/close-unsaved-tab-asks`, `navigation/close-tab`, `navigation/middle-click-closes-tab`, `navigation/next-tab`, `navigation/select-tab-by-number` | covered |
| `navigation.palette` | Command palette and double Shift | `ui.rs`, `search.rs` | `navigation/palette-opens-file` | partial |
| `navigation.jump-history` | Back and forward between jumps | `main.rs`, `editing.rs` | `navigation/jump-back-and-forward` | covered |
| `navigation.definition` | Go to definition, find usages, rename, call hierarchy | `language.rs`, `ui/references.rs` | `language/go-to-definition`, `language/rename-across-files` | partial |
| `language.problems` | Errors and warnings from the language server | `diagnostics.rs`, `language.rs` | `language/problems-list` | partial |
| `search.project` | Search and replace across the project | `search.rs` | `search/open-hit`, `search/replace-all-keeps-unsaved-tab`, `search/replace-all` | partial |
| `files.save` | Save, autosave | `save.rs`, `autosave.rs` | `editing/save-writes-file`, `files/autosave-after-delay`, `files/autosave-on-focus-loss`, `files/save-keeps-outside-change` | covered |
| `files.line-endings` | CRLF files stay CRLF | `save.rs`, `main.rs` | `files/crlf-kept-on-save` | partial |
| `files.reload` | Open tabs follow changes on disk | `main.rs`, `git.rs` | | none: clean tabs reload only after a Git pull, Replace All or an agent run, not on any change on disk |
| `files.shelves` | Shelve and restore tabs | `shelves.rs` | `files/shelve-and-unshelve` | partial |
| `files.scratch` | Scratch files | `main.rs` | `files/create-scratch` | partial |
| `files.drop` | Drop files on the window | `drop.rs` | `files/drop-opens-tab` | partial |
| `files.tree` | Project tree context menu: new file or folder, rename, delete (to the system trash), cut, copy and paste, drag and drop to move, copy path, reload from disk, mark a directory as excluded (not watched: read when opened, again on reload), keyboard shortcuts routed to the tree when it has the focus (F2 or Enter on macOS rename, Delete or ⌘⌫ delete, ⌘/Ctrl+C, X, V, up and down move the selected row, left and right fold and unfold directories) | `ui/tree_menu.rs`, `tree_actions.rs`, `tree_ops.rs`, `shortcuts.rs`, `lib.rs` (`scan`) | `files/tree-new-file`, `files/tree-rename-file`, `files/tree-rename-taken-name`, `files/tree-copy-paste`, `files/tree-copy-path`, `files/tree-delete-file`, `files/tree-exclude-directory`, `files/tree-keys-rename`, `files/tree-keys-delete`, `files/tree-keys-copy-paste`, `files/tree-keys-fold` | partial: the QA runs send a deleted file to a folder of the project instead of the system trash, and have no drag step, so dragging an entry onto a directory is covered by unit tests; open tabs that follow a rename or a move, cut and paste, and the file manager entry run in unit tests (a tab and a tree row share a name, which `click` cannot tell apart, and the file manager is a program outside Neruvik) |
| `files.open-problem` | A file that cannot be opened (unsupported, binary, too large, other encoding, no access, gone) shows a card instead of an empty editor | `open_problem.rs`, `ui/problem_card.rs`, `main.rs` (`load_tab`) | `files/open-unsupported-file` | partial: the other kinds run in unit tests |
| `project.open` | Open a project or a single file, welcome screen | `workspace.rs`, `welcome.rs`, `single.rs` | | none |
| `project.preferences` | Theme, font size, indentation, minimap, language and shortcuts | `preferences.rs`, `theme.rs`, `i18n.rs` | `editing/indent-follows-preference`, `navigation/shortcut-reference`, `navigation/preferences-appearance`, `navigation/preferences-search` | partial |
| `run.tasks` | Run configurations, environments, Make | `runs.rs`, `execution.rs`, `make.rs` | `run/run-configuration`, `run/picker-targets` | partial |
| `run.terminal` | Terminal and command mode | `pty.rs`, `ui/dock.rs` | | none (live only) |
| `run.tests` | Test explorer | `testing.rs`, `ui/tests_panel.rs` | | none |
| `run.debugger` | Breakpoints and debugging | `debugger.rs`, `ui/debug_panel.rs` | | manual (debugger) |
| `git.panel` | Changes grouped into Staged, Changed and Untracked, flat or tree view, stage by checkbox, commit, amend, commit and push, pull, push, history | `git.rs`, `git/panel.rs`, `history.rs`, `hunks.rs`, `commit.rs` | `git/stage-and-commit`, `git/stage-and-unstage-one-file`, `git/stage-files-in-tree-view`, `git/amend-the-previous-commit`, `git/commit-everything-from-the-menu` | partial |
| `git.diff` | The diff tab of a changed file: inline or side by side, whitespace modes (hunks that only change whitespace are collapsed), changed words marked, Change n / m and File n / m navigation, stage, unstage or revert one hunk from its header | `diff_view.rs`, `diff_view/`, `git.rs` | `git/diff-side-by-side`, `git/diff-whitespace-only-hunk`, `git/stage-one-hunk`, `git/revert-one-hunk` | partial: navigation and the whitespace menu have no scenario |
| `git.diff-with-head` | Diff with HEAD in an editor tab: each side HEAD, index, HEAD~1, a branch, tag or commit, or the editable working copy; the » arrow moves one change into the working copy | `compare.rs`, `compare/view.rs` | `git/diff-with-head-move-change` | partial: the side menus and typing in the working copy have no scenario |
| `git.move-changes` | Move single changes from a diff into the working directory: the arrow next to a change (side by side and inline), "Move hunk" on a hunk header, "Move selected lines" for picked lines, "Apply hunk" for a stash, and "Undo move" after each move | `git.rs`, `diff_view.rs`, `diff_view/draw.rs`, `hunks.rs` | `git/compare-move-hunk-and-undo`, `git/compare-move-change-with-gutter-arrow`, `git/stash-apply-hunk` | partial: picking lines by clicking rows has no scenario, only a unit test of the partial patch |
| `git.blame` | Git blame in the editor gutter: the toolbar's Blame toggle shows the author, how long ago and the subject of the commit of each run of lines, with a stripe in the commit's color and a card on hover; a click opens the commit. It is read on a worker thread and shown for a file without unsaved changes | `blame.rs`, `git.rs`, `ui/editor.rs` | `git/blame-in-the-gutter` | partial: the drawn column and the commit card are not checked, only the blame of the caret's line |
| `git.stash` | Stash tab: save, list, apply, pop and drop; Compare tab: files changed between a commit, branch or tag and the working directory (or another commit), with a swap button, untracked files and a patch export; entered from the commit menu and the branch list | `git/stash.rs`, `git/panel.rs` | `git/stash-changes-and-apply-them`, `git/compare-working-directory-with-a-commit` | partial: the revision pickers, the commit menu and the patch export have no scenario |
| `git.export` | Export pending changes from the share button of the Changes tab: all changes, staged only, files picked with Ctrl or Cmd and a click, or the current file; untracked files optional; to the clipboard (Ctrl or Cmd+Shift+C), a `.patch` file or a `.diff` file. A commit exports from its context menu in the history | `git/export.rs`, `git/panel.rs`, `history.rs` | `git/export-changes-as-diff-text` | partial: the save dialogs, picking files and the commit menu have no scenario, only unit tests of the patches |
| `git.conflicts` | Resolve merge conflicts | `conflicts.rs` | `git/resolve-conflict-with-both`, `git/resolve-conflict-with-theirs` | partial |
| `review.pull-requests` | PR panel with `gh` or `glab` | `review.rs`, `gitlab.rs`, `review/` | | manual (GitHub, GitLab) |
| `review.agent` | Start Review with Agent, check progress, hide and reopen the result with draft edits intact | `review/assist.rs` | `completed_review_can_be_reopened_without_restarting` (widget test) | manual (live forge and agent) |
| `agent.panel` | Ask, Plan, Propose, Execute | `agent.rs`, `ui/agent_panel.rs`, `proposal.rs`, `guard.rs`, `permission.rs` | `agent/apply-proposal`, `agent/ask`, `agent/execute-and-undo`, `agent/not-installed` | partial |
| `agent.permission` | Allow or deny what the agent wants to run | `permission.rs`, `guard.rs` | `agent/allow-command`, `agent/deny-command` | partial |
| `agent.tasks` | Parallel tasks in worktrees | `tasks.rs`, `worktree.rs`, `ui/tasks_panel.rs` | | manual (agent CLI) |
| `agent.recipes` | Prompt recipes | `recipes.rs` | | none |
| `data.database` | Database queries | `database.rs`, `database/` | | manual (database clients) |
| `data.http` | HTTP client for `.http` files: environments, `.env` files, captures | `http/` | `data/send-http-request`, `data/http-problems`, `editing/http-capture-directive` | partial |
| `data.http-run` | Run all requests of a file, `run`/`import` lines, `# @foreach` | `http/runner.rs`, `http/plan.rs` | `data/http-run-all`, `data/http-run-stops-at-connection-error` | partial |
| `data.http-convert` | Paste cURL, multipart and form bodies, formatting | `http/curl.rs`, `http/body.rs`, `http/format.rs` | `editing/http-paste-curl`, `editing/http-format-multipart` | partial |
| `data.http-response` | The response of a request saved as a file next to its history entry: sections, colors by type, image preview, a collapsed large body, copy, open, reveal and search | `http/body_file.rs`, `http/response_body.rs`, `http/view.rs`, `http/har.rs` | `data/http-response-file`, `data/http-response-large`, `data/http-response-image` | partial: streaming to disk, the extensions, the HAR fields, the limits of the history and the masking run in unit tests against a local server |
| `data.http-history` | Browse and compare the saved HAR history | `http/history.rs`, `http/history_view.rs` | `data/http-history` | partial |
| `data.http-scripts` | Pre-request scripts and response handlers in `.http` files: variables, `client.global`, tests, errors, limits | `http/script/`, `http/pipeline.rs`, `http/script_view.rs` | `data/http-script-tests` | partial |
| `data.http-oauth` | OAuth 2.0 tokens from the environment: `{{$auth.token("name")}}`, the Authentication tab, the token list | `http/oauth/`, `http/auth_view.rs` | `data/http-oauth-token` | partial: Authorization Code, Device and Implicit need a browser and run in unit tests against a local server |
| `data.http-graphql` | `GRAPHQL` requests: a query with JSON variables sent as a POST, the errors of the response, `GQL` in the history | `http/graphql.rs`, `http/resolve.rs`, `http/view.rs` | `data/http-graphql` | partial |
| `data.http-stream` | Server-sent event streams: detected from the response, followed live with a Stop button, the empty state, Run all not following them, `SSE` in the history | `http/sse.rs`, `http/live.rs`, `http/send.rs`, `http/stream_view.rs` | `data/http-stream`, `data/http-stream-empty`, `data/http-stream-run-all` | partial: the order of the events, the history entry and handlers run in unit tests against a local server |
| `data.http-websocket` | WebSocket sessions: messages in order with times, `=== wait-for-server`, sending a typed message, closing and reconnecting, the connection error state, Run all skipping the request, `WS` in the history with its Messages and Headers tabs | `http/websocket.rs`, `http/ws_connect.rs`, `http/ws_session.rs`, `http/socket_view.rs`, `http/live.rs` | `data/http-websocket`, `data/http-websocket-error`, `data/http-websocket-history`, `data/http-websocket-run-all` | partial: the exchange with a local server, close from the window and from the server, a refused connection, a broken one, binary frames, wss with the project's certificates, the proxy errors and the history entry run in unit tests |
| `data.elasticsearch` | Elasticsearch views | `elasticsearch.rs`, `elastic_workspace/` | `data/elasticsearch-overview`, `data/elasticsearch-operations`, `data/elasticsearch-details`, `data/elasticsearch-response`, `data/elasticsearch-diagnostics`, `data/elasticsearch-hits`, `data/elasticsearch-error`, `data/elasticsearch-completion` | partial |
| `extensions` | VS Code extensions | `extension_host.rs`, `extension_host/` | | manual (Node.js) |

## Known issues found by QA

None open. Fixed ones stay covered by their scenarios: #125 by `navigation/goto-line-focus-on-first-open`, #126 by `navigation/find-in-file`.
