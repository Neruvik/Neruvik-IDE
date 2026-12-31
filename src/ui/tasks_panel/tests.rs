use super::*;
use crate::tasks::State;

fn task(state: State) -> Task {
    let mut task = Task::default();
    task.title = "Fix the parser".into();
    task.state = state;
    task
}

#[test]
fn review_turns_green_once_the_changes_were_seen() {
    let mut review = task(State::Review);
    assert_eq!(state::label(&review).1, pal().amber);
    review.reviewed = true;
    assert_eq!(state::label(&review).1, pal().green);
}

#[test]
fn a_failure_shows_the_first_line_of_its_reason() {
    let failed = task(State::Failed("the build broke\nat line 3".into()));
    assert_eq!(state::label(&failed).1, pal().error);
    assert_eq!(state::remark(&failed).as_deref(), Some("the build broke"));
}

#[test]
fn resolved_conflicts_read_as_done() {
    let done = task(State::Conflicts(Vec::new()));
    let open = task(State::Conflicts(vec!["src/lib.rs".into()]));
    assert_eq!(state::label(&done).1, pal().green);
    assert_eq!(state::label(&open).1, pal().amber);
    assert_ne!(state::label(&done).0, state::label(&open).0);
}

#[test]
fn states_that_wait_for_the_person_say_what_comes_next() {
    let mut review = task(State::Review);
    let unseen = state::hint(&review);
    assert!(unseen.is_some());
    review.reviewed = true;
    assert!(state::hint(&review).is_some_and(|hint| Some(hint) != unseen));
    assert!(state::hint(&task(State::Queued)).is_some());
    assert!(state::hint(&task(State::Conflicts(vec!["a.rs".into()]))).is_some());
    assert_eq!(state::hint(&task(State::Working)), None);
}

#[test]
fn a_time_is_in_minutes_once_it_is_one() {
    use std::time::Duration;
    assert_eq!(state::minutes(Duration::ZERO), "1 s");
    assert_eq!(state::minutes(Duration::from_secs(59)), "59 s");
    assert_eq!(state::minutes(Duration::from_secs(380)), "6 min");
}

#[test]
fn the_dots_drag_a_task_to_another_place() -> std::io::Result<()> {
    use crate::RunUiQuiet as _;
    use egui::{Event, Modifiers, PointerButton, Pos2};
    let temp = tempfile::tempdir()?;
    let file = std::path::Path::new(".neruvik/specs/plan.md");
    let whole = temp.path().join(file);
    std::fs::create_dir_all(temp.path().join(".neruvik/specs"))?;
    std::fs::write(
        &whole,
        "# Plan\n\n## Tasks\n\n- [ ] First\n- [ ] Second\n- [ ] Third\n",
    )?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, None);
    app.recent_path = None;
    app.preferences_path = None;
    app.open_project(temp.path(), &ctx);
    app.open_plan(file);
    let mut time = 0.0;
    let mut frame = |events: Vec<Event>| {
        time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 700.0))),
            time: Some(time),
            events,
            ..egui::RawInput::default()
        };
        let output = ctx.run_ui_quiet(input, |ui| {
            let ctx = ui.ctx().clone();
            app.plan_page(ui, 0, &ctx);
        });
        let place = |text: &str| {
            let shapes = output.shapes.iter();
            let mut texts = shapes.filter_map(|shape| match &shape.shape {
                egui::Shape::Text(shape) => Some(shape),
                _ => None,
            });
            let found = texts.find(|shape| shape.galley.text() == text);
            found.map_or(Pos2::ZERO, |shape| {
                shape.visual_bounding_rect().left_center()
            })
        };
        (place("First"), place("Third"))
    };
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    frame(Vec::new());
    let (first, third) = frame(Vec::new());
    assert!(third.y > first.y, "{first:?} {third:?}");
    let dots = first - vec2(44.0, 0.0);
    let to = pos2(dots.x, third.y + 12.0);
    frame(vec![Event::PointerMoved(dots)]);
    frame(vec![press(dots, true)]);
    frame(vec![Event::PointerMoved(dots + vec2(0.0, 20.0))]);
    frame(vec![Event::PointerMoved(to)]);
    frame(vec![press(to, false)]);
    let text = std::fs::read_to_string(whole)?;
    assert!(
        text.ends_with("- [ ] Second\n- [ ] Third\n- [ ] First\n"),
        "{text}"
    );
    Ok(())
}
