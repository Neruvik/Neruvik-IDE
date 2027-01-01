//! The plugin that debugs Go under Delve.
use neruvik_debug_go::{Go, ID};
use neruvik_plugin_sdk::debuggers;
use std::io;

fn main() -> io::Result<()> {
    debuggers::serve(ID, Go)
}
