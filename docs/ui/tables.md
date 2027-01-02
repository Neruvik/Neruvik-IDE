# Tables

Design: board "Empty states and tables" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

Code: `src/table.rs` has the cells, and `theme::apply` sets the lines and the colors for every `egui_extras` table: a header on a surface of its own, and a soft line under each row instead of stripes. In the Elasticsearch workspace use `layout::grid`, which also lays out the columns.

- The rows and the header are `theme::table::ROW` high, which is 28 with the room around the cells.
- `title` is the title of a column, and `sortable` one that orders the rows. The first click orders them the way that is asked for most: names from A, numbers from the largest. The second one reverses that. `sortable_with` adds a muted note, such as the type of the values. Do not add a list of orders beside the table.
- `number` is for numbers: at the right, in the font of code. Their title is at the right too.
- `state` is a dot and a word. Never show a state only with a color.
- A dash means "not known", and 0 means nothing. `NULL` of a database is written by `value`.
- `pick` lets a row be chosen with a click anywhere in it, and `name` is its first cell, which the keyboard reaches.
- A table is as wide as its panel. When there is no room, `layout::fitting` leaves out the last columns, which have to be in the details of the row. A table without details, or one with columns that the person asked for, scrolls sideways.
- When a table has no row, show an [empty state](empty-states.md) in its place.
