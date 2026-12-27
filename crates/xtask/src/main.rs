//! `cargo all`: builds Neruvik with all of its bundled plugins, and puts the manifests of the
//! plugins beside it, so that the program finds them.
//!
//! What a manifest says stays in the scripts that also make the packages.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const USAGE: &str = "Usage: cargo all [--release]";

/// The features that turn the plugins which are also libraries of the program into programs.
const WORKERS: &str = "neruvik-database/workers,neruvik-http/worker,neruvik-framework/worker,\
                       neruvik-watch/worker";

const SCRIPTS: [&str; 2] = ["stage-elastic-plugin.sh", "stage-optional-plugins.sh"];

fn main() -> ExitCode {
    let options: Vec<String> = std::env::args().skip(1).collect();
    let done = match options.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => build(false),
        ["--release"] => build(true),
        ["--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(USAGE.to_owned()),
    };
    if let Err(error) = done {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn build(release: bool) -> Result<(), String> {
    let root = root();
    let directory = output(release)?;
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let cargo = |packages: &[&str]| {
        let mut command = Command::new(&cargo);
        command.current_dir(&root).args(["build", "--locked"]);
        command.args(release.then_some("--release")).args(packages);
        run(&mut command)
    };
    // Apart from each other, as for a package: the program does not need the features of the
    // plugins. This program is left out, because Windows does not replace one that runs.
    cargo(&["--package", "neruvik"])?;
    cargo(&[
        "--workspace",
        "--exclude=neruvik",
        "--exclude=neruvik-xtask",
        "--bins",
        "--features",
        WORKERS,
    ])?;
    let shell = shell()?;
    // The shell of Git for Windows takes slashes everywhere.
    let place = directory.to_string_lossy().replace('\\', "/");
    for script in SCRIPTS {
        let script = format!("scripts/{script}");
        run(Command::new(&shell)
            .current_dir(&root)
            .args([&script, &place]))?;
    }
    let program = format!("neruvik{}", std::env::consts::EXE_SUFFIX);
    println!("Ready: {}", directory.join(program).display());
    Ok(())
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Where Cargo puts the programs. This one lies there too, whatever the settings of Cargo say.
fn output(release: bool) -> Result<PathBuf, String> {
    let own = std::env::current_exe().map_err(|error| error.to_string())?;
    let target = own.parent().and_then(Path::parent);
    let target = target.ok_or("Cannot tell where Cargo puts programs")?;
    Ok(target.join(if release { "release" } else { "debug" }))
}

/// The shell for the scripts. On Windows it is the one of Git, which is there without its own
/// terminal; another `sh` or `bash` on the search path can be that of WSL.
fn shell() -> Result<PathBuf, String> {
    if !cfg!(windows) {
        return Ok("sh".into());
    }
    let missing = || "Install Git for Windows: its shell runs the scripts".to_owned();
    let git = Command::new("git").arg("--exec-path").output();
    let git = git.map_err(|_| missing())?;
    let inside = String::from_utf8_lossy(&git.stdout).trim().to_owned();
    // Such as C:/Program Files/Git/mingw64/libexec/git-core.
    let shells = Path::new(&inside).ancestors();
    let mut shells = shells.map(|directory| directory.join("bin/sh.exe"));
    shells.find(|shell| shell.is_file()).ok_or_else(missing)
}

fn run(command: &mut Command) -> Result<(), String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let status = command.status();
    let status = status.map_err(|error| format!("{name}: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{name} failed: {status}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_runs_and_the_scripts_are_there() -> Result<(), String> {
        let mut command = Command::new(shell()?);
        // The scripts need these beside the shell itself.
        run(command.args(["-c", "command -v sed && command -v mktemp && uname -s"]))?;
        for script in SCRIPTS {
            assert!(root().join("scripts").join(script).is_file(), "{script}");
        }
        Ok(())
    }
}
