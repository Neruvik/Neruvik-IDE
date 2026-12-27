//! The marks of the results, drawn as lines. Each state has its own shape, so that the color is
//! not all there is.

use crate::testing::Status;
use crate::{Color32, Stroke, Ui, pal};
use egui::{Pos2, Rect, Response, Role, Sense, Shape, Vec2, WidgetInfo, pos2, vec2};
use std::f32::consts::TAU;

const STROKE: f32 = 1.5;

fn line(ui: &Ui, center: Pos2, points: &[(f32, f32)], color: Color32) {
    let points = points.iter().map(|(x, y)| center + vec2(*x, *y));
    let shape = Shape::line(points.collect(), Stroke::new(STROKE, color));
    ui.painter().add(shape);
}

/// A part of a circle, from and to in turns.
fn arc(ui: &Ui, center: Pos2, radius: f32, (from, to): (f32, f32), color: Color32) {
    let points = (0..=12).map(|step| {
        let turn = from + (to - from) * step as f32 / 12.0;
        center + Vec2::angled(turn * TAU) * radius
    });
    let shape = Shape::line(points.collect(), Stroke::new(STROKE, color));
    ui.painter().add(shape);
}

pub(super) fn color(status: Status) -> Color32 {
    match status {
        Status::Passed => pal().green,
        Status::Warned | Status::Risky => pal().amber,
        Status::Failed | Status::Errored => pal().error,
        Status::Running => pal().accent,
        Status::Skipped | Status::Incomplete | Status::Unknown => pal().muted,
    }
}

/// Paints the mark of a state, about 13 points wide at a scale of 1.
pub(super) fn paint(ui: &Ui, center: Pos2, scale: f32, status: Status, color: Color32) {
    let scaled = |points: &[(f32, f32)]| -> Vec<(f32, f32)> {
        points.iter().map(|(x, y)| (x * scale, y * scale)).collect()
    };
    let radius = 6.0 * scale;
    let ring = || {
        let stroke = Stroke::new(STROKE, color);
        ui.painter().circle_stroke(center, radius, stroke);
    };
    match status {
        Status::Passed => {
            let tick = scaled(&[(-5.0, 0.2), (-1.7, 3.6), (5.0, -3.6)]);
            line(ui, center, &tick, color);
        }
        Status::Failed => {
            line(ui, center, &scaled(&[(-4.0, -4.0), (4.0, 4.0)]), color);
            line(ui, center, &scaled(&[(4.0, -4.0), (-4.0, 4.0)]), color);
        }
        Status::Errored | Status::Warned | Status::Risky => {
            ring();
            line(ui, center, &scaled(&[(0.0, -3.2), (0.0, 0.8)]), color);
            ui.painter()
                .circle_filled(center + vec2(0.0, 3.0 * scale), 0.9 * scale, color);
        }
        Status::Skipped => {
            ring();
            line(ui, center, &scaled(&[(-2.2, 2.2), (2.2, -2.2)]), color);
        }
        Status::Incomplete => {
            ring();
            for x in [-2.6, 0.0, 2.6] {
                ui.painter()
                    .circle_filled(center + vec2(x, 0.0) * scale, 0.8 * scale, color);
            }
        }
        Status::Running => {
            let time = ui.input(|input| input.time);
            #[expect(clippy::cast_possible_truncation, reason = "a part of one turn")]
            let turn = time.rem_euclid(1.0) as f32;
            arc(ui, center, radius - 0.6, (turn, turn + 0.75), color);
            let soon = std::time::Duration::from_millis(50);
            ui.ctx().request_repaint_after(soon);
        }
        Status::Unknown => {
            for part in 0..8 {
                let start = part as f32 / 8.0;
                arc(ui, center, radius, (start, start + 0.07), color);
            }
        }
    }
}

/// The mark of a state, with its name for screen readers.
pub(super) fn show(ui: &mut Ui, status: Status) {
    let (rect, response) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
    paint(ui, rect.center(), 1.0, status, color(status));
    let name = status.name();
    response.widget_info(|| WidgetInfo::labeled(Role::Image, true, &*name));
    response.on_hover_text(&*name);
}

/// What the buttons show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Icon {
    Run,
    RunFailed,
    Stop,
    Up,
    Down,
    Structure,
    Directory,
    Open,
    Agent,
    Copy,
    Search,
}

