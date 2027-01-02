# Radio buttons

Code: `src/radio.rs`. Design: board "Numbers, radio and sliders" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

Two to five options of a form that need a sentence each. Short options are [segmented choices](segmented.md), many are a [drop-down](drop-down.md), and in a [menu](menus.md) the chosen one has a tick.

- `Radio::new(title)` takes the title that stands above the options, which a screen reader says for the group.
- `option(value, label, about)` adds one. `about` explains it below the label, and goes on in the next line when it is long.
- `show` sets the value, and is true when it changed.

```rust
Radio::new(&*title)
    .option(Outcome::Merge, t!("outcome.merge"), t!("outcome.merge.about"))
    .option(Outcome::PullRequest, t!("outcome.pr"), t!("outcome.pr.about"))
    .show(ui, &mut outcome);
```

The options are one stop of Tab. Arrows choose the next or the previous one, and a click on the text chooses too. Do not use `egui::RadioButton`.
