<p align="center">
  <img src="assets/logos/neruvik-banner-generated.png" alt="Neruvik" width="720">
</p>

<p align="center">
  <strong>A native IDE. From the first line to green tests.</strong><br>
  Editor, language servers, Git, databases and an AI agent in one window, written in Rust. No Electron, no Chromium.
</p>

<p align="center">
  <a href="https://github.com/Neruvik/Neruvik-IDE/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/Neruvik/Neruvik-IDE?include_prereleases&sort=semver"></a>
  <a href="https://github.com/Neruvik/Neruvik-IDE/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/Neruvik/Neruvik-IDE/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="LICENSE"><img alt="MIT License" src="https://img.shields.io/github/license/Neruvik/Neruvik-IDE"></a>
  <a href="https://discord.gg/TZbCuDYDuZ"><img alt="Discord" src="https://img.shields.io/badge/Discord-join-5865F2?logo=discord&logoColor=white"></a>
</p>

<p align="center">
  <a href="https://github.com/Neruvik/Neruvik-IDE/releases/latest"><strong>Download for macOS &amp; Windows</strong></a> ·
  <a href="https://neruvik.github.io/Neruvik-IDE/">Website</a> ·
  <a href="docs/user-guide.md">User guide</a> ·
  <a href="https://discord.gg/TZbCuDYDuZ">Discord</a>
</p>

<p align="center">
  <img src="docs/media/neruvik-demo.gif" alt="Neruvik opening a file with Search Everywhere, jumping to a result from Search in Project, and showing the Git history graph" width="960">
</p>

Neruvik is a native desktop IDE written in Rust and built with egui. It brings an editor, project navigation, Git, terminals, language servers, and optional AI-assisted workflows together in one application.

> **Early development.** Neruvik is young and moving fast. The interface is in English, with Polish available under Settings → Appearance → Language. Feedback and contributions are very welcome.

## Why Neruvik?

- **Native and light.** A single Rust binary with a GPU-rendered egui window, not a browser in disguise.
- **The tools you reach for every day, in one place.** Run configurations with per-project environments, a terminal, a Git history graph, pull request review, and clients for SQL, HTTP, and Elasticsearch, without plugins to hunt for.
- **An AI agent you stay in control of.** Neruvik drives the Claude Code or Codex CLI you already use. Proposed edits come as diffs you review, changes can be reverted, and the agent's fixes are checked by running your tests.
- **Built on tools you already have.** Language servers, `git`, and `gh`/`glab` from your `PATH`; databases are reached through built-in drivers. Your project is never uploaded anywhere by Neruvik.

## Performance

### Windows

