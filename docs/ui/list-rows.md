# List rows

Code: `src/list_row.rs`. Design: board "Cards, messages and lists" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

`ListRow` is the row of a list or a tree: its height, its surface in every state, the ring of the keyboard focus, and its name for a screen reader. What is on it is laid out by the list.

- `.height(…)` is one of `theme::row`: `DENSE` in trees and panels, `NORMAL` in lists, `TALL` for a name with a description below it.
- `.selected(chosen)` is for a list of which one row is chosen, and `.marked(true)` for a row that is picked beside the chosen one. `.expanded(open)` is for a branch of a tree.
- `.quiet(true)` mutes the text of a row with less to do than the others.
- `show(ui, name)` takes the room, draws the surface and gives back the place and the response. Paint the text in `ink()`, which fits the state.
- `line(ui, text, font, left)` is a whole row with one line of text.
- `describe`, `surface` and `fill` are the parts of `show`, for a row with several targets or a role of its own.

```rust
let look = ListRow::new().selected(chosen);
let (rect, response) = look.show(ui, &branch.name);
text_cell(ui, rect, place, (&branch.name, font, look.ink()));
```

Each row is a stop of Tab. A tree with its own keys, such as the results of tests, uses `.sense(Sense::CLICK)`.

The rows of menus are described in [Title bar and its menus](title-bar.md), and the options of a drop-down in [Drop-down](drop-down.md).
