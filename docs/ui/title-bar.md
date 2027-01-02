# Title bar and its menus

Code: `src/ui/titlebar.rs` with `titlebar/`, `src/ui/menu_list.rs`, `src/ui/parts.rs`. Design: page **Title bar** of `Neruvik-IDE.fig` and `previews/titlebar-*.png` in `Neruvik/Neruvik-IDE-Design`.

## The bar

The bar is 44 high, its controls are 28 high. From the left: the project, the branch, the search in the middle of the window, the run control and the agent.

- Nothing moves because a state changed. The run control grows to the left and **Stop** appears before the run button, which stays where it is. The agent button has one width. The search depends on the width of the window and on the names at the left, not on what runs.
- Only a state that needs attention colors a whole control: a run that goes or failed, a repair, conflicts, a question of the agent. A run that passed or was stopped changes the icon alone.
- With less room the search gets shorter and then only its icon, the agent loses its name, and the run control leaves out the details: first how many tests, then the time or the result.
- In a window without the focus everything is muted and keeps its place.
- What a control shows besides its name goes to a screen reader as its description (`parts::describe`). The name of a control stays the same in every state.
- A control is `press` with a `Strip` of `Part`s: icons, texts, a dot, a progress ring, a tile, a badge. Add a part there, not in a control.
- `press` also takes drags, so that they do not move the window.

## Menus

`menu_list::popup` opens a menu 4 below the bar, at the left or right end of its control. The search uses the same window (`menu_list::frame`) in the place of its field. The window, `menu::caption` and `menu::separator` are the ones of every [menu](menus.md).

- `Row` is 28 high, or 44 with a second line (`below`). It can have an icon or another `Part` before the title, a note after it, a text, link, command or key at the end, and `IconButton`s after that.
- `about` says what a row stands for. Use it where rows can come or go while the menu is open, or a click can go to the row that takes its place.
- Rows do not move while a menu is open: a run that ends keeps its row, with its result, until the menu closes.
- `filter` is a field for the rows below it.
- A menu with a field closes on a click outside (`CloseOnClickOutside`), and the choice closes it. Others close on any click.
- A list that can be long scrolls inside the menu, so that the actions below it stay visible.
- Errors of what a menu started belong to the panel that has a place for them. The Git panel opens when an action of the branch menu fails.
- `menu_list::keys` writes a shortcut the way the settings do.
