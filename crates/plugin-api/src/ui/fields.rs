//! Fields of settings forms: a label, a description, an error and an input.

use super::{Control, ControlKind, MAX_LABEL_BYTES, Section, View, valid_id};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Capability that a plugin with fields in its mounted panels advertises besides
/// [`super::CAPABILITY`]. Forms of run targets have fields without it.
pub const FIELDS_CAPABILITY: &str = "neruvik.ui.fields.v1";
/// How many options a select may have.
pub const MAX_CHOICES: usize = 2048;
/// Maximum UTF-8 byte length of the value of a field in a view.
pub const MAX_VALUE_BYTES: usize = 4096;

/// How many options fit side by side.
const MAX_SEGMENTS: usize = 6;
/// How many controls one row may have, and how many of them may have a value.
const MAX_ROW: usize = 4;
const MAX_ROW_VALUES: usize = 2;

/// A control of a settings form. Its section is one row.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    /// The label of the row when its section has no title, and always the accessible name.
    pub label: String,
    /// A quieter text below the label.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Why the value cannot be used. It replaces the description.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// Whether a change of the value asks the plugin for the form again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refresh: bool,
    pub input: Input,
}

/// What a field looks like and which value it has. Values are texts; `initial` counts while the
/// person has not entered another one.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Text {
        #[serde(default)]
        initial: String,
        /// Shown while the field is empty.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        hint: String,
        /// More than one row is a field for several lines.
        #[serde(default = "one", skip_serializing_if = "is_one")]
        rows: u8,
    },
    /// A list to choose from. A value that is not among the options stays and is shown.
    Select {
        #[serde(default)]
        initial: String,
        #[serde(default)]
        options: Vec<Choice>,
        #[serde(default, skip_serializing_if = "Options::is_ready")]
        state: Options,
        /// Another value can be typed.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        editable: bool,
    },
    /// A few options side by side.
    Choice {
        initial: String,
        options: Vec<Choice>,
    },
    /// On or off: the value is `true` or `false`.
    Switch { initial: bool },
    /// A path that can be typed or picked. One inside the project is relative to it, with `/`.
    Path {
        #[serde(default)]
        initial: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        hint: String,
        pick: Pick,
    },
    /// Kept in the credential store of the system. The plugin only learns whether it is set.
    Secret {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        hint: String,
    },
    /// Another run target. Neruvik supplies the options; the value is the target's ID, and empty
    /// for this computer.
    Target {
        #[serde(default)]
        initial: String,
    },
    /// An action in a row with a label. The control ID is the action ID.
    Button { text: String },
}

/// What a [`Input::Path`] picks.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Pick {
    File,
    Directory,
}

/// A value to choose and how it is shown.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub value: String,
    /// The value is shown without one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

impl Choice {
    /// The text that a person sees.
    pub fn shown(&self) -> &str {
        if self.label.is_empty() {
            &self.value
        } else {
            &self.label
        }
    }
}

/// Whether the options of a select are known.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Options {
    #[default]
    Ready,
    /// Another reply will bring them.
    Loading,
    /// They could not be read, and why.
    Failed(String),
}

impl Options {
    fn is_ready(&self) -> bool {
        *self == Self::Ready
    }
}

fn one() -> u8 {
    1
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes the field by reference"
)]
fn is_one(rows: &u8) -> bool {
    *rows == 1
}

fn valid_choices(options: &[Choice], limit: usize) -> bool {
    let mut values = BTreeSet::new();
    options.len() <= limit
        && options.iter().all(|option| {
            option.value.len() <= MAX_VALUE_BYTES
                && option.label.len() <= MAX_LABEL_BYTES
                && values.insert(&option.value)
        })
}

impl Field {
    pub(super) fn is_valid(&self) -> bool {
        !self.label.trim().is_empty()
            && [&self.label, &self.description, &self.error]
                .iter()
                .all(|text| text.len() <= MAX_LABEL_BYTES)
            && self.input.is_valid()
            && !(self.refresh && matches!(self.input, Input::Button { .. }))
    }
}

impl Input {
    fn is_valid(&self) -> bool {
        let hint = match self {
            Self::Text { hint, .. } | Self::Path { hint, .. } | Self::Secret { hint } => hint,
            _ => "",
        };
        let value = self.initial().is_none_or(|initial| self.accepts(&initial));
        hint.len() <= MAX_LABEL_BYTES
            && value
            && match self {
                Self::Text { rows, .. } => (1..=24).contains(rows),
                Self::Select { options, state, .. } => {
                    valid_choices(options, MAX_CHOICES)
                        && !matches!(state, Options::Failed(message)
                            if message.trim().is_empty() || message.len() > MAX_LABEL_BYTES)
                }
                Self::Choice { options, .. } => {
                    options.len() > 1
                        && valid_choices(options, MAX_SEGMENTS)
                        && options.iter().all(|option| !option.shown().is_empty())
                }
                Self::Button { text } => !text.is_empty() && text.len() <= MAX_LABEL_BYTES,
                _ => true,
            }
    }

