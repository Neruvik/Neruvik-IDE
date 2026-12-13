//! `.http` files: requests written as text, sent from the editor, and the history of
//! what was sent.
//!
//! The parser, the variables, the sender, the HAR history and the formatter know nothing
//! about the editor, so this folder can become a plugin. [`ui`] and [`view`] are the only
//! files that touch the application: it offers the editor's gutter, formatter and highlighter the
//! pieces they ask for (see [`crate::gutter`] and [`crate::grammars`]).

mod body;
mod capture;
mod clock;
pub mod cookies;
mod digest;
mod dotenv;
pub mod env;
pub mod format;
pub mod har;
mod ignore;
pub mod network;
pub mod plan;
mod resolve;
mod scope;
mod runner;
mod secrets;
pub mod settings;
mod send;
mod suggest;
mod syntax;
mod ui;
mod vars;
mod view;

pub use env::{Choice, Environment, Source, Value};
pub use format::format_document;
pub use resolve::request_at;
pub use scope::{Captured, Scope};
pub use settings::Settings;
pub use send::{Response, Transport, save_body, send_with};
pub use suggest::{Kind as SuggestionKind, suggestions};
pub use syntax::{Origin, Request, Summary, request_lines, summaries};
pub use ui::{GRAMMAR, Panel, completions, gutter_marks, problems};

/// Whether a file is a request file, going by its extension.
pub fn is_http_file(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("http"))
}
