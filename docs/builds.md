# Local Rust builds

Use the repository root. The default build includes WGPU, accessibility, all three database drivers and HTTP scripting. Release packaging uses that configuration.

| Task | Command |
| --- | --- |
| Check the editor without linking | `cargo quick` |
| Build or launch the minimal IDE | `cargo fast` or `cargo start` |
| Include selected integrations | `cargo fast --features sqlite,http-scripts` |
| Test the editor components | `cargo test -p neruvik-editor` |
| Test HTTP body encoding, SSE, clock and secret metadata | `cargo test -p neruvik-http` |
| Test database drivers | `cargo test -p neruvik-database --all-features` |
| Test the Elasticsearch client and worker | `cargo test -p neruvik-elastic` |
| Build the full IDE | `cargo build --locked` |
| Run all default tests | `cargo test --locked --workspace` |

The minimal aliases select `--no-default-features --features minimal`. They use OpenGL via Glow and omit the default accessibility backend. Add `mysql`, `postgres`, `sqlite` or `http-scripts` as needed. Saved connections retain their settings. A missing driver or script engine reports an error. The HTTP client, including WebSocket support, and Elasticsearch still share network libraries with the IDE. Run `sh scripts/check-minimal.sh` to check the dependency graph on your platform.

Cargo caches each feature combination separately. Stick to one during a work session. The dev profile optimizes egui, epaint, harfrust, read-fonts and syntect while keeping most dependencies at the default development optimization level. The release profile is unchanged. The translation catalog lives in `neruvik-locales` and is regenerated when files under `locales/` change.

## Iterate on Elasticsearch with the editor open

In a trusted local checkout, build the worker and start the debug IDE from the same target directory.

```sh
cargo build --locked -p neruvik-elastic
NERUVIK_ELASTIC_WORKER=1 cargo start
```

In PowerShell set `$env:NERUVIK_ELASTIC_WORKER = "1"` before `cargo start`. Rebuild with `cargo build --locked -p neruvik-elastic` after editing the request execution code. The running IDE starts the new executable on the next request. On Windows, wait for the active request to finish before replacing the executable.

This development mode trusts the sibling `neruvik-elastic` executable in the IDE build directory. Use only a directory you control. No search of PATH or project settings is involved. Each process receives a single versioned JSON request over stdin, including the selected connection's credential if authentication requires it. It writes one JSON reply to stdout and exits. The client timeout is 30 seconds and the host terminates the worker after 40 seconds. An unavailable or incompatible worker fails the request without automatic retries. Restart without the environment variable to use the embedded client.

Changes to the panel, shared protocol, client-side parsing, credential handling or application state still require rebuilding the IDE. The release build uses the embedded client. Database and HTTP packages remain linked into the IDE.

## Compare changes

Use Python 3.12 or later and run `cargo fetch --locked` for both revisions first. Run `python3 scripts/bench-build.py --baseline 744e045` with that commit available locally, or omit the option to measure only the new builds. Keep the toolchain, hardware, linker, environment and concurrent load constant. The script runs offline, sequentially, with fresh target directories. It changes editor spacing and the Elasticsearch response limit in temporary copies. Worker setup is timed separately from backend iteration. For persistent Cargo reports run `cargo fast --timings` or `cargo build --timings` and open the HTML report in `target/cargo-timings/`.

### Measurements on Linux

At `c4c5b4a`, using Rust 1.100.1 on x86-64 Linux with two CPUs and 8 GiB of RAM, sequential offline dev builds with fresh target directories took 263.3 seconds for the full IDE and 187.3 seconds for the minimal IDE. The minimal configuration saved 76 seconds (29%) compared with the full configuration at this revision.

In a separate warm-cache run the editor spacing change took 6.03 seconds in the minimal IDE. Building the standalone Elasticsearch worker initially took 29.9 seconds after the editor build. The subsequent response-limit edit took 0.58 seconds to rebuild the worker alone. These are single observations. [PR #249](https://github.com/Neruvik/Neruvik-IDE/pull/249) includes a later comparison against the pre-split revision. These measurements predate the font optimizations.
