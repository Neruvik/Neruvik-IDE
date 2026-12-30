# Tool windows

Code: `src/tool_window.rs`. Design: board "Tool windows" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

A `ToolWindow` stays open while the person works, such as the search in the project, the shelves, the project map or the output of hooks. It does not cover the app, and a click outside does not close it.

| What it is | Use |
| --- | --- |
| An answer is needed before anything goes on | A [dialog](dialogs.md) |
| Something to look at or to use beside the editor | `ToolWindow` |
| It belongs to a place in the text | `ToolWindow::caret`, or `at_caret` for a list without a title |
| People keep it open all day | A panel |
| It says that something is done | The status bar |

- `new` is as wide as it says and as high as its content. `resizable` can be made larger and smaller.
- `beside` is a muted text after the title, such as a shortcut or a count.
- It opens in the middle, or with `top` so far below the top of the app. The person moves it by its header, and it opens again where it was.
- `rule` is a line across it, between two parts. `footer` is its last row, with keys or a count. It never has Cancel: there is nothing to cancel.

```rust
ToolWindow::new("shelves", t!("shelves.title"), 560.0)
    .beside(count.to_string())
    .show(ctx, &mut self.shelves_open, |ui| self.shelves(ui));
```

Escape closes one window at a time and gives the focus to the editor. A new window that stays open belongs in `App::close_tool_window` in `src/ui.rs`. While the text has several carets, suggestions or a search, Escape ends those first.

Do not call `egui::Window::new`.

## Pin

`pin(name, &mut pressed)` puts a pin beside the button that closes, for a window that people use so often that it is a panel too. Only the search has one: `App::pin_search` moves it, and what was found stays. In the panel the same pin, pressed, takes it back.
