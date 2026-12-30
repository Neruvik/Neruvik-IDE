use super::*;
use crate::theme;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use std::cell::Cell;

fn harness<'a>(mut windows: impl FnMut(&Context) + 'a) -> Harness<'a> {
    let mut harness = Harness::builder()
        .with_size(vec2(900.0, 600.0))
        .build_ui(move |ui| {
            theme::apply(ui.ctx(), "material");
            windows(ui.ctx());
        });
    harness.run_steps(4);
    harness
}

fn area(harness: &Harness<'_>, id: &str) -> Rect {
    let area = harness
        .ctx
        .memory(|memory| memory.area_rect(Id::unique(id)));
    area.expect("the window is open")
}

fn drag(harness: &mut Harness<'_>, from: Pos2, to: Pos2) {
    harness.drag_at(from);
    harness.run_steps(2);
    harness.hover_at(to);
    harness.run_steps(2);
    harness.drop_at(to);
    harness.run_steps(2);
}

#[test]
fn the_title_is_at_the_left_and_the_button_at_the_right_closes() {
    let open = Cell::new(true);
    let harness_open = &open;
    let mut harness = harness(move |ctx| {
        let mut open = harness_open.get();
        ToolWindow::new("shelves", "Shelves", 400.0)
            .beside("3")
            .show(ctx, &mut open, |ui| ui.label("Content"));
        harness_open.set(open);
    });
    let close = harness.get_by_label("Close").rect();
    let content = harness.get_by_label("Content").rect();
    let window = area(&harness, "shelves");
    assert_eq!(
        harness
            .get_by_role(egui::accesskit::Role::Pane)
            .accesskit_node()
            .label()
            .as_deref(),
        Some("Shelves")
    );
    assert!((window.width() - 402.0).abs() <= 2.0, "{window}");
    assert!((window.center().x - 450.0).abs() <= 1.0, "in the middle");
    assert!((window.right() - close.right() - 9.0).abs() <= 1.0);
    assert!((content.left() - window.left() - 17.0).abs() <= 1.0);
    assert!(content.top() > close.bottom());
    harness.get_by_label("Close").click();
    harness.run_steps(3);
    assert!(harness.query_by_label("Content").is_none());
    drop(harness);
    assert!(!open.get());
}

#[test]
fn it_moves_by_its_header_and_opens_again_where_it_was() {
    let open = Cell::new(true);
    let shown = &open;
    let mut harness = harness(move |ctx| {
        let mut open = shown.get();
        ToolWindow::new("shelves", "Shelves", 400.0)
            .top(98.0)
            .show(ctx, &mut open, |ui| ui.label("Content"));
    });
    let window = |harness: &Harness<'_>| area(harness, "shelves");
    let before = window(&harness);
    let grab = before.min + vec2(120.0, 20.0);
    drag(&mut harness, grab, grab + vec2(60.0, 90.0));
    let moved = window(&harness);
    assert!(
        (moved.min - before.min - vec2(60.0, 90.0)).length() < 8.0,
        "{before} {moved}"
    );
    open.set(false);
    harness.run_steps(3);
    open.set(true);
    harness.run_steps(3);
    assert!((window(&harness).min - moved.min).length() < 1.0);
}

#[test]
fn a_wide_window_fits_a_narrow_app() {
    let harness = harness(|ctx| {
        ToolWindow::new(
            "search",
            "A title that is too long for this window ".repeat(4),
            2000.0,
        )
        .show(ctx, &mut true, |ui| {
            footer(ui, |ui| ui.label("Enter opens"))
        });
    });
    let window = area(&harness, "search");
    assert!(window.left() >= 0.0 && window.right() <= 900.0, "{window}");
    let close = harness.get_by_label("Close").rect();
    assert!(window.contains_rect(close), "{window} {close}");
}

#[test]
fn what_belongs_to_the_caret_opens_below_it() {
    let harness = harness(|ctx| {
        let caret = pos2(200.0, 150.0);
        ToolWindow::new("docs", "Documentation", 300.0)
            .caret(caret)
            .show(ctx, &mut true, |ui| ui.label("Content"));
    });
    let window = area(&harness, "docs");
    assert!((window.min - pos2(200.0, 154.0)).length() < 2.0, "{window}");
}
