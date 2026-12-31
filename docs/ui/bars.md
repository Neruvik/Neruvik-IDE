# Bars of panels

Code: `src/bars.rs`, keyboard in `src/roving.rs`. Design: board "Panel bars" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

The bars at the left, right and bottom of the window hold buttons that open and hide panels. They are not [tabs](tabs.md): a second click hides the panel, and several panels can be open at once.

A new panel does not draw its button. Add it to `Panel` and `PANELS` in `src/tool_windows.rs`, with an icon in `src/ui/panel_icons.rs` and a title in `src/ui/tool_windows.rs`.

Before that, see whether it belongs to a panel that is there. Panels in one of the `GROUPS` of `src/tool_windows.rs` share a place, a button and a header with their tabs:

- **Results**: what tests, requests and queries gave. Add a new kind of result here, and to `result_docks`.
- **History**: the commits and the branches.
- **Data**: the databases, Elasticsearch and HTTP.

`show` opens the shared panel with the asked tab in front, and `shows` is only true for that one. `is_there`, `open` and `close` are about the shared panel, whatever its tab.

A panel that is empty most of the time has a button only while it has something to show: add it to `has_icon`, and give people another way to open it, such as an action in the search. The agent has its button in the title bar and none in a bar. The bar at the right is not there while it has no button.

## `ButtonBar` and `BarButton`

- `ButtonBar::new(name, side)`. The name says to a screen reader which bar it is, such as "Panels at the left".
- `group` for buttons that belong together, with a line between groups at the sides. `end` for those at the other end, which do not scroll away.
- `labels(false)` leaves only icons, with the names in tooltips. The bar at the right never has labels.
- `BarButton::new(value, icon, title)` opens something else than a panel, such as the settings.
- `panel(open, id)` for a panel: a screen reader hears whether it is expanded and what the button controls. It can be dragged and has a menu.
- `lit` when what a button without a panel opens is in front.
- `runs` shows a dot in the color of what runs or failed, also at the bottom, after the title.
- `news` shows a dot, and `count` a number, red for errors. Both need a name that says what they mean, such as "Git, new changes" or "Problems, 3 errors, 1 warning".
- `show` gives a `Used` for each button, with its response and whether the keyboard asks for its menu.

## Keyboard

A bar is one stop of the Tab key, and Tab comes back to the button that was used last. Up and Down move in a bar at a side, Left and Right in the one at the bottom, Home and End go to its ends. Enter and Space open or hide the panel, and only the terminal takes the focus.

Shift+F10 or the menu key opens the menu of a panel, for example to move it to another edge. Elsewhere Shift+F10 runs the chosen configuration.

A panel that is hidden with the keyboard gives the focus to its button.

## Narrow windows

`ToolWindows::fit` says how a panel gets its room now, and `setup` what the person chose. Below 1200 points the agent covers the editor, and below 1000 the panels at the left do, and hide after a click elsewhere. The editor keeps room for about 60 characters beside panels that push it.
