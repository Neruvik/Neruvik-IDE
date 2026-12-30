# Buttons

Code: `src/button.rs`. Icons: `src/ui/menu_icons.rs`. Design: boards "Buttons" and "Toggle, send, split and link" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

## `ActionButton`: a button with a text

| Kind | When |
| --- | --- |
| `primary` | The main action, at most one in a place |
| `secondary` | Any other action |
| `quiet` | In bars and rows where an outline would be too much |
| `danger` | Destroys something; only in the confirmation of it |
| `danger_outlined` | Opens that confirmation |
| `toggle` | Stays pressed while what it shows is on, such as Blame. A second click undoes the first |

- `icon` puts a `MenuIcon` before the text. Do not write symbols such as `▶` in the text: a screen reader reads them.
- `enabled(false)` when it cannot be pressed now; `busy(true)` while what it started runs.
- `name` when the text alone does not tell a screen reader this button from another one.
- `menu` when the button opens a [menu](menus.md), and `form` when it opens a small form with fields.
- `min_width` makes it wider than its text; `width` measures it before it is laid out.
- The text stays on one line. Without room it ends with "…" and is shown whole on hover.

## `IconButton`: a button with only an icon

- It always has a name, which is the tooltip and what a screen reader says.
- `close` for everything that closes, removes or clears, never the text `×`. `run` and `stop` for programs.
- `selected` makes it a switch between two states.
- `tint` only for a color with a meaning.
- `primary` is only for sending to the agent. `outlined` is what takes its place, which stops the agent.
- `hint` when the tooltip has to say more than the name, and `shortcut` for the keys that do the same.
- A row of actions that may not fit is a [toolbar](panels.md).

## `SplitButton`: an action and a menu with other ways to do it

`SplitButton::primary(label, more)` is as wide as its place, and `show` takes the entries of the [menu](menus.md). `more` is what a screen reader says for the arrow, which is a stop of Tab of its own. `enabled(false)` turns off only the action: entries of the menu are off one by one. The design also has a secondary one; add it when a place needs it.

For a menu without a main action use `ActionButton::menu`. For two to four values of one setting use [segmented choices](segmented.md), not toggles.

## In a bar laid out by hand

`show_at` of both draws the button in a given place. Take its size from `width` and the table below. Where a line of a diff is lower than the button, give it that line: the ring then goes inside.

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

- Entries of menus are described in [Menus](menus.md).
- The controls of the title bar are described in [Title bar and its menus](title-bar.md).
- Marks in the gutter of a diff or of conflicts belong to the editor and keep its measures.
