# Tabs

Code: `src/tabs.rs`, keyboard in `src/roving.rs`. Design: board "Tabs and segmented choices" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

Tabs switch what one place shows, and exactly one is selected. To choose a value or a way to show something, use a [segmented choice](segmented.md). The bars at the sides and at the bottom are buttons, because a second click hides their panel.

## `TabStrip` and `Tab`

- The name of a `TabStrip` says to a screen reader what the tabs belong to, such as "Git".
- `Tab::new(value, title)`, or just `(value, title)`.
- `count` for how many things the panel has; none is not shown. The name becomes "Changes, 12".
- `badge` for another short text, red when it is about a problem. Then give a `name` that says what it means, such as "Tests, 1/2 passed".
- `inset` where the strip goes to the edge of its panel.
- `icon` for something 16 wide before the title, and `wide_icon` for what needs more. A state that it shows belongs to the `name` too.
- `about` says what a tab stands for. Use it where tabs come, go or change places; without it a tab is known by its place.
- `hint` for a tooltip. A title over 170 is cut, and shown whole over the pointer.
- `room` for buttons at the right end, which go into `rest`. Draw them with `IconButton::show_at`.
- It is 36 high, has its own line below, and takes the whole width. `rest` is the room at its right, for buttons.
- Without room the tabs get closer together, and then scroll sideways. Keep titles short.

## Tabs that can be closed

- `closable` with the name of the button, such as "Close main.rs" (`tabs.close`). The button is beside the tab for a screen reader, and the Tab key passes over it. The middle button of the mouse and Delete close too. A square appears behind the button while the pointer is on it; a click beside the square selects the tab.
- `unsaved` shows a dot in place of the button until the pointer is there, and the name becomes "lib.rs, unsaved".
- `closed` of the `Shown` strip is the tab to close. Ask first if something would be lost: the focus goes to the next tab once the tab is gone.
- `movable` lets tabs be dragged. `show_with` gives the responses of the tabs, for what a drag does and for context menus.
- `in_front(false)` makes the line of the selected tab pale, for a pane of the editor that commands do not go to.

## `panel`

Draw what the tabs switch inside `tabs::panel` with the `selected` ID of the strip, so that a screen reader names it after its tab.

```rust
let tabs = [
    Tab::new(Page::Changes, t!("review.page.changes")),
    Tab::new(Page::Comments, t!("review.page.comments")).count(count),
];
let shown = TabStrip::new(t!("review.pages"), tabs).show(ui, &mut self.page);
tabs::panel(ui, shown.selected, |ui| self.page_ui(ui));
```

## Keyboard

The strip is one stop of Tab. Left, Right, Home and End move the focus, Enter and Space select, Delete closes a tab that can be closed. Do not add keys in a module.
