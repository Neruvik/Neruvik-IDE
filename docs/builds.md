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
| Build the full IDE and Elasticsearch worker | `cargo build --locked -p neruvik -p neruvik-elastic` |
| Run all default tests | `cargo test --locked --workspace` |

The minimal aliases select `--no-default-features --features minimal`. They use OpenGL via Glow and omit the default accessibility backend. Add `mysql`, `postgres`, `sqlite` or `http-scripts` as needed. Saved connections retain their settings. A missing driver or script engine reports an error. The Elasticsearch executable builds separately in both configurations. The IDE still uses Reqwest for HTTP and other features. Run `sh scripts/check-minimal.sh` to check the dependency graph on your platform.

Cargo caches each feature combination separately. Stick to one during a work session. The dev profile optimizes egui, epaint, harfrust, read-fonts and syntect while keeping most dependencies at the default development optimization level. The release profile is unchanged. The translation catalog lives in `neruvik-locales` and is regenerated when files under `locales/` change.

## Iterate on Elasticsearch with the editor open

In a trusted local checkout, build the worker and stage its manifest beside the IDE binary.

```sh
cargo build --locked -p neruvik-elastic
sh scripts/stage-elastic-plugin.sh target/debug
cargo start
```

On Windows, run the staging script from Git Bash. Substitute your target directory if you set `CARGO_TARGET_DIR` or build for a specific target. The `NERUVIK_ELASTIC_WORKER` development flag has been retired. The IDE starts the installed worker on the first Elasticsearch operation.

1. Open **Project Plugins** from the command palette or **Plugins** in Preferences.
2. Select **Stop** and wait for **Stopped** before rebuilding. This releases the executable on Windows.
3. Edit `crates/elastic` and run `cargo build --locked -p neruvik-elastic`. If the manifest version or protocol changed, run the staging script again.
4. Select **Restart** and execute an Elasticsearch request. The worker starts with a new PID. The IDE keeps running.

Backend changes under `crates/elastic` do not require rebuilding the IDE. Changes to the panels, shared protocol and validation, credential lookup, or translation catalog can rebuild the IDE. See the [native plugin protocol](native-plugin-protocol.md) for trusted roots and limits.

For the ignored live-cluster tests, set `NERUVIK_TEST_ELASTIC_PLUGIN_DIR` to an absolute staged installation path and `NERUVIK_TEST_ELASTICSEARCH_URL` to an isolated cluster. Some of these tests create and remove test indices.

### Install, upgrade and remove the worker

Full distributions bundle the manifest and matching worker in the same directory as the IDE executable.

| Distribution | Installed location |
| --- | --- |
| Linux AppImage | `usr/bin` within the image |
| macOS app bundle | `Neruvik.app/Contents/MacOS` |
| Windows ZIP | Next to `neruvik.exe` |

Upgrade with a matching full release. For an unpacked installation you control, stop the worker and replace its binary and manifest together. For a signed macOS bundle or a Linux AppImage, replace the whole bundle or image. To remove the plugin from an unpacked build, stop it and remove `neruvik-elastic.json` and `neruvik-elastic` (or `neruvik-elastic.exe`). A user-level disable works across projects and restarts. Saved project connections, local CA decisions, and keyring entries are retained.

## Compare changes

Use Python 3.12 or later and run `cargo fetch --locked` for both revisions first. Run `python3 scripts/bench-build.py --baseline 744e045` with that commit available locally, or omit the option to measure only the new builds. Keep the toolchain, hardware, linker, environment and concurrent load constant. The script runs offline, sequentially, with fresh target directories. It changes editor spacing and the Elasticsearch response limit in temporary copies. Worker setup is timed separately from backend iteration. For persistent Cargo reports run `cargo fast --timings` or `cargo build --timings` and open the HTML report in `target/cargo-timings/`.

### Measurements on Linux

At `c4c5b4a`, using Rust 1.100.1 on x86-64 Linux with two CPUs and 8 GiB of RAM, sequential offline dev builds with fresh target directories took 263.3 seconds for the full IDE and 187.3 seconds for the minimal IDE. The minimal configuration saved 76 seconds (29%) compared with the full configuration at this revision.

In a separate warm-cache run the editor spacing change took 6.03 seconds in the minimal IDE. Building the standalone Elasticsearch worker initially took 29.9 seconds after the editor build. The subsequent response-limit edit took 0.58 seconds to rebuild the worker alone. These are single observations. [PR #249](https://github.com/Neruvik/Neruvik-IDE/pull/249) includes a later comparison against the pre-split revision. These measurements predate the font optimizations.
