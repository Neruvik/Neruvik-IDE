//! The small icons beside menu entries and in dialogs, drawn as lines so they take the color
//! of the text and need no image files.

use egui::{Color32, Pos2, Rect, Shape, Stroke, Ui, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MenuIcon {
    FilePlus,
    FolderPlus,
    Folder,
    Scissors,
    Copy,
    Paste,
    Trash,
    Refresh,
    ArrowUp,
    ArrowUpFromLine,
    X,
    CircleAlert,
    Cloud,
    GitBranch,
    GitMerge,
    GitRebase,
    ShieldCheck,
}

/// The icons are drawn on a 16 by 16 grid and scaled to the rectangle.
struct Canvas<'a> {
    ui: &'a Ui,
    rect: Rect,
    stroke: Stroke,
}

impl Canvas<'_> {
    fn point(&self, x: f32, y: f32) -> Pos2 {
        self.rect.min + vec2(x, y) * (self.rect.width() / 16.0)
    }

    fn line(&self, points: &[(f32, f32)]) {
        let points = points.iter().map(|(x, y)| self.point(*x, *y)).collect();
        self.ui.painter().add(Shape::line(points, self.stroke));
    }

    fn closed(&self, points: &[(f32, f32)]) {
        let points = points.iter().map(|(x, y)| self.point(*x, *y)).collect();
        self.ui
            .painter()
            .add(Shape::closed_line(points, self.stroke));
    }

    fn rect(&self, min: (f32, f32), max: (f32, f32), radius: f32) {
        let rect = Rect::from_min_max(self.point(min.0, min.1), self.point(max.0, max.1));
        self.ui.painter().rect_stroke(
            rect,
            radius * self.rect.width() / 16.0,
            self.stroke,
            egui::StrokeKind::Inside,
        );
    }

    fn circle(&self, center: (f32, f32), radius: f32) {
        self.ui.painter().circle_stroke(
            self.point(center.0, center.1),
            radius * self.rect.width() / 16.0,
            self.stroke,
        );
    }

    /// An arc of the circle at `center`, from `from` to `to` degrees.
    fn arc(&self, center: (f32, f32), radius: f32, from: f32, to: f32) {
        let steps = 24;
        let points: Vec<(f32, f32)> = (0..=steps)
            .map(|step| {
                let angle = (from + (to - from) * step as f32 / steps as f32).to_radians();
                (
                    center.0 + radius * angle.cos(),
                    center.1 + radius * angle.sin(),
                )
            })
            .collect();
        self.line(&points);
    }
}

fn file(canvas: &Canvas<'_>) {
    canvas.line(&[
        (9.5, 1.5),
        (3.5, 1.5),
        (3.5, 14.5),
        (12.5, 14.5),
        (12.5, 4.5),
        (9.5, 1.5),
    ]);
    canvas.line(&[(9.5, 1.5), (9.5, 4.5), (12.5, 4.5)]);
}

fn folder(canvas: &Canvas<'_>) {
    canvas.closed(&[
        (1.5, 3.5),
        (6.0, 3.5),
        (7.5, 5.0),
        (14.5, 5.0),
        (14.5, 13.0),
        (1.5, 13.0),
    ]);
}

