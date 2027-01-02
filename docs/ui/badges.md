# Badges and chips

Code: `src/badge.rs`, `src/chip.rs`. Design: board "Cards, messages and lists" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

## Badge

A number or a word on a pill. Nobody can press it.

- `Badge::new(text, tone)`: `Neutral` for a fact, `Accent` for what is current, `Success`, `Warning` and `Error` for a state. The color never says something that the text does not.
- `Badge::count(text, problem)` is the number beside a title.
- `.widest(width)` cuts a long text. The tooltip and a screen reader still say it whole.
- `lay_out` gives a badge that knows its width and paints itself in a row that is laid out by hand. The name of the row has to say its text then.

```rust
ui.add(Badge::new(t!("es.queries.partial"), Tone::Warning));
```

The tabs of `src/tabs.rs` draw their numbers with it. The bars of panels have numbers of their own, as they are drawn in the design.

## Chip

Something a person added, such as a file in the context of the agent, with a button that takes it away.

```rust
let remove = t!("agent_panel.remove_context.name", name = label);
if Chip::new(label, remove).hint(t!("agent_panel.remove_context")).show(ui) {
    removed = Some(index);
}
```

The second text is the name of the button for a screen reader and says what it takes away: "Remove src/lib.rs from the context". Only the button is a stop of Tab.
