# Menus

Code: `src/menu.rs`. The menus of the title bar have rows of their own: [Title bar and its menus](title-bar.md). The design has no board for other menus yet.

These are the entries of a context menu, and of the menu of a button (`ActionButton::menu`) or a field (`MenuField`).

- `item` does something, and `item_if` cannot always be chosen. Keep an entry that is off, and say why in its tooltip.
- `choice` is one of several names, of which the current one is marked.
- `radio` is one of a few options of a setting. For an option to turn on or off use a `Checkbox`.
- `submenu` opens a menu beside it.
- `entry` is for one with more, such as a shortcut at its end.

Close the menu with `ui.close()` once something was chosen, unless the popup closes on any click.
