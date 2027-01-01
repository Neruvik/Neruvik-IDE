//! The small icons beside menu entries, in buttons and in dialogs, drawn as lines so they take
//! the color of the text and need no image files.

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
    CircleX,
    CircleInfo,
    CircleCheck,
    Cloud,
    GitBranch,
    GitMerge,
    GitRebase,
    ShieldCheck,
    ShieldAlert,
    GitCompare,
    GitCompareArrows,
    GitCommit,
    Undo,
    Squash,
    Pencil,
    Tag,
    GitBranchPlus,
    Reset,
    FileDiff,
    ClipboardCopy,
    Check,
    Play,
    PlayFailed,
    Stop,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Structure,
    Directory,
    OpenFile,
    Sparkles,
    Search,
    Dots,
    Locate,
    Maximize,
    Restore,
    Plus,
    PlayInBackground,
    /// Starts something again that runs.
    Again,
    Warning,
    Shelves,
    /// The agent, in the title bar and its menus.
    Agent,
    List,
    Filter,
    ExpandAll,
    CollapseAll,
    Share,
    SwapVertical,
    SwapHorizontal,
    Minus,
    OpenElsewhere,
    PullLeft,
    PullRight,
    Enter,
    ChevronUp,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    /// A window that is divided, and one that is crossed out.
    SplitRight,
    SplitDown,
    ClosePane,
    /// A window with a panel at its right edge.
    PanelRight,
    Pin,
    Layers,
    /// What was done before: a clock.
    History,
    /// Puts a text where the caret is.
    InsertText,
    /// A command typed after a slash.
    Slash,
    Eye,
    Database,
    /// A table, and its columns.
    Table,
    Columns,
    Key,
    /// A relation between two tables.
    Link,
    /// Nothing can be changed.
    Lock,
    /// The debugger, and how it goes on.
    Bug,
    Pause,
    StepOver,
    StepInto,
    StepOut,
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

    fn dot(&self, center: (f32, f32), radius: f32) {
        self.ui.painter().circle_filled(
            self.point(center.0, center.1),
            radius * self.rect.width() / 16.0,
            self.stroke.color,
        );
    }

    /// The triangle that stands for running.
    fn triangle(&self, points: [(f32, f32); 3]) {
        let points = points.map(|(x, y)| self.point(x, y)).to_vec();
        let shape = Shape::convex_polygon(points, self.stroke.color, Stroke::NONE);
        self.ui.painter().add(shape);
    }

    /// A star with four points.
    fn star(&self, center: (f32, f32), size: f32) {
        let points: Vec<_> = (0..8)
            .map(|step| {
                let radius = if step % 2 == 0 { size } else { size * 0.32 };
                let at = radius * egui::Vec2::angled(step as f32 * std::f32::consts::FRAC_PI_4);
                (center.0 + at.x, center.1 + at.y)
            })
            .collect();
        self.closed(&points);
    }

    /// A star with four points and hollow sides.
    fn spark(&self) {
        let tips = [(8.0, 2.2), (13.8, 8.0), (8.0, 13.8), (2.2, 8.0), (8.0, 2.2)];
        let mut points = Vec::new();
        for pair in tips.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            for step in 0_u8..8 {
                let at = f32::from(step) / 8.0;
                // The curve bends towards a point near the middle of the star.
                let bend = |from: f32, to: f32| {
                    let middle = 8.0 + 0.18 * (from + to - 16.0);
                    (1.0 - at).powi(2) * from + 2.0 * at * (1.0 - at) * middle + at * at * to
                };
                points.push((bend(from.0, to.0), bend(from.1, to.1)));
            }
        }
        self.closed(&points);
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

/// A shield with a tick, or with an exclamation mark.
fn paint_shield(canvas: &Canvas<'_>, icon: MenuIcon) {
    canvas.closed(&[
        (8.0, 1.5),
        (13.0, 3.5),
        (13.0, 8.0),
        (8.0, 14.5),
        (3.0, 8.0),
        (3.0, 3.5),
    ]);
    if icon == MenuIcon::ShieldCheck {
        canvas.line(&[(5.8, 8.0), (7.3, 9.5), (10.3, 6.5)]);
    } else {
        canvas.line(&[(8.0, 4.8), (8.0, 8.0)]);
        canvas.line(&[(8.0, 10.2), (8.0, 10.6)]);
    }
}