/// Draw `icon` in `rect`.
pub(crate) fn paint(ui: &Ui, rect: Rect, icon: MenuIcon, color: Color32) {
    let canvas = Canvas {
        ui,
        rect,
        stroke: Stroke::new(1.25_f32, color),
    };
    match icon {
        MenuIcon::FilePlus => {
            file(&canvas);
            canvas.line(&[(8.0, 7.5), (8.0, 12.5)]);
            canvas.line(&[(5.5, 10.0), (10.5, 10.0)]);
        }
        MenuIcon::FolderPlus => {
            folder(&canvas);
            canvas.line(&[(8.0, 7.2), (8.0, 11.2)]);
            canvas.line(&[(6.0, 9.2), (10.0, 9.2)]);
        }
        MenuIcon::Folder => {
            canvas.line(&[
                (1.5, 13.0),
                (1.5, 3.5),
                (6.0, 3.5),
                (7.5, 5.0),
                (12.5, 5.0),
                (12.5, 7.0),
            ]);
            canvas.closed(&[(3.2, 13.0), (5.0, 7.0), (15.0, 7.0), (13.2, 13.0)]);
        }
        MenuIcon::Scissors => {
            canvas.circle((4.0, 4.0), 2.0);
            canvas.circle((4.0, 12.0), 2.0);
            canvas.line(&[(5.6, 5.4), (13.5, 12.5)]);
            canvas.line(&[(5.6, 10.6), (13.5, 3.5)]);
        }
        MenuIcon::Copy => {
            canvas.rect((5.5, 5.5), (14.0, 14.0), 1.5);
            canvas.line(&[(2.5, 10.5), (2.5, 2.5), (10.5, 2.5), (10.5, 4.0)]);
        }
        MenuIcon::Paste => {
            canvas.rect((3.0, 3.0), (13.0, 14.5), 1.5);
            canvas.rect((5.5, 1.5), (10.5, 4.5), 1.0);
            canvas.line(&[(6.0, 8.5), (10.0, 8.5)]);
            canvas.line(&[(6.0, 11.5), (10.0, 11.5)]);
        }
        MenuIcon::Trash => {
            canvas.line(&[(2.5, 4.5), (13.5, 4.5)]);
            canvas.line(&[(6.0, 4.5), (6.0, 2.5), (10.0, 2.5), (10.0, 4.5)]);
            canvas.line(&[(3.5, 4.5), (4.5, 14.0), (11.5, 14.0), (12.5, 4.5)]);
            canvas.line(&[(6.5, 7.0), (6.5, 11.5)]);
            canvas.line(&[(9.5, 7.0), (9.5, 11.5)]);
        }
        MenuIcon::Refresh => {
            canvas.arc((8.0, 8.0), 5.5, 20.0, 300.0);
            canvas.line(&[(13.2, 2.8), (13.4, 6.4), (9.8, 6.2)]);
        }
        MenuIcon::ArrowUp => {
            canvas.line(&[(3.5, 7.0), (8.0, 2.5), (12.5, 7.0)]);
            canvas.line(&[(8.0, 2.5), (8.0, 13.5)]);
        }
        MenuIcon::ArrowUpFromLine => {
            canvas.line(&[(3.5, 6.0), (8.0, 1.5), (12.5, 6.0)]);
            canvas.line(&[(8.0, 1.5), (8.0, 11.5)]);
            canvas.line(&[(3.5, 14.5), (12.5, 14.5)]);
        }
        MenuIcon::X => {
            canvas.line(&[(4.0, 4.0), (12.0, 12.0)]);
            canvas.line(&[(12.0, 4.0), (4.0, 12.0)]);
        }
        MenuIcon::CircleAlert => {
            canvas.circle((8.0, 8.0), 6.5);
            canvas.line(&[(8.0, 4.8), (8.0, 8.5)]);
            canvas.line(&[(8.0, 11.0), (8.0, 11.1)]);
        }
        MenuIcon::Cloud => {
            canvas.arc((4.5, 10.0), 2.5, 90.0, 270.0);
            canvas.arc((8.0, 7.5), 3.5, 180.0, 360.0);
            canvas.arc((11.5, 10.0), 2.5, -90.0, 90.0);
            canvas.line(&[(4.5, 12.5), (11.5, 12.5)]);
        }
        MenuIcon::GitBranch => {
            canvas.circle((4.5, 3.5), 1.7);
            canvas.circle((4.5, 12.5), 1.7);
            canvas.circle((11.5, 5.5), 1.7);
            canvas.line(&[(4.5, 5.2), (4.5, 10.8)]);
            canvas.line(&[(11.5, 7.2), (11.0, 9.0), (8.0, 10.0), (4.5, 10.5)]);
        }
        MenuIcon::GitMerge => {
            canvas.circle((4.0, 4.0), 1.7);
            canvas.circle((12.0, 12.0), 1.7);
            canvas.line(&[
                (4.0, 5.7),
                (4.0, 8.0),
                (4.6, 10.4),
                (6.5, 11.6),
                (10.3, 12.0),
            ]);
        }
        MenuIcon::GitRebase => {
            canvas.circle((3.5, 3.5), 1.7);
            canvas.circle((3.5, 12.5), 1.7);
            canvas.circle((12.5, 12.5), 1.7);
            canvas.line(&[(3.5, 5.2), (3.5, 10.8)]);
            canvas.line(&[(8.0, 2.0), (10.5, 4.0), (8.0, 6.0)]);
            canvas.line(&[(10.5, 4.0), (11.5, 4.0), (12.5, 5.0), (12.5, 10.8)]);
        }
        MenuIcon::ShieldCheck => {
            canvas.closed(&[
                (8.0, 1.5),
                (13.0, 3.5),
                (13.0, 8.0),
                (8.0, 14.5),
                (3.0, 8.0),
                (3.0, 3.5),
            ]);
            canvas.line(&[(5.8, 8.0), (7.3, 9.5), (10.3, 6.5)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;

    #[test]
    fn every_icon_draws_something_inside_its_box() {
        let icons = [
            MenuIcon::FilePlus,
            MenuIcon::FolderPlus,
            MenuIcon::Folder,
            MenuIcon::Scissors,
            MenuIcon::Copy,
            MenuIcon::Paste,
            MenuIcon::Trash,
            MenuIcon::Refresh,
            MenuIcon::ArrowUp,
            MenuIcon::ArrowUpFromLine,
            MenuIcon::X,
            MenuIcon::CircleAlert,
            MenuIcon::Cloud,
            MenuIcon::GitBranch,
            MenuIcon::GitMerge,
            MenuIcon::GitRebase,
            MenuIcon::ShieldCheck,
        ];
        let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), vec2(16.0, 16.0));
        for icon in icons {
            let ctx = egui::Context::default();
            let output = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
                paint(ui, rect, icon, Color32::WHITE);
            });
            let drawn = output
                .shapes
                .iter()
                .map(|shape| shape.shape.visual_bounding_rect())
                .filter(Rect::is_positive)
                .fold(Rect::NOTHING, Rect::union);
            assert!(drawn.is_positive(), "{icon:?} drew nothing");
            assert!(
                rect.expand(1.5).contains_rect(drawn),
                "{icon:?} spills out of its box: {drawn:?}"
            );
        }
    }
}
