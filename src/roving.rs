//! The keyboard of controls that belong together, such as tabs: all of them are one stop of the
//! Tab key, and arrows, Home and End move the focus among them.

use egui::accesskit::Action;
use egui::{EventFilter, Id, Key, Modifiers, Response, Sense, Ui};

/// Which arrows move the focus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Arrows {
    /// Left and right. Up and down leave the group, as they do for other controls.
    Across,
    /// Up and down. Left and right leave the group.
    Down,
    /// Up and down do the same as left and right.
    Any,
}

/// The state of a group in this frame. It has to be made before its controls are.
pub(crate) struct Roving {
    /// The control that Tab goes to.
    stop: usize,
    /// The control that a key moved the focus to just now.
    pub(crate) moved: Option<usize>,
}

impl Roving {
    /// `controls` are the IDs in their order, and whether each can be used. Tab goes to `chosen`,
    /// or to the first that can be used.
    pub(crate) fn new(
        ui: &Ui,
        controls: &[(Id, bool)],
        chosen: Option<usize>,
        arrows: Arrows,
    ) -> Self {
        let usable = |index: &usize| controls.get(*index).is_some_and(|(_, usable)| *usable);
        // `egui` itself only passes this on to controls that take part in the order of Tab.
        let asked = controls.iter().find(|(id, usable)| {
            *usable && ui.input(|input| input.has_accesskit_action_request(*id, Action::Focus))
        });
        if let Some((id, _)) = asked {
            ui.memory_mut(|memory| memory.request_focus(*id));
            ui.ctx().request_repaint();
        }
        let focused = ui
            .memory(egui::Memory::focused)
            .and_then(|focus| controls.iter().position(|(id, _)| *id == focus));
        let Some(focused) = focused.filter(|_| ui.is_enabled()) else {
            let first = (0..controls.len()).find(usable).unwrap_or(0);
            let stop = chosen.filter(usable).unwrap_or(first);
            return Self { stop, moved: None };
        };
        let count = controls.len();
        let to = ui.input_mut(|input| {
            let mut pressed = |keys: [Key; 2]| {
                let keys = match arrows {
                    Arrows::Across => &keys[..1],
                    Arrows::Down => &keys[1..],
                    Arrows::Any => &keys[..],
                };
                keys.iter()
                    .any(|key| input.consume_key(Modifiers::NONE, *key))
            };
            if pressed([Key::ArrowRight, Key::ArrowDown]) {
                (1..count).map(|by| (focused + by) % count).find(usable)
            } else if pressed([Key::ArrowLeft, Key::ArrowUp]) {
                (1..count)
                    .map(|by| (focused + count - by) % count)
                    .find(usable)
            } else if input.consume_key(Modifiers::NONE, Key::Home) {
                (0..count).find(usable)
            } else if input.consume_key(Modifiers::NONE, Key::End) {
                (0..count).rev().find(usable)
            } else {
                None
            }
        });
        let stop = to.unwrap_or(focused);
        let id = controls[stop].0;
        let filter = EventFilter {
            horizontal_arrows: arrows != Arrows::Down,
            vertical_arrows: arrows != Arrows::Across,
            ..EventFilter::default()
        };
        ui.memory_mut(|memory| {
            if stop != focused {
                memory.request_focus(id);
            }
            memory.set_focus_lock_filter(id, filter);
        });
        if stop != focused {
            // The filter only counts from the next frame on.
            ui.ctx().request_repaint();
        }
        Self {
            stop,
            moved: to.filter(|to| *to != focused),
        }
    }

    /// How the control at `index` listens: only the stop takes part in the order of Tab.
    pub(crate) fn sense(&self, index: usize) -> Sense {
        if index == self.stop {
            Sense::click()
        } else {
            Sense::CLICK
        }
    }

    /// Lets assistive technology move the focus to a control that Tab passes over.
    pub(crate) fn describe(ui: &Ui, response: &Response) {
        if response.enabled() {
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.add_action(Action::Focus));
        }
    }
}
