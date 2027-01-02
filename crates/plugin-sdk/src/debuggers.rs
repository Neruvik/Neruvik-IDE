//! Debuggers: the pieces of a plugin that debugs the programs of a language.
//!
//! A plugin implements [`Provider`] and calls [`serve`]. It never starts a program: it returns the
//! command of an adapter that speaks the Debug Adapter Protocol, or [`Probe`]s, and Neruvik runs
//! them.
//!
//! ```
//! use neruvik_plugin_sdk::debuggers::{Dialect, PORT, Start, StartRequest};
//! use neruvik_plugin_sdk::targets::{Command, Outcome, Probe};
//! use serde_json::json;
//!
//! fn start(request: &StartRequest) -> Start {
//!     let Some(version) = request.result("version") else {
//!         let probe = Probe::new("version", Command::new("rdbg").arg("--version"));
//!         return Start::Probes { probes: vec![probe] };
//!     };
//!     if *version == Outcome::NotFound {
//!         return Start::Failed { message: "Install the gem debug.".into() };
//!     }
//!     let port = format!("--port={PORT}");
//!     let arguments = json!({"request": "attach", "localfs": true, "nonstop": true});
//!     Start::Launch {
//!         adapter: Command::new("rdbg").args(["--open", &port, &request.file]),
//!         arguments: arguments.as_object().cloned().unwrap_or_default(),
//!         dialect: Dialect::default(),
//!     }
//! }
//! ```

use crate::runtime::{self, Identity, Plugin, Request, VERSION};
use crate::targets::{Command, Os, Outcome, reply};
use std::io;

pub use crate::targets::Probe;
pub use neruvik_plugin_api::debuggers::*;
use setup::{SETUP, SetupReply, SetupRequest};

/// Messages of the Debug Adapter Protocol, for a plugin whose program is the adapter too.
/// [`Start::Launch`] then names that program with an argument, and it does not call [`serve`].
pub mod adapter {
    use neruvik_plugin_api::frame;
    use serde_json::Value;
    use std::io::{self, BufRead, Write};

    /// The next message. `None` when the editor has gone.
    ///
    /// # Errors
    /// Returns an error if it cannot be read, or is not JSON.
    pub fn read(input: &mut impl BufRead) -> io::Result<Option<Value>> {
        let Some(body) = frame::read(input)? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_slice(&body)?))
    }

    /// Writes a message.
    ///
    /// # Errors
    /// Returns an error if it cannot be written.
    pub fn write(output: &mut impl Write, message: &Value) -> io::Result<()> {
        frame::write(output, message)
    }
}

/// The check of an adapter that the settings of the project name, in place of one that the plugin
/// looks for. `not_found` and `own` are texts for the person.
///
/// # Errors
/// Returns the probe whose result it needs first.
pub fn own_adapter(
    request: &SetupRequest,
    name: &str,
    (not_found, own): (&str, &str),
) -> Result<Option<setup::Check>, Vec<Probe>> {
    const PROBE: &str = "own-adapter";
    let Some((program, _)) = request.adapter.split_first() else {
        return Ok(None);
    };
    let Some(outcome) = request.result(PROBE) else {
        let command = Command::new(program).arg("--version");
        return Err(vec![Probe::new(PROBE, command)]);
    };
    // It is enough that it starts: not every adapter knows the argument.
    let missing = matches!(outcome, Outcome::NotFound | Outcome::Failed { .. });
    let (level, note) = if missing {
        (setup::Level::Wrong, not_found)
    } else {
        (setup::Level::Right, own)
    };
    Ok(Some(setup::Check {
        name: name.into(),
        value: request.adapter.join(" "),
        level,
        note: note.into(),
    }))
}

/// What a plugin with debuggers answers. The methods must not block.
pub trait Provider {
    /// The debuggers, with their texts in this locale, for a computer with this system. `None`
    /// when Neruvik does not know the system.
    fn debuggers(&self, locale: &str, os: Option<Os>) -> Vec<Debugger>;

    /// How to start the program of a file or a project.
    fn start(&self, request: &StartRequest) -> Start;

    /// Whether the debugger has what it needs, for one with a [`setup::Setup`].
    fn setup(&self, _: &SetupRequest) -> SetupReply {
        SetupReply::Report(Box::default())
    }
}

/// Serves a plugin that provides nothing but debuggers.
///
/// # Errors
/// Returns an error if the transport fails.
pub fn serve(id: &str, provider: impl Provider) -> io::Result<()> {
    struct Only<P>(P);
    impl<P: Provider> Plugin for Only<P> {
        fn request(&mut self, request: Request) -> io::Result<()> {
            if answer(&self.0, &request)? {
                return Ok(());
            }
            runtime::error(request.id, -32601, "Method not found")
        }
    }
    let identity = Identity {
        id: id.into(),
        protocol_version: VERSION,
        capabilities: vec![CAPABILITY.into()],
    };
    runtime::serve(&identity, &mut Only(provider))
}

/// Answers a request about debuggers, for a plugin that has other methods too. Returns whether it
/// was one.
///
/// # Errors
/// Returns an error if the reply cannot be written.
pub fn answer(provider: &impl Provider, request: &Request) -> io::Result<bool> {
    match request.method.as_str() {
        LIST => reply(request, Debuggers::is_valid, |request: &ListRequest| {
            Ok(Debuggers {
                debuggers: provider.debuggers(&request.locale, request.os),
            })
        })?,
        START => reply(request, Start::is_valid, |request| {
            Ok(provider.start(request))
        })?,
        SETUP => reply(request, SetupReply::is_valid, |request| {
            Ok(provider.setup(request))
        })?,
        _ => return Ok(false),
    }
    Ok(true)
}
