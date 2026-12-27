//! Fields of a settings form. Neruvik draws them, so that the forms of all plugins look the same.
//!
//! ```
//! use neruvik_plugin_sdk::{Panel, fields};
//!
//! let view = Panel::new("container", 1)
//!     .field(
//!         fields::choice("mode", "Run in", [("running", "Running container"), ("new", "New one")])
//!             .initial("running")
//!             .refresh(),
//!     )
//!     .field(
//!         fields::select("container", "Container")
//!             .description("The list comes from the engine.")
//!             .loading(),
//!     )
//!     .row(
//!         "place",
//!         "User and directory",
//!         [fields::text("user", "User"), fields::text("directory", "Directory").initial("/app")],
//!     )
//!     .build();
//! assert!(view.is_valid());
//! ```

use crate::Control;
use neruvik_plugin_api::ui::{self, Choice, ControlKind, Input, Options, Pick};

/// Builds a field. A method that does not apply to its kind changes nothing.
#[derive(Clone, Debug)]
#[must_use]
pub struct Field {
    id: String,
    field: ui::Field,
}

fn field(id: impl Into<String>, label: impl Into<String>, input: Input) -> Field {
    Field {
        id: id.into(),
        field: ui::Field {
            label: label.into(),
            description: String::new(),
            error: String::new(),
            refresh: false,
            input,
        },
    }
}

fn choices<V: Into<String>, L: Into<String>>(
    options: impl IntoIterator<Item = (V, L)>,
) -> Vec<Choice> {
    let choice = |(value, label): (V, L)| Choice {
        value: value.into(),
        label: label.into(),
    };
    options.into_iter().map(choice).collect()
}

/// A line of text.
pub fn text(id: impl Into<String>, label: impl Into<String>) -> Field {
    let input = Input::Text {
        initial: String::new(),
        hint: String::new(),
        rows: 1,
    };
    field(id, label, input)
}

/// A list to choose from. A value that is not among the options stays and is shown.
pub fn select(id: impl Into<String>, label: impl Into<String>) -> Field {
    let input = Input::Select {
        initial: String::new(),
        options: Vec::new(),
        state: Options::Ready,
        editable: false,
    };
    field(id, label, input)
}

/// Two to six options side by side, as values with labels. The first one is chosen.
pub fn choice<V: Into<String>, L: Into<String>>(
    id: impl Into<String>,
    label: impl Into<String>,
    options: impl IntoIterator<Item = (V, L)>,
) -> Field {
    let options = choices(options);
    let initial = options
        .first()
        .map_or_else(String::new, |option| option.value.clone());
    field(id, label, Input::Choice { initial, options })
}

/// On or off. The value is `true` or `false`.
pub fn switch(id: impl Into<String>, label: impl Into<String>, initial: bool) -> Field {
    field(id, label, Input::Switch { initial })
}

/// The path of a file, relative to the project when it is inside.
pub fn file(id: impl Into<String>, label: impl Into<String>) -> Field {
    path(id, label, Pick::File)
}

/// The path of a directory, relative to the project when it is inside.
pub fn directory(id: impl Into<String>, label: impl Into<String>) -> Field {
    path(id, label, Pick::Directory)
}

fn path(id: impl Into<String>, label: impl Into<String>, pick: Pick) -> Field {
    let input = Input::Path {
        initial: String::new(),
        hint: String::new(),
        pick,
    };
    field(id, label, input)
}

/// A secret for the credential store of the system. Only for run targets.
pub fn secret(id: impl Into<String>, label: impl Into<String>) -> Field {
    let hint = String::new();
    field(id, label, Input::Secret { hint })
}

/// Another run target of the project, or this computer. Neruvik supplies the options. Only for
/// run targets, in the field that [`crate::targets::Kind::through_field`] names.
pub fn target(id: impl Into<String>, label: impl Into<String>) -> Field {
    let initial = String::new();
    field(id, label, Input::Target { initial })
}

/// An action in a row with a label. The ID of the field is the ID of the action.
pub fn button(id: impl Into<String>, label: impl Into<String>, text: impl Into<String>) -> Field {
    field(id, label, Input::Button { text: text.into() })
}

impl Field {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// A quieter text below the label.
    pub fn description(mut self, text: impl Into<String>) -> Self {
        self.field.description = text.into();
        self
    }

    /// Why the value cannot be used. An empty text is no error.
    pub fn error(mut self, message: impl Into<String>) -> Self {
        self.field.error = message.into();
        self
    }

    /// Asks for the form again when the value changes.
    pub fn refresh(mut self) -> Self {
        self.field.refresh = true;
        self
    }

    /// The value while the person has not entered one. Not for a switch, which has its own.
    pub fn initial(mut self, value: impl Into<String>) -> Self {
        if let Input::Text { initial, .. }
        | Input::Select { initial, .. }
        | Input::Choice { initial, .. }
        | Input::Path { initial, .. }
        | Input::Target { initial } = &mut self.field.input
        {
            *initial = value.into();
        }
        self
    }

    /// Shown while a text, a path or a secret is empty.
    pub fn hint(mut self, text: impl Into<String>) -> Self {
        if let Input::Text { hint, .. } | Input::Path { hint, .. } | Input::Secret { hint } =
            &mut self.field.input
        {
            *hint = text.into();
        }
        self
    }

    /// Room for several lines of a text.
    pub fn rows(mut self, count: u8) -> Self {
        if let Input::Text { rows, .. } = &mut self.field.input {
            *rows = count;
        }
        self
    }

    /// The options of a select, as values with labels. An empty label shows the value.
    pub fn options<V: Into<String>, L: Into<String>>(
        mut self,
        list: impl IntoIterator<Item = (V, L)>,
    ) -> Self {
        if let Input::Select { options, .. } = &mut self.field.input {
            *options = choices(list);
        }
        self
    }

    /// The options of the select are still being read: the form comes with probes.
    pub fn loading(self) -> Self {
        self.state(Options::Loading)
    }

    /// The options of the select could not be read, and why.
    pub fn failed(self, message: impl Into<String>) -> Self {
        self.state(Options::Failed(message.into()))
    }

    fn state(mut self, new: Options) -> Self {
        if let Input::Select { state, .. } = &mut self.field.input {
            *state = new;
        }
        self
    }

    /// Lets the person type a value that is not among the options of the select.
    pub fn editable(mut self) -> Self {
        if let Input::Select { editable, .. } = &mut self.field.input {
            *editable = true;
        }
        self
    }
}

impl From<Field> for Control {
    fn from(field: Field) -> Self {
        Self {
            id: field.id,
            kind: ControlKind::Field(field.field),
        }
    }
}
