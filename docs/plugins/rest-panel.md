# Build and reload the Elasticsearch REST panel

[Czytaj po polsku](rest-panel.pl.md).

`neruvik-plugin-sdk` is a workspace crate for building declarative views. Open
`crates/elastic/src/panel.rs` to see the running integration. It uses
`Panel::new("elastic.rest", 1)` to define the form and the result tabs.

An output tab uses a stable ID, a visible label, and a host-provided text source.

```rust
use neruvik_plugin_sdk::Panel;

let view = Panel::new("elastic.rest", 1)
    .output("raw", "Raw response", "body")
    .build();

assert!(view.is_valid());
```

Open an unpacked development build with a configured Elasticsearch connection.
Open **Elastic**, select **REST**, run a safe read, and leave an edit in the
request body. Record the IDE PID and hash of its executable and the worker PID
shown in **Settings → Plugins**. Select **Stop** before replacing the worker on Windows.

1. Add the `raw` tab to the panel in `crates/elastic/src/panel.rs`. To test the
   action too, change how a read-only test query is prepared in `panel::event`.
2. Run `cargo build --locked -p neruvik-elastic` and
   `sh scripts/stage-elastic-plugin.sh target/debug`.
3. Select **Restart** in Plugins and return to REST. Run the test query and check
   the new tab, result, and unsaved draft. Compare the worker PID, IDE PID, and
   IDE binary hash with the recorded values.

The development IDE launches from its own executable directory. Stage the worker
in that directory if it differs from `target/debug`. For the complete stdio
contract, see the [protocol guide](../native-plugin-protocol.md). The host
currently recognizes the bundled Elasticsearch installation.

## Development build measurement

Five consecutive edits added a different result tab label and changed the
read-only query prepared by the Run action. Each sample ran
`cargo build --offline --locked -p neruvik-elastic`, then started the new worker
and read the tab and action through JSON-RPC. A subsequent
`cargo build --offline --locked --bin neruvik -v` reported the IDE as `Fresh` in
every sample. The IDE binary had SHA-256
`9838be1e3e902df375941892ef00b40538e074b75f0c4c448ddc4456f50961ec`
throughout.

| Measurement | Median | Range |
| --- | ---: | ---: |
| Warm worker build | 0.499 s | 0.389–0.738 s |
| Cargo freshness check for the IDE | 0.270 s | 0.226–0.330 s |

Measured at commit `ca902a3` on Linux x86-64 with Rust 1.100.1, a two-CPU quota and 8 GiB of RAM.
The dev profile used `CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_INCREMENTAL=0`.
The measurement covers standalone worker and Cargo commands. The separate
headless QA scenario exercises the running IDE and checks that an edited draft
can be saved after plugin restart.
