//! Optional one-shot development worker. One JSON request on stdin, one reply on
//! stdout. A new process for each call makes a rebuilt binary immediately visible.
use crate::{Auth, Config, HttpResponse};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Keep the trusted CA path separate from project-serializable settings.
#[derive(Serialize, Deserialize)]
pub enum Request {
    V1 {
        config: Config,
        ca_file: String,
        secret: Option<String>,
        method: String,
        path: String,
        body: String,
        locale: String,
    },
}

#[derive(Serialize, Deserialize)]
pub enum Reply {
    V1(Result<HttpResponse, String>),
}

impl Request {
    pub fn new(
        config: &Config,
        secret: Option<&str>,
        method: &reqwest::Method,
        path: &str,
        body: &str,
    ) -> Self {
        Self::V1 {
            config: config.clone(),
            ca_file: config.ca_file.clone(),
            secret: secret
                .filter(|_| config.auth != Auth::None)
                .map(str::to_owned),
            method: method.to_string(),
            path: path.to_owned(),
            body: body.to_owned(),
            locale: rust_i18n::locale().to_string(),
        }
    }

    /// Run only a trusted build product. Never retry a failed write against the cluster.
    ///
    /// # Errors
    /// Returns an error if the process fails, times out or speaks another protocol.
    pub fn send(&self, executable: &Path) -> io::Result<Reply> {
        let input = serde_json::to_vec(self)?;
        let mut command = Command::new(executable);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        // Drain stdout while waiting, including replies larger than the pipe buffer.
        let exchange = std::thread::spawn(move || -> io::Result<Reply> {
            stdin
                .ok_or_else(|| io::Error::other("missing worker pipe"))?
                .write_all(&input)?;
            let output = stdout.ok_or_else(|| io::Error::other("missing worker pipe"))?;
            Ok(serde_json::from_reader(output.take(32 * 1024 * 1024))?)
        });
        let result = wait(&mut child, Duration::from_secs(40));
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result?;
        exchange
            .join()
            .map_err(|_| io::Error::other("worker I/O failed"))?
    }
}

fn wait(child: &mut std::process::Child, timeout: Duration) -> io::Result<()> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("worker exited with {status}")))
            };
        }
        if start.elapsed() >= timeout {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
