# Checkbox and switch

Code: `src/checkbox.rs`. Design: board "Fields and choices" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

- `Checkbox::new(&mut value, text)` is an option of a form, which counts when the form is confirmed. The text belongs to it: a click on it counts, and a long one goes on below.
- `Checkbox::without_text(&mut value, name)` is only the box, beside something that says what it is about. A screen reader says the name.
- `switch(ui, &mut value, name)` is a setting that takes effect at once. The row beside it shows the name.
- `box_at` is the box of a row that is laid out by hand, such as a file in the Git panel.

```rust
if ui.add(Checkbox::new(&mut untracked, t!("git.compare.untracked"))).changed() {
    self.compare();
}
```

Both are one stop of Tab, and Space or Enter changes them. Use `ui.add_enabled` to disable them. A checkbox is as high as a row of the layout it is in. Do not call `ui.checkbox`. In a menu an option is an entry with a tick: [Menus](menus.md).
