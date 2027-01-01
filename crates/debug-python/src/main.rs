//! The plugin that debugs Python under debugpy.
use neruvik_debug_python::{ID, Python};
use neruvik_plugin_sdk::debuggers;
use std::io;

fn main() -> io::Result<()> {
    debuggers::serve(ID, Python)
}
