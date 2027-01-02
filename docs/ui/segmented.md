# Segmented choices

Code: `src/segmented.rs`, keyboard in `src/roving.rs`. Design: board "Tabs and segmented choices" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

For a value, or a way to show something, from two to four short options. Use a [drop-down](drop-down.md) for more, and [tabs](tabs.md) for what a place shows.

- The name of a `Segmented` says to a screen reader what is chosen, such as "Diff layout".
- `Choice::new(value, text)`, or just `(value, text)`. A `Choice` can have a `name` for a screen reader, a `hint` as a tooltip, and `enabled(false)`.
- `show` sets the value and is true when it changed. `draw` also gives the ID of the group and its place, for a form that adds an error or a description.
- It is 32 high. `width` measures it before it is laid out, and `wide` gives all options the same share of a width.

```rust
let options = [(Layout::Inline, t!("diff.inline")), (Layout::Split, t!("diff.side_by_side"))];
if Segmented::new(t!("diff.layout"), options).show(ui, &mut layout) {
    self.rebuild();
}
```

It is one stop of Tab. Arrows, Home and End choose right away, as with other radio buttons.
