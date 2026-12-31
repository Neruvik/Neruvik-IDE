# Build and reload the Elasticsearch REST panel

[Elasticsearch plugin repository](https://github.com/Neruvik/elasticsearch-plugin)

[Czytaj po polsku](rest-panel.pl.md).

`neruvik-plugin-sdk` is a workspace crate for building declarative views. Open
`src/panel.rs` to see the running integration. It uses
`Panel::new("elastic.rest", 1)` to define the form and the result tabs.

An output tab uses a stable ID, a visible label, and a host-provided text source.

```rust
use neruvik_plugin_sdk::Panel;

let view = Panel::new("elastic.rest", 1)
    .output("raw", "Raw response", "body")
    .build();

assert!(view.is_valid());
```

In the plugin repository, edit a view or action in `src/panel.rs` and run
`cargo build --locked`. Generate a local catalog with
`python3 scripts/package-marketplace.py target/debug/neruvik-elastic target/local-catalog`.
Install the catalog through Marketplace, open a project with an Elasticsearch
connection, then open **Data → Open Elasticsearch → REST**. Run a read-only
query and check the new tab or action. Stop and start Elasticsearch under
**Settings → Plugins** to remount the view.

See the [protocol guide](../native-plugin-protocol.md) for the stdio contract.

## Development build measurement

Five consecutive edits added a different result tab label and changed the
read-only query prepared by the Run action. Each sample ran
`cargo build --offline --locked`, then started the new worker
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
