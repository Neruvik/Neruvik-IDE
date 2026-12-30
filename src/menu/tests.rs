use super::*;
use crate::button::ActionButton;
use crate::theme;
use egui::Key;
use egui::accesskit::{Role as Kind, Toggled};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use std::cell::RefCell;

/// A window with one button, whose menu has these entries, opened.
fn harness<'a>(mut entries: impl FnMut(&mut Ui) + 'a) -> Harness<'a> {
    let mut harness = Harness::builder()
        .with_size(vec2(800.0, 500.0))
        .build_ui(move |ui| {
            theme::apply(ui.ctx(), "material");
            let opener = ui.add(ActionButton::secondary("Open"));
            below(&opener).show(&mut entries);
        });
    harness.run_steps(3);
    harness.get_by_label("Open").click();
    harness.run_steps(4);
    harness
}

fn press(harness: &mut Harness<'_>, key: Key) {
    harness.key_press(key);
    harness.run_steps(4);
}

#[test]
fn entries_have_one_height_and_the_width_of_the_menu() {
    let harness = harness(|ui| {
        item(ui, "Short");
        ui.add(Item::new("Copy").icon(MenuIcon::Copy).shortcut("Ctrl+C"));
        ui.add(Item::new("Off").unless(Some("No reason".into())));
        choice(ui, true, "Chosen");
        submenu(ui, "More", |ui| item(ui, "Inside"));
    });
    for name in ["Short", "Copy", "Off", "Chosen", "More"] {
        let size = harness.get_by_label(name).rect().size();
        assert_eq!(size, vec2(172.0, 28.0), "{name}");
    }
}

#[test]
fn a_menu_grows_for_its_entries_but_not_for_the_longest_names() {
    let long = "a name that goes on ".repeat(6);
    let menu = harness(move |ui| {
        item(ui, "Copy");
        item(ui, &long);
    });
    assert!((menu.get_by_label("Copy").rect().width() - 352.0).abs() <= 1.0);
    let menu = harness(|ui| {
        item(ui, "Copy");
        item(ui, "Compare with the working directory");
    });
    let width = menu.get_by_label("Copy").rect().width();
    assert!(width > 172.0 && width < 352.0, "{width}");
}

#[test]
fn a_screen_reader_hears_what_an_entry_is() {
    let harness = harness(|ui| {
        ui.add(Item::new("Copy").shortcut("Ctrl+C"));
        choice(ui, true, "Tree");
        choice(ui, false, "List");
        option(ui, &mut true, "Untracked files");
        explained(ui, "HEAD", "The last commit", false);
        submenu(ui, "Copy path", |ui| item(ui, "Relative"));
    });
    let role = |name| harness.get_by_label(name).accesskit_node().role();
    assert_eq!(role("Copy"), Kind::MenuItem);
    assert_eq!(role("Tree"), Kind::MenuItemRadio);
    assert_eq!(role("Untracked files"), Kind::MenuItemCheckBox);
    let toggled = |name| harness.get_by_label(name).accesskit_node().toggled();
    assert_eq!(toggled("Tree"), Some(Toggled::True));
    assert_eq!(toggled("List"), Some(Toggled::False));
    assert_eq!(toggled("Untracked files"), Some(Toggled::True));
    assert_eq!(toggled("Copy"), None);
    let copy = harness.get_by_label("Copy").accesskit_node();
    assert_eq!(copy.data().keyboard_shortcut(), Some("Ctrl+C"));
    let head = harness.get_by_label("HEAD").accesskit_node();
    assert_eq!(head.data().description(), Some("The last commit"));
    let more = harness.get_by_label("Copy path").accesskit_node();
    assert_eq!(more.data().has_popup(), Some(HasPopup::Menu));
    assert_eq!(more.data().is_expanded(), Some(false));
}

#[test]
fn an_entry_that_is_off_stays_and_says_why() {
    let chosen = RefCell::new(false);
    let mut harness = harness(|ui| {
        let paste = Item::new("Paste").unless(Some("Copy a file first.".into()));
        *chosen.borrow_mut() |= paste.chosen(ui);
    });
    assert!(harness.get_by_label("Paste").accesskit_node().is_disabled());
    harness.get_by_label("Paste").hover();
    harness.run_steps(60);
    assert!(harness.query_by_label("Copy a file first.").is_some());
    harness.get_by_label("Paste").click();
    harness.run_steps(3);
    drop(harness);
    assert!(!*chosen.borrow());
}

#[test]
fn the_keyboard_reaches_every_entry_and_the_menu_beside_it() {
    let chosen = RefCell::new(Vec::new());
    let mut harness = harness(|ui| {
        for name in ["First", "Second"] {
            if Item::new(name).chosen(ui) {
                chosen.borrow_mut().push(name);
            }
        }
        ui.add(Item::new("Off").unless(Some("Not now".into())));
        submenu(ui, "More", |ui| {
            if Item::new("Inside").chosen(ui) {
                chosen.borrow_mut().push("Inside");
            }
        });
    });
    let focused = |harness: &Harness<'_>, name| harness.get_by_label(name).is_focused();
    press(&mut harness, Key::ArrowDown);
    assert!(focused(&harness, "First"));
    press(&mut harness, Key::ArrowDown);
    assert!(focused(&harness, "Second"));
    press(&mut harness, Key::ArrowDown);
    assert!(focused(&harness, "More"), "goes past what is off");
    press(&mut harness, Key::ArrowRight);
    assert!(focused(&harness, "Inside"));
    press(&mut harness, Key::ArrowLeft);
    assert!(focused(&harness, "More"));
    press(&mut harness, Key::ArrowRight);
    press(&mut harness, Key::Enter);
    assert!(harness.query_by_label("First").is_none(), "a choice closes");
    drop(harness);
    assert_eq!(*chosen.borrow(), ["Inside"]);
}

#[test]
fn escape_closes_the_menu_and_the_focus_goes_back() {
    let mut harness = harness(|ui| {
        item(ui, "First");
    });
    press(&mut harness, Key::ArrowDown);
    assert!(harness.get_by_label("First").is_focused());
    press(&mut harness, Key::Escape);
    assert!(harness.query_by_label("First").is_none());
    assert!(harness.get_by_label("Open").is_focused());
}

#[test]
fn an_option_changes_and_the_button_of_an_entry_is_its_own() {
    let pressed = RefCell::new(Vec::new());
    let on = RefCell::new(false);
    let mut harness = Harness::new_ui(|ui| {
        theme::apply(ui.ctx(), "material");
        option(ui, &mut on.borrow_mut(), "Untracked files");
        let compare = IconButton::new(MenuIcon::GitCompare, "Compare");
        let (entry, button) = Item::new("main").with_button(ui, compare);
        if entry.clicked() {
            pressed.borrow_mut().push("main");
        }
        if button.clicked() {
            pressed.borrow_mut().push("Compare");
        }
    });
    for name in ["Untracked files", "Compare", "main"] {
        harness.get_by_label(name).click();
        harness.run_steps(3);
    }
    drop(harness);
    assert!(*on.borrow());
    assert_eq!(*pressed.borrow(), ["Compare", "main"]);
}
