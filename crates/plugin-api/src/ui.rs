//! Versioned declarative UI types for native plugins.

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
#[derive(Debug, Deserialize, Serialize)]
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
}

/// A tab that displays a named text result.
#[derive(Debug, Deserialize, Serialize)]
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
#[derive(Debug, Deserialize, Serialize)]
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
#[derive(Debug, Deserialize, Serialize)]
pub struct Control {
    /// Stable identifier, unique within the view.
    pub id: String,
    /// Rendering and input behavior.
    #[serde(flatten)]
    pub kind: ControlKind,
}

/// Supported native control types in UI v1.
#[derive(Debug, Deserialize, Serialize)]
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
}

/// Values captured only when the user explicitly activates a control.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    /// Mounted panel identifier.
    pub view: String,
    /// Revision from which the user activated the action.
    pub revision: u64,
    /// Identifier of the activated button.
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
            {
                return false;
            }
            if !section.controls.iter().all(|control| {
                valid_id(&control.id) && ids.insert(control.id.as_str()) && control.kind.is_valid()
            }) {
                return false;
            }
        }
        self.outputs.len() <= MAX_SECTIONS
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
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}
