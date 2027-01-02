# Panels, toolbars and tooltips

Design: board "Panels, toolbars and tooltips" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`. The buttons that open the panels are described in [Bars of panels](bars.md).

## `PanelHeader`

Code: `src/panel_header.rs`. The top of every panel is 40 high, with the title at the left and icon buttons at the right.

- Use `sidebar_header` for a panel at the side and `panel_buttons` for the last two buttons: the menu of the panel, and the one that hides it. That one is always the last.
- `show` gives back the room between the title and the buttons, for a choice such as which agent answers.
- Below it come tabs, only where views replace each other, then a toolbar, then the content. The main action is at the bottom.
- Where the panel has only two views, they are its tabs in place of the title, as in the terminal (`src/ui/terminal_panel.rs`). Its button in the bar has the name already, and a second bar below the header would only hold a switch.
- What a panel does rarely is at the top of its menu, with `panel_buttons_with`. One action that people look for can stay in the header; in a narrow panel it is an icon.
- A result has at most two rows above it: its state in the header of the panel, beside the title, and one row with its pages and actions (`src/http/head.rs`). What is done rarely is in the menu. In a narrow panel the state gets a row of its own.
- `count` puts the number of things in the panel beside the title.

## `Toolbar`

Code: `src/toolbar.rs`. A row of actions that puts what does not fit into the menu "…" at its end, from the right. Nothing is cut, and nothing goes into a second row.

- Add the `Action`s in the order of their use: the last one leaves the bar first.
- `toggle` stays pressed, and has a tick in the menu.
- `rare` is only in the menu.
- Give an `icon` for the menu, and the `shortcut` for the tooltip and the menu.
- `show_at_end(ui, area)` draws it at the right of a bar that is laid out by hand.
- Actions that must not change their places, such as the steps of the debugger, are icons in the header of the panel in place of a `Toolbar`.

```rust
let blame = Action::new(Does::Blame, t!("editor.toolbar.blame"), hint).toggle(on);
let attach = Action::new(Does::Attach, t!("editor.toolbar.to_agent"), hint).rare();
let (picked, left) = Toolbar::new(t!("editor.toolbar.name"))
    .action(blame)
    .action(attach)
    .show_at_end(ui, bar);
```

## `EditorBanner`

Code: `src/editor_banner.rs`. A notice about the open file, across the top of the editor, until it is answered. `info` is something to know, `warning` something to decide. The action that keeps the person's work is the last. In a narrow pane the buttons go below the text. Elsewhere use a [message](messages.md).

## Tooltips

Code: `src/tooltip.rs`. The name first, then the shortcut as keys: never write a shortcut in the text. `IconButton::shortcut` and `Action::shortcut` do this, and `tooltip` is for any other control. Write a sentence only when it says more than the name, or why a control cannot be used.

A toolbar action can open a contextual form on a secondary click: `show_at_end_with` passes each action and its response to a callback, which returns an action when the form is submitted. The same callback is used for entries in the overflow menu.
