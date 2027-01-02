# Contributing to Neruvik

Thank you for helping improve Neruvik. Contributions can include bug reports, documentation, design, tests, and code. Please follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Before you start

- Use English in issues, pull requests, documentation, comments, and project discussions so contributors can participate across languages.
- Search existing issues and pull requests before opening a new one. For a substantial change, open an issue first to discuss the approach.
- Report security vulnerabilities privately as described in [SECURITY.md](SECURITY.md), not in a public issue.

## Development setup

Install Git and stable Rust with rustfmt and Clippy. See the [build instructions in the README](README.md#building-from-source) for platform prerequisites. Clone the repository and create a branch from `main`. Run `cargo build --locked` to compile the application or `cargo run --locked` to build and launch it. `cargo all` builds it with every bundled plugin beside it.

## Submitting a change

1. Keep the change focused, explain the problem and behavior, and add or update documentation and tests where appropriate. Write each commit message as a single line of at most 160 characters, without a body.
2. Run the checks below, and if `Cargo.lock` changed, [regenerate the license report](#project-conventions). Describe any checks you could not run and why in the pull request.
3. Open a pull request against `main`, link any relevant issues, and describe how to verify the change. Screenshots are useful for visual changes.
4. Respond to review feedback. Maintainers may request changes before merging.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

CI runs these checks on Linux and Windows for every pull request and push to `main`; the release workflow runs them on macOS before packaging. Branch protection requires the Linux and Windows checks, together with one approving review, before merging. Some integration tests require external tools or services. For example, `NERUVIK_TEST_LSP=rust,php,go,typescript cargo test real_servers -- --ignored --nocapture` requires those language servers on `PATH`. Database tests connect to the servers given as `host:port:user:password:database` in `NERUVIK_TEST_POSTGRES` and `NERUVIK_TEST_MYSQL`, for example `NERUVIK_TEST_POSTGRES=127.0.0.1:5432:user:password:db NERUVIK_TEST_MYSQL=127.0.0.1:3306:user:password:db cargo test -p neruvik-database --all-features`; without them only SQLite is tested. `NERUVIK_TEST_POSTGRES_SELF_SIGNED=1` adds a TLS check against a PostgreSQL server with a self-signed certificate. `NERUVIK_TEST_DOCKER=1 cargo test -p neruvik-docker --test engine -- --ignored` runs programs in containers of a real Docker engine, those of Compose projects too, in about a minute. It names its containers, networks and projects `neruvik-qa-*` or `neruvik-<run>` and removes them, and downloads `alpine:latest` and `debian:stable-slim` only when they are missing. `NERUVIK_TEST_SSH="host other-host" cargo test -p neruvik-ssh --test server -- --ignored` runs programs on Linux hosts that your `ssh` logs in to without a question, with your own SSH settings and known hosts; it writes nothing there. `NERUVIK_TEST_SSH_PASSWORD="host password"` adds a login with a password.

### Measuring Markdown files

The `timings` tests measure how long the text and the preview of a Markdown file take, by stage and for opening, typing, changing the width and scrolling. They are ignored in normal runs, because their numbers depend on the machine. They print Markdown tables, with the first run apart from the median of the next ten; run them on an idle computer:

```sh
cargo test --release --locked --bin neruvik timings -- --ignored --nocapture --test-threads=1
```

Set `NERUVIK_TIMINGS_FILE` to the full path of a Markdown file to measure that file instead of the generated documents.

On Linux with KWin, Xwayland, `dbus-run-session` and libXtst, a script measures the same in the real window: the time from the key press or the click until the text or the preview is on screen, and the memory of the app. It works in a virtual session of its own, so it does not touch your settings or your screen. `-s KIB` sets the size of the generated document, `-f FILE` measures a file of yours and `-n RUNS` sets the number of runs. `-e vscode` and `-e phpstorm` measure these editors in the same way, in new profiles; the start of the script shows how:

```sh
cargo build --release --locked
python3 scripts/bench-markdown-linux.py
```

## Review and merge bots

[CodeRabbit](https://www.coderabbit.ai) can review pull requests against `main` using `.coderabbit.yaml` and the guidelines in `AGENTS.md`. It is optional and does not run on its own: comment `@coderabbitai review` when you want a review, and again after later pushes. Its `CodeRabbit` check is not required for merging. Treat its comments like any other review: fix them or reply with the reason. Useful commands in a pull request comment:

- `@coderabbitai review` reviews the commits added since its last review; `@coderabbitai full review` reviews the whole pull request again, and also retries a failed review.
- `@coderabbitai resolve` resolves its comments once they are addressed.

[Mergify](https://mergify.com) runs the merge queue and branch commands from `.mergify.yml`. Commands need write access to the repository; the author of a pull request from a fork may also run `update` and `refresh` on it:

- `@mergifyio queue` merges an approved pull request with green checks, after bringing it up to date with `main`. `@mergifyio dequeue` takes it out.
- `@mergifyio rebase` rebases the branch on `main` and force-pushes it. It does not work for pull requests from forks; use `@mergifyio update` there, which merges `main` into the branch.

## Project conventions

Read [AGENTS.md](AGENTS.md) for repository conventions. Follow the [BeautifulRust guidelines](.claude/skills/rust-best-practices/SKILL.md) and use the [Rust review checklist](.claude/skills/rust-review/SKILL.md) for review. The `[lints]` tables in [Cargo.toml](Cargo.toml) set lint levels, and [clippy.toml](clippy.toml) sets thresholds and disallowed methods. Keep functions under 120 lines. For egui panels, split rendering into methods that return user actions and handle those actions after drawing. Build interface from the shared components and the values of `theme`: [Interface components](AGENTS.md#interface-components) links to a page about each of them, and says when to use tabs, segmented choices and buttons. Clippy refuses the plain controls of egui.

Keep credentials and runtime data out of commits. Project settings and environment values may contain sensitive information. Do not edit the vendored egui text editor in `crates/editor/src/text_edit/upstream/` by hand. Add new editor behavior through the `Extension` trait. Put any necessary changes to the widget hooks in `scripts/text_edit.patch`, then run `sh scripts/vendor-text-edit.sh` to regenerate the files from the egui version in `Cargo.lock`. Pass `--check` to verify the generated files.

By submitting a contribution, you confirm that you have the right to license it and agree to its distribution under the project's [MIT License](LICENSE). If rights to any part belong to an employer, client, or other party, obtain permission before submitting it. Keep third-party attribution and license notices intact, and identify the origin and license of any third-party material in the pull request.

When changing `Cargo.lock`, including through a dependency bump or a merge that combines dependency changes, review the dependency licenses and regenerate the report with `sh scripts/update-license-report.sh` using [cargo-about 0.7.1](https://github.com/EmbarkStudios/cargo-about/releases/tag/0.7.1). Check whether new or updated packages need upstream notices in `licenses/additional-notices.txt`, particularly if they bundle native code, fonts, or other assets. Commit `licenses/dependencies.html` and `licenses/cargo-lock.git-hash` together with the `Cargo.lock` change: CI does not check them, but `scripts/stage-licenses.sh` stops release packaging when `Cargo.lock` no longer matches the recorded hash. That is all it compares, so also regenerate the report after changing `scripts/licenses.toml` or `scripts/license-report.hbs`. If cargo-about rejects a package, read its license files and add a `clarify` entry to `scripts/licenses.toml`; add a license to `accepted` only after checking that Neruvik can be distributed under its terms. Before redistributing an older binary, use the license notices for the dependency versions in that release.

## Architecture map

| Area | Where to start |
| --- | --- |
| Application and window | [`src/main.rs`](src/main.rs) defines `App`, owns open documents, and coordinates the egui update loop. [`src/app/`](src/app/) holds its behavior by concern: the project tree, documents, projects, tabs, and language server requests. [`src/ui.rs`](src/ui.rs) and [`src/ui/`](src/ui/) contain the window layout and panels, including the project sidebar, editor, dock, and status bar. |
| Editor and storage | [`src/ui/editor.rs`](src/ui/editor.rs) draws and connects the editor to the document. [`crates/editor/src/text_edit/`](crates/editor/src/text_edit/) contains the egui widget and its extension hooks. [`crates/editor/src/gutter.rs`](crates/editor/src/gutter.rs) draws the gutter from data and reports clicks, and [`src/gutter.rs`](src/gutter.rs) lists the marks of the features and what a click on them does. [`src/workspace.rs`](src/workspace.rs) holds project settings and file operations, and [`src/save.rs`](src/save.rs) handles manual saves and autosave. |
| Language servers and extensions | [`src/language.rs`](src/language.rs) manages language-server processes and LSP messages. [`src/editing.rs`](src/editing.rs) applies editor and workspace edits. [`src/diagnostics.rs`](src/diagnostics.rs) groups diagnostics by producer, and [`src/extension_host.rs`](src/extension_host.rs) connects VSIX extensions to the editor. See the [extension host protocol](docs/extension-host-protocol.md) for document synchronization and live diagnostics. |
| Agent and permissions | [`src/agent.rs`](src/agent.rs) coordinates agent turns and results. [`src/permission.rs`](src/permission.rs) handles agent permission prompts, and [`src/trust.rs`](src/trust.rs) stores per-project trust decisions in the user's settings. |
| Git | [`src/git.rs`](src/git.rs) wraps Git operations for the app. [`src/history.rs`](src/history.rs) implements the history graph, and [`src/worktree.rs`](src/worktree.rs) manages task worktrees and integration of their changes. |

## Translations

The interface is in English with Polish as a second language. Texts live in `locales/<area>.yml` ([rust-i18n](https://github.com/longbridge/rust-i18n) format version 2) and every key carries both languages:

```yaml
git.panel.pushed:
  en: "Pushed %{branch}"
  pl: "Wypchnięto %{branch}"
```

- Never write user-visible text as a string literal in `src/`: add a key and call `t!("area.key", name = value)`. Use named placeholders for whole sentences instead of concatenating fragments.
- Quote every value, and keep the same `%{placeholders}` in both languages.
- For counts use `i18n::plural("area.files", n)` with `.one`, `.few` and `.many` keys: Polish needs all three (1 plik, 2 pliki, 5 plików); in English `few` and `many` are the same.
- English uses Title Case for buttons, menu items and titles, and sentence case for messages and tooltips.
- If you don't speak Polish, add the English text and write the Polish value as your best attempt, and say so in the pull request; a maintainer will check it.
- `cargo test` checks that every key has both languages with matching placeholders, that every key used in `src/` exists, and that no Polish text is left in string literals outside tests.
- Prompts sent to the AI agent are written in English and ask the model to answer in the interface language.
