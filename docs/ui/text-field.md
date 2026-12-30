# Text and search field

Code: `src/text_field.rs`. Design: board "Fields and choices" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

- `TextField::new(&mut text)` is a field with one line, and `rows(3)` makes it one with several.
- `TextField::search(&mut text)` searches or filters: an icon in front and, once something is typed, the button "Clear". The hint is its name for a screen reader. Tab passes the button by, since the text can be deleted with the keyboard.
- `hint` shows in an empty field. Do not use it as the only label of a form. Join the label with `labelled_by`, or give the field a `name`.
- `width` is with the edges. Without it the field takes all there is, so set it when something comes after the field in the same row.
- It is 32 high, and 28 with `toolbar()`.
- `code()` for paths, patterns and code, `secret(true)` for passwords, `icon` for what the text is, `end` for room at the right.
- `invalid(true)` when the text is not accepted. Say why with `problem` below it: a color alone is not enough.

```rust
let name = ui.add(TextField::new(&mut form.name).width(280.0).invalid(taken));
if taken {
    problem(ui, &name, &t!("form.name.taken"));
}
```

`Form::line` and `Form::text` of a [dialog](dialogs.md) take a `TextField`. For numbers use a [number field](number-field.md). The text editor, the terminal and the message to the agent have fields of their own.
