//! The plugin with run targets in Docker containers.
use neruvik_docker::container::{Docker, ID};
use neruvik_plugin_sdk::targets;
use std::io;

fn main() -> io::Result<()> {
    targets::serve(ID, Docker)
}
