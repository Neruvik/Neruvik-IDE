# Dialogs

Code: `src/dialog.rs`. Design: boards "Dialogs" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

- `Confirm` is a question with its buttons. `show` draws details below the question, and `show_form` fields to fill in. `danger()` when something is lost, `caution()` when Enter should not confirm too soon, `alternative` for a third button.
- `Surface` is a dialog with a layout of its own. `footer` draws the bottom row of one that is `flush()`.
- `.beside()` is for a question from something that waits in the background, such as the agent. The person can go on working: it does not cover the window, and takes no key and no focus.
- `heading` is the title at the top of a `Surface`, and `buttons` the bottom row of one with margins. Give a `Surface` the same title with `.name(…)`, for screen readers.
- `Form::first`, `line` and `text` give a field the focus when the dialog opens.

Except for `.beside()`, both cover the window, close with Escape and give the keyboard back to what had it before.

The buttons are at the bottom right, in the order of the system: Cancel before the action on macOS and Linux, after it on Windows. `Confirm` does this; in a `Surface` take the order from `from_right`. Only options, such as a checkbox, may be at the left of that row.

A list to pick one from, such as the environment of a request, has `ListRow`s and only Cancel at the bottom. Windows that stay open to show something, such as the output of hooks, are [tool windows](tool-windows.md).
