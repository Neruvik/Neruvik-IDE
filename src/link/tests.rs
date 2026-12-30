use super::*;
use crate::theme;
use egui::accesskit::Role as Kind;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

fn harness<'a>(mut page: impl FnMut(&mut Ui) + 'a) -> Harness<'a> {
    let mut harness = Harness::new_ui(move |ui| {
        theme::apply(ui.ctx(), "material");
        page(ui);
    });
    harness.run_steps(3);
    harness
}

#[test]
fn a_link_is_a_link_for_a_screen_reader_and_enter_follows_it() {
    let mut followed = false;
    let mut harness = harness(|ui| {
        followed |= ui.add(Link::new("Open file")).clicked();
    });
    let link = harness.get_by_label("Open file");
    assert_eq!(link.accesskit_node().role(), Kind::Link);
    link.focus();
    harness.run_steps(2);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(2);
    drop(harness);
    assert!(followed);
}

#[test]
fn a_link_to_the_web_opens_its_address() {
    let mut harness = harness(|ui| {
        ui.add(Link::web("Community", "https://example.com/talk"));
    });
    harness.get_by_label("Community").click();
    harness.step();
    let mut opened = Vec::new();
    for _ in 0..3 {
        for command in &harness.output().platform_output.commands {
            if let egui::OutputCommand::OpenUrl(open) = command {
                opened.push(open.url.clone());
            }
        }
        harness.step();
    }
    assert_eq!(opened, ["https://example.com/talk"]);
}

#[test]
fn a_long_link_ends_where_the_room_does() {
    let harness = harness(|ui| {
        ui.set_max_width(120.0);
        ui.add(Link::new("a/very/long/path/that/does/not/fit/in/the/panel.rs").code());
    });
    let link = harness.get_by_role(Kind::Link).rect();
    assert!(link.width() <= 120.5, "{}", link.width());
}