    /// The value while the person has not entered one. A secret and a button have none.
    pub fn initial(&self) -> Option<String> {
        match self {
            Self::Text { initial, .. }
            | Self::Select { initial, .. }
            | Self::Choice { initial, .. }
            | Self::Path { initial, .. }
            | Self::Target { initial } => Some(initial.clone()),
            Self::Switch { initial } => Some(initial.to_string()),
            Self::Secret { .. } | Self::Button { .. } => None,
        }
    }

    /// Whether the plugin may give the field this value.
    fn accepts(&self, value: &str) -> bool {
        value.len() <= MAX_VALUE_BYTES
            && match self {
                Self::Secret { .. } | Self::Button { .. } => false,
                Self::Switch { .. } => matches!(value, "true" | "false"),
                Self::Choice { options, .. } => options.iter().any(|option| option.value == value),
                Self::Target { .. } => value.is_empty() || valid_id(value),
                _ => true,
            }
    }
}

impl Control {
    /// The field of a settings form that this control is.
    pub fn field(&self) -> Option<&Field> {
        match &self.kind {
            ControlKind::Field(field) => Some(field),
            _ => None,
        }
    }

    /// The value while the person has not entered one. None for a control without a value and for
    /// a secret.
    pub fn initial(&self) -> Option<String> {
        match &self.kind {
            ControlKind::Text { initial, .. } | ControlKind::Select { initial, .. } => {
                Some(initial.clone())
            }
            ControlKind::Field(field) => field.input.initial(),
            ControlKind::Button { .. } | ControlKind::Region { .. } | ControlKind::Tabs { .. } => {
                None
            }
        }
    }

    /// Whether the value goes to the credential store.
    pub fn is_secret(&self) -> bool {
        self.field()
            .is_some_and(|field| matches!(field.input, Input::Secret { .. }))
    }

    fn accepts(&self, value: &str) -> bool {
        match &self.kind {
            ControlKind::Text { .. } => value.len() <= MAX_LABEL_BYTES,
            ControlKind::Select { options, .. } => options.iter().any(|option| option == value),
            ControlKind::Field(field) => field.input.accepts(value),
            ControlKind::Button { .. } | ControlKind::Region { .. } | ControlKind::Tabs { .. } => {
                false
            }
        }
    }
}

impl Section {
    /// Whether the section is a row of a settings form.
    pub fn is_row(&self) -> bool {
        self.controls
            .iter()
            .any(|control| control.field().is_some())
    }

    pub(super) fn is_valid_row(&self) -> bool {
        let values = |control: &&Control| control.initial().is_some() || control.is_secret();
        !self.is_row()
            || self.controls.len() <= MAX_ROW
                && self.controls.iter().filter(values).count() <= MAX_ROW_VALUES
                && !self.controls.iter().any(|control| {
                    matches!(
                        control.kind,
                        ControlKind::Region { .. } | ControlKind::Tabs { .. }
                    )
                })
    }
}

impl View {
    /// All controls in display order.
    pub fn controls(&self) -> impl Iterator<Item = &Control> {
        self.sections.iter().flat_map(|section| &section.controls)
    }

    /// Whether an event may name this control: a button, or a field that asks for the form again
    /// when it changes.
    pub fn accepts_action(&self, id: &str) -> bool {
        self.button_label(id).is_some()
            || self.controls().any(|control| {
                control.id == id && control.field().is_some_and(|field| field.refresh)
            })
    }

    /// Whether a panel of a plugin with these capabilities may show the view. A panel has no
    /// place for a secret, and does not run anything in a target.
    pub fn fits_panel(&self, capabilities: &[String]) -> bool {
        let declared = capabilities.iter().any(|name| name == FIELDS_CAPABILITY);
        let refused = |field: &Field| {
            !declared || matches!(field.input, Input::Secret { .. } | Input::Target { .. })
        };
        (declared || self.set.is_empty())
            && !self.controls().filter_map(Control::field).any(refused)
    }

    pub(super) fn has_valid_set(&self) -> bool {
        self.set.iter().all(|(id, value)| {
            self.controls()
                .any(|control| control.id == *id && control.accepts(value))
        })
    }
}
