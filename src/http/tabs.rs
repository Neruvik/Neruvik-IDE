//! The tabs above the response in the dock.

/// What the dock's HTTP view shows under the status line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Response,
    /// What was sent.
    Request,
    /// The earlier exchanges of the same request.
    History,
    Tests,
    Pre,
    Post,
    Auth,
}
