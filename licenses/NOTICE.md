# Neruvik license notices

Neruvik's own code is available under the MIT License. See [LICENSE](../LICENSE) in the source repository or `Neruvik-MIT.txt` in a binary distribution.

- **egui TextEdit** has been copied and modified in Neruvik. Its original MIT notice is in [LICENSE-egui-MIT](../crates/editor/src/text_edit/LICENSE-egui-MIT) or `egui-MIT.txt` in a binary distribution. The source copy and the patch are based on [egui 0.31.1](https://github.com/emilk/egui/tree/0.31.1/crates/egui/src/widgets/text_edit).
- **Rust dependencies** and their license texts are listed in [dependencies.html](dependencies.html). [additional-notices.txt](additional-notices.txt) includes upstream notices missing from some Cargo packages and notices for bundled native code and font data, including Inter and Roboto Mono (SIL Open Font License 1.1) in Linux builds.
- **Rust standard library** copyright information is copied from the build toolchain to `Rust-COPYRIGHT-library.html` in binary distributions.
- **option-ext 0.2.0** is licensed under MPL-2.0. Its complete source, including the license, is available in the [exact Cargo package](https://static.crates.io/crates/option-ext/option-ext-0.2.0.crate) and can be browsed on [docs.rs](https://docs.rs/crate/option-ext/0.2.0/source/).
- **D-Bus on Linux** is vendored through `libdbus-sys` 0.2.7. The bundled library is available under AFL-2.1, as described in the additional notices. Its complete source is in `vendor/dbus` in the [exact Cargo package](https://static.crates.io/crates/libdbus-sys/libdbus-sys-0.2.7.crate), which is also browsable on [docs.rs](https://docs.rs/crate/libdbus-sys/0.2.7/source/vendor/dbus/).
- **AppImage runtime** (Linux AppImage only): [type2-runtime](https://github.com/AppImage/type2-runtime/tree/20251108) statically links libfuse (LGPL-2.1, modified), squashfuse, zstd, zlib, musl and mimalloc. Their license texts and source locations are in `appimage-runtime-notices.txt`, in `licenses/` of the source repository and in the AppImage. Releases with an AppImage also attach the libfuse and runtime sources.
- **BeautifulRust** guidance is supplied with its [separate MIT notice](../.claude/skills/LICENSE-BeautifulRust) in the source repository.

Optional external tools, such as Phpactor (MIT), Claude Code, Codex, and database clients, are installed separately and use their own terms.
