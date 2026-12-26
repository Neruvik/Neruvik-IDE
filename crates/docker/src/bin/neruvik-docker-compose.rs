//! The plugin with run targets in services of Docker Compose.
use neruvik_docker::compose::{Compose, ID};
use neruvik_plugin_sdk::targets;
use std::io;

fn main() -> io::Result<()> {
    targets::serve(ID, Compose)
}
