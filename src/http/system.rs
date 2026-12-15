//! Asking the operating system to show a file or to open it with the program it belongs to.

use std::{
    io,
    path::Path,
    process::{Child, Command, Stdio},
};

/// Waits for the program in the background, so that it does not stay a zombie.
fn detach(mut child: Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

fn start(mut command: Command) -> io::Result<()> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.spawn().map(detach)
}

/// Shows `path` in the file manager, selected where the system can do it.
///
/// # Errors
///
/// Fails when the file manager cannot be started.
pub fn reveal(path: &Path) -> io::Result<()> {
    if cfg!(target_os = "macos") {
        let mut command = Command::new("open");
        command.arg("-R").arg(path);
        start(command)
    } else if cfg!(target_os = "windows") {
        let mut command = Command::new("explorer");
        command.arg(format!("/select,{}", path.display()));
        start(command)
    } else {
        let mut command = Command::new("xdg-open");
        command.arg(path.parent().unwrap_or(path));
        start(command)
    }
}

/// Opens `path` with the program the system has for its type.
///
/// # Errors
///
/// Fails when that program cannot be started.
pub fn open(path: &Path) -> io::Result<()> {
    if cfg!(target_os = "macos") {
        let mut command = Command::new("open");
        command.arg(path);
        start(command)
    } else if cfg!(target_os = "windows") {
        let mut command = Command::new("explorer");
        command.arg(path);
        start(command)
    } else {
        let mut command = Command::new("xdg-open");
        command.arg(path);
        start(command)
    }
}
