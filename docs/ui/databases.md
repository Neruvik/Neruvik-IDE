# Databases

Code: `src/database/panel.rs` (the tree), `tree.rs` (what the tree knows and how it is read), `form.rs` (the dialog of a source), `result.rs` with `grid.rs` (the result), and `statement.rs` (the statement under the cursor). Design: `previews/data-*.png` in `Neruvik/Neruvik-IDE-Design`, from `Neruvik-IDE-HTTP.fig`.

- The panel is a tree, and every kind of source is in it, Elasticsearch too. The settings of a source are only in its dialog.
- The tree reads on a connection of its own (`Panel::read_tree`), so that it never ends an open result. An in-memory SQLite database has only one connection, so its reads wait until that is free.
- Looking must not change anything: a SQLite file that is not there yet is reported, not made. `catalog_connection` opens it read-only, also for the check in the dialog.
- After a query that changes the schema, call `Branch::refresh`. The old tables stay until the new ones are there.
- `Panel::table_fields` gives the types for the titles of a result. They are only known for the rows of a table, not for a query, whose columns the engines name without their types.
- The order and the filter of a result are for the loaded rows, and the line below them says so when there are more.
- `statement::plan` refuses everything but one statement, because what follows `EXPLAIN …;` would run.
