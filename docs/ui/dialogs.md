# Dialogs

Code: `src/dialog.rs`. Design: boards "Dialogs" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

- `Confirm` is a question with its buttons. `show` draws details below the question, and `show_form` fields to fill in. `danger()` when something is lost, `caution()` when Enter should not confirm too soon, `alternative` for a third button.
- `Surface` is a dialog with a layout of its own. `footer` draws the bottom row of one that is `flush()`.
- `Form::first`, `line` and `text` give a field the focus when the dialog opens.

Both cover the window, close with Escape and give the keyboard back to what had it before.

The buttons are at the bottom right, in the order of the system: Cancel before the action on macOS and Linux, after it on Windows. `Confirm` does this; in a `Surface` take the order from `from_right`. Only options, such as a checkbox, may be at the left of that row.
