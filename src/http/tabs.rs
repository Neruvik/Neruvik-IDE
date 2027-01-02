//! The tabs above the response in the dock.

/// What the dock's HTTP view shows below the row of its pages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Response,
    /// The headers of the response.
    Headers,
    /// What was sent.
    Request,
    /// The earlier exchanges of the same request.
    History,
    Tests,
    Pre,
    Post,
    Auth,
}
