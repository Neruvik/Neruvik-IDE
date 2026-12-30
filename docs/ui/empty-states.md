# Empty states

Design: board "Empty states and tables" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

Code: `src/empty_state.rs`. What a panel, a list or a window shows in place of its content: an icon in a circle, a title, a short text and at most one button, in the middle of the room.

- `new(icon, title)`: nothing is there yet, or nothing matches. The icon says what would be there, and is `Search` for a search.
- `failed(title)`: it could not be read. The text is the error, and the action tries again. An error beside content that is still there is a [message](messages.md).
- `loading(title)`: it is being read. It only shows after half a second, so that a quick answer does not flash.
- The title says what is missing, without a full stop: "No requests yet". `about` says why, or how something gets there. Do not write a sentence that repeats the title.
- `action` is the one thing to do about it: clear the search, open a project, try again. Leave it out when there is none.
- `inline` takes only the height that it needs: under other things, or in a window as high as its content.
- `open_project` is what every panel shows without a project.
- In a low panel the icon goes first, so that the words fit.

```rust
let clear = ActionButton::secondary(t!("history.clear_search"));
if EmptyState::new(MenuIcon::Search, t!("history.no_match")).action(clear).show(ui) {
    self.search.clear();
}
```
