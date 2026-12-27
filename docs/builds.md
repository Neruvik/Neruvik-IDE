# Local Rust builds

Use the repository root. The default IDE enables WGPU, accessibility, all three database drivers and the HTTP script client. Release packaging builds the workers separately.

`cargo all` builds the IDE and every bundled plugin, puts the plugin manifests beside them, and prints where the program is, `target/debug/neruvik` by default. `cargo all --release` does the same for a release build. It needs Git on Windows, whose shell runs the staging scripts, but no Git Bash window. The alias is in `.cargo/config.toml`, so it works in any directory of the repository, and the program behind it is [`crates/xtask`](../crates/xtask/src/main.rs).

| Task | Command |
| --- | --- |
| Build the IDE with all bundled plugins | `cargo all` or `cargo all --release` |
| Check the editor without linking | `cargo quick` |
| Build or launch the minimal IDE | `cargo fast` or `cargo start` |
| Include selected integrations | `cargo fast --features sqlite,http-scripts` |
| Test the editor components | `cargo test -p neruvik-editor` |
| Test HTTP body encoding, SSE, clock and secret metadata | `cargo test -p neruvik-http` |
| Test database drivers | `cargo test -p neruvik-database --all-features` |
| Test the Elasticsearch client and worker | `cargo test -p neruvik-elastic` |
| Build the Docker and Docker Compose run targets | `cargo build --locked -p neruvik-docker`, then `sh scripts/stage-optional-plugins.sh target/debug` with the other workers |
| Build the SSH run targets | `cargo build --locked -p neruvik-ssh`, then `sh scripts/stage-optional-plugins.sh target/debug` with the other workers |
| Build the WSL run targets | `cargo build --locked -p neruvik-wsl`, then `sh scripts/stage-optional-plugins.sh target/debug` with the other workers |
| Build the full IDE and both workers | `cargo build --locked -p neruvik -p neruvik-elastic -p neruvik-http-script` |
| Run all default tests | `cargo test --locked --workspace` |

The minimal aliases select `--no-default-features --features minimal`. They use OpenGL via Glow and omit the default accessibility backend. Add `mysql`, `postgres`, `sqlite` or `http-scripts` as needed. Saved connections retain their settings. A missing driver or script engine reports an error. The Elasticsearch executable builds separately in both configurations. The IDE still uses Reqwest for HTTP and other features. Run `sh scripts/check-minimal.sh` to check the dependency graph on your platform.

Cargo caches each feature combination separately. Stick to one during a work session.
The dev profile optimizes egui, epaint, harfrust, read-fonts and syntect while keeping most
dependencies at the default development optimization level. Workspace crates keep line tables
for source locations in backtraces. Third-party dependencies omit debug information, and
the IDE package uses 64 codegen units in this profile. For detailed debugging of both the
IDE and its dependencies, build with
`CARGO_PROFILE_DEV_DEBUG=2 cargo build --config 'profile.dev.package."*".debug=2'`.
These profile settings apply to development builds. The translation catalog lives in `neruvik-locales` and is
regenerated when files under `locales/` change.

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

On Linux, add `--phases` to time the final binary's `rustc` invocation and its
C linker driver separately. The reported compiler column subtracts the linker
from that invocation. The Cargo wall time also includes dependency work and
scheduling. `--report FILE` records the raw samples as JSON. `--baseline-only`
runs just the embedded revision, and `--scratch DIRECTORY` places disposable
source copies and build artifacts on a volume with enough free space.

```sh
CARGO_BUILD_JOBS=2 python3 scripts/bench-build.py --baseline 744e045 --mode full \
  --samples 5 --phases --report results.json
```

The backend series checks that the edited binary changes. After the worker
series, Cargo must report the IDE fresh and the IDE's SHA-256 must match its
hash before the worker builds.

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

### Default-feature tuning after the plugin split

The measurements compare the embedded baseline at `744e045`, the full IDE at
`a24f85a`, and the tuned build with
third-party debug info omitted and the IDE package set to 64 codegen units. All
three ran offline with default features on the same Linux x86-64 machine, with
Rust 1.100.1, the `cc` driver, two Cargo jobs, a two-CPU quota and 8 GiB of RAM.
Each clean IDE build used a fresh target directory and the same populated Cargo
registry cache. Incremental compilation used the normal dev defaults. [#251](https://github.com/Neruvik/Neruvik-IDE/issues/251)

| Build | Cargo wall time (s) | Binary rustc outside linker (s) | Linker (s) |
| --- | ---: | ---: | ---: |
| Embedded baseline, clean IDE | 661.091 | 28.144 | 1.246 |
| Before tuning, clean IDE | 249.638 | 23.749 | 1.492 |
| After tuning, clean IDE | 201.761 | 21.955 | 1.288 |
| First standalone worker build after the full IDE | 18.836 | 0.593 | 0.105 |

| Warm edit | Cargo samples (s) | Cargo median (range), s | Rustc outside linker median (range), s | Linker median (range), s |
| --- | --- | --- | --- | --- |
| Embedded baseline, editor | 5.576, 5.687, 4.979, 4.433, 4.792 | 4.979 (4.433–5.687) | 3.671 (3.395–4.361) | 0.723 (0.697–1.040) |
| Before tuning, editor | 5.618, 5.518, 4.689, 6.864, 5.406 | 5.518 (4.689–6.864) | 3.517 (3.191–5.196) | 1.383 (1.036–1.508) |
| After tuning, editor | 5.180, 4.473, 4.542, 4.066, 4.164 | 4.473 (4.066–5.180) | 3.122 (2.955–3.504) | 0.856 (0.805–1.066) |
| Embedded baseline, Elasticsearch | 4.882, 4.542, 5.046, 4.268, 3.996 | 4.542 (3.996–5.046) | 3.456 (2.838–3.785) | 0.767 (0.619–0.891) |
| Standalone worker, Elasticsearch | 0.492, 0.495, 0.496, 0.755, 0.633 | 0.496 (0.492–0.755) | 0.117 (0.109–0.326) | 0.099 (0.094–0.173) |

The editor rebuild median fell from 5.518 to 4.473 seconds after tuning, a 19%
reduction on this machine. It was 10% below the embedded baseline. The linker
median fell from 1.383 to 0.856 seconds. Each median is calculated independently.
The preliminary codegen-only trials gave medians of 5.833 s with 16 units,
4.999 s with 64 units and 5.530 s with 512 units.

The worker rebuilt in a median of 0.496 seconds after changing the response
limit. Its binary changed on all five edits. Cargo reported the IDE fresh,
and its SHA-256 stayed
`31a084a9ce44f0fd45d40bb3d6e2467fc960450204fcb799315744dfec799858`.

### Verify the packaged workers

Run `sh scripts/check-packaged-plugin.sh BINARY_DIRECTORY` after staging or extracting the
distribution. Pass `Neruvik.app/Contents/MacOS` on macOS, the directory containing
`neruvik.exe` on Windows, or `squashfs-root/usr/bin` from `--appimage-extract` on Linux.
The check uses the installed manifest and worker with a local HTTP fixture. It disables
the plugin during a write, checks that the write is never replayed, re-enables it in a
new process, and waits for cleanup. It also executes two request scripts with the
packaged HTTP worker. The Release workflow runs the checks on all three operating
systems. Use the live scenarios in [the QA guide](qa/README.md) to check the editor UI.
