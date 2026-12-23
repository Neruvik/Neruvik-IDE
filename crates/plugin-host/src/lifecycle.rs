//! Graceful shutdown shared by native workers and stdio adapters.

use std::time::{Duration, Instant};

/// Time allowed for each stage of graceful shutdown.
pub const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);

/// Request shutdown, wait for its reply, then notify the worker to exit.
///
/// The transport supplies the request ID and bounds its waits by the given
/// deadlines. The process owner remains responsible for termination and reaping.
pub fn shutdown(
    mut send: impl FnMut(&'static str) -> bool,
    wait_for_reply: impl FnOnce(Instant),
    wait_for_exit: impl FnOnce(Instant),
) {
    if send("shutdown") {
        wait_for_reply(Instant::now() + SHUTDOWN_GRACE);
        send("exit");
    }
    wait_for_exit(Instant::now() + SHUTDOWN_GRACE);
}
