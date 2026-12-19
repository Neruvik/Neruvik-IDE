# Local Rust builds

Use the repository root. The default IDE enables WGPU, accessibility, all three database drivers and the HTTP script client. Release packaging builds the workers separately.

| Task | Command |
| --- | --- |
| Check the editor without linking | `cargo quick` |
| Build or launch the minimal IDE | `cargo fast` or `cargo start` |
| Include selected integrations | `cargo fast --features sqlite,http-scripts` |
| Test the editor components | `cargo test -p neruvik-editor` |
| Test HTTP body encoding, SSE, clock and secret metadata | `cargo test -p neruvik-http` |
| Test database drivers | `cargo test -p neruvik-database --all-features` |
| Test the Elasticsearch client and worker | `cargo test -p neruvik-elastic` |
| Build the full IDE and both workers | `cargo build --locked -p neruvik -p neruvik-elastic -p neruvik-http-script` |
| Run all default tests | `cargo test --locked --workspace` |

The minimal aliases select `--no-default-features --features minimal`. They use OpenGL via Glow and omit the default accessibility backend. Add `mysql`, `postgres`, `sqlite` or `http-scripts` as needed. Saved connections retain their settings. A missing driver or script engine reports an error. The Elasticsearch executable builds separately in both configurations. The IDE still uses Reqwest for HTTP and other features. Run `sh scripts/check-minimal.sh` to check the dependency graph on your platform.

Cargo caches each feature combination separately. Stick to one during a work session. The dev profile optimizes egui, epaint, harfrust, read-fonts and syntect while keeping most dependencies at the default development optimization level. The release profile is unchanged. The translation catalog lives in `neruvik-locales` and is regenerated when files under `locales/` change.

## Use the local plugin marketplace

The default build includes the SQLite marketplace. A minimal build can opt in with
`cargo fast --features marketplace`. See the [marketplace guide](../site/plugins/marketplace.html)
for source setup, signed catalogs, explicit activation, and rollback.

## Develop HTTP request scripts

If you use the `http-scripts` feature, build the separate engine with
`cargo build --locked -p neruvik-http-script`. The client launches it alongside the
IDE executable when a request first needs scripting. It uses the existing script
protocol, scope, limits and idle timeout. Changes to the engine under `crates/http-script`
can be built independently. Restart the IDE or let the worker exit after a minute idle
to pick up the replacement. On Windows, wait for the worker to exit before overwriting
the binary. Full releases include this executable. The minimal IDE omits the script
client unless you enable `http-scripts`.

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

Use Python 3.12 or later and run `cargo fetch --locked` for both revisions first. Run `python3 scripts/bench-build.py --baseline 744e045` with that commit available locally, or omit the option to measure only the new builds. Keep the toolchain, hardware, linker, environment and concurrent load constant. The script runs offline, sequentially, with fresh target directories. It changes editor spacing and the Elasticsearch response limit in temporary copies. Worker setup is timed separately from backend iteration. Each edit series defaults to five builds. Editor spacing cycles through 6, 7 and 8 pixels and the response cap through 2, 3 and 4 MiB. The script prints each elapsed time, the median and the minimum and maximum. Clean and worker setup are single measurements. Each time covers the whole Cargo invocation including linking.

Run `python3 scripts/bench-build.py --mode full --samples 5` for the default IDE and standalone worker, or use `--mode minimal` for the minimal IDE and worker. If supplied, the baseline runs first and measures the embedded backend.

For persistent Cargo reports run `cargo fast --timings` or `cargo build --timings` and open the HTML report in `target/cargo-timings/`.

### Measurements on Linux

At `c4c5b4a`, using Rust 1.100.1 on x86-64 Linux with two CPUs and 8 GiB of RAM, sequential offline dev builds with fresh target directories took 263.3 seconds for the full IDE and 187.3 seconds for the minimal IDE. The minimal configuration saved 76 seconds (29%) compared with the full configuration at this revision.

In a separate warm-cache run the editor spacing change took 6.03 seconds in the minimal IDE. Building the standalone Elasticsearch worker initially took 29.9 seconds after the editor build. The subsequent response-limit edit took 0.58 seconds to rebuild the worker alone. These are single observations. [PR #249](https://github.com/Neruvik/Neruvik-IDE/pull/249) includes a later comparison against the pre-split revision. These measurements predate the font optimizations.

### Five edits per target on Linux

With application sources at `50eb24b`, a full offline dev build took 499.103 s from a fresh target directory. Building the standalone worker in that directory after the editor series took 45.650 s. This run used Rust 1.100.1 on Linux x86-64 with a two-CPU quota and 8 GiB of RAM.

```sh
CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 python3 scripts/bench-build.py --mode full --samples 5
```

| Warm target | Samples in order (s) | Median (s) | Range (s) |
| --- | --- | --- | --- |
| IDE after editor edit | 52.575, 48.100, 53.374, 42.551, 46.297 | 48.100 | 42.551–53.374 |
| Worker after response limit edit | 1.691, 1.207, 2.214, 2.098, 2.186 | 2.098 | 1.207–2.214 |

These measurements include linking. The run reused compiled dependencies with Rust incremental compilation disabled. It did not measure a pre-split baseline under the same conditions.

### Worker isolation after generalizing the host

On Linux x86-64 with Rust 1.100.1, a two-CPU quota and 8 GiB of RAM, five warm
Elasticsearch worker builds after editing `MAX_RESPONSE` took 1.985, 1.544, 1.538,
1.742 and 1.793 seconds. The median was 1.742 seconds. These offline dev builds
included linking and ran with incremental compilation and debug information off.
License generation ran concurrently during this series.

After each edit the worker hash changed and `cargo build -p neruvik --verbose`
reported the IDE as fresh in 0.428–0.698 seconds. The IDE SHA-256 stayed
`fd5227aa0b18f645072c18491e5c78dd9bb8bd593b8c956230972706f12de426`.
This series verifies binary isolation. It used the current workspace and did not
exercise an open editor, compare against the embedded baseline, or measure clean builds.

### Verify the packaged workers

Run `sh scripts/check-packaged-plugin.sh BINARY_DIRECTORY` after staging or extracting the
distribution. Pass `Neruvik.app/Contents/MacOS` on macOS, the directory containing
`neruvik.exe` on Windows, or `squashfs-root/usr/bin` from `--appimage-extract` on Linux.
The check uses the installed manifest and worker with a local HTTP fixture. It disables
the plugin during a write, checks that the write is never replayed, re-enables it in a
new process, and waits for cleanup. It also executes two request scripts with the
packaged HTTP worker. The Release workflow runs the checks on all three operating
systems. Use the live scenarios in [the QA guide](qa/README.md) to check the editor UI.