Startup to the first window and memory with this repository open, measured with [`scripts/bench-windows.ps1`](scripts/bench-windows.ps1) on a laptop with an Intel Core i5-1335U, 16 GB RAM and Windows 11, on AC power. Median of 10 warm launches; memory is the private working set of the whole process tree (Task Manager's Memory column) 10 seconds after launch.

| Editor | Startup | Memory |
|---|---|---|
| **Neruvik** (main, December 2026) | **174 ms** | **37 MiB** |
| VS Code 1.148 | 261 ms | 1001 MiB |
| WebStorm 2026.2 | 994 ms | 1646 MiB |

### macOS

Measured with [`scripts/bench-macos.swift`](scripts/bench-macos.swift) on an Intel MacBook Pro with a Core i5-1038NG7, 16 GB RAM, and macOS 26.7.3. Each editor opened the same checkout of this repository at `124ab9e`. VS Code used a separate profile with no added extensions. The script discards the first launch and reports 10 warm launches. For each launch it sums resident memory (RSS) across the process tree 10 seconds after the first visible window.

| Editor | Startup median (min–max) | Memory median |
|---|---:|---:|
| **Neruvik** (release, `124ab9e`) | **615 ms** (577–680 ms) | **98 MiB** |
| VS Code 1.135.0 | 1381 ms (1301–1408 ms) | 1446 MiB |
| IntelliJ IDEA 2026.2.1 | 1813 ms (1701–2035 ms) | 2058 MiB |

The startup timer stops at the first visible window. Painting and indexing can continue afterward, and memory can grow as language servers and indexes warm up. Run the scripts to compare the editors on your machine.

### Linux

Measured with [`scripts/bench-linux.py`](scripts/bench-linux.py) on a desktop with an AMD Ryzen 9 5900X, 126 GB RAM, an Intel Arc B570, and Fedora 43 with KDE Plasma on Wayland; the editors ran through XWayland. Each editor opened the same checkout of this repository at `87bf4c7`. VS Code used a separate profile with no added extensions. PhpStorm used a copy of an existing profile without user-installed plugins, with the default 2 GiB maximum heap and the project trusted in advance; `-Dawt.toolkit.name=XToolkit` put it on XWayland, because it otherwise runs natively on Wayland, where the script cannot see its window. The script discards the first launch and reports 10 warm launches. For each launch it sums memory across the process tree 10 seconds after the first visible window: resident memory (RSS), as in the macOS benchmark, and proportional memory (PSS), which divides each shared page among all the processes that map it.

| Editor | Startup median (min–max) | Memory median (RSS) | Memory median (PSS) |
|---|---:|---:|---:|
| **Neruvik** (AppImage, `87bf4c7`) | **129 ms** (116–143 ms) | **92 MiB** | **49 MiB** |
| **Neruvik** (release binary, `87bf4c7`) | **80 ms** (69–87 ms) | **81 MiB** | **38 MiB** |
| VS Code 1.150.0 | 346 ms (336–358 ms) | 1890 MiB | 1058 MiB |
| PhpStorm 2026.3.2 | 3686 ms (2549–4087 ms) | 3908 MiB | 3409 MiB |

## Install

Download the latest build from the [releases page](https://github.com/Neruvik/Neruvik-IDE/releases/latest):

- **macOS** (Apple Silicon and Intel): unzip `Neruvik-*-macos-universal.zip` and move `Neruvik.app` to Applications. The app is not yet signed with an Apple Developer certificate, so on first launch right-click it and choose *Open*, or run `xattr -dr com.apple.quarantine /Applications/Neruvik.app`.
- **Windows** (x64): unzip `Neruvik-*-windows-x64.zip` and run `neruvik.exe`. The binary is not yet code-signed, so SmartScreen may ask you to confirm.
- **Linux** (x86_64 and aarch64): download `neruvik-*.AppImage` for your architecture, make it executable with `chmod +x` and run it, or run `sh scripts/install-appimage.sh` from a checkout to install it with a menu entry (needs `curl` and `jq`). Releases without an AppImage need a [build from source](#building-from-source).

## Features

- Edit files in UTF-8, UTF-16, Windows-1250 and ISO-8859-2 with syntax highlighting, multiple cursors, search and replace, tabs, and project navigation. Language-server integrations provide completion, diagnostics, symbol navigation, and call hierarchies where supported.
- Work with Git status, diffs, history, branches, and GitHub pull requests or GitLab merge requests through the corresponding CLI.
- Run projects and Make targets, use an integrated terminal, manage shelves and scratch files, and configure environments per project.
- Connect to PostgreSQL, MySQL/MariaDB, SQLite, Elasticsearch, and HTTP endpoints using the built-in tools and the relevant external clients.
- Right-click in a `.sql`, `.http` or `.es` editor and choose **Save a copy as…** to open the current text in a new file. The original tab keeps its edits. Use **Open query file…** to reopen a file, even outside the project. In Elasticsearch, use **Save as…** in REST or **Save → Save as…** in Queries. Choose a new filename to avoid overwriting existing files. The picker remembers the last directory for each file type and project during the session.
- Optionally use an installed and authenticated Claude Code or Codex CLI for questions, plans, proposed edits, and controlled execution. Agent changes can be reviewed and reverted; execution requires a Git repository and saved tabs.

Features and language-server support vary by tool and platform; the project is under active development.

## Building from source

Install a current stable Rust toolchain from [rustup](https://rustup.rs/) and Git. On macOS, install Xcode Command Line Tools as well. On Linux, native GTK development dependencies are required; the CI workflow installs `pkg-config` and `libgtk-3-dev` on Ubuntu.

```sh
git clone https://github.com/Neruvik/Neruvik-IDE.git
cd Neruvik-IDE
cargo run --locked
# Or open a project directly:
cargo run --locked -- /path/to/project
```

For HTTP request scripting, first run `cargo build --locked -p neruvik-http-script`. When running a release build, use `cargo build --release --locked -p neruvik-http-script` so both executables use `target/release`.

For faster iteration, use `cargo quick` to check the editor or `cargo start` to launch a [minimal development build](docs/builds.md) with OpenGL and without database drivers or HTTP scripting.

For day-to-day development, the default Cargo profile reuses incremental build artifacts and keeps source locations in backtraces. For a debugger session that needs local variables, run `CARGO_PROFILE_DEV_DEBUG=2 cargo run --locked` in a POSIX shell, or set `CARGO_PROFILE_DEV_DEBUG` to `2` in your shell before running Cargo.

To run a release build locally:

```sh
cargo run --release --locked
```

On Windows, `cargo build --release --locked` builds the IDE executable. See [local builds](docs/builds.md) to build and stage the Elasticsearch worker beside it. On macOS, `sh scripts/package-macos.sh` builds `target/Neruvik.app` with an ad-hoc signature; pass `--universal` for Apple Silicon and Intel. On Linux, `sh scripts/install-linux.sh` builds and installs the binary and desktop entry under your user account, and `sh scripts/package-linux.sh` builds an AppImage.

## Language tools and integrations

Syntax highlighting works locally. Completion and navigation require the relevant language server on `PATH`. On macOS and Linux, `sh scripts/install-language-tools.sh` installs the language servers into `~/.local/share/neruvik/tools`, which Neruvik searches. The script checks each group of servers before installing it and installs the groups independently, so a missing or too old prerequisite skips only that group, with a message that says what it found and what to do.

```sh
sh scripts/install-language-tools.sh             # every group
sh scripts/install-language-tools.sh go rust     # only these groups
sh scripts/install-language-tools.sh --check     # report what is installed, install nothing
```

| Group | Servers | Needs |
| --- | --- | --- |
| `rust` | rust-analyzer | rustup |
| `go` | gopls | Go `GO_MIN` or newer, or `GO_AUTO_MIN` or newer with `GOTOOLCHAIN=auto` |
| `ts` | typescript-language-server, TypeScript | Node.js `NODE_MIN` or newer, npm |
| `web` | vscode-langservers-extracted | Node.js, npm |
| `vue` | @vue/language-server | Node.js, npm |
| `svelte` | svelte-language-server | Node.js, npm |
| `php` | Phpactor | PHP CLI `PHP_MIN` or newer with the extensions [below](#php-setup), curl |

The installed versions (`GOPLS_VERSION`, `TSLS_VERSION`, `TYPESCRIPT_VERSION`, `PHPACTOR_VERSION`) and the minimums in the last column (`GO_MIN`, `GO_AUTO_MIN`, `NODE_MIN`, `PHP_MIN`) are defined in [`scripts/language-tools.versions`](scripts/language-tools.versions), which also explains why each version is pinned.

The script exits with a non-zero status when a group fails to install, and `--check` does when a server is missing. A group skipped because of an unmet prerequisite is reported as skipped and does not change the exit status of a default run, but it does when you name the group or use `--check`. The script needs `scripts/language-tools.versions` next to it, so run it from a Neruvik checkout. `--check` looks in `~/.local/share/neruvik/tools`, in `~/.local/bin`, and on `PATH`; Neruvik also searches a few more places, such as `~/.cargo/bin` and `~/.npm-global/bin`. Some distributions build Go with `GOTOOLCHAIN=local` (Fedora does); run `go env GOTOOLCHAIN` to see yours. Alternatively install the tools yourself. In a Neruvik checkout, `. scripts/language-tools.versions` defines the version variables used below in your shell, so the commands match what the script installs:

| Language | Server installation |
| --- | --- |
| Rust | `rustup component add rust-analyzer rust-src` |
| PHP | [Phpactor setup](#php-setup), version `$PHPACTOR_VERSION` |
| Go | `go install golang.org/x/tools/gopls@$GOPLS_VERSION` |
| JavaScript, JSX, TypeScript, TSX | `npm install -g typescript@$TYPESCRIPT_VERSION typescript-language-server@$TSLS_VERSION` |
| HTML, CSS, SCSS, JSON | `npm install -g vscode-langservers-extracted` |
| Vue | `npm install -g @vue/language-server` |
| Svelte | `npm install -g svelte-language-server` |

Server capabilities differ. Vue projects may need additional TypeScript configuration. The editor supports text files in UTF-8, UTF-16, Windows-1250 and ISO-8859-2, and saves each in its own encoding. Files over 512 KiB, up to 512 MiB, open for reading only, without syntax colors, folding and language servers; project search covers files up to 10 MiB. PR/MR integration requires an authenticated `gh` or `glab` CLI. Databases are reached through built-in Rust drivers for PostgreSQL, MySQL/MariaDB, and SQLite; no database client is needed.

For a fuller overview of shortcuts, project configuration, agent modes, and integrations, see the [user guide](docs/user-guide.md).

### PHP setup

Neruvik starts `phpactor language-server` for PHP. PHP editing, syntax highlighting and [writing PHPDoc blocks](docs/user-guide.md#phpdoc) are available without the server. The installer installs the Phpactor release named by `PHPACTOR_VERSION` in [`scripts/language-tools.versions`](scripts/language-tools.versions) and checks the download against `PHPACTOR_SHA256`. Phpactor permits commercial use under the [MIT license](https://github.com/phpactor/phpactor/blob/2026.11.22.0/LICENSE).

- **macOS and Linux:** Install PHP CLI `PHP_MIN` or newer (see the versions file) with `mbstring`, `posix`, `tokenizer`, and `phar`. For example, use `brew install php` on macOS, or `sudo apt install php-cli php-mbstring` on Debian 12+ or Ubuntu 24.04+. Run `sh scripts/install-language-tools.sh php` to install Phpactor. For a PHP-only install, put the executable on `PATH` or in `~/.local/bin` using [Phpactor's PHAR instructions](https://phpactor.readthedocs.io/en/master/usage/standalone.html).
- **Windows:** Run the Linux build of Neruvik with WSLg and install PHP and Phpactor inside the same WSL distribution. The native Windows build provides PHP editing, syntax highlighting and PHPDoc block writing only. See the [Phpactor platform requirements](https://github.com/phpactor/phpactor/blob/2026.11.22.0/README.md#requirements).

For Composer projects, install the project's dependencies with `composer install` and open the directory containing `composer.json`. Check the server with `phpactor --version` if you installed it on `PATH`, or with `~/.local/share/neruvik/tools/bin/phpactor --version` if you ran the installer. Phpactor can miss usages in PHP files at the project root or in projects opened from dot-prefixed directories. For PHP built-ins, the PHAR can return definitions inside the archive. Neruvik opens definitions backed by files on disk.

## Project data and security

Project configuration is stored in `.neruvik/config.json`, with session data and scratch files in `.neruvik/`. Environment variables in the configuration are stored as plain text: do not put secrets there. Supported credentials are stored in the system credential store. Agent integrations invoke external CLI tools and may read project content; review their permissions and proposed changes before applying them. See [SECURITY.md](SECURITY.md) for reporting vulnerabilities.

## Roadmap

The near-term priorities are tracked as issues:

- Language server installer for Windows ([#124](https://github.com/Neruvik/Neruvik-IDE/issues/124))
- Editor essentials: code folding, split view, auto-save, Git blame ([#31](https://github.com/Neruvik/Neruvik-IDE/issues/31), [#33](https://github.com/Neruvik/Neruvik-IDE/issues/33), [#36](https://github.com/Neruvik/Neruvik-IDE/issues/36), [#37](https://github.com/Neruvik/Neruvik-IDE/issues/37))
- Accessibility: screen readers, UI scaling, high contrast ([#43](https://github.com/Neruvik/Neruvik-IDE/issues/43))

See all [open issues](https://github.com/Neruvik/Neruvik-IDE/issues), or pick a [good first issue](https://github.com/Neruvik/Neruvik-IDE/labels/good%20first%20issue).

## Contributing

Issues, documentation, design, testing, and code contributions are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md) before participating. Please use English for project documentation, issues, pull requests, and discussions so the wider community can follow along. Join the [Discord community](https://discord.gg/TZbCuDYDuZ) for questions and ideas.

## License

Neruvik's own code is available under the [MIT License](LICENSE). See the [third-party license notices](licenses/NOTICE.md) for vendored code, dependencies, and bundled fonts. Binary releases include the license files.