pub(super) fn icon(ui: &Ui, center: Pos2, icon: Icon, color: Color32) {
    let stroke = Stroke::new(STROKE, color);
    let draw = |points: &[(f32, f32)]| line(ui, center, points, color);
    let square = |x: f32, y: f32, width: f32, height: f32| {
        let rect = Rect::from_center_size(center + vec2(x, y), vec2(width, height));
        let middle = egui::StrokeKind::Middle;
        ui.painter().rect_stroke(rect, 1.5, stroke, middle);
    };
    match icon {
        Icon::Run => {
            let points = [(-3.5, -5.0), (5.0, 0.0), (-3.5, 5.0)];
            let points = points.map(|(x, y)| center + vec2(x, y)).to_vec();
            ui.painter().add(Shape::closed_line(points, stroke));
        }
        Icon::RunFailed => {
            arc(ui, center, 5.0, (0.6, 1.42), color);
            draw(&[(-5.2, -5.2), (-5.2, -1.8), (-1.8, -1.8)]);
        }
        Icon::Stop => square(0.0, 0.0, 11.0, 11.0),
        Icon::Up => {
            draw(&[(0.0, 5.0), (0.0, -5.0)]);
            draw(&[(-4.0, -1.0), (0.0, -5.0), (4.0, -1.0)]);
        }
        Icon::Down => {
            draw(&[(0.0, -5.0), (0.0, 5.0)]);
            draw(&[(-4.0, 1.0), (0.0, 5.0), (4.0, 1.0)]);
        }
        Icon::Structure => {
            draw(&[(-6.0, -4.5), (6.0, -4.5)]);
            draw(&[(-4.0, -4.5), (-4.0, 4.5), (-1.0, 4.5)]);
            draw(&[(-4.0, 0.0), (-1.0, 0.0)]);
            draw(&[(1.0, 0.0), (6.0, 0.0)]);
            draw(&[(1.0, 4.5), (6.0, 4.5)]);
        }
        Icon::Directory => {
            draw(&[(-5.5, -5.5), (-5.5, 3.5), (-1.5, 3.5)]);
            draw(&[(-5.5, -3.0), (-1.5, -3.0)]);
            square(2.5, -3.0, 6.0, 4.5);
            square(2.5, 3.5, 6.0, 4.5);
        }
        Icon::Open => {
            draw(&[
                (1.5, -6.0),
                (-4.5, -6.0),
                (-4.5, 6.0),
                (4.5, 6.0),
                (4.5, -3.0),
                (1.5, -6.0),
            ]);
            draw(&[(-0.8, -0.8), (-2.4, 1.0), (-0.8, 2.8)]);
            draw(&[(0.8, -0.8), (2.4, 1.0), (0.8, 2.8)]);
        }
        Icon::Agent => {
            let star = |at: Pos2, size: f32| {
                let points = (0..8).map(|step| {
                    let radius = if step % 2 == 0 { size } else { size * 0.32 };
                    at + Vec2::angled(step as f32 / 8.0 * TAU) * radius
                });
                let shape = Shape::closed_line(points.collect(), Stroke::new(1.2_f32, color));
                ui.painter().add(shape);
            };
            star(center + vec2(-1.0, 1.0), 5.5);
            star(center + vec2(4.8, -4.6), 2.2);
        }
        Icon::Copy => {
            square(1.5, 1.5, 8.0, 8.0);
            draw(&[
                (-4.5, 2.0),
                (-5.5, 2.0),
                (-5.5, -5.5),
                (2.0, -5.5),
                (2.0, -4.5),
            ]);
        }
        Icon::Search => {
            ui.painter()
                .circle_stroke(center + vec2(-1.0, -1.0), 4.0, stroke);
            draw(&[(2.0, 2.0), (5.0, 5.0)]);
        }
    }
}

/// A button that is only an icon, with its name for screen readers.
pub(super) fn tool(
    ui: &mut Ui,
    what: Icon,
    label: &str,
    (enabled, color): (bool, Color32),
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(28.0, 28.0), sense);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    frame(ui, rect, &response, enabled);
    let color = if enabled {
        color
    } else {
        pal().muted.gamma_multiply(0.55)
    };
    icon(ui, rect.center(), what, color);
    response.on_hover_text(label)
}

/// The place of the pointer or the keys.
fn frame(ui: &Ui, rect: Rect, response: &Response, enabled: bool) {
    if enabled && response.hovered() {
        ui.painter().rect_filled(rect, 6.0, pal().hover);
    }
    if response.has_focus() {
        let stroke = Stroke::new(1.0_f32, pal().accent);
        let inside = egui::StrokeKind::Inside;
        ui.painter().rect_stroke(rect, 6.0, stroke, inside);
    }
}

/// A button with an icon and a text, or only the icon where there is little room. `name` is for
/// screen readers.
pub(super) fn button(
    ui: &mut Ui,
    (what, text, name): (Icon, &str, &str),
    (enabled, color): (bool, Color32),
    roomy: bool,
) -> Response {
    if !roomy {
        return tool(ui, what, name, (enabled, color));
    }
    let ink = if enabled { pal().ink } else { pal().muted };
    let font = egui::FontId::proportional(12.5);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, ink);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let size = vec2(galley.size().x + 40.0, 28.0);
    let (rect, response) = ui.allocate_exact_size(size, sense);
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    let stroke = Stroke::new(1.0_f32, pal().line);
    let inside = egui::StrokeKind::Inside;
    ui.painter().rect(rect, 6.0, pal().card, stroke, inside);
    frame(ui, rect, &response, enabled);
    let color = if enabled { color } else { pal().muted };
    icon(ui, rect.left_center() + vec2(17.0, 0.0), what, color);
    let at = pos2(rect.left() + 29.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, ink);
    response
}
