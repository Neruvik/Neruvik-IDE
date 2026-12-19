use crate::{Event, Patch, Unmount, View};
use std::collections::BTreeMap;

/// Tracks mounted snapshots for one worker process.
#[derive(Debug, Default)]
pub struct Views {
    mounted: BTreeMap<u64, Mounted>,
    revision: u64,
}

#[derive(Debug)]
struct Mounted {
    view: View,
    locale: String,
}

/// A rejected event or invalid plugin reply.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventError {
    /// The host should mount a fresh snapshot before dispatching another action.
    Stale,
    /// The event identifies an action absent from the mounted snapshot.
    UnknownAction,
    /// The handler returned a patch for a different snapshot or an invalid replacement.
    InvalidPatch,
}

impl Views {
    /// Records a snapshot and assigns its process-local revision.
    /// Returns `None` if the snapshot is invalid or the mount limit is reached.
    pub fn mount(&mut self, mut view: View, locale: String) -> Option<&View> {
        if self.mounted.len() >= 64 {
            return None;
        }
        view.revision = self.revision.checked_add(1)?;
        if !view.is_valid() {
            return None;
        }
        self.revision = view.revision;
        let mounted = self
            .mounted
            .entry(view.revision)
            .insert_entry(Mounted { view, locale });
        Some(&mounted.into_mut().view)
    }

    /// Checks the snapshot and action, then returns the locale used to mount it.
    ///
    /// # Errors
    /// Returns a stale revision or unknown action error.
    pub fn validate(&self, event: &Event) -> Result<&str, EventError> {
        let view = self
            .mounted
            .get(&event.revision)
            .filter(|mounted| mounted.view.id == event.view)
            .ok_or(EventError::Stale)?;
        view.view
            .button_label(&event.action)
            .map(|_| view.locale.as_str())
            .ok_or(EventError::UnknownAction)
    }

    /// Checks and records the replacement in a patch returned by an action handler.
    ///
    /// # Errors
    /// Returns an error when the patch no longer matches an active snapshot,
    /// or when its replacement is invalid.
    pub fn apply(&mut self, patch: &mut Patch) -> Result<(), EventError> {
        let Some(current) = self.mounted.get(&patch.base_revision) else {
            return Err(EventError::Stale);
        };
        if patch.view != current.view.id {
            return Err(EventError::InvalidPatch);
        }
        if let Some(replacement) = &mut patch.replacement {
            replacement.revision = self
                .revision
                .checked_add(1)
                .ok_or(EventError::InvalidPatch)?;
            if replacement.id != current.view.id || !replacement.is_valid() {
                return Err(EventError::InvalidPatch);
            }
            let mut mounted = self
                .mounted
                .remove(&patch.base_revision)
                .ok_or(EventError::Stale)?;
            self.revision = replacement.revision;
            mounted.view = replacement.clone();
            self.mounted.insert(replacement.revision, mounted);
        }
        Ok(())
    }

    /// Releases the specified snapshot. Late closes for older revisions are harmless.
    pub fn unmount(&mut self, request: &Unmount) {
        if self
            .mounted
            .get(&request.revision)
            .is_some_and(|mounted| mounted.view.id == request.view)
        {
            self.mounted.remove(&request.revision);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Control, ControlKind, Panel};

    fn panel() -> View {
        Panel::new("example", 1)
            .section(
                "form",
                "",
                vec![Control {
                    id: "run".into(),
                    kind: ControlKind::Button {
                        label: "Run".into(),
                    },
                }],
            )
            .build()
    }

    #[test]
    fn replacement_and_close_are_scoped_to_the_mounted_revision() {
        let mut views = Views::default();
        let initial = views.mount(panel(), "pl".into()).unwrap().revision;
        let other = views.mount(panel(), "en".into()).unwrap().revision;
        let mut event = Event {
            view: "example".into(),
            revision: initial,
            action: "run".into(),
            fields: BTreeMap::new(),
        };
        assert_eq!(views.validate(&event), Ok("pl"));
        let mut patch = Patch {
            view: event.view.clone(),
            base_revision: initial,
            replacement: Some(panel()),
            action: None,
        };
        views.apply(&mut patch).unwrap();
        assert_eq!(views.validate(&event), Err(EventError::Stale));
        let close = |revision| Unmount {
            view: "example".into(),
            revision,
        };
        views.unmount(&close(initial));
        event.revision = patch.replacement.unwrap().revision;
        assert!(event.revision > other);
        assert_eq!(views.validate(&event), Ok("pl"));
        views.unmount(&close(event.revision));
        assert_eq!(views.validate(&event), Err(EventError::Stale));
        event.revision = other;
        assert_eq!(views.validate(&event), Ok("en"));
    }
}
