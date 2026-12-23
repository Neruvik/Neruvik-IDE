//! Multiple carets and selections in the editor, with the PhpStorm gestures.
//!
//! The editor's text edit (a copy of egui's, see `crate::text_edit`) keeps a single
//! cursor, so this module owns all carets while more than one exists. The editor hands it the frame's input events before the
//! text edit sees them; editing and movement keys are applied to every caret and
//! removed, everything else goes back to the queue.

use crate::text_edit::LineBreak;
use crate::undo::{Snapshot, Undo};
use egui::text::{CCursor, CCursorRange};
use egui::{Event, Galley, Key, Modifiers, PointerButton, Response, Ui, Vec2};
use std::cell::Cell;
use std::hash::{Hash, Hasher};
use std::ops::Range;

/// A caret with an optional selection, as character offsets into the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caret {
    pub anchor: usize,
    pub head: usize,
    /// Column kept while moving up and down through shorter lines.
    pub goal: Option<usize>,
}

impl Caret {
    pub fn at(index: usize) -> Self {
        Self::range(index, index)
    }

    pub fn range(anchor: usize, head: usize) -> Self {
        Self {
            anchor,
            head,
            goal: None,
        }
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

/// Line starts of a text, in characters.
pub struct Lines {
    starts: Vec<usize>,
    len: usize,
}

impl Lines {
    pub fn new(text: &str) -> Self {
        let mut starts = vec![0];
        let mut len = 0;
        for character in text.chars() {
            len += 1;
            if character == '\n' {
                starts.push(len);
            }
        }
        Self { starts, len }
    }

    pub fn count(&self) -> usize {
        self.starts.len()
    }

    pub fn line(&self, index: usize) -> usize {
        self.starts.partition_point(|start| *start <= index) - 1
    }

    pub fn start(&self, line: usize) -> usize {
        self.starts[line]
    }

    /// End of the line, before its line break.
    pub fn end(&self, line: usize) -> usize {
        self.starts.get(line + 1).map_or(self.len, |next| next - 1)
    }

    pub fn column(&self, index: usize) -> usize {
        index - self.start(self.line(index))
    }

    /// Offset at a column, clamped to the end of the line.
    pub fn at(&self, line: usize, column: usize) -> usize {
        (self.start(line) + column).min(self.end(line))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    Up,
    Down,
    LineStart,
    LineEnd,
    DocStart,
    DocEnd,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Insert(String),
    Paste(String),
    Backspace,
    Delete,
    WordBackspace,
    WordDelete,
    LineBackspace,
    Enter,
    Tab,
    Move(Motion, bool),
    Copy,
    Cut,
    /// Select the word at the caret or add the next occurrence of the selection.
    NextOccurrence,
    /// Remove the most recently added occurrence.
    UnselectOccurrence,
    AllOccurrences,
    /// A caret at the end of every selected line.
    LineEnds,
    CloneAbove,
    CloneBelow,
    ToggleColumn,
}

impl Command {
    /// Commands bound to modifier shortcuts, whose key may also send a character.
    fn is_shortcut(&self) -> bool {
        matches!(
            self,
            Self::NextOccurrence
                | Self::UnselectOccurrence
                | Self::AllOccurrences
                | Self::LineEnds
                | Self::CloneAbove
                | Self::CloneBelow
                | Self::ToggleColumn
        )
    }
}

/// What the editor does with one input event.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Run(Command),
    /// Return to a single caret and let the text edit handle the event (select all).
    Collapse,
    /// Undo or redo from the document's own history.
    History,
    /// Leave the event to the text edit.
    Pass,
    /// Swallow the event: it would only reach the primary caret.
    Drop,
}

/// The caret state an input event is read in.
#[derive(Clone, Copy, Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about the caret state, read together by one function"
)]
pub struct Mode {
    /// More than one caret: editing keys apply at all of them.
    pub multi: bool,
    /// Column selection mode.
    pub column: bool,
    /// The clone modifier was pressed twice and is held.
    pub clone: bool,
    /// Copy and cut are the carets' to run: several carets, or a selection while code is
    /// folded, which the text edit would copy without the hidden text.
    pub clipboard: bool,
}

/// Map an input event to a caret command, following the PhpStorm keymaps.
pub fn action(event: &Event, mac: bool, mode: Mode) -> Action {
    let Mode {
        multi,
        column,
        clone,
        clipboard,
    } = mode;
    let Event::Key {
        key,
        physical_key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return match event {
            Event::Text(text) if multi => Action::Run(Command::Insert(text.clone())),
            Event::Paste(text) if multi => Action::Run(Command::Paste(text.clone())),
            Event::Copy if clipboard => Action::Run(Command::Copy),
            Event::Cut if clipboard => Action::Run(Command::Cut),
            Event::Ime(egui::ImeEvent::Commit(text)) if multi => {
                Action::Run(Command::Insert(text.clone()))
            }
            Event::Ime(_) if multi => Action::Drop,
            _ => Action::Pass,
        };
    };
    let key = *key;
    // Option and Shift change the logical key on macOS, so letters use the physical key.
    let letter = physical_key.unwrap_or(key);
    let m = *modifiers;
    if let Some(command) = shortcut(letter, key, m, mac) {
        return Action::Run(command);
    }
    let clone_modifier = if mac {
        m.alt && !m.ctrl && !m.mac_cmd
    } else {
        m.ctrl && !m.alt
    };
    if clone && clone_modifier && !m.shift {
        match key {
            Key::ArrowUp => return Action::Run(Command::CloneAbove),
            Key::ArrowDown => return Action::Run(Command::CloneBelow),
            _ => {}
        }
    }
    let arrow = matches!(
        key,
        Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown
    );
    if column && arrow && m.shift && !m.alt && !m.ctrl && !m.mac_cmd {
        return Action::Run(Command::Move(arrow_motion(key), true));
    }
    if matches!(key, Key::Z | Key::Y) && m.command && !m.alt {
        return Action::History;
    }
    if !multi {
        return Action::Pass;
    }
    let word = if mac { m.alt } else { m.ctrl };
    let line = mac && m.mac_cmd;
    match key {
        // AltGr is Ctrl+Alt on Windows: AltGr+Z and AltGr+A type ż and ą.
        Key::Z | Key::Y if m.command && !m.alt => Action::History,
        Key::A if m.command && !m.alt => Action::Collapse,
        Key::Backspace if line => Action::Run(Command::LineBackspace),
        Key::Backspace if word => Action::Run(Command::WordBackspace),
        Key::Backspace => Action::Run(Command::Backspace),
        Key::Delete if word => Action::Run(Command::WordDelete),
        Key::Delete => Action::Run(Command::Delete),
        Key::Enter if !m.command => Action::Run(Command::Enter),
        Key::Tab if m.is_none() => Action::Run(Command::Tab),
        Key::Tab => Action::Drop,
        Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown => {
            let motion = match (key, line, word) {
                (Key::ArrowLeft, true, _) => Motion::LineStart,
                (Key::ArrowRight, true, _) => Motion::LineEnd,
                (Key::ArrowUp, true, _) => Motion::DocStart,
                (Key::ArrowDown, true, _) => Motion::DocEnd,
                (Key::ArrowLeft, _, true) => Motion::WordLeft,
                (Key::ArrowRight, _, true) => Motion::WordRight,
                _ => arrow_motion(key),
            };
            Action::Run(Command::Move(motion, m.shift))
        }
        Key::Home | Key::End => {
            let document = m.command || m.ctrl;
            let motion = match (key, document) {
                (Key::Home, true) => Motion::DocStart,
                (Key::Home, false) => Motion::LineStart,
                (_, true) => Motion::DocEnd,
                _ => Motion::LineEnd,
            };
            Action::Run(Command::Move(motion, m.shift))
        }
        // Emacs keys of macOS text fields.
        Key::A | Key::E | Key::B | Key::F | Key::N | Key::P | Key::H
            if mac && m.ctrl && !m.mac_cmd =>
        {
            Action::Run(match key {
                Key::A => Command::Move(Motion::LineStart, false),
                Key::E => Command::Move(Motion::LineEnd, false),
                Key::B => Command::Move(Motion::Left, false),
                Key::F => Command::Move(Motion::Right, false),
                Key::N => Command::Move(Motion::Down, false),
                Key::P => Command::Move(Motion::Up, false),
                _ => Command::Backspace,
            })
        }
        Key::K | Key::U | Key::W | Key::H if m.ctrl => Action::Drop,
        _ => Action::Pass,
    }
}

