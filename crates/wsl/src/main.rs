//! The plugin with run targets in the distributions of the Windows Subsystem for Linux.
use neruvik_plugin_sdk::targets;
use neruvik_wsl::target::{ID, Wsl};
use std::io;

fn main() -> io::Result<()> {
    targets::serve(ID, Wsl)
}
