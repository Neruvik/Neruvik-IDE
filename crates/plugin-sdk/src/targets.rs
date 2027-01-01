//! Run targets: the pieces of a plugin that runs programs in another place.
//!
//! A plugin implements [`Provider`] and calls [`serve`]. It never starts a program: it returns
//! commands and [`Probe`]s, and Neruvik runs them and calls again with the results.
//!
//! ```
//! use neruvik_plugin_sdk::targets::{Check, CheckRequest, Command, Outcome, Probe};
//!
//! fn check(request: &CheckRequest) -> Check {
//!     let Some(version) = request.target.result("version") else {
//!         let probe = Probe::new("version", Command::new("docker").arg("version"));
//!         return Check::Probes { probes: vec![probe] };
//!     };
//!     match version {
//!         Outcome::Exited { code: Some(0), .. } => Check::Ok { detail: String::new() },
//!         _ => Check::Failed { message: "Docker does not answer.".into(), offer: None },
//!     }
//! }
//! ```

use crate::runtime::{self, Identity, Plugin, Request, VERSION};
use neruvik_plugin_api::EXECUTION;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io;

pub use neruvik_plugin_api::targets::*;

/// What a plugin with run targets answers. The methods must not block.
pub trait Provider {
    /// The kinds of targets, with their texts in this locale.
    fn kinds(&self, locale: &str) -> Vec<Kind>;

    /// The same for a computer with this system. A plugin with kinds that only some systems
    /// have says which is unavailable here; `None` when an older Neruvik does not tell.
    fn kinds_on(&self, locale: &str, os: Option<Os>) -> Vec<Kind> {
        let _ = os;
        self.kinds(locale)
    }

    /// The settings of a target. A form with probes is shown at once and asked for again.
    ///
    /// # Errors
    /// Returns a message for the person when the settings cannot be described.
    fn form(&self, request: &FormRequest) -> Result<Form, String>;

    /// Whether the target can be used.
    fn check(&self, request: &CheckRequest) -> Check;

    /// What the target is for another one that runs through it. Without an answer nothing is
    /// known there: the other target gets no directory of the project.
    fn place(&self, request: &PlaceRequest) -> PlaceReply {
        let _ = request;
        PlaceReply::Known(Place::default())
    }

    /// The command that runs a program in the target.
    fn command(&self, request: &CommandRequest) -> CommandReply;
}

/// Serves a plugin that provides nothing but run targets.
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

/// Answers a request about run targets, for a plugin that has other methods too. Returns whether
/// it was one.
///
/// # Errors
/// Returns an error if the reply cannot be written.
pub fn answer(provider: &impl Provider, request: &Request) -> io::Result<bool> {
    match request.method.as_str() {
        KINDS => reply(request, Kinds::is_valid, |request: &KindsRequest| {
            Ok(Kinds {
                kinds: provider.kinds_on(&request.locale, request.os),
            })
        })?,
        FORM => reply(request, Form::is_valid, |request| provider.form(request))?,
        CHECK => reply(request, Check::is_valid, |request| {
            Ok(provider.check(request))
        })?,
        PLACE => reply(request, PlaceReply::is_valid, |request| {
            Ok(provider.place(request))
        })?,
        COMMAND => reply(request, CommandReply::is_valid, |request| {
            Ok(provider.command(request))
        })?,
        _ => return Ok(false),
    }
    Ok(true)
}

pub(crate) fn reply<P: DeserializeOwned, R: Serialize>(
    request: &Request,
    valid: impl FnOnce(&R) -> bool,
    handle: impl FnOnce(&P) -> Result<R, String>,
) -> io::Result<()> {
    let Ok(params) = request.params::<P>() else {
        return runtime::error(request.id, -32602, "Invalid parameters");
    };
    match handle(&params) {
        Ok(reply) if valid(&reply) => runtime::result(request.id, &reply),
        Ok(_) => runtime::error(request.id, -32603, "Invalid reply of the plugin"),
        Err(message) => runtime::error(request.id, EXECUTION, &message),
    }
}