/// The key of a key press that a caret shortcut takes, so that the app's own shortcuts
/// and line edits leave it to the editor. `clone` is whether the clone modifier is armed.
pub fn claimed_key(event: &Event, mac: bool, clone: bool) -> Option<Key> {
    let Event::Key {
        key,
        physical_key,
        pressed: true,
        modifiers,
        ..
    } = event
    else {
        return None;
    };
    let letter = physical_key.unwrap_or(*key);
    let cloned = matches!(
        action(
            event,
            mac,
            Mode {
                clone,
                ..Mode::default()
            }
        ),
        Action::Run(Command::CloneAbove | Command::CloneBelow)
    );
    (shortcut(letter, *key, *modifiers, mac).is_some() || cloned).then_some(*key)
}

fn shortcut(letter: Key, key: Key, m: Modifiers, mac: bool) -> Option<Command> {
    if mac {
        // ⌃G, ⌃⇧G, ⌃⌘G, ⌥⇧G and ⌘⇧8 from the macOS keymap.
        let command = match letter {
            Key::G if m.ctrl && !m.alt && m.mac_cmd && !m.shift => Command::AllOccurrences,
            Key::G if m.ctrl && !m.alt && !m.mac_cmd => {
                if m.shift {
                    Command::UnselectOccurrence
                } else {
                    Command::NextOccurrence
                }
            }
            Key::G if m.alt && m.shift && !m.ctrl && !m.mac_cmd => Command::LineEnds,
            Key::Num8 if m.mac_cmd && m.shift && !m.alt && !m.ctrl => Command::ToggleColumn,
            _ => return None,
        };
        return Some(command);
    }
    // Alt+J, Alt+Shift+J, Ctrl+Alt+Shift+J, Alt+Shift+G and Alt+Shift+Insert elsewhere.
    let command = match letter {
        Key::J if m.alt && m.ctrl && m.shift => Command::AllOccurrences,
        Key::J if m.alt && !m.ctrl => {
            if m.shift {
                Command::UnselectOccurrence
            } else {
                Command::NextOccurrence
            }
        }
        Key::G if m.alt && m.shift && !m.ctrl => Command::LineEnds,
        _ if key == Key::Insert && m.alt && m.shift && !m.ctrl => Command::ToggleColumn,
        _ => return None,
    };
    Some(command)
}

fn arrow_motion(key: Key) -> Motion {
    match key {
        Key::ArrowLeft => Motion::Left,
        Key::ArrowRight => Motion::Right,
        Key::ArrowUp => Motion::Up,
        _ => Motion::Down,
    }
}

/// Detects a double press of the clone modifier that is then held
/// (⌥ on macOS, Ctrl elsewhere), as in PhpStorm.
#[derive(Default, Clone, Copy)]
pub struct DoubleTap {
    last: Option<f64>,
    down: bool,
    pub armed: bool,
}

impl DoubleTap {
    /// `held`: the modifier is down; `alone`: no other modifier is;
    /// `other`: the frame has key, text or pointer button events.
    pub fn update(&mut self, held: bool, alone: bool, other: bool, now: f64) {
        if !held {
            self.armed = false;
        }
        if (other || !alone) && !self.armed {
            self.last = None;
        }
        if held && !self.down && alone && !other {
            if self.last.is_some_and(|last| now - last < 0.4) {
                self.armed = true;
                self.last = None;
            } else {
                self.last = Some(now);
            }
        }
        self.down = held;
    }
}

/// A rectangle of lines and columns for column selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Block {
    anchor: (usize, usize),
    head: (usize, usize),
}

enum Gesture {
    Rect,
    Range(usize),
}

/// Result of feeding the frame's events to the carets.
#[derive(Default)]
pub struct Outcome {
    /// Events left for the text edit, in their original order.
    pub rest: Vec<Event>,
    /// Events for the next frame, in their original order: the carets' own commands
    /// that came after input left for the text edit, or after the carets changed the
    /// text while some of it is folded; while something is folded, also a second event
    /// that changes the text edit's text or selection. Everything after them waits too.
    pub later: Vec<Event>,
    pub changed: bool,
    /// The carets changed and the text edit has to show the new primary caret.
    pub moved: bool,
    pub copy: Option<String>,
    /// Scroll to the primary caret.
    pub reveal: bool,
}

/// The state of the carets' keys. It is the keyboard's rather than a view's, and goes with it
/// from one view to another.
#[derive(Clone, Copy, Default)]
pub struct Keys {
    column: bool,
    tap: DoubleTap,
}

#[derive(Default)]
pub struct Carets {
    /// In the order they were added; the last one is the primary caret.
    list: Vec<Caret>,
    /// Column selection mode: Shift+arrows and dragging select a rectangle.
    pub column: bool,
    block: Option<Block>,
    /// Occurrences started from a bare caret match whole words only.
    whole_words: bool,
    gesture: Option<(Gesture, Vec<Caret>)>,
    /// The editor the carets belong to.
    pub owner: Option<egui::Id>,
    pub tap: DoubleTap,
    /// Hash of the text the carets were last placed in, while there are several.
    seen: Option<u64>,
    /// While some of the text is folded away: the real lines that are on display. The
    /// text edit holds less than the carets do, and they stay on these lines.
    pub visible: Option<Vec<usize>>,
    /// Events held back from the last frame, to handle first in the next one.
    pub later: Vec<Event>,
    /// The exact edits of the last batch, in order and in the text before it, when one
    /// command made them all; `None` when the batch changed the text otherwise.
    pub edits: Option<Vec<crate::folding::Edit>>,
}

