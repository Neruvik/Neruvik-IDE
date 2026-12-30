# Messages

Code: `src/message.rs`. Design: board "Cards, messages and lists" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

A message says in a panel, a dialog or a page what happened, what went wrong or what to know. It fills the width it gets.

- `Message::info(text)` is something to know, `success` says that something is done, `warning` that something needs attention, and `error` that something did not work.
- `.title(title)` says in a few words what it is about, and the text explains it then. Give a title whenever there is one: a text alone is for what a program or a server wrote.
- `.action(button)` is the one thing a person can do about it, a secondary `ActionButton`. It is at the right, or below the text in a narrow panel.
- `.code()` is for the output of a program, and `.highest(height)` makes a long one scroll.
- `show` draws it and says whether the action was pressed. `draw` gives back the button, for its tooltip. `show_with` puts more below the text: lines of code, or several actions where one is not enough.

```rust
let retry = ActionButton::secondary(t!("pty.retry"));
if Message::error(error).action(retry).show(ui) {
    self.shell.error = None;
}
```

A screen reader says an error at once, and a warning or a success when it is done with what it says. It does not say an `info` on its own, so do not use one for a result.

For a text that a field does not accept, use `text_field::problem`. For a question that has to be answered first, use a [dialog](dialogs.md). A notice about the open file is an [editor banner](panels.md). A state in a row or a toolbar is a [badge](badges.md) or a plain label.
