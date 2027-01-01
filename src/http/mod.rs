//! `.http` files: requests written as text, sent from the editor, and the history of
//! what was sent.
//!
//! The parser, the variables, the sender, the HAR history and the formatter know nothing
//! about the editor, so this folder can become a plugin. [`ui`] and [`view`] are the only
//! files that touch the application: it offers the editor's gutter, formatter and highlighter the
//! pieces they ask for (see [`crate::gutter`] and [`crate::grammars`]).

mod auth_view;
mod plugin;
use neruvik_http::body;
pub(super) use plugin::host as transport_host;
pub mod body_file;
mod capture;
use neruvik_http::clock;
pub use neruvik_http::cookies;
pub mod curl;
mod digest;
mod dotenv;
pub mod env;
pub mod format;
pub mod graphql;
pub mod har;
mod head;
pub mod history;
mod history_view;
mod ignore;
pub mod live;
pub mod network;
pub mod oauth;
mod past_view;
pub mod pipeline;
pub mod plan;
pub mod postman;
mod resolve;
mod response_body;
mod runner;
mod scope;
pub mod script;
mod script_view;
use neruvik_http::secrets;
mod secret_form;
mod send;
pub mod sent;
pub mod settings;
mod side_panel;
mod socket_view;
pub use neruvik_http::sse;
mod stream;
mod stream_view;
mod suggest;
mod syntax;
pub(crate) mod system;
mod tabs;
mod ui;
mod vars;
mod view;
pub mod websocket;
mod ws_connect;
mod ws_session;

pub use auth_view::TokenAction;
pub use env::{Choice, Environment, Source, Value};
pub use format::format_document;
pub use resolve::request_at;
pub use scope::{Captured, Scope};
#[cfg(test)]
pub use send::send_with;
pub use send::{Reply, Response, Transport, save_body, send_reply};
pub use settings::Settings;
pub use suggest::{Kind as SuggestionKind, suggestions};
pub use syntax::{Origin, Protocol, Request, Summary, request_lines, summaries, summary_at};
pub use ui::{GRAMMAR, Panel, completions, gutter_marks, problems};

/// Whether a file is a request file, going by its extension.
pub fn is_http_file(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("http"))
}

#[cfg(test)]
mod stream_tests;
#[cfg(test)]
mod test_certificates;
#[cfg(test)]
mod websocket_tests;
