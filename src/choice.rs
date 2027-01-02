//! An option of a [`crate::segmented::Segmented`] choice or a [`crate::drop_down::DropDown`].

pub(crate) struct Choice<T> {
    pub(crate) value: T,
    pub(crate) text: String,
    pub(crate) name: Option<String>,
    pub(crate) hint: Option<String>,
    pub(crate) enabled: bool,
    /// In a list it has a line above it.
    pub(crate) apart: bool,
}

impl<T> Choice<T> {
    pub(crate) fn new(value: T, text: impl Into<String>) -> Self {
        Self {
            value,
            text: text.into(),
            name: None,
            hint: None,
            enabled: true,
            apart: false,
        }
    }

    /// What a screen reader says in place of the text.
    pub(crate) fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// A tooltip.
    pub(crate) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Something else begins here: a list draws a line above it.
    pub(crate) fn apart(mut self) -> Self {
        self.apart = true;
        self
    }
}

impl<T, S: Into<String>> From<(T, S)> for Choice<T> {
    fn from((value, text): (T, S)) -> Self {
        Self::new(value, text)
    }
}
