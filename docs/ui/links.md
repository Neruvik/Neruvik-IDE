# Links

Code: `src/link.rs`. Design: board "Toggle, send, split and link" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

A link goes somewhere: to a file, to another view, or to a page on the web. What changes something is a [button](buttons.md), a `quiet` one where an outline would be too much.

- `Link::new(label)` gives a response. What follows a click is up to you.
- `Link::web(label, url)` opens the address in the browser. It has an icon that says so, and the address is its tooltip.
- `code` for a label that is a path.
- Without room the label ends with "…" and is shown whole on hover.

```rust
if ui.add(Link::new(t!("http.response.open_file"))).clicked() {
    action = Some(Action::Open);
}
```

It is one stop of Tab, and Enter follows it. Use `ui.add_enabled` to disable it. Do not call `ui.link` or `ui.hyperlink`; the links inside a rendered Markdown document belong to that document.