impl Carets {
    pub fn is_multi(&self) -> bool {
        self.list.len() > 1
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn list(&self) -> &[Caret] {
        &self.list
    }

    pub fn primary(&self) -> Option<Caret> {
        self.list.last().copied()
    }

    pub fn dragging(&self) -> bool {
        self.gesture.is_some()
    }

    pub fn keys(&self) -> Keys {
        Keys {
            column: self.column,
            tap: self.tap,
        }
    }

    pub fn take_keys(&mut self, keys: Keys) {
        self.column = keys.column;
        self.tap = keys.tap;
    }

    /// Forget all carets, for example after switching files.
    pub fn reset(&mut self) {
        self.list.clear();
        self.block = None;
        self.gesture = None;
        self.whole_words = false;
    }

    /// Keep only the primary caret.
    pub fn collapse(&mut self) {
        if let Some(primary) = self.primary() {
            self.list = vec![primary];
        }
        self.block = None;
        self.gesture = None;
    }

    /// Keep only the primary caret when the text changed outside the carets, e.g. by
    /// formatting, a line edit or the agent: the other places no longer mean anything.
    pub fn forget_if_edited(&mut self, text: &str) {
        if self.is_multi() && self.seen != Some(text_hash(text)) {
            self.collapse();
        }
    }

    /// Note the text the carets are in at the end of a frame.
    pub fn saw(&mut self, text: &str) {
        self.seen = self.is_multi().then(|| text_hash(text));
    }

    /// Follow the text edit's own cursor while there is a single caret.
    pub fn sync(&mut self, anchor: usize, head: usize) {
        if let [only] = self.list.as_slice()
            && only.anchor == anchor
            && only.head == head
        {
            return;
        }
        self.list = vec![Caret::range(anchor, head)];
        self.block = None;
        self.whole_words = false;
    }

    pub fn handle(
        &mut self,
        text: &mut String,
        events: Vec<Event>,
        mac: bool,
        indent: usize,
        undo: &mut Undo,
    ) -> Outcome {
        let mut outcome = Outcome::default();
        // egui-winit sends the character of a key right after the key itself, unless
        // Ctrl or Cmd is held: Alt+J also brings "j", and ⌥⇧G on macOS "˝".
        // A shortcut owns that character, so it is neither typed nor passed on.
        let mut swallow = false;
        // Input left for the text edit runs after this loop, and the lines on display
        // are the ones before the carets' edits: a command of the carets after either
        // waits for the next frame, so that everything happens in the order it came.
        let mut behind = false;
        // The text edit got an event that may change its text or move its selection.
        let mut touched = false;
        self.edits = Some(Vec::new());
        for event in events {
            if !outcome.later.is_empty() {
                outcome.later.push(event);
                continue;
            }
            if std::mem::take(&mut swallow) && matches!(event, Event::Text(_)) {
                continue;
            }
            let mode = Mode {
                multi: self.is_multi(),
                column: self.column,
                clone: self.tap.armed,
                clipboard: self.is_multi()
                    || (self.visible.is_some() && self.list.iter().any(|c| !c.is_empty())),
            };
            let action = action(&event, mac, mode);
            if (behind || (outcome.changed && self.visible.is_some()))
                && !matches!(action, Action::Pass | Action::Drop)
            {
                outcome.later.push(event);
                continue;
            }
            match action {
                Action::Pass => {
                    // While something is folded an edit of the text edit has to come
                    // first in its frame, before any key, click or drag that could move
                    // the selection: it is read against the selection the frame began
                    // with, which tells a replaced selection from a deletion and typing.
                    let edits = edits_the_text(&event);
                    // A copy too: the carets take it once they have the new selection,
                    // with the hidden text, which the text edit's copy leaves out.
                    let waits = edits || matches!(event, Event::Copy);
                    if waits && touched && self.visible.is_some() {
                        outcome.later.push(event);
                        continue;
                    }
                    touched |= edits || moves_the_selection(&event);
                    behind |= changes_the_text_edit(&event);
                    outcome.rest.push(event);
                }
                Action::Drop => {}
                Action::Collapse => {
                    self.collapse();
                    outcome.moved = true;
                    outcome.rest.push(event);
                }
                Action::History => {
                    let redo = matches!(
                        event,
                        Event::Key { key: Key::Y, .. }
                            | Event::Key {
                                key: Key::Z,
                                modifiers: Modifiers { shift: true, .. },
                                ..
                            }
                    );
                    self.step_history(text, redo, undo, &mut outcome);
                }
                Action::Run(command) => {
                    swallow = command.is_shortcut();
                    self.apply(text, command, indent, &mut outcome);
                }
            }
        }
        outcome
    }

    pub fn apply(&mut self, text: &mut String, command: Command, indent: usize, out: &mut Outcome) {
        if self.list.is_empty() {
            return;
        }
        out.moved = true;
        self.run(text, command, indent, out);
    }

    fn run(&mut self, text: &mut String, command: Command, indent: usize, out: &mut Outcome) {
        match command {
            Command::Insert(insert) => {
                out.changed |= self.edit(text, |_, _, c, _| (c.start(), c.end(), insert.clone()));
            }
            Command::Paste(pasted) => {
                let pasted = pasted.replace("\r\n", "\n");
                let parts: Vec<&str> = pasted
                    .strip_suffix('\n')
                    .unwrap_or(&pasted)
                    .split('\n')
                    .collect();
                let spread = parts.len() == self.list.len() && parts.len() > 1;
                out.changed |= self.edit(text, |rank, _, c, _| {
                    let insert = if spread { parts[rank] } else { pasted.as_str() };
                    (c.start(), c.end(), insert.to_owned())
                });
            }
            Command::Backspace => {
                out.changed |= self.edit(text, |_, _, c, _| {
                    if c.is_empty() {
                        (c.head.saturating_sub(1), c.head, String::new())
                    } else {
                        (c.start(), c.end(), String::new())
                    }
                });
            }
            Command::Delete => {
                out.changed |= self.edit(text, |_, chars, c, _| {
                    if c.is_empty() {
                        (c.head, (c.head + 1).min(chars.len()), String::new())
                    } else {
                        (c.start(), c.end(), String::new())
                    }
                });
            }
            Command::WordBackspace => {
                out.changed |= self.edit(text, |_, chars, c, _| {
                    if c.is_empty() {
                        (word_left(chars, c.head), c.head, String::new())
                    } else {
                        (c.start(), c.end(), String::new())
                    }
                });
            }
            Command::WordDelete => {
                out.changed |= self.edit(text, |_, chars, c, _| {
                    if c.is_empty() {
                        (c.head, word_right(chars, c.head), String::new())
                    } else {
                        (c.start(), c.end(), String::new())
                    }
                });
            }
            Command::LineBackspace => {
                out.changed |= self.edit(text, |_, _, c, lines| {
                    if c.is_empty() {
                        (lines.start(lines.line(c.head)), c.head, String::new())
                    } else {
                        (c.start(), c.end(), String::new())
                    }
                });
            }
            Command::Enter => {
                out.changed |= self.edit(text, |_, chars, c, lines| {
                    let start = c.start().min(chars.len());
                    let line_start = lines.start(lines.line(start));
                    let insert = crate::text_edit::indented_newline(
                        chars[line_start..start].iter().copied(),
                    );
                    (start, c.end(), insert)
                });
            }
            Command::Tab => {
                let tabs = crate::preferences::uses_tabs(text);
                out.changed |= self.edit(text, |_, _, c, lines| {
                    let column = lines.column(c.start());
                    let insert = if tabs {
                        "\t".to_owned()
                    } else {
                        let width = indent.max(1);
                        " ".repeat(width - column % width)
                    };
                    (c.start(), c.end(), insert)
                });
            }
            Command::Move(motion, select) => self.motion(text, motion, select),
            Command::Copy => out.copy = Some(self.copied(text)),
            Command::Cut => {
                out.copy = Some(self.copied(text));
                out.changed |= self.edit(text, |_, _, c, _| (c.start(), c.end(), String::new()));
            }
            Command::NextOccurrence => out.reveal = self.next_occurrence(text),
            Command::UnselectOccurrence => {
                if self.list.len() > 1 {
                    self.list.pop();
                    out.reveal = true;
                }
            }
            Command::AllOccurrences => self.all_occurrences(text),
            Command::LineEnds => self.line_ends(text),
            Command::CloneAbove => out.reveal = self.clone_caret(text, true),
            Command::CloneBelow => out.reveal = self.clone_caret(text, false),
            Command::ToggleColumn => {
                self.column = !self.column;
                self.block = None;
            }
        }
    }

    /// Replace a range for every caret; `f` gets the caret's rank in the document.
    fn edit(
        &mut self,
        text: &mut String,
        mut f: impl FnMut(usize, &[char], &Caret, &Lines) -> (usize, usize, String),
    ) -> bool {
        let chars: Vec<char> = text.chars().collect();
        let lines = Lines::new(text);
        let mut order: Vec<usize> = (0..self.list.len()).collect();
        order.sort_by_key(|index| (self.list[*index].start(), self.list[*index].end()));
        let mut edits = vec![(0, 0, String::new()); self.list.len()];
        for (rank, index) in order.iter().enumerate() {
            edits[*index] = f(rank, &chars, &self.list[*index], &lines);
        }
        if edits
            .iter()
            .all(|(start, end, insert)| start == end && insert.is_empty())
        {
            return false;
        }
        let mut output = String::with_capacity(text.len());
        let mut position = 0;
        let mut written = 0;
        let mut heads = vec![0; edits.len()];
        let mut made = Vec::with_capacity(edits.len());
        for index in order {
            let (start, end, insert) = &edits[index];
            let start = (*start).clamp(position, chars.len());
            let end = (*end).clamp(start, chars.len());
            if start < end || !insert.is_empty() {
                made.push(crate::folding::Edit {
                    start,
                    end,
                    text: insert.clone(),
                });
            }
            output.extend(&chars[position..start]);
            written += start - position;
            output.push_str(insert);
            written += insert.chars().count();
            heads[index] = written;
            position = end;
        }
        output.extend(&chars[position..]);
        *text = output;
        // One command's edits are exact; a second one in the batch would need its own.
        self.edits = match self.edits.take() {
            Some(earlier) if earlier.is_empty() => Some(made),
            _ => None,
        };
        for (caret, head) in self.list.iter_mut().zip(heads) {
            *caret = Caret::at(head);
        }
        self.block = None;
        self.normalize(written + chars.len() - position);
        true
    }

    /// Clamp, then merge overlapping carets; the merged caret keeps the later place in the order.
    fn normalize(&mut self, len: usize) {
        for caret in &mut self.list {
            caret.anchor = caret.anchor.min(len);
            caret.head = caret.head.min(len);
        }
        let mut sorted: Vec<(usize, Caret)> = self.list.iter().copied().enumerate().collect();
        sorted.sort_by_key(|(_, caret)| (caret.start(), caret.end()));
        let mut merged: Vec<(usize, Caret)> = Vec::with_capacity(sorted.len());
        for (order, caret) in sorted {
            if let Some((last_order, last)) = merged.last_mut()
                && (caret.start() < last.end() || caret.start() == last.start())
            {
                let (start, end) = (last.start(), caret.end().max(last.end()));
                let winner = if order > *last_order { caret } else { *last };
                *last = if winner.head >= winner.anchor {
                    Caret::range(start, end)
                } else {
                    Caret::range(end, start)
                };
                if start == end {
                    last.goal = winner.goal;
                }
                *last_order = order.max(*last_order);
                continue;
            }
            merged.push((order, caret));
        }
        merged.sort_by_key(|(order, _)| *order);
        self.list = merged.into_iter().map(|(_, caret)| caret).collect();
    }

    fn copied(&self, text: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        let mut carets = self.list.clone();
        carets.sort_by_key(Caret::start);
        carets
            .iter()
            .map(|caret| chars[caret.start()..caret.end()].iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn motion(&mut self, text: &str, motion: Motion, select: bool) {
        let lines = Lines::new(text);
        if self.column
            && select
            && matches!(
                motion,
                Motion::Left | Motion::Right | Motion::Up | Motion::Down
            )
        {
            self.extend_block(&lines, motion);
            return;
        }
        self.block = None;
        let visible = self.visible.as_deref();
        let chars: Vec<char> = text.chars().collect();
        for caret in &mut self.list {
            let collapse = !select && !caret.is_empty();
            let mut goal = None;
            let head = match motion {
                Motion::Left if collapse => caret.start(),
                Motion::Right if collapse => caret.end(),
                Motion::Left => caret.head.saturating_sub(1),
                Motion::Right => (caret.head + 1).min(chars.len()),
                Motion::WordLeft => word_left(&chars, caret.head),
                Motion::WordRight => word_right(&chars, caret.head),
                Motion::Up | Motion::Down => {
                    let line = lines.line(caret.head);
                    let column = caret.goal.unwrap_or_else(|| lines.column(caret.head));
                    goal = Some(column);
                    match step_line(visible, lines.count(), line, motion == Motion::Up) {
                        Some(next) => lines.at(next, column),
                        None => caret.head,
                    }
                }
                Motion::LineStart => lines.start(lines.line(caret.head)),
                Motion::LineEnd => lines.end(lines.line(caret.head)),
                Motion::DocStart => 0,
                Motion::DocEnd => chars.len(),
            };
            *caret = Caret {
                anchor: if select { caret.anchor } else { head },
                head,
                goal,
            };
        }
        self.normalize(chars.len());
    }

    fn extend_block(&mut self, lines: &Lines, motion: Motion) {
        let Some(primary) = self.primary() else {
            return;
        };
        let mut block = self.block.unwrap_or(Block {
            anchor: (lines.line(primary.anchor), lines.column(primary.anchor)),
            head: (lines.line(primary.head), lines.column(primary.head)),
        });
        match motion {
            Motion::Left => block.head.1 = block.head.1.saturating_sub(1),
            Motion::Right => {
                let (top, bottom) = order(block.anchor.0, block.head.0);
                let widest = (top..=bottom)
                    .map(|line| lines.end(line) - lines.start(line))
                    .max()
                    .unwrap_or(0);
                block.head.1 = (block.head.1 + 1).min(widest.max(block.anchor.1));
            }
            Motion::Up | Motion::Down => {
                let up = motion == Motion::Up;
                let next = step_line(self.visible.as_deref(), lines.count(), block.head.0, up);
                block.head.0 = next.unwrap_or(block.head.0);
            }
            _ => {}
        }
        self.block = Some(block);
        self.list = materialize(block, lines, self.visible.as_deref());
    }

    fn next_occurrence(&mut self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        let Some(primary) = self.primary() else {
            return false;
        };
        if primary.is_empty() {
            // Like PhpStorm: the first press selects the word at every bare caret.
            let mut found = false;
            for caret in &mut self.list {
                if let Some((start, end)) = word_at(&chars, caret.head).filter(|_| caret.is_empty())
                {
                    *caret = Caret::range(start, end);
                    found = true;
                }
            }
            if found && self.list.len() == 1 {
                self.whole_words = true;
            }
            self.normalize(chars.len());
            return found;
        }
        if self.list.len() == 1 && !self.whole_words_for(&chars, primary) {
            self.whole_words = false;
        }
        let needle = &chars[primary.start()..primary.end()];
        let taken = |start: usize| {
            self.list
                .iter()
                .any(|caret| caret.start() == start && caret.end() == start + needle.len())
        };
        let found = occurrences(&chars, needle, self.whole_words)
            .into_iter()
            .filter(|start| !taken(*start))
            .min_by_key(|start| (*start < primary.end(), *start));
        match found {
            Some(start) => {
                let forward = primary.head >= primary.anchor;
                let (anchor, head) = (start, start + needle.len());
                self.list.push(if forward {
                    Caret::range(anchor, head)
                } else {
                    Caret::range(head, anchor)
                });
                true
            }
            None => false,
        }
    }

    /// Whole-word matching stays on while the selection still is the word picked at the caret.
    fn whole_words_for(&self, chars: &[char], caret: Caret) -> bool {
        self.whole_words && word_at(chars, caret.start()) == Some((caret.start(), caret.end()))
    }

    fn all_occurrences(&mut self, text: &str) {
        let chars: Vec<char> = text.chars().collect();
        let Some(mut primary) = self.primary() else {
            return;
        };
        let mut whole = self.whole_words && self.list.len() > 1;
        if primary.is_empty() {
            let Some((start, end)) = word_at(&chars, primary.head) else {
                return;
            };
            primary = Caret::range(start, end);
            whole = true;
        }
        let needle = &chars[primary.start()..primary.end()];
        let mut carets: Vec<Caret> = occurrences(&chars, needle, whole)
            .into_iter()
            .filter(|start| *start != primary.start())
            .map(|start| Caret::range(start, start + needle.len()))
            .collect();
        carets.push(primary);
        self.list = carets;
        self.whole_words = whole;
        self.block = None;
        self.normalize(chars.len());
    }

    fn line_ends(&mut self, text: &str) {
        let lines = Lines::new(text);
        let mut carets = Vec::new();
        for caret in &self.list {
            if caret.is_empty() {
                carets.push(*caret);
                continue;
            }
            let top = lines.line(caret.start());
            let mut bottom = lines.line(caret.end());
            if bottom > top && lines.column(caret.end()) == 0 {
                bottom -= 1;
            }
            carets.extend((top..=bottom).map(|line| Caret::at(lines.end(line))));
        }
        self.list = carets;
        self.block = None;
        self.normalize(lines.len);
    }

    fn clone_caret(&mut self, text: &str, up: bool) -> bool {
        let lines = Lines::new(text);
        let source = if up {
            self.list.iter().min_by_key(|caret| caret.head)
        } else {
            self.list.iter().max_by_key(|caret| caret.head)
        };
        let Some(source) = source.copied() else {
            return false;
        };
        let line = lines.line(source.head);
        let column = source.goal.unwrap_or_else(|| lines.column(source.head));
        let target = match up {
            true if line > 0 => line - 1,
            false if line + 1 < lines.count() => line + 1,
            _ => return false,
        };
        let head = lines.at(target, column);
        self.list.push(Caret {
            anchor: head,
            head,
            goal: Some(column),
        });
        self.block = None;
        self.normalize(lines.len);
        true
    }

    /// Start a rectangle at a line and column; `add` keeps the existing carets.
    pub fn begin_rect(&mut self, text: &str, at: (usize, usize), add: bool) {
        let base = if add { self.list.clone() } else { Vec::new() };
        self.gesture = Some((Gesture::Rect, base));
        let lines = Lines::new(text);
        let at = (at.0.min(lines.count() - 1), at.1);
        self.block = Some(Block {
            anchor: at,
            head: at,
        });
        self.drag_rect(text, at);
    }

    pub fn drag_rect(&mut self, text: &str, to: (usize, usize)) {
        let lines = Lines::new(text);
        let (Some((Gesture::Rect, base)), Some(block)) = (&self.gesture, &mut self.block) else {
            return;
        };
        block.head = (to.0.min(lines.count() - 1), to.1);
        let mut carets = base.clone();
        carets.extend(materialize(*block, &lines, self.visible.as_deref()));
        self.list = carets;
        self.normalize(lines.len);
    }

    /// Alt+Shift+click: remove the caret under the pointer, or add one there.
    /// Returns whether a caret was added, which a drag then turns into a selection.
    /// The only caret stays: a click on it neither removes it nor adds a second one there.
    pub fn toggle_caret(&mut self, index: usize) -> bool {
        let hit = self.list.iter().position(|caret| {
            caret.head == index
                || (!caret.is_empty() && caret.start() <= index && index <= caret.end())
        });
        if let Some(hit) = hit {
            if self.list.len() > 1 {
                self.list.remove(hit);
            }
            self.gesture = None;
            return false;
        }
        self.gesture = Some((Gesture::Range(index), self.list.clone()));
        self.list.push(Caret::at(index));
        self.block = None;
        true
    }

    pub fn drag_range(&mut self, text: &str, index: usize) {
        let Some((Gesture::Range(anchor), base)) = &self.gesture else {
            return;
        };
        let mut carets = base.clone();
        carets.push(Caret::range(*anchor, index));
        self.list = carets;
        self.normalize(text.chars().count());
    }

    /// Alt+Shift+double-click: add the word under the pointer as a selection.
    pub fn add_word(&mut self, text: &str, index: usize) {
        let chars: Vec<char> = text.chars().collect();
        if let Some((start, end)) = word_at(&chars, index) {
            self.list.push(Caret::range(start, end));
            self.normalize(chars.len());
        }
    }

    pub fn end_gesture(&mut self) {
        self.gesture = None;
    }

    /// Goes one step back or forward in the document's history, bringing back the text
    /// and all its carets.
    fn step_history(&mut self, text: &mut String, redo: bool, undo: &mut Undo, out: &mut Outcome) {
        let carets = if self.list.is_empty() {
            vec![Caret::at(0)]
        } else {
            self.list.clone()
        };
        let current = Snapshot::new(text, &carets);
        let step = if redo {
            undo.redo(&current)
        } else {
            undo.undo(&current)
        };
        let Some(step) = step else {
            return;
        };
        let (list, restored) = step.into_parts();
        *text = restored;
        self.edits = None;
        self.list = list;
        self.block = None;
        self.gesture = None;
        self.whole_words = false;
        self.normalize(text.chars().count());
        out.changed = true;
        out.moved = true;
        out.reveal = true;
    }
}

fn text_hash(text: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn ccursor_range(caret: Caret) -> CCursorRange {
    CCursorRange::two(CCursor::new(caret.anchor), CCursor::new(caret.head))
}

/// The mouse gestures, run by the text edit before its own selection handling.
pub struct Pointer<'a> {
    /// While something is folded, the galley shows the display text: its projection and
    /// the real text the carets are in.
    pub fold: Option<(&'a crate::folding::Projection, &'a str)>,
    pub carets: &'a mut Carets,
    pub mac: bool,
    pub row_height: f32,
    pub char_width: f32,
    /// The file is PHP, where Enter also writes and continues doc blocks.
    pub php: bool,
    /// The state before Enter wrote a whole doc block, to undo it in one step.
    pub expanded: Cell<Option<Snapshot>>,
}

impl Pointer<'_> {
    /// The caret as the text edit shows it: in the display text while something is folded.
    fn shown(&self, caret: Caret) -> CCursorRange {
        match self.fold {
            Some((projection, _)) => CCursorRange::two(
                CCursor::new(projection.to_display(caret.anchor)),
                CCursor::new(projection.to_display(caret.head)),
            ),
            None => ccursor_range(caret),
        }
    }
}

/// The characters of the line that come before the galley row at `y`: nonzero where a
/// wrapped line continues.
fn row_start_column(galley: &Galley, y: f32) -> usize {
    let row = galley
        .layout_from_cursor(galley.cursor_from_pos(Vec2::new(0.0, y)))
        .row;
    galley.rows[..row.min(galley.rows.len())]
        .iter()
        .rev()
        .take_while(|earlier| !earlier.ends_with_newline)
        .map(|earlier| earlier.glyphs.len())
        .sum()
}

impl crate::text_edit::Extension for Pointer<'_> {
    fn line_break(&self, text: &str, selection: Range<usize>) -> LineBreak {
        // While something is folded the widget holds the display text; the real one has
        // what is hidden. Earlier events in this frame can already have changed the display
        // text, and then the original projection only still serves the text before the caret.
        let before = &text[..crate::byte_at(text, selection.start)];
        let (source, at, whole) = match self.fold {
            Some((projection, real)) if projection.text().starts_with(before) => {
                let cursor = projection
                    .range_to_real(selection.start, selection.end)
                    .start;
                (real, cursor, projection.text() == text)
            }
            Some(_) => (text, selection.start, false),
            None => (text, selection.start, true),
        };
        if self.php {
            let block = (whole && selection.is_empty())
                .then(|| crate::phpdoc::block(source, at))
                .flatten();
            if block.is_some() {
                self.expanded
                    .set(Some(Snapshot::new(source, &[Caret::at(at)])));
            }
            if let Some(line_break) = block.or_else(|| crate::phpdoc::continuation(source, at)) {
                return line_break;
            }
        }
        let line_prefix = source[..crate::byte_at(source, at)]
            .rsplit('\n')
            .next()
            .unwrap_or_default();
        let text = crate::text_edit::indented_newline(line_prefix.chars());
        let caret = text.chars().count();
        LineBreak {
            text,
            caret,
            replaced: 0,
        }
    }

    fn pointer(
        &mut self,
        ui: &Ui,
        response: &Response,
        galley: &Galley,
        pos: Vec2,
    ) -> Option<CCursorRange> {
        let (m, primary, middle) = ui.input(|input| {
            (
                input.modifiers,
                input.pointer.primary_pressed(),
                input.pointer.button_pressed(PointerButton::Middle),
            )
        });
        let index = galley.cursor_from_pos(pos).index.0;
        // A wrapped line spans several rows of the galley, so the line comes from there.
        let row = neruvik_editor::gutter::LineRows::new(galley, self.row_height).line_at(pos.y);
        let (text, index, row) = match self.fold {
            Some((projection, real)) => {
                (real, projection.to_real(index), projection.real_line(row))
            }
            None => (galley.text(), index, row),
        };
        let cell = (
            row,
            row_start_column(galley, pos.y)
                + crate::chrome::whole((pos.x / self.char_width).round()),
        );
        let command = if self.mac { m.mac_cmd } else { m.ctrl };
        let add = m.alt && m.shift;
        let carets = &mut *self.carets;
        if response.double_clicked() && add {
            carets.add_word(text, index);
        } else if response.hovered() && (primary || middle) {
            if middle || (m.alt && !m.shift) || (carets.column && !m.shift) {
                // Alt+drag, the middle button and column mode select a rectangle.
                carets.begin_rect(text, cell, false);
            } else if add && command {
                carets.begin_rect(text, cell, true);
            } else if add {
                carets.toggle_caret(index);
            } else {
                carets.end_gesture();
                return None;
            }
        } else if carets.dragging() && ui.ctx().is_being_dragged(response.id) {
            carets.drag_rect(text, cell);
            carets.drag_range(text, index);
        } else {
            return None;
        }
        carets.primary().map(|caret| self.shown(caret))
    }

    fn cursors(&self) -> Vec<CCursorRange> {
        let list = self.carets.list();
        list[..list.len().saturating_sub(1)]
            .iter()
            .map(|caret| self.shown(*caret))
            .collect()
    }
}

/// Whether the text edit changes its text or selection on this event: typing, the
/// clipboard, a click, and the keys that edit or move.
fn changes_the_text_edit(event: &Event) -> bool {
    edits_the_text(event)
        || matches!(
            event,
            Event::Copy | Event::PointerButton { pressed: true, .. }
        )
        || matches!(event, Event::Key { key, pressed: true, .. } if moving_key(*key))
}

/// Whether the text edit may change its text on this event: typing, pasting, cutting,
/// the editing keys, and Ctrl or Cmd shortcuts, such as Ctrl+H, K, U and W, which delete
/// on macOS too (not `AltGr`, which is Ctrl and Alt and only types a character).
fn edits_the_text(event: &Event) -> bool {
    match event {
        Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } => {
            ((modifiers.command || modifiers.ctrl) && !modifiers.alt)
                || matches!(key, Key::Backspace | Key::Delete | Key::Enter | Key::Tab)
        }
        Event::Text(_) | Event::Paste(_) | Event::Cut | Event::Ime(_) => true,
        _ => false,
    }
}

