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

pub mod debuggers;
pub mod fields;
pub mod runtime;
pub mod targets;
mod views;

pub use views::{EventError, Views};

use fields::Field;
pub use neruvik_plugin_api::paths;
pub use neruvik_plugin_api::ui;
pub use neruvik_plugin_api::ui::{
    Action, Control, ControlKind, Event, Mount, OutputTab, Patch, Section, Tab, Unmount, View,
};
pub use neruvik_plugin_api::{Dependency, Manifest, Permission};
use std::collections::BTreeMap;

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
                set: BTreeMap::new(),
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

    /// Appends a field of a settings form in a row of its own, with its label and description.
    pub fn field(self, field: Field) -> Self {
        let id = format!("{}.row", field.id());
        self.section(id, "", vec![field.into()])
    }

    /// Appends one row with a label of its own and several fields: at most two with a value, such
    /// as a user and a directory, and buttons. The label of each field is its accessible name.
    pub fn row(
        self,
        id: impl Into<String>,
        label: impl Into<String>,
        fields: impl IntoIterator<Item = Field>,
    ) -> Self {
        self.section(id, label, fields.into_iter().map(Control::from).collect())
    }

    /// Gives a field of this view a value now, in an answer to a change or an action. It does not
    /// replace what the person entered since then.
    pub fn set(mut self, field: impl Into<String>, value: impl Into<String>) -> Self {
        self.view.set.insert(field.into(), value.into());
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
