use super::*;
use egui::{Modifiers, PointerButton, Role, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use std::time::{Duration, Instant};

struct Output {
    text: String,
    links: Links,
    opened: Vec<Link>,
    _project: tempfile::TempDir,
}

fn output(text: &str) -> Harness<'static, Output> {
    let project = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(project.path()).unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("src/größe.rs"), "").unwrap();
    let state = Output {
        text: text.to_owned(),
        links: Links::here(&root, ".", &Context::default()),
        opened: Vec::new(),
        _project: project,
    };
    let mut harness = Harness::new_ui_state(
        |ui, state: &mut Output| {
            state.links.poll();
            let opened = text_rows(ui, "output", &state.text, Some(&mut state.links), |_| None);
            state.opened.extend(opened);
        },
        state,
    );
    let limit = Instant::now() + Duration::from_secs(10);
    while harness.query_all_by_role(Role::Link).count() == 0 {
        assert!(Instant::now() < limit);
        std::thread::sleep(Duration::from_millis(5));
        harness.step();
    }
    harness
}

const ROW: &str = "Übel: src/größe.rs:3:14 hier";

fn name() -> String {
    t!("dock.output.open", file = "src/größe.rs", line = 3).into_owned()
}

#[test]
fn a_link_is_clicked_with_the_mouse_and_the_keyboard() {
    let mut harness = output(&format!("first\n{ROW}\nlast 12:30\n"));
    harness.get_by_role_and_label(Role::Link, &name()).hover();
    harness.step();
    let cursor = harness.output().platform_output.cursor_icon;
    assert_eq!(cursor, egui::CursorIcon::PointingHand);
    harness.get_by_role_and_label(Role::Link, &name()).click();
    harness.step();
    let opened = &harness.state().opened;
    assert_eq!(opened.len(), 1);
    assert_eq!((opened[0].line, opened[0].column), (3, 14));

    // After the button that copies the output.
    harness.key_press(Key::Tab);
    harness.step();
    for _ in 0..3 {
        if harness
            .get_by_role_and_label(Role::Link, &name())
            .is_focused()
        {
            break;
        }
        harness.key_press(Key::Tab);
        harness.step();
    }
    harness.key_press(Key::Enter);
    harness.step();
    assert_eq!(harness.state().opened.len(), 2);
}

#[test]
fn text_is_selected_and_copied_across_links() {
    let mut harness = output(&format!("first\n{ROW}\nlast\n"));
    let link = harness.get_by_role_and_label(Role::Link, &name()).rect();
    let row = harness.get_by_label(ROW).rect();
    assert!(row.contains_rect(link.shrink(1.0)), "{row:?} {link:?}");
    // From the beginning of the link to the end of the row, and over it from the row before.
    for (from, to, text) in [
        (
            pos2(link.left() + 1.0, link.center().y),
            pos2(row.right() + 5.0, row.center().y),
            "src/größe.rs:3:14 hier".to_owned(),
        ),
        (
            pos2(row.left(), row.top() - 5.0),
            pos2(row.right() + 5.0, row.center().y),
            format!("first\n{ROW}"),
        ),
    ] {
        harness.hover_at(from);
        harness.step();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        harness.event(button(from, true));
        harness.step();
        for part in [0.5, 1.0] {
            harness.hover_at(from + (to - from) * part);
            harness.step();
        }
        harness.event(button(to, false));
        harness.step();
        harness.event(egui::Event::Copy);
        harness.step();
        let commands = &harness.output().platform_output.commands;
        let copied = commands.iter().find_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        });
        assert_eq!(copied, Some(text));
        assert!(harness.state().opened.is_empty(), "a drag opens nothing");
    }
}

/// Draws an output as the panel does.
fn scrolled(text: &str) -> Harness<'static, App> {
    let mut app = App::new(&Context::default(), None);
    text.clone_into(&mut app.elastic.result);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(400.0, 200.0))
        .build_ui_state(
            |ui, app: &mut App| {
                app.dock_text(ui, Dock::Elasticsearch, true);
            },
            app,
        );
    harness.run_steps(3);
    harness
}

#[test]
fn a_long_output_scrolls_both_ways_and_the_copy_button_stays() {
    let long = "x".repeat(300);
    let mut harness = scrolled(&format!("{long}\n").repeat(60));
    let copy = |harness: &Harness<'_, App>| harness.get_by_label("Copy").rect();
    let place = copy(&harness);
    harness.hover_at(pos2(200.0, 120.0));
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(-150.0, -300.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    harness.run_steps(30);
    assert_eq!(copy(&harness), place);
    let row = harness.query_all_by_label(&long).next().unwrap().rect();
    assert!(row.left() < -50.0, "{row:?}");
}
