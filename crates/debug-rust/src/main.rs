//! The plugin that debugs Rust under lldb-dap or gdb.
use neruvik_debug_rust::{ID, Rust};
use neruvik_plugin_sdk::debuggers;
use std::io;

fn main() -> io::Result<()> {
    debuggers::serve(ID, Rust)
}
