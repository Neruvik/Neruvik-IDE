//! The behavior of `App` and of what it owns, by concern. `App`, `Workspace` and `Document` are
//! defined in `main.rs`.

pub(super) mod document;
pub(super) mod lsp;
mod panes;
pub(super) mod project;
pub(super) mod tabs;
pub(super) mod tree;