/// Whether the text edit's selection may move on this event without its text changing:
/// the moving keys, and the pointer, which selects while it drags.
fn moves_the_selection(event: &Event) -> bool {
    match event {
        Event::Key {
            key, pressed: true, ..
        } => moving_key(*key),
        Event::PointerMoved(_) | Event::PointerButton { .. } => true,
        _ => false,
    }
}

fn moving_key(key: Key) -> bool {
    matches!(
        key,
        Key::ArrowDown
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::ArrowUp
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
    )
}

/// The line above or below `line` that is on display, if there is one.
fn step_line(visible: Option<&[usize]>, count: usize, line: usize, up: bool) -> Option<usize> {
    let next = match (visible, up) {
        (None, true) => line.checked_sub(1),
        (None, false) => (line + 1 < count).then_some(line + 1),
        (Some(visible), true) => {
            // The row `line` is on starts at the last line on display up to it: a hidden
            // line, such as a fold's closer, is on its header's row. Up goes to the row
            // before that one.
            let row = visible.partition_point(|shown| *shown <= line);
            row.checked_sub(2).map(|at| visible[at])
        }
        (Some(visible), false) => {
            let at = visible.partition_point(|shown| *shown <= line);
            visible.get(at).copied()
        }
    };
    next.filter(|next| *next < count)
}

