# Menus

Code: `src/menu.rs`. Design: board "Menus" on the page **Components** of `Neruvik-IDE.fig` in `Neruvik/Neruvik-IDE-Design`.

Every menu has the same window, entries, captions and separators: context menus, the menus of buttons and fields, and those of the title bar, whose rows can have more on them: [Title bar and its menus](title-bar.md).

## Opening one

- `menu::below(&response).show(…)` is the menu of a button. An `ActionButton` has `menu` for it, and a field that shows the current value is a `MenuField`.
- `menu::context(&response).show(…)` is the menu of the right button.
- A popup that opens in another way takes `menu::style`, and `menu::frame` for its window.
- A form with fields below a button is not a menu: use `ActionButton::form`, which stays open while something in it is clicked.

## Entries

- `Item::new(label)` with `chosen(ui)`, which is true when it was chosen and closes the menu. `item`, `item_if`, `choice`, `explained` and `option` are short for the simple ones, and leave it to you to close a menu that a click does not close.
- `icon` where one helps to find the entry. Labels begin in one line whether there is an icon or not.
- `shortcut` for the keys that do the same, `note` for a muted text after the label, such as a count, and `below` for a line that explains.
- `one_of(current)` is one of several values, and `option(on)` is an option of its own. Both have a tick in the place of the icon. Radio buttons and checkboxes are for forms.
- `danger` for what destroys something. It is in the last group, and asks before it does it.
- `unless(why)` for an entry that cannot be chosen now. It stays in its place, and its tooltip says why.
- `submenu` opens a menu beside it. `with_button` adds a button that does something else with the same thing.
- `highlighted` marks the entry that the keys choose while the focus stays elsewhere, as in the list of quick fixes.
- An entry that asks for more ends with "…". One that acts at once does not.

`separator` divides groups, and `caption` names one. More than 12 entries need a search.

A menu is as wide as its entries, from 180 to 360. A longer label ends with "…" and has a tooltip.

```rust
menu::context(&row).show(|ui| {
    if Item::new(t!("tree.menu.copy")).icon(MenuIcon::Copy).chosen(ui) {
        action = Some(Action::Copy);
    }
    menu::separator(ui);
    let delete = Item::new(t!("tree.menu.delete")).icon(MenuIcon::Trash);
    if delete.danger().unless(why_not).chosen(ui) {
        action = Some(Action::Delete);
    }
});
```

## Keyboard and screen reader

Up and Down move between the entries that can be chosen, Right and Left open and leave the menu beside one, and Enter chooses. Escape closes the menu, with the ones beside it, and the focus that was in it goes back to what opened it.

A screen reader hears an entry of a menu, with its shortcut, whether it is chosen or on, and whether it opens another menu.
