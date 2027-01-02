//! The place of a session at the [`exchange`](crate::exchange), which has the port of Xdebug.

use super::Event;
use crate::exchange::{Bid, Card, READY, TAKEN, hear, tell};
use rust_i18n::t;
use serde_json::json;
use std::io::{BufRead as _, BufReader};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

/// Another window can be just starting the exchange, or be the last one that leaves it.
const PATIENCE: Duration = Duration::from_secs(3);
const PAUSE: Duration = Duration::from_millis(150);

pub(super) struct Window {
    socket: TcpStream,
    card: Card,
}

impl Drop for Window {
    fn drop(&mut self) {
        // The thread that reads has the socket too.
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

impl Window {
    /// Shares the port with the other windows, as the first one or as another one. What the
    /// exchange says comes as events.
    pub(super) fn join(port: u16, name: &str, sender: &Sender<Event>) -> Result<Self, String> {
        let end = Instant::now() + PATIENCE;
        loop {
            if let Some(window) = Self::enter(port, name, sender) {
                return Ok(window);
            }
            match start(port) {
                Ok(said) if said == READY => continue,
                Ok(said) if said == TAKEN => {
                    if Instant::now() > end {
                        return Err(t!("debugger.php.port", port = port).into_owned());
                    }
                }
                Ok(error) => {
                    return Err(t!("debugger.php.listen", port = port, error = error).into_owned());
                }
                Err(error) => {
                    return Err(t!("debugger.php.listen", port = port, error = error).into_owned());
                }
            }
            thread::sleep(PAUSE);
        }
    }

    fn enter(port: u16, name: &str, sender: &Sender<Event>) -> Option<Self> {
        let card = Card::read(port)?;
        let socket = connect(&card)?;
        tell(&socket, &json!({"secret": card.secret, "name": name})).ok()?;
        let reading = socket.try_clone().ok()?;
        reading.set_read_timeout(Some(PATIENCE)).ok()?;
        let mut reader = BufReader::new(reading);
        // The first thing that it says is who is there.
        let first = hear(&mut reader)?;
        reader.get_ref().set_read_timeout(None).ok()?;
        let sender = sender.clone();
        thread::spawn(move || {
            let mut next = Some(first);
            while let Some(message) = next {
                if sender.send(Event::Exchange(message)).is_err() {
                    return;
                }
                next = hear(&mut reader);
            }
            let _ = sender.send(Event::Alone);
        });
        Some(Self { socket, card })
    }

    pub(super) fn bid(&self, bid: &Bid) {
        // When the exchange is gone, the thread says so.
        let _ = tell(&self.socket, &json!(bid));
    }

    /// The connection to a program that belongs to this session.
    pub(super) fn take(&self, program: u64) -> Option<TcpStream> {
        let socket = connect(&self.card)?;
        tell(
            &socket,
            &json!({"secret": self.card.secret, "program": program}),
        )
        .ok()?;
        Some(socket)
    }
}

fn connect(card: &Card) -> Option<TcpStream> {
    let socket = TcpStream::connect((Ipv4Addr::LOCALHOST, card.control)).ok()?;
    socket.set_nodelay(true).ok()?;
    Some(socket)
}

/// Starts the exchange in a process that no session takes along. It says whether it has the port.
#[cfg(not(test))]
fn start(port: u16) -> std::io::Result<String> {
    use std::process::{Command, Stdio};
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg(crate::EXCHANGE)
        .arg(port.to_string())
        // A directory that nobody wants to remove.
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // CREATE_NO_WINDOW
    let mut child = command.spawn()?;
    let mut said = String::new();
    if let Some(output) = child.stdout.take() {
        BufReader::new(output).read_line(&mut said)?;
    }
    // It ends by itself, and somebody has to take note of it.
    thread::spawn(move || child.wait());
    Ok(said.trim().to_owned())
}

/// Tests are no program that could start itself.
#[cfg(test)]
fn start(port: u16) -> std::io::Result<String> {
    let (reader, writer) = std::io::pipe()?;
    thread::spawn(move || crate::exchange::run(port, writer));
    let mut said = String::new();
    BufReader::new(reader).read_line(&mut said)?;
    Ok(said.trim().to_owned())
}
