# Neruvik IDE

Neruvik is a native desktop IDE written in Rust and built with egui. It brings an editor, project navigation, Git, terminals, language servers, and optional AI-assisted workflows together in one application. The project is in early development: macOS is the initial target, and CI also builds and tests Windows. A Linux installation script is provided, but Linux is not currently in the CI build matrix.

![Neruvik banner](assets/logos/neruvik-banner-generated.png)

## Features

- Edit UTF-8 files with syntax highlighting, multiple cursors, search and replace, tabs, and project navigation. Language-server integrations provide completion, diagnostics, symbol navigation, and call hierarchies where supported.
- Work with Git status, diffs, history, branches, and GitHub pull requests or GitLab merge requests through the corresponding CLI.
- Run projects and Make targets, use an integrated terminal, manage shelves and scratch files, and configure environments per project.
- Connect to PostgreSQL, MySQL/MariaDB, SQLite, Elasticsearch, and HTTP endpoints using the built-in tools and the relevant external clients.
- Optionally use an installed and authenticated Claude Code or Codex CLI for questions, plans, proposed edits, and controlled execution. Agent changes can be reviewed and reverted; execution requires a Git repository and saved tabs.

The current application interface contains Polish text. Contributions to internationalization are welcome. Features and language-server support vary by tool and platform; the project is under active development.

## Getting started

Install a current stable Rust toolchain from [rustup](https://rustup.rs/) and Git. On macOS, install Xcode Command Line Tools as well. On Linux, native GTK development dependencies are required; the lint workflow installs `pkg-config` and `libgtk-3-dev` on Ubuntu.

```sh
git clone https://github.com/Neruvik/Neruvik-IDE.git
cd Neruvik-IDE
cargo run --release --locked
# Or open a project directly:
cargo run --release --locked -- /path/to/project
```

On Windows, `cargo build --release --locked` produces `target\release\neruvik.exe`. On macOS, `sh scripts/package-macos.sh` builds `target/Neruvik.app` with an ad-hoc signature; pass `--universal` for Apple Silicon and Intel. On Linux, `sh scripts/install-linux.sh` builds and installs the binary and desktop entry under your user account. Releases, when available, are on the [releases page](https://github.com/Neruvik/Neruvik-IDE/releases). Release builds are not signed with an Apple Developer or Windows code-signing certificate.

## Language tools and integrations

Syntax highlighting works locally. Completion and navigation require the relevant language server on `PATH`. For macOS, `sh scripts/install-language-tools.sh` installs supported servers; it requires Node.js, npm, Go, and rustup. Alternatively install the tools yourself:

| Language | Server installation |
| --- | --- |
| Rust | `rustup component add rust-analyzer rust-src` |
| PHP | `npm install -g intelephense` |
| Go | `go install golang.org/x/tools/gopls@latest` |
| JavaScript, JSX, TypeScript, TSX | `npm install -g typescript@5.9 typescript-language-server` |
| HTML, CSS, SCSS, JSON | `npm install -g vscode-langservers-extracted` |
| Vue | `npm install -g @vue/language-server` |
| Svelte | `npm install -g svelte-language-server` |

Server capabilities differ. Vue projects may need additional TypeScript configuration. The editor supports UTF-8 text files up to 512 KiB. PR/MR integration requires an authenticated `gh` or `glab` CLI. Database access uses `psql`, `mysql`, or `sqlite3` from `PATH`.

For a fuller overview of shortcuts, project configuration, agent modes, and integrations, see the [user guide](docs/user-guide.md).

## Project data and security

Project configuration is stored in `.neruvik/config.json`, with session data and scratch files in `.neruvik/`. Environment variables in the configuration are stored as plain text: do not put secrets there. Supported credentials are stored in the system credential store. Agent integrations invoke external CLI tools and may read project content; review their permissions and proposed changes before applying them. See [SECURITY.md](SECURITY.md) for reporting vulnerabilities.

## Contributing

Issues, documentation, design, testing, and code contributions are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md) before participating. Please use English for project documentation, issues, pull requests, and discussions so the wider community can follow along. Join the [Discord community](https://discord.gg/TZbCuDYDuZ) for questions and ideas.

## License

Neruvik's own code is available under the [MIT License](LICENSE). See the [third-party license notices](licenses/NOTICE.md) for vendored code, dependencies, and bundled fonts. Binary releases include the license files.
