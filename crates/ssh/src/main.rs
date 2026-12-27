//! The plugin with run targets on other computers, and the helper that answers the questions of
//! the `ssh` commands that it makes.
use neruvik_plugin_sdk::targets;
use neruvik_ssh::askpass;
use neruvik_ssh::target::{ID, Ssh};
use std::io;
use std::process::ExitCode;

fn main() -> io::Result<ExitCode> {
    if askpass::is_asked() {
        return Ok(askpass::run());
    }
    let program = std::env::current_exe()?;
    targets::serve(ID, Ssh::new(program.to_string_lossy()))?;
    Ok(ExitCode::SUCCESS)
}
