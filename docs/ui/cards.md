# Cards

Code: `src/card.rs`. Design: board "Cards, messages and lists" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

A card holds one thing among others, such as a project, a task or a group of settings.

- `Card::new().show(ui, contents)` is as wide as the room there is. `.frame()` gives an `egui::Frame` for a card as wide as its content.
- `.dense()` is for a panel or a list, and `.flush()` for content that reaches the edges, such as rows with lines between them.
- `.problem(true)` says with a red line that something in the card does not work. A text in it has to say what.
- `.press(ui, name, contents)` is a card that is pressed as a whole, with a name for a screen reader. Put no other control in it. `.selected(chosen)` is for a card among several of which one is chosen.
- `paint` and `describe` do the same for a card that is laid out by hand, and `shape` is the surface alone.

```rust
let card = Card::new().dense().press(ui, &name, |ui| {
    ui.label(&place.reason);
});
if card.response.clicked() {
    target = Some(place);
}
```

Something that happened is a [message](messages.md) and not a card. Code and the output of a program are in a box with the background of an editor.
