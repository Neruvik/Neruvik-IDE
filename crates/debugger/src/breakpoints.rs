//! What a breakpoint does besides stopping at its line, and the exceptions that stop a program.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// When a breakpoint counts that the program comes to again and again.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Hits {
    /// The first hits are passed.
    From(u32),
    Exactly(u32),
    /// Each time after so many.
    Every(u32),
}

impl Hits {
    pub fn count(self) -> u32 {
        match self {
            Self::From(count) | Self::Exactly(count) | Self::Every(count) => count,
        }
    }
}

/// A breakpoint of a line.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Breakpoint {
    /// It stays in the list, and the program passes it.
    pub off: bool,
    /// An expression of the language. It always stops without one.
    pub condition: String,
    pub hits: Option<Hits>,
    /// A text to print in place of a stop.
    pub log: String,
}

/// How a breakpoint is drawn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Look {
    Plain,
    Conditional,
    Prints,
    Off,
}

impl Breakpoint {
    pub fn look(&self) -> Look {
        if self.off {
            Look::Off
        } else if !self.log.is_empty() {
            Look::Prints
        } else if !self.condition.is_empty() || self.hits.is_some() {
            Look::Conditional
        } else {
            Look::Plain
        }
    }
}

/// The breakpoints of a file, by their lines from 0.
pub type Lines = BTreeMap<usize, Breakpoint>;

/// The exceptions and errors that stop a program.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Exceptions {
    pub all: bool,
    pub uncaught: bool,
    /// Warnings and others that are no exceptions, see
    /// [`neruvik_plugin_api::debuggers::Exceptions::errors`].
    pub errors: bool,
    /// Classes, and whether they are on.
    pub classes: BTreeMap<String, bool>,
}

impl Default for Exceptions {
    fn default() -> Self {
        Self {
            all: false,
            uncaught: true,
            errors: false,
            classes: BTreeMap::new(),
        }
    }
}
