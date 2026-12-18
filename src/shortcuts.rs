//! Routing of keyboard shortcuts: the element that has the focus is asked first, then the
//! next level, up to the global IDE shortcuts.
//!
//! Handlers are not called from the drawing code. They are registered with a [`Scope`] (the
//! focus they apply to) and a key, and [`Registry::route`] finds the one that reacts. The
//! list is open: a plugin registers its own shortcuts through [`Registry::register`] with
//! [`Source::Plugin`], and a clash with another handler is reported, never resolved silently.

use std::borrow::Cow;

use egui::{Event, InputState, Key, KeyboardShortcut, Modifiers};

/// The part of the window the keyboard belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Focus {
    /// The editor, and every part of the window that has no shortcuts of its own.
    #[default]
    Editor,
    /// The project tree.
    Tree,
}

/// Where a shortcut applies. A focus asks its own scope first and the global one last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    Tree,
    Editor,
    Global,
}

impl Focus {
    /// The scopes asked for this focus, the most specific first.
    pub fn levels(self) -> [Scope; 2] {
        match self {
            Self::Editor => [Scope::Editor, Scope::Global],
            Self::Tree => [Scope::Tree, Scope::Global],
        }
    }
}

/// What a shortcut runs, named so that plugins can add their own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommandId(Cow<'static, str>);

impl CommandId {
    pub const fn new(name: &'static str) -> Self {
        Self(Cow::Borrowed(name))
    }
}

pub(crate) mod tree {
    use super::CommandId;

    pub const RENAME: CommandId = CommandId::new("tree.rename");
    pub const DELETE: CommandId = CommandId::new("tree.delete");
    pub const COPY: CommandId = CommandId::new("tree.copy");
    pub const CUT: CommandId = CommandId::new("tree.cut");
    pub const PASTE: CommandId = CommandId::new("tree.paste");
    pub const UP: CommandId = CommandId::new("tree.up");
    pub const DOWN: CommandId = CommandId::new("tree.down");
    pub const LEFT: CommandId = CommandId::new("tree.left");
    pub const RIGHT: CommandId = CommandId::new("tree.right");
}

/// Who registered a handler: the IDE, or a plugin that must not take a built-in shortcut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    BuiltIn,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "plugins register their shortcuts once they exist")
    )]
    Plugin(String),
}

#[derive(Clone, Debug)]
pub(crate) struct Binding {
    pub scope: Scope,
    pub shortcut: KeyboardShortcut,
    pub command: CommandId,
    pub source: Source,
}

/// Two handlers for one shortcut in one context.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Conflict {
    pub existing: CommandId,
    pub existing_source: Source,
}

#[derive(Default)]
pub(crate) struct Registry {
    bindings: Vec<Binding>,
}

impl Registry {
    /// The shortcuts of the project tree. `mac` picks Enter to rename and ⌘⌫ to delete.
    pub fn with_tree_shortcuts(mac: bool) -> Self {
        let mut registry = Self::default();
        let none = Modifiers::NONE;
        let mut tree = vec![
            (tree::RENAME, KeyboardShortcut::new(none, Key::F2)),
            (tree::DELETE, KeyboardShortcut::new(none, Key::Delete)),
            (
                tree::COPY,
                KeyboardShortcut::new(Modifiers::COMMAND, Key::C),
            ),
            (tree::CUT, KeyboardShortcut::new(Modifiers::COMMAND, Key::X)),
            (
                tree::PASTE,
                KeyboardShortcut::new(Modifiers::COMMAND, Key::V),
            ),
            (tree::UP, KeyboardShortcut::new(none, Key::ArrowUp)),
            (tree::DOWN, KeyboardShortcut::new(none, Key::ArrowDown)),
            (tree::LEFT, KeyboardShortcut::new(none, Key::ArrowLeft)),
            (tree::RIGHT, KeyboardShortcut::new(none, Key::ArrowRight)),
        ];
        if mac {
            tree.push((tree::RENAME, KeyboardShortcut::new(none, Key::Enter)));
            tree.push((
                tree::DELETE,
                KeyboardShortcut::new(Modifiers::COMMAND, Key::Backspace),
            ));
        }
        for (command, shortcut) in tree {
            registry
                .register(Scope::Tree, shortcut, command, Source::BuiltIn)
                .expect("the built-in shortcuts do not clash");
        }
        registry
    }

    /// Add a handler.
    ///
    /// # Errors
    ///
    /// Fails when another handler has the shortcut in the same scope, or when a plugin asks
    /// for a shortcut a built-in handler has in its scope or in the global one.
    pub fn register(
        &mut self,
        scope: Scope,
        shortcut: KeyboardShortcut,
        command: CommandId,
        source: Source,
    ) -> Result<(), Conflict> {
        let clash = self.bindings.iter().find(|bound| {
            bound.shortcut == shortcut
                && (bound.scope == scope
                    || (matches!(source, Source::Plugin(_))
                        && bound.source == Source::BuiltIn
                        && bound.scope == Scope::Global))
        });
        if let Some(bound) = clash {
            return Err(Conflict {
                existing: bound.command.clone(),
                existing_source: bound.source.clone(),
            });
        }
        self.bindings.push(Binding {
            scope,
            shortcut,
            command,
            source,
        });
        Ok(())
    }

