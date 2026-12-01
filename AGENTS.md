# Kern IDE

- Kern is a Rust desktop IDE, initially targeting macOS and later Windows.
- Keep project data inside `.kern`; never commit credentials or runtime data.
- Implement real behavior, report unsupported features explicitly, and test changes.
- Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`.
