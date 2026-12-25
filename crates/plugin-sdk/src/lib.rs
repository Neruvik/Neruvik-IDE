//! Stdio runtime and declarative panel builders for native Neruvik plugins.
//!
//! ```
//! use neruvik_plugin_sdk::Panel;
//!
//! let view = Panel::new("example", 1)
//!     .output("result", "Result", "body")
//!     .build();
//! assert!(view.is_valid());
//! ```

pub mod runtime;
pub mod targets;
mod views;

pub use views::{EventError, Views};

pub use neruvik_plugin_api::ui;
pub use neruvik_plugin_api::ui::{
    Action, Control, ControlKind, Event, Mount, OutputTab, Patch, Section, Tab, Unmount, View,
};
pub use neruvik_plugin_api::{Dependency, Manifest, Permission};

/// Builds an ordered list of sections for one panel.
#[derive(Debug)]
#[must_use]
pub struct Panel {
    view: View,
}

impl Panel {
    /// Starts a panel with stable identity and a positive revision.
    pub fn new(id: impl Into<String>, revision: u64) -> Self {
        Self {
            view: View {
                id: id.into(),
                revision,
                sections: Vec::new(),
                outputs: Vec::new(),
            },
        }
    }

    /// Appends a named section in display order.
    pub fn section(
        mut self,
        id: impl Into<String>,
        title: impl Into<String>,
        controls: Vec<Control>,
    ) -> Self {
        self.view.sections.push(Section {
            id: id.into(),
            title: title.into(),
            controls,
        });
        self
    }

    /// Appends a named host renderer and the actions available in that section.
    pub fn region(self, source: &str, mut controls: Vec<Control>) -> Self {
        controls.insert(
            0,
            Control {
                id: format!("{source}-content"),
                kind: ControlKind::Region {
                    source: source.into(),
                },
            },
        );
        self.section(source, "", controls)
    }

    /// Adds a read-only result tab backed by a host-provided text source.
    pub fn output(
        mut self,
        id: impl Into<String>,
        label: impl Into<String>,
        source: impl Into<String>,
    ) -> Self {
        self.view.outputs.push(OutputTab {
            id: id.into(),
            label: label.into(),
            source: source.into(),
        });
        self
    }

    /// Returns the view for a mount reply or a patch.
    pub fn build(self) -> View {
        self.view
    }
}
