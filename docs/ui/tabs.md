# Tabs

Code: `src/tabs.rs`, keyboard in `src/roving.rs`. Design: board "Tabs and segmented choices" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

Tabs switch what one place shows, and exactly one is selected. To choose a value or a way to show something, use a [segmented choice](segmented.md). The bars at the sides and at the bottom are buttons, because a second click hides their panel.

## `TabStrip` and `Tab`

- The name of a `TabStrip` says to a screen reader what the tabs belong to, such as "Git".
- `Tab::new(value, title)`, or just `(value, title)`.
- `count` for how many things the panel has; none is not shown. The name becomes "Changes, 12".
- `badge` for another short text, red when it is about a problem. Then give a `name` that says what it means, such as "Tests, 1/2 passed".
- `inset` where the strip goes to the edge of its panel.
- It is 36 high, has its own line below, and takes the whole width. `rest` is the room at its right, for buttons.
- Without room the tabs get closer together, and then scroll sideways. Keep titles short.

## `panel`

Draw what the tabs switch inside `tabs::panel` with the `selected` ID of the strip, so that a screen reader names it after its tab.

```rust
let tabs = [
    Tab::new(Page::Changes, t!("review.page.changes")),
    Tab::new(Page::Comments, t!("review.page.comments")).count(count),
];
let shown = TabStrip::new(t!("review.pages"), tabs).show(ui, &mut self.page);
tabs::panel(ui, shown.selected, |ui| self.page_ui(ui));
```

## Keyboard

The strip is one stop of Tab. Left, Right, Home and End move the focus, Enter and Space select. Do not add keys in a module.

## Not from here yet

Tabs that can be closed or have unsaved changes: the files and tools of the editor (`src/ui/editor.rs`), the runs (`src/ui/output_tabs.rs`) and the queries of Elasticsearch (`src/elastic_workspace/queries.rs`) still draw their own.
