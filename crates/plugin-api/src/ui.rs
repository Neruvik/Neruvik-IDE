//! Versioned declarative UI types for native plugins.

mod fields;

pub use fields::{
    Choice, FIELDS_CAPABILITY, Field, Input, MAX_CHOICES, MAX_VALUE_BYTES, Options, Pick,
};

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Capability advertised by plugins with declarative panels.
pub const CAPABILITY: &str = "neruvik.ui.v1";
/// Requests a panel snapshot.
pub const MOUNT: &str = "ui.mount";
/// Dispatches an explicit renderer action.
pub const EVENT: &str = "ui.event";
/// Releases a panel.
pub const UNMOUNT: &str = "ui.unmount";
/// The plugin no longer has the snapshot referenced by an event.
pub const STALE_VIEW: i32 = -32006;
/// Maximum UTF-8 byte length of a view, section or control identifier.
pub const MAX_ID_BYTES: usize = 96;

const MAX_SECTIONS: usize = 32;
const MAX_CONTROLS: usize = 256;
const MAX_OPTIONS: usize = 64;
const MAX_LABEL_BYTES: usize = 1024;

/// Selects a view by stable identifier.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Mount {
    /// Identifier of a panel contributed by this plugin.
    pub view: String,
    /// User interface locale for the view labels.
    pub locale: String,
}

/// Releases a mounted snapshot by identifier and revision.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Unmount {
    /// Identifier of the mounted panel.
    pub view: String,
    /// Last revision accepted by the host.
    pub revision: u64,
}

/// A plugin-owned snapshot with a host-local editing state.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    /// Stable panel identifier within the plugin.
    pub id: String,
    /// Positive snapshot revision. Revisions are scoped to a process generation.
    pub revision: u64,
    /// Sections in display order.
    pub sections: Vec<Section>,
    /// Read-only views of named results supplied to the renderer by the host.
    #[serde(default)]
    pub outputs: Vec<OutputTab>,
    /// Values that fields of this view get now, such as one that depends on another field. It
    /// counts only in an answer to a change or an action, and not for a field that the person
    /// has changed since then.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub set: BTreeMap<String, String>,
}

/// A tab that displays a named text result.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OutputTab {
    /// Stable identifier, unique within the view.
    pub id: String,
    /// Localized tab label.
    pub label: String,
    /// Host-defined result identifier.
    pub source: String,
}

/// A titled group of controls.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    /// Stable identifier, unique within the view.
    pub id: String,
    /// Display title in the locale negotiated on initialize.
    pub title: String,
    /// Controls in display order.
    pub controls: Vec<Control>,
}

/// A control with an identity shared across compatible revisions.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Control {
    /// Stable identifier, unique within the view.
    pub id: String,
    /// Rendering and input behavior.
    #[serde(flatten)]
    pub kind: ControlKind,
}

/// A choice of host content identified by a stable tab ID.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Tab {
    pub id: String,
    pub label: String,
}

/// Supported native control types in UI v1, and the fields of settings forms.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlKind {
    /// A single-line input or multiline source editor.
    Text {
        /// Empty-field hint.
        hint: String,
        /// Desired row count. One row selects a single-line input.
        rows: u8,
        /// Initial text used when this input has no local state.
        initial: String,
    },
    /// A picker with stable string values.
    Select {
        /// Choices displayed in order.
        options: Vec<String>,
        /// Initial value, which must occur in the choices.
        initial: String,
    },
    /// A clickable action. The control ID is the action ID.
    Button {
        /// Localized button text.
        label: String,
    },
    /// A named renderer supplied by the host for rich, local content.
    Region {
        /// Renderer identifier agreed by the host and the plugin.
        source: String,
    },
    /// Ordered tabs for content rendered by the parent region.
    Tabs { tabs: Vec<Tab> },
    /// A field of a settings form. A panel needs [`FIELDS_CAPABILITY`] for it.
    Field(Field),
}

/// Values captured only when the user explicitly activates a control.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    /// Mounted panel identifier.
    pub view: String,
    /// Revision from which the user activated the action.
    pub revision: u64,
    /// Identifier of the activated button, or of a changed field with `refresh`.
    pub action: String,
    /// Current values of controls in the panel.
    pub fields: BTreeMap<String, String>,
}

