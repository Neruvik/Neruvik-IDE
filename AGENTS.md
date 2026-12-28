# Neruvik

- Neruvik is a Rust desktop IDE, initially targeting macOS and later Windows.
- Keep project data inside `.neruvik`; never commit credentials or runtime data.
- Implement real behavior, report unsupported features explicitly, and test changes.
- Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test`.
- Write Rust by `.claude/skills/rust-best-practices` (BeautifulRust); review with `.claude/skills/rust-review`. Lints live in `Cargo.toml` `[lints]` and `clippy.toml`: fix a warning rather than silence it, and use `#[expect(lint, reason = "...")]` on the narrowest item when it is genuinely wrong.
- Whenever `Cargo.lock`, `scripts/licenses.toml` or `scripts/license-report.hbs` changes, run `sh scripts/update-license-report.sh`, check `licenses/additional-notices.txt`, and include the result in the same change, as `CONTRIBUTING.md` describes. CI does not catch a stale report; release packaging fails only when `Cargo.lock` does not match it.
- Cover editor behavior a person can see with QA scenarios in `qa/scenarios` (see `docs/qa/README.md`): add one with each new feature and keep `docs/qa/catalog.md` current.
- Keep functions under 120 lines (clippy enforces it): split egui panels into methods that draw one part and return what was clicked, and handle the click after drawing.

## Interface components

Build new or changed interface from the components below, not from an `egui::Button` or a painted control of its own. When a case is missing, extend the component and its design (page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`) instead of making a variant in a module.

| Component | File | When to use it |
| --- | --- | --- |
| `ActionButton` | `src/button.rs` | A button with a text. `primary`: the main action, at most one in a place. `secondary`: any other action. `quiet`: in bars and rows where an outline would be too much. `danger`: only in the confirmation of something that destroys. `danger_outlined`: opens that confirmation. `busy` while what it started runs; `menu` when it opens a menu |
| `IconButton` | `src/button.rs` | A button with only an icon. It always has a name, which is also the tooltip. `close` for everything that closes, removes or clears, never the text `×`; `run` and `stop` for programs; `selected` for a switch between two states |
| `MenuIcon` | `src/ui/menu_icons.rs` | The icons of buttons, menus and dialogs. Add a new icon there |
| `Confirm`, `Surface` | `src/dialog.rs` | A question with its buttons, and a dialog with a layout of its own. The order of the buttons comes from `from_right` |

- Text sizes, roundings, heights and colors come from `src/theme.rs`: `text`, `radius`, `row`, `control` and `pal()`. Write no literal values in the modules.
- Buttons are 32 high in dialogs and forms, 28 in toolbars (`toolbar()`) and 24 in rows and cards (`row()`). An `IconButton` is 28 unless it says `normal()` or `row()`.
- What can be pressed shows the keyboard focus: use `button::focus_ring` for a control that is not a button.
- Entries of menus stay plain `ui.button`: a menu has a look of its own.
- The title bar keeps its own buttons in `src/chrome.rs` until it has a design. The text editor, the diff and the conflict view keep their own measures for lines and gutters.

## Language

- Use English for project-facing documentation, issues, pull requests, code comments, and discussions, so contributors can follow them. Respect the requested language in direct conversations.
