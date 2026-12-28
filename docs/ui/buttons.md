# Buttons

Code: `src/button.rs`. Icons: `src/ui/menu_icons.rs`. Design: boards "Buttons" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

## `ActionButton`: a button with a text

| Kind | When |
| --- | --- |
| `primary` | The main action, at most one in a place |
| `secondary` | Any other action |
| `quiet` | In bars and rows where an outline would be too much |
| `danger` | Destroys something; only in the confirmation of it |
| `danger_outlined` | Opens that confirmation |

- `icon` puts a `MenuIcon` before the text. Do not write symbols such as `▶` in the text: a screen reader reads them.
- `enabled(false)` when it cannot be pressed now; `busy(true)` while what it started runs.
- `name` when the text alone does not tell a screen reader this button from another one.
- `menu` when the button opens a menu.
- `min_width` makes it wider than its text; `width` measures it before it is laid out.
- The text stays on one line. Without room it ends with "…" and is shown whole on hover.

## `IconButton`: a button with only an icon

- It always has a name, which is the tooltip and what a screen reader says.
- `close` for everything that closes, removes or clears, never the text `×`. `run` and `stop` for programs.
- `selected` makes it a switch between two states.
- `tint` only for a color with a meaning.
- `show_at` draws it in a row that is laid out by hand.

## Heights

| Where | Height | `ActionButton` | `IconButton` |
| --- | --- | --- | --- |
| Dialogs and forms | 32 | default | `normal()` |
| Toolbars | 28 | `toolbar()` | default |
| Rows and cards | 24 | `row()` | `row()` |

## Example

```rust
let save = ActionButton::primary(t!("common.save")).enabled(dirty).busy(saving);
if ui.add(save).clicked() {
    action = Some(Action::Save);
}
if ui.add(IconButton::close(t!("common.close")).row()).clicked() {
    action = Some(Action::Close);
}
```

## Not from here

- Entries of menus stay plain `ui.button`: a menu has a look of its own.
- The controls of the title bar are described in [Title bar and its menus](title-bar.md).
- The design has no text button that stays selected and no primary button with only an icon. Ask for a design before you add one.