/// A correlated response to `ui.event`.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    /// Mounted panel identifier.
    pub view: String,
    /// Revision to which this update applies.
    pub base_revision: u64,
    /// An optional replacement snapshot with a newer revision.
    pub replacement: Option<View>,
    /// An optional intent to route through a host integration.
    pub action: Option<Action>,
}

/// A typed intent. The host decides whether it can honor it.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Route an Elasticsearch workspace intent through the active IDE connection.
    ElasticsearchWorkspace {
        action: crate::elastic::WorkspaceAction,
    },
    /// Prepare a query for the selected Elasticsearch connection.
    ElasticsearchRequest {
        /// Elasticsearch REST query using the editor syntax.
        query: String,
    },
    /// Open a renderer contributed to the Elasticsearch workspace.
    OpenElasticsearchPage { page: crate::elastic::Page },
    /// Run a read on the selected Elasticsearch connection and render its diagnostics.
    ElasticsearchDiagnostic {
        /// Selects the output heading.
        diagnostic: crate::elastic::Diagnostic,
        /// Relative resource requested by the panel.
        path: String,
    },
    /// Save a query through the host's project storage.
    SaveElasticsearchQuery {
        /// Saved query name.
        name: String,
        /// Elasticsearch REST query using the editor syntax.
        query: String,
    },
}

impl View {
    /// Finds a declared action and returns its display label.
    pub fn button_label(&self, id: &str) -> Option<&str> {
        let control = self.controls().find(|control| control.id == id)?;
        match &control.kind {
            ControlKind::Button { label } => Some(label),
            ControlKind::Field(Field {
                input: Input::Button { text },
                ..
            }) => Some(text),
            _ => None,
        }
    }

    /// Checks the view's size, identifiers, and control-specific limits.
    pub fn is_valid(&self) -> bool {
        if self.revision == 0 || !valid_id(&self.id) || self.sections.len() > MAX_SECTIONS {
            return false;
        }
        let mut ids = BTreeSet::new();
        let mut controls = 0;
        for section in &self.sections {
            controls += section.controls.len();
            if controls > MAX_CONTROLS
                || !valid_id(&section.id)
                || !ids.insert(section.id.as_str())
                || section.title.len() > MAX_LABEL_BYTES
                || !section.is_valid_row()
            {
                return false;
            }
            if !section.controls.iter().all(|control| {
                valid_id(&control.id) && ids.insert(control.id.as_str()) && control.kind.is_valid()
            }) {
                return false;
            }
        }
        self.has_valid_set()
            && self.outputs.len() <= MAX_SECTIONS
            && self.outputs.iter().all(|tab| {
                valid_id(&tab.id)
                    && ids.insert(tab.id.as_str())
                    && valid_id(&tab.source)
                    && !tab.label.is_empty()
                    && tab.label.len() <= MAX_LABEL_BYTES
            })
    }
}

impl ControlKind {
    fn is_valid(&self) -> bool {
        match self {
            Self::Text {
                hint,
                rows,
                initial,
            } => {
                (1..=24).contains(rows)
                    && hint.len() <= MAX_LABEL_BYTES
                    && initial.len() <= MAX_LABEL_BYTES
            }
            Self::Select { options, initial } => {
                options.len() <= MAX_OPTIONS
                    && options.iter().all(|option| option.len() <= MAX_LABEL_BYTES)
                    && options.contains(initial)
                    && options.iter().collect::<BTreeSet<_>>().len() == options.len()
            }
            Self::Button { label } => !label.is_empty() && label.len() <= MAX_LABEL_BYTES,
            Self::Region { source } => valid_id(source),
            Self::Field(field) => field.is_valid(),
            Self::Tabs { tabs } => {
                let mut ids = BTreeSet::new();
                !tabs.is_empty()
                    && tabs.len() <= MAX_OPTIONS
                    && tabs.iter().all(|tab| {
                        valid_id(&tab.id)
                            && ids.insert(&tab.id)
                            && !tab.label.is_empty()
                            && tab.label.len() <= MAX_LABEL_BYTES
                    })
            }
        }
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

#[cfg(test)]
mod tests;
