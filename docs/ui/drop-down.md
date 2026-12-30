# Drop-down

Code: `src/drop_down.rs`. Design: board "Fields and choices" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

For one of several options. For two to four short ones, [segmented choices](segmented.md) show them all.

- `DropDown::new(name, options)`: the name says to a screen reader what is chosen. An option is `(value, text)`, or a `Choice` with a `hint` as a tooltip, `enabled(false)`, or `apart()` for a line above it.
- `show` sets the value and is true when it changed. `draw` leaves it to you what a choice does, such as an option that opens something, and gives the response of the field for a tooltip.
- It is 32 high, and 28 with `toolbar()`. Without a `width` it is as wide as its longest option.
- `shown` says something else in the field than the option, `hint` what is missing while nothing is chosen, `note` why there are no options, and `waits(true)` that they are on their way.
- Ten options or more have a search.
- In the rows of a list give each one a `salt`.
- `Suggestions` are the options of a [text field](text-field.md) that can also be typed in.
- `MenuField` opens a menu with [entries](menus.md) that a list cannot have, such as two lines or a button. Prefer a `DropDown`.

```rust
let modes = [AutoSave::Off, AutoSave::AfterDelay].map(|mode| (mode, mode.label()));
if DropDown::new(t!("prefs.auto_save"), modes).width(220.0).show(ui, &mut prefs.auto_save) {
    self.save();
}
```

It is one stop of Tab. Enter, Space and the arrows open the list. There the arrows, Home, End and letters highlight an option, Enter chooses it, and Escape closes the list and keeps the value. Do not use `egui::ComboBox`.