/// The icons of the commit menu and the rebase dialog.
fn paint_history(canvas: &Canvas<'_>, icon: MenuIcon) {
    match icon {
        MenuIcon::GitCompare => {
            canvas.circle((4.0, 3.5), 1.7);
            canvas.circle((12.0, 12.5), 1.7);
            canvas.line(&[(4.0, 5.2), (4.0, 12.5), (9.0, 12.5)]);
            canvas.line(&[(12.0, 10.8), (12.0, 3.5), (7.0, 3.5)]);
            canvas.line(&[(8.5, 1.8), (7.0, 3.5), (8.5, 5.2)]);
        }
        MenuIcon::GitCompareArrows => {
            canvas.circle((4.0, 3.5), 1.7);
            canvas.circle((12.0, 12.5), 1.7);
            canvas.line(&[(4.0, 5.2), (4.0, 12.5), (9.0, 12.5)]);
            canvas.line(&[(12.0, 10.8), (12.0, 3.5), (7.0, 3.5)]);
            canvas.line(&[(7.5, 10.8), (9.2, 12.5), (7.5, 14.2)]);
            canvas.line(&[(8.5, 1.8), (7.0, 3.5), (8.5, 5.2)]);
        }
        MenuIcon::GitCommit => {
            canvas.circle((8.0, 8.0), 2.6);
            canvas.line(&[(1.5, 8.0), (5.4, 8.0)]);
            canvas.line(&[(10.6, 8.0), (14.5, 8.0)]);
        }
        MenuIcon::Undo => {
            canvas.line(&[(5.5, 3.5), (2.5, 6.5), (5.5, 9.5)]);
            canvas.line(&[
                (2.5, 6.5),
                (10.0, 6.5),
                (13.5, 8.5),
                (13.5, 11.0),
                (11.0, 13.0),
                (7.0, 13.0),
            ]);
        }
        MenuIcon::Squash => {
            canvas.rect((1.5, 1.5), (6.5, 6.5), 1.0);
            canvas.rect((9.5, 9.5), (14.5, 14.5), 1.0);
            canvas.line(&[(9.5, 4.0), (12.0, 4.0), (12.0, 7.0)]);
            canvas.line(&[(6.5, 12.0), (4.0, 12.0), (4.0, 9.0)]);
            canvas.line(&[(10.5, 5.5), (12.0, 7.2), (13.5, 5.5)]);
            canvas.line(&[(2.5, 10.5), (4.0, 8.8), (5.5, 10.5)]);
        }
        MenuIcon::Pencil => {
            canvas.closed(&[
                (11.0, 2.0),
                (14.0, 5.0),
                (5.0, 14.0),
                (1.8, 14.2),
                (2.0, 11.0),
            ]);
            canvas.line(&[(9.0, 4.0), (12.0, 7.0)]);
        }
        MenuIcon::Tag => {
            canvas.closed(&[(1.5, 2.0), (8.5, 2.0), (14.5, 8.0), (8.0, 14.5), (1.5, 8.0)]);
            canvas.circle((5.0, 5.5), 1.0);
        }
        MenuIcon::GitBranchPlus => {
            canvas.circle((4.5, 3.5), 1.7);
            canvas.circle((4.5, 12.5), 1.7);
            canvas.circle((11.5, 4.5), 1.7);
            canvas.line(&[(4.5, 5.2), (4.5, 10.8)]);
            canvas.line(&[(11.5, 6.2), (10.8, 8.2), (8.0, 9.0), (4.8, 9.6)]);
            canvas.line(&[(12.0, 11.0), (12.0, 15.0)]);
            canvas.line(&[(10.0, 13.0), (14.0, 13.0)]);
        }
        MenuIcon::Reset => {
            canvas.arc((8.5, 8.5), 5.5, -240.0, 40.0);
            canvas.line(&[(2.0, 2.5), (2.6, 6.2), (6.2, 5.8)]);
        }
        MenuIcon::FileDiff => {
            file(canvas);
            canvas.line(&[(8.0, 6.8), (8.0, 10.2)]);
            canvas.line(&[(6.3, 8.5), (9.7, 8.5)]);
            canvas.line(&[(6.3, 12.0), (9.7, 12.0)]);
        }
        MenuIcon::ClipboardCopy => {
            canvas.rect((3.0, 3.0), (13.0, 14.5), 1.5);
            canvas.rect((5.5, 1.5), (10.5, 4.5), 1.0);
            canvas.line(&[(10.0, 9.5), (6.0, 9.5)]);
            canvas.line(&[(7.5, 8.0), (6.0, 9.5), (7.5, 11.0)]);
        }
        MenuIcon::Check => {
            canvas.line(&[(3.0, 8.5), (6.5, 12.0), (13.0, 4.5)]);
        }
        MenuIcon::Cloud => {
            canvas.arc((4.5, 10.0), 2.5, 90.0, 270.0);
            canvas.arc((8.0, 7.5), 3.5, 180.0, 360.0);
            canvas.arc((11.5, 10.0), 2.5, -90.0, 90.0);
            canvas.line(&[(4.5, 12.5), (11.5, 12.5)]);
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
        MenuIcon::ShieldCheck | MenuIcon::ShieldAlert => paint_shield(canvas, icon),
        _ => {}
    }
}

/// The icons of buttons.
fn paint_action(canvas: &Canvas<'_>, icon: MenuIcon) {
    match icon {
        MenuIcon::Play => canvas.triangle([(4.8, 3.0), (12.8, 8.0), (4.8, 13.0)]),
        MenuIcon::PlayInBackground => {
            canvas.triangle([(2.0, 4.0), (8.0, 8.0), (2.0, 12.0)]);
            canvas.triangle([(8.0, 4.0), (14.0, 8.0), (8.0, 12.0)]);
        }
        MenuIcon::PlayFailed => {
            canvas.arc((8.0, 8.0), 5.0, 216.0, 511.0);
            canvas.line(&[(2.8, 2.8), (2.8, 6.2), (6.2, 6.2)]);
        }
        MenuIcon::Stop => {
            let square = Rect::from_min_max(canvas.point(3.6, 3.6), canvas.point(12.4, 12.4));
            let painter = canvas.ui.painter();
            painter.rect_filled(square, 2.0, canvas.stroke.color);
        }
        MenuIcon::ArrowDown => {
            canvas.line(&[(3.5, 9.0), (8.0, 13.5), (12.5, 9.0)]);
            canvas.line(&[(8.0, 13.5), (8.0, 2.5)]);
        }
        MenuIcon::ArrowLeft => {
            canvas.line(&[(7.0, 3.5), (2.5, 8.0), (7.0, 12.5)]);
            canvas.line(&[(2.5, 8.0), (13.5, 8.0)]);
        }
        MenuIcon::ArrowRight => {
            canvas.line(&[(9.0, 3.5), (13.5, 8.0), (9.0, 12.5)]);
            canvas.line(&[(13.5, 8.0), (2.5, 8.0)]);
        }
        MenuIcon::OpenFile => {
            file(canvas);
            canvas.line(&[(7.2, 7.2), (5.6, 9.0), (7.2, 10.8)]);
            canvas.line(&[(8.8, 7.2), (10.4, 9.0), (8.8, 10.8)]);
        }
        MenuIcon::Sparkles => {
            canvas.star((7.0, 9.0), 5.5);
            canvas.star((12.8, 3.4), 2.2);
        }
        MenuIcon::Search => {
            canvas.circle((7.0, 7.0), 4.1);
            canvas.line(&[(10.0, 10.0), (13.2, 13.2)]);
        }
        MenuIcon::Dots => {
            for x in [4.0, 8.0, 12.0] {
                canvas.dot((x, 8.0), 1.0);
            }
        }
        MenuIcon::Plus => {
            canvas.line(&[(8.0, 3.0), (8.0, 13.0)]);
            canvas.line(&[(3.0, 8.0), (13.0, 8.0)]);
        }
        MenuIcon::Again => {
            canvas.arc((8.0, 8.0), 4.8, 0.0, 313.0);
            canvas.line(&[(12.9, 2.4), (12.9, 5.3), (10.0, 5.3)]);
        }
        MenuIcon::Warning => {
            canvas.closed(&[(8.0, 2.8), (13.8, 13.0), (2.2, 13.0)]);
            canvas.line(&[(8.0, 6.8), (8.0, 9.5)]);
            canvas.dot((8.0, 11.3), 0.8);
        }
        MenuIcon::CircleInfo => {
            canvas.circle((8.0, 8.0), 6.0);
            canvas.dot((8.0, 5.3), 0.85);
            canvas.line(&[(8.0, 7.4), (8.0, 11.0)]);
        }
        MenuIcon::CircleCheck => {
            canvas.circle((8.0, 8.0), 6.0);
            canvas.line(&[(5.4, 8.2), (7.2, 10.0), (10.6, 6.2)]);
        }
        MenuIcon::Agent => canvas.spark(),
        _ => paint_place(canvas, icon),
    }
}

/// The icons of buttons for where something is, and how it is shown.
fn paint_place(canvas: &Canvas<'_>, icon: MenuIcon) {
    match icon {
        MenuIcon::Structure => {
            canvas.line(&[(2.0, 3.5), (14.0, 3.5)]);
            canvas.line(&[(4.0, 3.5), (4.0, 12.5), (7.0, 12.5)]);
            canvas.line(&[(4.0, 8.0), (7.0, 8.0)]);
            canvas.line(&[(9.0, 8.0), (14.0, 8.0)]);
            canvas.line(&[(9.0, 12.5), (14.0, 12.5)]);
        }
        MenuIcon::Directory => {
            canvas.line(&[(2.5, 2.5), (2.5, 11.5), (6.5, 11.5)]);
            canvas.line(&[(2.5, 5.0), (6.5, 5.0)]);
            canvas.rect((7.5, 2.7), (13.5, 7.3), 1.0);
            canvas.rect((7.5, 9.2), (13.5, 13.8), 1.0);
        }
        MenuIcon::Locate => {
            canvas.circle((8.0, 8.0), 4.8);
            canvas.line(&[(8.0, 1.0), (8.0, 5.0)]);
            canvas.line(&[(8.0, 11.0), (8.0, 15.0)]);
            canvas.line(&[(1.0, 8.0), (5.0, 8.0)]);
            canvas.line(&[(11.0, 8.0), (15.0, 8.0)]);
        }
        MenuIcon::Maximize => {
            canvas.rect((2.5, 2.5), (13.5, 13.5), 1.5);
            canvas.line(&[(2.5, 5.0), (13.5, 5.0)]);
        }
        MenuIcon::Restore => {
            canvas.rect((2.2, 5.8), (10.2, 13.8), 1.0);
            canvas.line(&[
                (5.8, 5.8),
                (5.8, 2.2),
                (13.8, 2.2),
                (13.8, 10.2),
                (10.2, 10.2),
            ]);
        }
        _ => paint_view(canvas, icon),
    }
}

/// The icons of buttons that change what a list or a diff shows, and move changes in it.
fn paint_view(canvas: &Canvas<'_>, icon: MenuIcon) {
    match icon {
        MenuIcon::List => {
            for y in [3.5, 8.0, 12.5] {
                canvas.line(&[(3.0, y), (13.5, y)]);
            }
        }
        MenuIcon::Shelves => {
            canvas.line(&[(2.5, 3.0), (2.5, 13.5), (13.5, 13.5), (13.5, 3.0)]);
            canvas.line(&[(5.0, 13.5), (5.0, 7.0), (7.5, 7.0), (7.5, 13.5)]);
            canvas.line(&[(9.0, 13.5), (9.0, 9.0), (11.5, 9.0), (11.5, 13.5)]);
        }
        MenuIcon::Filter => canvas.closed(&[
            (2.5, 3.5),
            (13.5, 3.5),
            (9.0, 8.5),
            (9.0, 13.0),
            (7.0, 13.0),
            (7.0, 8.5),
        ]),
        MenuIcon::ExpandAll => {
            canvas.line(&[(4.0, 3.0), (8.0, 6.5), (12.0, 3.0)]);
            canvas.line(&[(4.0, 9.5), (8.0, 13.0), (12.0, 9.5)]);
        }
        MenuIcon::CollapseAll => {
            canvas.line(&[(4.0, 6.5), (8.0, 3.0), (12.0, 6.5)]);
            canvas.line(&[(4.0, 13.0), (8.0, 9.5), (12.0, 13.0)]);
        }
        MenuIcon::Share => {
            canvas.line(&[(8.0, 2.5), (8.0, 10.0)]);
            canvas.line(&[(5.0, 5.5), (8.0, 2.5), (11.0, 5.5)]);
            canvas.line(&[(3.0, 8.0), (3.0, 13.5), (13.0, 13.5), (13.0, 8.0)]);
        }
        MenuIcon::SwapVertical => {
            canvas.line(&[(5.0, 13.0), (5.0, 3.0)]);
            canvas.line(&[(2.5, 5.5), (5.0, 3.0), (7.5, 5.5)]);
            canvas.line(&[(11.0, 3.0), (11.0, 13.0)]);
            canvas.line(&[(8.5, 10.5), (11.0, 13.0), (13.5, 10.5)]);
        }
        MenuIcon::SwapHorizontal => {
            canvas.line(&[(3.0, 5.0), (13.0, 5.0)]);
            canvas.line(&[(10.5, 2.5), (13.0, 5.0), (10.5, 7.5)]);
            canvas.line(&[(13.0, 11.0), (3.0, 11.0)]);
            canvas.line(&[(5.5, 8.5), (3.0, 11.0), (5.5, 13.5)]);
        }
        _ => paint_change(canvas, icon),
    }
}

/// The icons of the buttons of a diff and of conflicts.
fn paint_change(canvas: &Canvas<'_>, icon: MenuIcon) {
    match icon {
        MenuIcon::Minus => canvas.line(&[(3.0, 8.0), (13.0, 8.0)]),
        MenuIcon::OpenElsewhere => {
            canvas.line(&[
                (7.5, 4.0),
                (2.5, 4.0),
                (2.5, 13.5),
                (12.0, 13.5),
                (12.0, 8.5),
            ]);
            canvas.line(&[(7.0, 9.0), (13.5, 2.5)]);
            canvas.line(&[(9.5, 2.5), (13.5, 2.5), (13.5, 6.5)]);
        }
        MenuIcon::PullLeft => {
            canvas.line(&[(3.0, 3.5), (3.0, 12.5)]);
            canvas.line(&[(4.0, 8.0), (13.0, 8.0)]);
            canvas.line(&[(7.5, 4.5), (4.0, 8.0), (7.5, 11.5)]);
        }
        MenuIcon::PullRight => {
            canvas.line(&[(13.0, 3.5), (13.0, 12.5)]);
            canvas.line(&[(12.0, 8.0), (3.0, 8.0)]);
            canvas.line(&[(8.5, 4.5), (12.0, 8.0), (8.5, 11.5)]);
        }
        MenuIcon::Enter => {
            canvas.line(&[(13.0, 3.5), (13.0, 9.0), (3.5, 9.0)]);
            canvas.line(&[(6.5, 6.0), (3.5, 9.0), (6.5, 12.0)]);
        }
        MenuIcon::PanelRight => {
            canvas.rect((1.5, 2.5), (14.5, 13.5), 2.0);
            canvas.line(&[(10.0, 2.5), (10.0, 13.5)]);
        }
        MenuIcon::Pin => {
            canvas.line(&[(5.0, 2.0), (11.0, 2.0)]);
            canvas.line(&[
                (6.0, 2.0),
                (6.0, 6.5),
                (3.8, 9.5),
                (12.2, 9.5),
                (10.0, 6.5),
                (10.0, 2.0),
            ]);
            canvas.line(&[(8.0, 9.5), (8.0, 14.0)]);
        }
        MenuIcon::History => {
            canvas.arc((8.0, 8.0), 5.6, -150.0, 160.0);
            canvas.line(&[(2.6, 2.4), (2.6, 5.4), (5.6, 5.4)]);
            canvas.line(&[(8.0, 5.0), (8.0, 8.2), (10.2, 9.4)]);
        }
        MenuIcon::Slash => {
            canvas.rect((2.5, 2.5), (13.5, 13.5), 2.0);
            canvas.line(&[(6.2, 10.6), (9.8, 5.4)]);
        }
        _ => paint_debug(canvas, icon),
    }
}

/// The icons of the debugger.
fn paint_debug(canvas: &Canvas<'_>, icon: MenuIcon) {
    match icon {
        MenuIcon::Bug => {
            canvas.closed(&[
                (8.0, 5.0),
                (10.6, 5.8),
                (11.6, 8.2),
                (11.4, 11.0),
                (9.8, 13.2),
                (8.0, 13.8),
                (6.2, 13.2),
                (4.6, 11.0),
                (4.4, 8.2),
                (5.4, 5.8),
            ]);
            canvas.line(&[(5.8, 5.4), (6.2, 3.8), (8.0, 3.0), (9.8, 3.8), (10.2, 5.4)]);
            canvas.line(&[(8.0, 5.0), (8.0, 13.8)]);
            canvas.line(&[(1.6, 9.4), (4.4, 9.4)]);
            canvas.line(&[(11.6, 9.4), (14.4, 9.4)]);
            canvas.line(&[(2.2, 5.0), (4.8, 7.0)]);
            canvas.line(&[(13.8, 5.0), (11.2, 7.0)]);
            canvas.line(&[(2.2, 13.8), (4.9, 11.8)]);
            canvas.line(&[(13.8, 13.8), (11.1, 11.8)]);
        }
        MenuIcon::Pause => {
            canvas.rect((4.0, 3.0), (6.6, 13.0), 0.8);
            canvas.rect((9.4, 3.0), (12.0, 13.0), 0.8);
        }
        MenuIcon::StepOver => {
            canvas.arc((8.0, 9.6), 5.6, 190.0, 335.0);
            canvas.line(&[(13.9, 3.6), (13.4, 7.4), (9.8, 6.8)]);
            canvas.circle((8.0, 11.6), 1.2);
        }
        MenuIcon::StepInto => {
            canvas.line(&[(8.0, 2.0), (8.0, 9.6)]);
            canvas.line(&[(4.8, 6.6), (8.0, 9.8), (11.2, 6.6)]);
            canvas.circle((8.0, 13.0), 1.2);
        }
        MenuIcon::StepOut => {
            canvas.line(&[(8.0, 9.8), (8.0, 2.2)]);
            canvas.line(&[(4.8, 5.2), (8.0, 2.0), (11.2, 5.2)]);
            canvas.circle((8.0, 13.0), 1.2);
        }
        _ => paint_data(canvas, icon),
    }
}

/// The icons of databases, and of the parts of a window.
fn paint_data(canvas: &Canvas<'_>, icon: MenuIcon) {
    match icon {
        MenuIcon::Database => {
            canvas.arc((8.0, 5.6), 5.2, 196.0, 344.0);
            canvas.arc((8.0, 2.8), 5.2, 16.0, 164.0);
            canvas.arc((8.0, 6.6), 5.2, 16.0, 164.0);
            canvas.arc((8.0, 10.4), 5.2, 16.0, 164.0);
            canvas.line(&[(3.0, 4.2), (3.0, 11.8)]);
            canvas.line(&[(13.0, 4.2), (13.0, 11.8)]);
        }
        MenuIcon::Table => {
            canvas.rect((1.8, 2.5), (14.2, 13.5), 1.5);
            canvas.line(&[(1.8, 6.2), (14.2, 6.2)]);
            canvas.line(&[(6.2, 6.2), (6.2, 13.5)]);
        }
        MenuIcon::Columns => {
            canvas.rect((1.8, 2.5), (14.2, 13.5), 1.5);
            canvas.line(&[(6.0, 2.5), (6.0, 13.5)]);
            canvas.line(&[(10.0, 2.5), (10.0, 13.5)]);
        }
        MenuIcon::Key => {
            canvas.circle((5.2, 10.8), 3.0);
            canvas.line(&[(7.4, 8.6), (13.6, 2.4)]);
            canvas.line(&[(10.8, 5.2), (12.9, 7.3)]);
        }
        MenuIcon::Link => {
            canvas.line(&[
                (7.0, 4.4),
                (8.8, 2.6),
                (11.0, 2.0),
                (13.2, 3.0),
                (14.0, 5.2),
                (13.2, 7.4),
                (11.0, 9.4),
                (8.6, 9.6),
                (6.8, 8.6),
            ]);
            canvas.line(&[
                (9.0, 11.6),
                (7.2, 13.4),
                (5.0, 14.0),
                (2.8, 13.0),
                (2.0, 10.8),
                (2.8, 8.6),
                (5.0, 6.6),
                (7.4, 6.4),
                (9.2, 7.4),
            ]);
        }
        MenuIcon::Lock => {
            canvas.rect((3.0, 7.0), (13.0, 14.0), 1.5);
            canvas.line(&[
                (5.2, 7.0),
                (5.2, 4.6),
                (6.2, 2.9),
                (8.0, 2.2),
                (9.8, 2.9),
                (10.8, 4.6),
                (10.8, 7.0),
            ]);
        }
        MenuIcon::Eye => {
            canvas.closed(&[
                (1.5, 8.0),
                (3.6, 5.3),
                (6.2, 3.9),
                (9.8, 3.9),
                (12.4, 5.3),
                (14.5, 8.0),
                (12.4, 10.7),
                (9.8, 12.1),
                (6.2, 12.1),
                (3.6, 10.7),
            ]);
            canvas.circle((8.0, 8.0), 1.9);
        }
        MenuIcon::InsertText => {
            canvas.line(&[(9.5, 2.5), (13.5, 2.5)]);
            canvas.line(&[(11.5, 2.5), (11.5, 13.5)]);
            canvas.line(&[(9.5, 13.5), (13.5, 13.5)]);
            canvas.line(&[(1.8, 8.0), (8.0, 8.0)]);
            canvas.line(&[(5.6, 5.6), (8.0, 8.0), (5.6, 10.4)]);
        }
        MenuIcon::Layers => {
            canvas.closed(&[(8.0, 1.8), (14.0, 5.0), (8.0, 8.2), (2.0, 5.0)]);
            canvas.line(&[(2.0, 8.0), (8.0, 11.2), (14.0, 8.0)]);
            canvas.line(&[(2.0, 11.0), (8.0, 14.2), (14.0, 11.0)]);
        }
        MenuIcon::ChevronUp => canvas.line(&[(4.0, 10.0), (8.0, 6.0), (12.0, 10.0)]),
        MenuIcon::ChevronDown => canvas.line(&[(4.0, 6.0), (8.0, 10.0), (12.0, 6.0)]),
        MenuIcon::ChevronLeft => canvas.line(&[(10.0, 4.0), (6.0, 8.0), (10.0, 12.0)]),
        MenuIcon::ChevronRight => canvas.line(&[(6.0, 4.0), (10.0, 8.0), (6.0, 12.0)]),
        MenuIcon::SplitRight | MenuIcon::SplitDown | MenuIcon::ClosePane => {
            canvas.rect((1.5, 2.5), (14.5, 13.5), 2.0);
            match icon {
                MenuIcon::SplitRight => canvas.line(&[(8.0, 2.5), (8.0, 13.5)]),
                MenuIcon::SplitDown => canvas.line(&[(1.5, 8.0), (14.5, 8.0)]),
                _ => {
                    canvas.line(&[(6.0, 6.0), (10.0, 10.0)]);
                    canvas.line(&[(10.0, 6.0), (6.0, 10.0)]);
                }
            }
        }
        _ => {}
    }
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
            canvas.line(&[(4.6, 4.6), (11.4, 11.4)]);
            canvas.line(&[(11.4, 4.6), (4.6, 11.4)]);
        }
        MenuIcon::CircleAlert => {
            canvas.circle((8.0, 8.0), 6.5);
            canvas.line(&[(8.0, 4.8), (8.0, 8.5)]);
            canvas.line(&[(8.0, 11.0), (8.0, 11.1)]);
        }
        MenuIcon::CircleX => {
            canvas.circle((8.0, 8.0), 6.0);
            canvas.line(&[(6.0, 6.0), (10.0, 10.0)]);
            canvas.line(&[(10.0, 6.0), (6.0, 10.0)]);
        }
        MenuIcon::GitBranch => {
            canvas.circle((4.5, 3.5), 1.7);
            canvas.circle((4.5, 12.5), 1.7);
            canvas.circle((11.5, 5.5), 1.7);
            canvas.line(&[(4.5, 5.2), (4.5, 10.8)]);
            canvas.line(&[(11.5, 7.2), (11.0, 9.0), (8.0, 10.0), (4.5, 10.5)]);
        }
        MenuIcon::GitCompare
        | MenuIcon::GitCompareArrows
        | MenuIcon::GitCommit
        | MenuIcon::Undo
        | MenuIcon::Squash
        | MenuIcon::Pencil
        | MenuIcon::Tag
        | MenuIcon::GitBranchPlus
        | MenuIcon::Reset
        | MenuIcon::FileDiff
        | MenuIcon::ClipboardCopy
        | MenuIcon::Check
        | MenuIcon::Cloud
        | MenuIcon::GitMerge
        | MenuIcon::GitRebase
        | MenuIcon::ShieldCheck
        | MenuIcon::ShieldAlert => paint_history(&canvas, icon),
        _ => paint_action(&canvas, icon),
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
            MenuIcon::CircleX,
            MenuIcon::CircleInfo,
            MenuIcon::CircleCheck,
            MenuIcon::Cloud,
            MenuIcon::GitBranch,
            MenuIcon::GitMerge,
            MenuIcon::GitRebase,
            MenuIcon::ShieldCheck,
            MenuIcon::ShieldAlert,
            MenuIcon::GitCompare,
            MenuIcon::GitCompareArrows,
            MenuIcon::GitCommit,
            MenuIcon::Undo,
            MenuIcon::Squash,
            MenuIcon::Pencil,
            MenuIcon::Tag,
            MenuIcon::GitBranchPlus,
            MenuIcon::Reset,
            MenuIcon::FileDiff,
            MenuIcon::ClipboardCopy,
            MenuIcon::Check,
            MenuIcon::Play,
            MenuIcon::PlayFailed,
            MenuIcon::Stop,
            MenuIcon::ArrowDown,
            MenuIcon::ArrowLeft,
            MenuIcon::ArrowRight,
            MenuIcon::Structure,
            MenuIcon::Directory,
            MenuIcon::OpenFile,
            MenuIcon::Sparkles,
            MenuIcon::Search,
            MenuIcon::Dots,
            MenuIcon::Locate,
            MenuIcon::Maximize,
            MenuIcon::Restore,
            MenuIcon::Plus,
            MenuIcon::PlayInBackground,
            MenuIcon::Again,
            MenuIcon::Warning,
            MenuIcon::Shelves,
            MenuIcon::Agent,
            MenuIcon::List,
            MenuIcon::Filter,
            MenuIcon::ExpandAll,
            MenuIcon::CollapseAll,
            MenuIcon::Share,
            MenuIcon::SwapVertical,
            MenuIcon::SwapHorizontal,
            MenuIcon::Minus,
            MenuIcon::OpenElsewhere,
            MenuIcon::PullLeft,
            MenuIcon::PullRight,
            MenuIcon::Enter,
            MenuIcon::ChevronUp,
            MenuIcon::ChevronDown,
            MenuIcon::ChevronLeft,
            MenuIcon::ChevronRight,
            MenuIcon::PanelRight,
            MenuIcon::Layers,
            MenuIcon::History,
            MenuIcon::InsertText,
            MenuIcon::Slash,
            MenuIcon::Eye,
            MenuIcon::Database,
            MenuIcon::Table,
            MenuIcon::Columns,
            MenuIcon::Key,
            MenuIcon::Link,
            MenuIcon::Lock,
            MenuIcon::Bug,
            MenuIcon::Pause,
            MenuIcon::StepOver,
            MenuIcon::StepInto,
            MenuIcon::StepOut,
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
