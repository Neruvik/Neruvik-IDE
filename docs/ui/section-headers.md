# Section headers

Code: `src/section.rs`. Design: board "Cards, messages and lists" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

The header of a part of a panel that can be folded away. A click, Enter or Space folds it. A screen reader says the title, the count and whether it is expanded: "Changes, 12, expanded".

- `SectionHeader::new(title).fold(ui, id, open, contents)` draws the header and the content, and remembers whether it is open. `open` is how it starts.
- `.show(ui, open)` draws only the header, for a section whose state and rows the caller keeps. It gives back what was pressed.
- `.count(count)` is the number of items. `.problem()` makes it red, for what has to be solved.
- `.note(text)` says at the right what the section is about, such as the name of a file.
- `.tool(button)` is an icon at the right, such as one that adds something. `Pressed::tool` is its index.
- `.action(button)` is what can be done with all items, a quiet `ActionButton`. It is a control of its own and does not fold the section.

```rust
let header = SectionHeader::new(t!("http.panel.files")).count(files.len());
header.fold(ui, "http-files", true, |ui| file_rows(ui, files));
```

A title above something that cannot be folded is a plain caption. A tree of values has the arrow, `section::chevron`, and no header.
