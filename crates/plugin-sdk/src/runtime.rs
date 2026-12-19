use neruvik_plugin_api::{
    Call, Cancel, INCOMPATIBLE, Initialize, NOT_INITIALIZED, frame, write_error, write_result,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::io;

pub use neruvik_plugin_api::{Identity, VERSION};

/// A call received after the host and plugin have agreed on an identity.
pub struct Request {
    pub id: u64,
    pub method: String,
    params: Value,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("Request")
            .field("id", &self.id)
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

impl Request {
    /// Decodes the parameters of this call into the method's wire type.
    ///
    /// # Errors
    /// Returns an error when the parameters do not match that type.
    pub fn params<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        T::deserialize(&self.params)
    }
}

/// A native plugin's handlers. Calls arrive on the stdio reader thread. Move
/// blocking work to another thread so shutdown, cancellation and other requests
/// can still be dispatched. Send at most one reply for each request ID.
pub trait Plugin {
    /// Called after checking the host's identity, before dispatching requests.
    fn initialize(&mut self, _locale: &str) {}

    /// Dispatches a request. Malformed parameters should produce code `-32602`.
    /// Unknown methods should produce code `-32601`.
    ///
    /// # Errors
    /// Returns an I/O failure when the transport cannot continue.
    fn request(&mut self, request: Request) -> io::Result<()>;

    /// Asks the plugin to cancel work associated with this request ID.
    ///
    /// # Errors
    /// Returns an I/O failure when cancellation leaves the worker unusable.
    fn cancel(&mut self, _id: u64) -> io::Result<()> {
        Ok(())
    }

    /// Stops accepting work and signals active calls to finish or cancel.
    ///
    /// # Errors
    /// Returns an I/O failure when the worker cannot perform shutdown.
    fn shutdown(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(PartialEq, Eq)]
enum State {
    Initializing,
    Ready,
    Stopping,
}

/// Serves a plugin over bounded, framed JSON-RPC on stdin and stdout.
/// Stdout is reserved for messages sent by this runtime.
///
/// # Errors
/// Returns an error if framing, JSON-RPC validation or a handler fails.
pub fn serve(identity: &Identity, plugin: &mut impl Plugin) -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut state = State::Initializing;
    while let Some(body) = frame::read(&mut input)? {
        let call = serde_json::from_slice::<Call>(&body)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid JSON-RPC call"))?;
        if call.jsonrpc != "2.0" {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid JSON-RPC version",
            ));
        }
        match (call.method.as_str(), call.id) {
            ("exit", None) => break,
            ("$/cancelRequest", None) => {
                if let Ok(Cancel { id }) = serde_json::from_value(call.params) {
                    plugin.cancel(id)?;
                }
            }
            ("initialize", Some(id)) => {
                initialize(&mut state, identity, plugin, id, call.params)?;
            }
            (_, Some(id)) if state != State::Ready => {
                error(id, NOT_INITIALIZED, "Worker is not accepting requests")?;
            }
            ("shutdown", Some(id)) => {
                state = State::Stopping;
                plugin.shutdown()?;
                result(id, &())?;
            }
            (_, Some(id)) => plugin.request(Request {
                id,
                method: call.method,
                params: call.params,
            })?,
            (_, None) => {}
        }
    }
    Ok(())
}

fn initialize(
    state: &mut State,
    identity: &Identity,
    plugin: &mut impl Plugin,
    id: u64,
    params: Value,
) -> io::Result<()> {
    if *state != State::Initializing {
        return error(id, -32600, "Worker was already initialized");
    }
    let Ok(params) = serde_json::from_value::<Initialize>(params) else {
        return error(id, -32602, "Invalid initialize parameters");
    };
    if &params.identity != identity {
        return error(id, INCOMPATIBLE, "Incompatible plugin protocol");
    }
    plugin.initialize(&params.locale);
    *state = State::Ready;
    result(id, identity)
}

/// Sends a result for a request. The transport serializes concurrent replies.
///
/// # Errors
/// Returns an error when the reply exceeds the frame limit or cannot be written.
pub fn result(id: u64, value: &impl Serialize) -> io::Result<()> {
    write_result(&mut io::stdout().lock(), id, value)
}

/// Sends a protocol or handler error for a request.
///
/// # Errors
/// Returns an error when the reply cannot be written.
pub fn error(id: u64, code: i32, message: &str) -> io::Result<()> {
    write_error(&mut io::stdout().lock(), id, code, message)
}
