# Choosing from a list

Code: `src/choose.rs`. Design: board "Choosing and questions" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

`Choose` is a dialog to pick one thing, such as the environment of a request. A click or Enter chooses and closes, so there is only Cancel at the bottom. For a value in a form use a [drop-down](drop-down.md).

- `option(label, about, mark)` adds one. `about` tells it from the others: an address, a date or a count. `mark` is at the right, such as "last used".
- The first option is highlighted. Add the one used last first.
- `about` says below the title what the choice is for, and `always` adds a box to choose the same from now on.
- From 10 options on there is a search. The arrows work in it too.

```rust
let picked = Choose::new("http-environment", t!("http.ask.title"))
    .about(file)
    .option("dev", "http://localhost:8080 · 6 variables", "last used")
    .always(t!("http.ask.always"))
    .show(ctx);
if let Some(Picked::Option { index, always }) = picked {
    // …
}
```

Do not put values of secrets or private files in `about`.