fn order(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

/// One caret per line of the rectangle; the head line's caret is the primary one.
fn materialize(block: Block, lines: &Lines, visible: Option<&[usize]>) -> Vec<Caret> {
    let line_range: Vec<usize> = if block.head.0 >= block.anchor.0 {
        (block.anchor.0..=block.head.0).collect()
    } else {
        (block.head.0..=block.anchor.0).rev().collect()
    };
    line_range
        .into_iter()
        .filter(|line| visible.is_none_or(|visible| visible.binary_search(line).is_ok()))
        .map(|line| Caret::range(lines.at(line, block.anchor.1), lines.at(line, block.head.1)))
        .collect()
}

fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn word_left(chars: &[char], mut index: usize) -> usize {
    while index > 0 && !is_word(chars[index - 1]) {
        index -= 1;
    }
    while index > 0 && is_word(chars[index - 1]) {
        index -= 1;
    }
    index
}

fn word_right(chars: &[char], mut index: usize) -> usize {
    while index < chars.len() && !is_word(chars[index]) {
        index += 1;
    }
    while index < chars.len() && is_word(chars[index]) {
        index += 1;
    }
    index
}

fn word_at(chars: &[char], index: usize) -> Option<(usize, usize)> {
    let inside = chars.get(index).is_some_and(|c| is_word(*c))
        || (index > 0 && chars.get(index - 1).is_some_and(|c| is_word(*c)));
    if !inside {
        return None;
    }
    let mut start = index.min(chars.len());
    while start > 0 && is_word(chars[start - 1]) {
        start -= 1;
    }
    let mut end = index;
    while end < chars.len() && is_word(chars[end]) {
        end += 1;
    }
    Some((start, end))
}

fn occurrences(chars: &[char], needle: &[char], whole: bool) -> Vec<usize> {
    if needle.is_empty() || needle.len() > chars.len() {
        return Vec::new();
    }
    (0..=chars.len() - needle.len())
        .filter(|start| chars[*start..*start + needle.len()] == *needle)
        .filter(|start| {
            let end = start + needle.len();
            !whole
                || ((*start == 0 || !is_word(chars[start - 1]))
                    && (end == chars.len() || !is_word(chars[end])))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MULTI: Mode = Mode {
        multi: true,
        column: false,
        clone: false,
        clipboard: true,
    };

    fn carets(list: &[(usize, usize)]) -> Carets {
        Carets {
            list: list.iter().map(|(a, h)| Caret::range(*a, *h)).collect(),
            ..Default::default()
        }
    }

    fn run(carets: &mut Carets, text: &mut String, command: Command) -> Outcome {
        let mut outcome = Outcome::default();
        carets.apply(text, command, 4, &mut outcome);
        outcome
    }

    fn spans(carets: &Carets) -> Vec<(usize, usize)> {
        carets.list.iter().map(|c| (c.anchor, c.head)).collect()
    }

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// Review of #48: a table of lines on display from before an edit never yields a
    /// line past the end of the text.
    #[test]
    fn up_from_a_folds_closer_leaves_its_row() {
        // Line 2 is a header whose fold hides lines 3 to 5; the closer on line 5 shows on
        // the header's row, and line 6 is the next row.
        let visible = [0, 2, 6, 7];
        let up = |line| step_line(Some(&visible), 9, line, true);
        assert_eq!(
            up(5),
            Some(0),
            "the closer's row is the header's: up leaves it"
        );
        assert_eq!(up(2), Some(0), "from the header");
        assert_eq!(up(6), Some(2));
        assert_eq!(up(0), None, "the first row");
        assert_eq!(step_line(Some(&visible), 9, 5, false), Some(6));
    }

    #[test]
    fn step_line_stays_inside_the_text() {
        assert_eq!(step_line(Some(&[0, 4, 5, 6]), 5, 4, false), None);
        assert_eq!(step_line(Some(&[0, 4, 5, 6]), 7, 4, false), Some(5));
        assert_eq!(step_line(None, 5, 4, false), None);
    }

    #[test]
    fn carets_move_and_select_columns_over_the_lines_on_display_only() {
        // Lines 1 and 2 are folded away.
        let mut text = "aa\nbb\ncc\ndd\n".to_owned();
        let mut set = carets(&[(0, 0), (1, 1)]);
        set.visible = Some(vec![0, 3, 4]);
        run(&mut set, &mut text, Command::Move(Motion::Down, false));
        let heads: Vec<usize> = set.list().iter().map(|caret| caret.head).collect();
        assert_eq!(heads, [9, 10]);
        run(&mut set, &mut text, Command::Move(Motion::Up, false));
        let heads: Vec<usize> = set.list().iter().map(|caret| caret.head).collect();
        assert_eq!(heads, [0, 1]);
        // A rectangle from line 0 to line 3 leaves the hidden lines out.
        let mut rect = carets(&[(0, 0)]);
        rect.visible = Some(vec![0, 3, 4]);
        let lines = Lines::new(&text);
        let block = Block {
            anchor: (0, 0),
            head: (3, 1),
        };
        let made = materialize(block, &lines, rect.visible.as_deref());
        assert_eq!(made.len(), 2);
    }

    #[test]
    fn typing_and_deleting_reach_every_caret() {
        let mut text = "ab\ncd\nef".to_owned();
        let mut set = carets(&[(0, 0), (3, 3), (6, 6)]);
        run(&mut set, &mut text, Command::Insert("x".into()));
        assert_eq!(text, "xab\nxcd\nxef");
        assert_eq!(spans(&set), [(1, 1), (5, 5), (9, 9)]);
        run(&mut set, &mut text, Command::Backspace);
        run(&mut set, &mut text, Command::Delete);
        assert_eq!(text, "b\nd\nf");
        run(&mut set, &mut text, Command::Enter);
        assert_eq!(text, "\nb\n\nd\n\nf");
    }

    #[test]
    fn enter_copies_each_carets_own_indentation() {
        let mut text = "  a\n\tb\nc".to_owned();
        let mut set = carets(&[(3, 3), (6, 6), (8, 8)]);
        run(&mut set, &mut text, Command::Enter);
        assert_eq!(text, "  a\n  \n\tb\n\t\nc\n");
        assert_eq!(spans(&set), [(6, 6), (11, 11), (14, 14)]);
    }

    #[test]
    fn selections_are_replaced_and_overlapping_carets_merge() {
        let mut text = "foo bar foo".to_owned();
        let mut set = carets(&[(0, 3), (8, 11)]);
        run(&mut set, &mut text, Command::Insert("zażółć".into()));
        assert_eq!(text, "zażółć bar zażółć");
        let mut set = carets(&[(0, 0), (1, 1)]);
        let mut text = "ab".to_owned();
        run(&mut set, &mut text, Command::Backspace);
        run(&mut set, &mut text, Command::Backspace);
        assert_eq!(text, "b");
        assert_eq!(set.len(), 1);
    }

    #[test]
    fn copy_joins_selections_and_paste_spreads_lines() {
        let mut text = "one two three".to_owned();
        let mut set = carets(&[(8, 13), (0, 3)]);
        let copied = run(&mut set, &mut text, Command::Copy).copy;
        assert_eq!(copied.as_deref(), Some("one\nthree"));
        let mut set = carets(&[(0, 0), (4, 4)]);
        run(&mut set, &mut text, Command::Paste("A\nB\n".into()));
        assert_eq!(text, "Aone Btwo three");
        let mut set = carets(&[(0, 0), (5, 5)]);
        run(&mut set, &mut text, Command::Paste("x\ny\nz".into()));
        assert_eq!(text, "x\ny\nzAone x\ny\nzBtwo three");
        let mut text = "ab cd".to_owned();
        let mut set = carets(&[(0, 2), (3, 5)]);
        let out = run(&mut set, &mut text, Command::Cut);
        assert_eq!((text.as_str(), out.copy.as_deref()), (" ", Some("ab\ncd")));
    }

    #[test]
    fn movement_keeps_the_column_and_extends_selections() {
        let mut text = "abcdef\nab\nabcdef".to_owned();
        let mut set = carets(&[(5, 5)]);
        run(&mut set, &mut text, Command::Move(Motion::Down, false));
        assert_eq!(spans(&set), [(9, 9)]);
        run(&mut set, &mut text, Command::Move(Motion::Down, false));
        assert_eq!(spans(&set), [(15, 15)]);
        let mut set = carets(&[(0, 0), (7, 7)]);
        run(&mut set, &mut text, Command::Move(Motion::WordRight, true));
        assert_eq!(spans(&set), [(0, 6), (7, 9)]);
        run(&mut set, &mut text, Command::Move(Motion::Left, false));
        assert_eq!(spans(&set), [(0, 0), (7, 7)]);
        run(&mut set, &mut text, Command::Move(Motion::LineEnd, false));
        assert_eq!(spans(&set), [(6, 6), (9, 9)]);
        run(&mut set, &mut text, Command::WordBackspace);
        assert_eq!(text, "\n\nabcdef");
    }

    #[test]
    fn next_occurrence_selects_the_word_then_whole_word_matches() {
        let text = "item items item\nitem".to_owned();
        let mut set = carets(&[(2, 2)]);
        let mut text = text;
        run(&mut set, &mut text, Command::NextOccurrence);
        assert_eq!(spans(&set), [(0, 4)]);
        run(&mut set, &mut text, Command::NextOccurrence);
        run(&mut set, &mut text, Command::NextOccurrence);
        assert_eq!(spans(&set), [(0, 4), (11, 15), (16, 20)]);
        run(&mut set, &mut text, Command::NextOccurrence);
        assert_eq!(set.len(), 3, "no further whole-word match");
        run(&mut set, &mut text, Command::UnselectOccurrence);
        assert_eq!(spans(&set), [(0, 4), (11, 15)]);
        // A selection made by hand matches inside words too, wrapping around.
        let mut set = carets(&[(11, 15)]);
        run(&mut set, &mut text, Command::NextOccurrence);
        run(&mut set, &mut text, Command::NextOccurrence);
        assert_eq!(spans(&set), [(11, 15), (16, 20), (0, 4)]);
        let mut set = carets(&[(1, 1)]);
        run(&mut set, &mut text, Command::AllOccurrences);
        assert_eq!(set.len(), 3);
        assert_eq!(set.primary(), Some(Caret::range(0, 4)));
    }

    #[test]
    fn line_ends_and_cloned_carets() {
        let mut text = "abc\nde\nfghi\n".to_owned();
        let mut set = carets(&[(1, 7)]);
        run(&mut set, &mut text, Command::LineEnds);
        assert_eq!(spans(&set), [(3, 3), (6, 6)]);
        let mut set = carets(&[(3, 3)]);
        run(&mut set, &mut text, Command::CloneBelow);
        run(&mut set, &mut text, Command::CloneBelow);
        assert_eq!(spans(&set), [(3, 3), (6, 6), (10, 10)]);
        run(&mut set, &mut text, Command::CloneAbove);
        assert_eq!(set.len(), 3, "nothing above the first line");
    }

    #[test]
    fn column_mode_selects_a_rectangle() {
        let mut text = "abcd\nab\nabcd".to_owned();
        let mut set = carets(&[(1, 1)]);
        set.column = true;
        for motion in [Motion::Right, Motion::Right, Motion::Down, Motion::Down] {
            run(&mut set, &mut text, Command::Move(motion, true));
        }
        assert_eq!(spans(&set), [(1, 3), (6, 7), (9, 11)]);
        run(&mut set, &mut text, Command::Insert("-".into()));
        assert_eq!(text, "a-d\na-\na-d");
        let mut set = Carets::default();
        set.begin_rect(&text, (2, 1), false);
        set.drag_rect(&text, (0, 2));
        set.end_gesture();
        assert_eq!(spans(&set), [(8, 9), (5, 6), (1, 2)]);
    }

    #[test]
    fn mouse_adds_toggles_and_drags_carets() {
        let text = "one two".to_owned();
        let mut set = carets(&[(0, 0)]);
        assert!(set.toggle_caret(4));
        set.drag_range(&text, 7);
        set.end_gesture();
        assert_eq!(spans(&set), [(0, 0), (4, 7)]);
        assert!(!set.toggle_caret(5));
        assert_eq!(spans(&set), [(0, 0)]);
        set.add_word(&text, 5);
        assert_eq!(spans(&set), [(0, 0), (4, 7)]);
    }

    #[test]
    fn keys_follow_both_keymaps() {
        let alt = Modifiers::ALT;
        let shift_alt = Modifiers::ALT | Modifiers::SHIFT;
        let mac_ctrl = Modifiers::CTRL;
        let mac_cmd = Modifiers::MAC_CMD | Modifiers::COMMAND;
        let run = |event, mac| match action(&event, mac, Mode::default()) {
            Action::Run(command) => Some(command),
            _ => None,
        };
        assert_eq!(run(key(Key::J, alt), false), Some(Command::NextOccurrence));
        assert_eq!(
            run(key(Key::J, shift_alt), false),
            Some(Command::UnselectOccurrence)
        );
        assert_eq!(
            run(
                key(Key::J, shift_alt | Modifiers::CTRL | Modifiers::COMMAND),
                false
            ),
            Some(Command::AllOccurrences)
        );
        assert_eq!(run(key(Key::G, shift_alt), false), Some(Command::LineEnds));
        assert_eq!(
            run(key(Key::Insert, shift_alt), false),
            Some(Command::ToggleColumn)
        );
        assert_eq!(
            run(key(Key::G, mac_ctrl), true),
            Some(Command::NextOccurrence)
        );
        assert_eq!(
            run(key(Key::G, mac_ctrl | Modifiers::SHIFT), true),
            Some(Command::UnselectOccurrence)
        );
        assert_eq!(
            run(key(Key::G, mac_ctrl | mac_cmd), true),
            Some(Command::AllOccurrences)
        );
        assert_eq!(
            run(key(Key::Num8, mac_cmd | Modifiers::SHIFT), true),
            Some(Command::ToggleColumn)
        );
        // Option+Shift+G arrives as "˝" with the physical key G.
        let option_g = Event::Key {
            key: Key::Quote,
            physical_key: Some(Key::G),
            pressed: true,
            repeat: false,
            modifiers: shift_alt,
        };
        assert_eq!(run(option_g.clone(), true), Some(Command::LineEnds));
        let mut set = carets(&[(0, 0)]);
        let mut text = "a\nb".to_owned();
        let out = set.handle(
            &mut text,
            vec![option_g, Event::Text("˝".into())],
            true,
            4,
            &mut Undo::default(),
        );
        assert_eq!(out.rest, Vec::<Event>::new());
        assert_eq!(text, "a\nb");
        // Doubled Ctrl held with an arrow clones the caret; a single caret passes plain keys on.
        assert_eq!(
            action(
                &key(Key::ArrowDown, Modifiers::CTRL | Modifiers::COMMAND),
                false,
                Mode {
                    clone: true,
                    ..Mode::default()
                }
            ),
            Action::Run(Command::CloneBelow)
        );
        assert_eq!(
            action(
                &key(Key::Backspace, Modifiers::NONE),
                false,
                Mode::default()
            ),
            Action::Pass
        );
        assert_eq!(
            action(&key(Key::Z, Modifiers::COMMAND), false, Mode::default()),
            Action::History
        );
        assert_eq!(
            action(&key(Key::A, Modifiers::COMMAND), false, MULTI),
            Action::Collapse
        );
    }

    #[test]
    fn undo_and_redo_bring_back_the_text_with_all_its_carets() {
        let mut undo = Undo::default();
        let mut text = "ab\ncd".to_owned();
        let mut set = carets(&[(0, 0), (3, 3)]);
        undo.feed(0.0, &Snapshot::new(&text, set.list()));
        run(&mut set, &mut text, Command::Insert("x".into()));
        assert_eq!(text, "xab\nxcd");
        undo.feed(2.0, &Snapshot::new(&text, set.list()));
        undo.feed(4.0, &Snapshot::new(&text, set.list()));
        let step =
            |set: &mut Carets, text: &mut String, undo: &mut Undo, key_: Key, shift: bool| {
                let modifiers = Modifiers {
                    shift,
                    ..Modifiers::COMMAND
                };
                let out = set.handle(text, vec![key(key_, modifiers)], false, 4, undo);
                assert!(out.rest.is_empty(), "the text edit never sees the key");
                assert!(out.changed && out.moved);
            };
        step(&mut set, &mut text, &mut undo, Key::Z, false);
        assert_eq!(text, "ab\ncd");
        assert_eq!(spans(&set), [(0, 0), (3, 3)]);
        step(&mut set, &mut text, &mut undo, Key::Y, false);
        assert_eq!(text, "xab\nxcd");
        assert_eq!(spans(&set), [(1, 1), (5, 5)]);
        step(&mut set, &mut text, &mut undo, Key::Z, false);
        step(&mut set, &mut text, &mut undo, Key::Z, true);
        assert_eq!(text, "xab\nxcd", "Shift+Z redoes");
        // Nothing left to redo: the text and the carets stay.
        let out = set.handle(
            &mut text,
            vec![key(Key::Y, Modifiers::COMMAND)],
            false,
            4,
            &mut undo,
        );
        assert!(!out.changed && out.rest.is_empty());
        assert_eq!(text, "xab\nxcd");
    }

    #[test]
    fn altgr_letters_are_typed_at_every_caret() {
        let altgr = Modifiers::CTRL | Modifiers::COMMAND | Modifiers::ALT;
        for letter in [Key::Z, Key::A] {
            assert_eq!(action(&key(letter, altgr), false, MULTI), Action::Pass);
        }
        let mut set = carets(&[(0, 0), (2, 2)]);
        let mut text = "ab".to_owned();
        let events = vec![key(Key::Z, altgr), Event::Text("ż".into())];
        let out = set.handle(&mut text, events, false, 4, &mut Undo::default());
        assert_eq!(text, "żabż");
        assert_eq!(set.len(), 2);
        assert_eq!(out.rest.len(), 1, "the key itself goes on to the text edit");
    }

    /// The key and the character egui-winit sends for it (none while Ctrl or Cmd is held).
    fn typed(key: Key, physical: Key, modifiers: Modifiers, text: &str) -> Vec<Event> {
        let mut events = vec![Event::Key {
            key,
            physical_key: Some(physical),
            pressed: true,
            repeat: false,
            modifiers,
        }];
        let command = modifiers.ctrl || modifiers.command || modifiers.mac_cmd;
        if !text.is_empty() && !command {
            events.push(Event::Text(text.into()));
        }
        events
    }

    #[test]
    fn shortcuts_swallow_the_character_of_their_key() {
        let alt = Modifiers::ALT;
        let shift_alt = Modifiers::ALT | Modifiers::SHIFT;
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let mac_ctrl = Modifiers::CTRL;
        let mac_cmd = Modifiers::MAC_CMD | Modifiers::COMMAND;
        let source = "foo foo foo\nbar\n";
        // Each shortcut pressed three times on a selected word: the third press runs
        // with several carets, where the character would otherwise be typed.
        let cases = [
            (false, typed(Key::J, Key::J, alt, "j")),
            (false, typed(Key::J, Key::J, shift_alt, "J")),
            (false, typed(Key::J, Key::J, shift_alt | ctrl, "J")),
            (false, typed(Key::G, Key::G, shift_alt, "G")),
            (false, typed(Key::Insert, Key::Insert, shift_alt, "")),
            (true, typed(Key::G, Key::G, mac_ctrl, "g")),
            (
                true,
                typed(Key::G, Key::G, mac_ctrl | Modifiers::SHIFT, "G"),
            ),
            (true, typed(Key::G, Key::G, mac_ctrl | mac_cmd, "g")),
            (true, typed(Key::Quote, Key::G, shift_alt, "˝")),
            (
                true,
                typed(Key::Num8, Key::Num8, mac_cmd | Modifiers::SHIFT, "*"),
            ),
        ];
        for (mac, events) in cases {
            let mut set = carets(&[(0, 3), (4, 7)]);
            let mut text = source.to_owned();
            for _ in 0..3 {
                let out = set.handle(&mut text, events.clone(), mac, 4, &mut Undo::default());
                assert!(out.rest.is_empty(), "{events:?} leaked {:?}", out.rest);
            }
            assert_eq!(text, source, "{events:?} typed its character");
        }
        // Clone above and below with the doubled modifier, and column selection.
        let mut set = carets(&[(4, 4)]);
        set.tap.armed = true;
        let mut text = source.to_owned();
        let out = set.handle(
            &mut text,
            typed(Key::ArrowDown, Key::ArrowDown, ctrl, ""),
            false,
            4,
            &mut Undo::default(),
        );
        assert_eq!(out.rest, Vec::<Event>::new());
        assert_eq!((text.as_str(), set.len()), (source, 2));
        let out = set.handle(
            &mut text,
            typed(Key::ArrowUp, Key::ArrowUp, alt, ""),
            true,
            4,
            &mut Undo::default(),
        );
        assert_eq!(out.rest, Vec::<Event>::new());
        set.column = true;
        let shift = Modifiers::SHIFT;
        let out = set.handle(
            &mut text,
            typed(Key::ArrowRight, Key::ArrowRight, shift, ""),
            false,
            4,
            &mut Undo::default(),
        );
        assert_eq!(out.rest, Vec::<Event>::new());
        assert_eq!(text, source);
        // A character that follows another key in the same frame is still typed.
        let mut set = carets(&[(0, 0), (4, 4)]);
        let mut events = typed(Key::J, Key::J, shift_alt, "J");
        events.push(Event::Text("x".into()));
        let out = set.handle(&mut text, events, false, 4, &mut Undo::default());
        assert_eq!(set.len(), 1);
        assert_eq!(out.rest, [Event::Text("x".into())], "left to the text edit");
    }

    #[test]
    fn a_double_tap_arms_cloning_while_held() {
        let mut tap = DoubleTap::default();
        tap.update(true, true, false, 0.0);
        tap.update(false, true, false, 0.1);
        tap.update(true, true, false, 0.2);
        assert!(tap.armed);
        tap.update(true, true, true, 0.3);
        assert!(tap.armed, "arrows keep it armed");
        tap.update(false, true, false, 0.4);
        assert!(!tap.armed);
        tap.update(true, true, false, 1.0);
        tap.update(false, true, false, 1.1);
        tap.update(true, true, false, 1.8);
        assert!(!tap.armed, "too slow");
    }
}