    /// Every registered shortcut, for menus, tooltips and a shortcut reference.
    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    /// The shortcut to show next to a command in `scope`.
    pub fn shortcut_of(&self, scope: Scope, command: &CommandId) -> Option<KeyboardShortcut> {
        self.bindings()
            .iter()
            .find(|bound| bound.scope == scope && &bound.command == command)
            .map(|bound| bound.shortcut)
    }

    /// Ask the levels of `focus` in order and take the shortcut from the input for the
    /// first handler that has it.
    pub fn route(&self, focus: Focus, input: &mut InputState) -> Option<CommandId> {
        for scope in focus.levels() {
            for bound in self.bindings.iter().filter(|bound| bound.scope == scope) {
                if take(input, bound.shortcut) {
                    return Some(bound.command.clone());
                }
            }
        }
        None
    }
}

/// Take a shortcut from the input. A native window sends ⌘/Ctrl+C, X and V as copy, cut and
/// paste events, so those are taken as well: otherwise the editor would also see them.
fn take(input: &mut InputState, shortcut: KeyboardShortcut) -> bool {
    let mut taken = input.consume_shortcut(&shortcut);
    let plain_command = shortcut.modifiers == Modifiers::COMMAND;
    if plain_command {
        let before = input.events.len();
        input.events.retain(|event| {
            !matches!(
                (shortcut.logical_key, event),
                (Key::C, Event::Copy) | (Key::X, Event::Cut) | (Key::V, Event::Paste(_))
            )
        });
        taken |= input.events.len() != before;
    }
    taken
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;

    fn press(modifiers: Modifiers, key: Key) -> egui::RawInput {
        egui::RawInput {
            events: vec![Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..Default::default()
        }
    }

    fn routed(registry: &Registry, focus: Focus, raw: egui::RawInput) -> Option<CommandId> {
        let ctx = egui::Context::default();
        let mut found = None;
        let _ = ctx.run_ui_quiet(raw, |ui| {
            found = ui.ctx().input_mut(|input| registry.route(focus, input));
        });
        found
    }

    #[test]
    fn the_focused_tree_takes_its_shortcut_and_the_editor_does_not() {
        let registry = Registry::with_tree_shortcuts(false);
        let raw = || press(Modifiers::NONE, Key::F2);
        assert_eq!(routed(&registry, Focus::Tree, raw()), Some(tree::RENAME));
        assert_eq!(routed(&registry, Focus::Editor, raw()), None);
    }

    #[test]
    fn copy_cut_and_paste_events_are_the_trees_when_it_has_the_focus() {
        let registry = Registry::with_tree_shortcuts(false);
        let ctx = egui::Context::default();
        for (event, command) in [
            (Event::Copy, tree::COPY),
            (Event::Cut, tree::CUT),
            (Event::Paste("x".into()), tree::PASTE),
        ] {
            let raw = egui::RawInput {
                events: vec![event.clone()],
                ..Default::default()
            };
            let mut left = 0;
            let mut found = None;
            let _ = ctx.run_ui_quiet(raw, |ui| {
                found = ui
                    .ctx()
                    .input_mut(|input| registry.route(Focus::Tree, input));
                left = ui.ctx().input(|input| input.events.len());
            });
            assert_eq!(found, Some(command));
            assert_eq!(left, 0, "the editor must not see {event:?}");
            let raw = egui::RawInput {
                events: vec![event],
                ..Default::default()
            };
            assert_eq!(routed(&registry, Focus::Editor, raw), None);
        }
    }

    #[test]
    fn enter_and_command_backspace_belong_to_the_tree_on_macos_only() {
        let mac = Registry::with_tree_shortcuts(true);
        let other = Registry::with_tree_shortcuts(false);
        let enter = || press(Modifiers::NONE, Key::Enter);
        assert_eq!(routed(&mac, Focus::Tree, enter()), Some(tree::RENAME));
        assert_eq!(routed(&other, Focus::Tree, enter()), None);
        let delete = || press(Modifiers::COMMAND, Key::Backspace);
        assert_eq!(routed(&mac, Focus::Tree, delete()), Some(tree::DELETE));
        assert_eq!(routed(&other, Focus::Tree, delete()), None);
    }

    #[test]
    fn a_conflict_is_reported_and_a_plugin_cannot_take_a_built_in_shortcut() {
        let mut registry = Registry::with_tree_shortcuts(false);
        let f2 = KeyboardShortcut::new(Modifiers::NONE, Key::F2);
        let clash = registry
            .register(
                Scope::Tree,
                f2,
                CommandId::new("plugin.rename"),
                Source::Plugin("tidy".into()),
            )
            .unwrap_err();
        assert_eq!(clash.existing, tree::RENAME);
        // The same key in another context is not a clash.
        assert!(
            registry
                .register(
                    Scope::Editor,
                    f2,
                    CommandId::new("plugin.rename"),
                    Source::Plugin("tidy".into()),
                )
                .is_ok()
        );
    }

    #[test]
    fn registered_shortcuts_can_be_listed_for_menus() {
        let registry = Registry::with_tree_shortcuts(false);
        let copy = registry.shortcut_of(Scope::Tree, &tree::COPY).unwrap();
        assert_eq!(copy.logical_key, Key::C);
        assert_eq!(registry.shortcut_of(Scope::Editor, &tree::COPY), None);
        assert!(registry.bindings().len() >= 9);
    }
}
