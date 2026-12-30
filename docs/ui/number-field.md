# Number field and slider

Code: `src/number_field.rs` and `src/slider.rs`. Design: board "Numbers, radio and sliders" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

## `NumberField`

- `NumberField::new(name, range, step)` draws itself with `show`, which is true when the number changed. The name is what a screen reader says. Take the text of the label beside it.
- `unit` is shown in muted after the number, such as `px`, and can be typed too. `decimals` is for money and the like, and `toolbar()` makes it 28 high.
- It is as wide as its longest number with the unit. Do not set a width.
- The number counts at Enter, at a step, or when the focus leaves the field, not while it is typed. Save it when `show` is true.
- A number outside the range is refused with a message that names the range. The value stays as it was, and so does what was typed. Never move a number into the range: nobody should get a value they did not type.
- In a row the message is beside the field, elsewhere below it.

```rust
let field = NumberField::new(&*label, 1..=60, 1).unit("s");
if field.show(ui, &mut settings.time_limit) {
    self.save();
}
```

Up and down take one step, and ten with Shift. Escape puts the old number back. The wheel changes nothing, since people scroll over fields.

## `slider`

`slider(ui, name, &mut value, range)` is for whole numbers whose effect is seen at once, such as the size of the font. It always stands beside a number field for the exact value. Arrows, Home and End move it.

Do not use `egui::DragValue` or `egui::Slider`.
