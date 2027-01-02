//! The gutter beside a text: line numbers, fold arrows, marks and annotations.
//!
//! A gutter is driven by data. [`Columns`] say what it holds and on which side of the text
//! it stands, [`Mark`]s and [`Lines`] what its lines show, and [`Style`] the colors. It
//! knows nothing of what a mark is for: a click comes back as an [`Event`] with the mark's
//! [`ActionId`], for the application to act on.
//!
//! Lines are those of the shown text, counted from zero, so a folded line has none.

mod columns;
mod decoration;
mod rows;

pub use columns::{BUTTONS_WIDTH, Column, ColumnId, Columns, FOLDS_WIDTH, LINE_MARK, Side};
pub use decoration::{Decoration, EDGE, Extent, Fill, TextArea};
pub use rows::LineRows;

use std::ops::Range;

use egui::{
    Align2, Color32, CursorIcon, FontId, Id, Pos2, Rangef, Rect, Response, Role, Sense, Shape,
    Stroke, StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2,
};

/// The width of an annotation's stripe.
const STRIPE: f32 = 3.0;
/// Points from the start of the line column to the bar beside the caret's line.
const CARET_BAR: f32 = 9.0;
/// Points between a line number and the inner end of its column.
const NUMBER_GAP: f32 = 2.0;

/// Names what a click on a mark does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ActionId(pub &'static str);

/// What a color says; [`Colors`] has the color itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorRole {
    Ink,
    Muted,
    Accent,
    Success,
    Warning,
    Error,
}

/// The colors of a gutter and of the decorations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    pub ink: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub success: Color32,
    pub warning: Color32,
    pub error: Color32,
    /// What is written on a mark filled with its color.
    pub on_mark: Color32,
    /// The background and the border of a mark drawn as a button.
    pub button: Color32,
    pub button_border: Color32,
    /// The line between the gutter and the text.
    pub separator: Color32,
    /// The band behind the caret's line.
    pub current_line: Color32,
}

impl Colors {
    fn of(&self, role: ColorRole) -> Color32 {
        match role {
            ColorRole::Ink => self.ink,
            ColorRole::Muted => self.muted,
            ColorRole::Accent => self.accent,
            ColorRole::Success => self.success,
            ColorRole::Warning => self.warning,
            ColorRole::Error => self.error,
        }
    }
}

/// How a gutter and the decorations look.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub colors: Colors,
    /// The font of the line numbers; the marks and annotations are sized after it.
    pub font: FontId,
    pub row_height: f32,
    /// How strong the color of a [`Fill::Tint`] is, from 0 to 1.
    pub tint: f32,
}

/// Where in the gutter a mark sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// At the outer edge of the line column.
    Edge,
    /// Beside the line number.
    Line,
    /// On a small rounded button.
    Button,
    /// In the [`Column::Marks`] of this name.
    Column(ColumnId),
}

/// What a mark looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Glyph(&'static str),
    /// A glyph on a rounded label filled with the mark's color.
    Label(&'static str),
    Dot,
    /// A dot with two bars: a breakpoint with a condition.
    DotBars,
    /// A breakpoint that prints and does not stop.
    Diamond,
    /// A breakpoint that is off.
    Ring,
    /// Where the program stopped.
    Arrow,
    /// The same at a breakpoint: the arrow is in its dot.
    DotArrow,
}

/// A mark on a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub line: usize,
    pub icon: Icon,
    pub role: ColorRole,
    pub place: Place,
    pub tooltip: Option<String>,
    /// What a click does; without it, a click on the mark is one on its line.
    pub action: Option<ActionId>,
}

/// Whether a block that can fold is folded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fold {
    Open,
    Closed,
}

/// What the annotations column shows on a line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Annotation {
    /// The color of the stripe at the left of the line.
    pub stripe: Color32,
    pub cells: Vec<Cell>,
}

/// A piece of an annotation's text, cut off where its room ends.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    /// Its room, in points from the left of the column.
    pub span: Range<f32>,
    pub text: String,
    pub role: ColorRole,
}

/// What the lines of the text show. Asked only about the lines on screen.
pub trait Lines {
    /// The number to show at a line.
    fn number(&self, line: usize) -> usize {
        line + 1
    }

    /// Whether a line shows its number; one that only stands for others has none.
    fn has_number(&self, _line: usize) -> bool {
        true
    }

    /// The state of the block that starts at a line, when one does.
    fn fold(&self, _line: usize) -> Option<Fold> {
        None
    }

    fn annotation(&self, _line: usize) -> Option<Annotation> {
        None
    }

    /// The card shown while the pointer rests on the annotation of a line.
    fn annotation_card(&self, _ui: &mut Ui, _line: usize) {}
}

/// What was clicked in a gutter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A mark with an action.
    Action { line: usize, action: ActionId },
    /// The gutter beside a line, away from what has its own meaning.
    Line { line: usize },
    /// The gutter beside a line, with the other button of the mouse.
    Menu { line: usize },
    /// The fold arrow of a line.
    Fold { line: usize },
    /// The annotation of a line.
    Annotation { line: usize },
}

impl Event {
    /// The same event on another line, such as on that of the text without its folds.
    #[must_use]
    pub fn map_line(self, map: impl FnOnce(usize) -> usize) -> Self {
        match self {
            Self::Action { line, action } => Self::Action {
                line: map(line),
                action,
            },
            Self::Line { line } => Self::Line { line: map(line) },
            Self::Menu { line } => Self::Menu { line: map(line) },
            Self::Fold { line } => Self::Fold { line: map(line) },
            Self::Annotation { line } => Self::Annotation { line: map(line) },
        }
    }
}

/// The line the caret is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaretLine {
    /// The text has no caret, such as one that is only read.
    None,
    /// Only its number stands out.
    Plain(usize),
    /// A bar marks it too.
    Barred(usize),
    /// The bar is beside the lines from the second to the third, which belong together.
    Within(usize, usize, usize),
}

impl CaretLine {
    fn line(self) -> Option<usize> {
        match self {
            Self::None => None,
            Self::Plain(line) | Self::Barred(line) | Self::Within(line, ..) => Some(line),
        }
    }
}

/// A gutter, ready to be drawn beside a text that is laid out already.
pub struct Gutter<'a> {
    /// Tells its widgets from those of another gutter.
    pub id: Id,
    pub columns: &'a Columns,
    pub style: &'a Style,
    /// Painted in this order; when two are on the same spot, a click hits the first.
    pub marks: &'a [Mark],
    pub lines: &'a dyn Lines,
    pub caret: CaretLine,
    pub rows: &'a LineRows,
    /// Where the first line starts on screen.
    pub text_top: f32,
}

impl Gutter<'_> {
    /// Draws the gutter in `rect`, which is [`Columns::width`] wide, and gives what was
    /// clicked in it.
    pub fn show(&self, ui: &mut Ui, rect: Rect) -> Option<Event> {
        let annotations = self.columns.annotations_width();
        let inner = self.across(rect, annotations..self.columns.width());
        let response = ui.allocate_rect(inner, Sense::click());
        let separator = match self.columns.side() {
            Side::Left => inner.right(),
            Side::Right => inner.left(),
        };
        ui.painter().vline(
            separator,
            ui.clip_rect().y_range(),
            Stroke::new(1.0_f32, self.style.colors.separator),
        );
        self.paint_caret_bar(ui, rect);
        self.paint_numbers(ui, rect);
        self.paint_arrows(ui, rect, &response);
        self.paint_marks(ui, rect);
        self.show_tooltip(rect, &response);
        let clicked = self
            .column_marks(ui, rect)
            .or_else(|| self.clicked(rect, &response));
        let annotated = self.show_annotations(ui, self.across(rect, 0.0..annotations));
        clicked.or(annotated)
    }

    /// The x on screen of a point `offset` from the gutter's outer edge.
    fn x(&self, rect: Rect, offset: f32) -> f32 {
        match self.columns.side() {
            Side::Left => rect.left() + offset,
            Side::Right => rect.right() - offset,
        }
    }

    /// How far a point on screen is from the gutter's outer edge.
    fn offset(&self, rect: Rect, x: f32) -> f32 {
        match self.columns.side() {
            Side::Left => x - rect.left(),
            Side::Right => rect.right() - x,
        }
    }

    /// The part of the gutter between two distances from its outer edge.
    fn across(&self, rect: Rect, span: Range<f32>) -> Rect {
        let (start, end) = (self.x(rect, span.start), self.x(rect, span.end));
        Rect::from_x_y_ranges(Rangef::new(start.min(end), start.max(end)), rect.y_range())
    }

    fn center(&self, line: usize) -> f32 {
        self.text_top + self.rows.first_center(line)
    }

    fn line_at(&self, y: f32) -> usize {
        self.rows.line_at(y - self.text_top)
    }

    fn visible(&self, ui: &Ui) -> Range<usize> {
        let viewport = ui.clip_rect();
        self.rows.visible(
            viewport.top() - self.text_top,
            viewport.bottom() - self.text_top,
        )
    }

    fn paint_caret_bar(&self, ui: &Ui, rect: Rect) {
        let Some(column) = self.columns.line_span() else {
            return;
        };
        let (first, last) = match self.caret {
            CaretLine::Barred(line) => (line, line),
            CaretLine::Within(_, first, last) => (first, last),
            CaretLine::Plain(_) | CaretLine::None => return,
        };
        let top = self.text_top + self.rows.span(first).0;
        let last = self.text_top + self.rows.span(last).0;
        ui.painter().vline(
            self.x(rect, column.start + CARET_BAR),
            (top + 4.0)..=(last + self.style.row_height - 4.0),
            Stroke::new(2.0_f32, self.style.colors.accent),
        );
    }

    /// Numbers of the visible lines, aligned to the text; the caret's one in accent.
    fn paint_numbers(&self, ui: &Ui, rect: Rect) {
        let Some(column) = self.columns.numbers_span() else {
            return;
        };
        let align = match self.columns.side() {
            Side::Left => Align2::RIGHT_CENTER,
            Side::Right => Align2::LEFT_CENTER,
        };
        for line in self.visible(ui).filter(|line| self.lines.has_number(*line)) {
            ui.painter().text(
                pos2(self.x(rect, column.end - NUMBER_GAP), self.center(line)),
                align,
                self.lines.number(line),
                self.style.font.clone(),
                if Some(line) == self.caret.line() {
                    self.style.colors.accent
                } else {
                    self.style.colors.muted
                },
            );
        }
    }

    /// Arrows of the blocks that can fold: those that are folded always, the others while
    /// the pointer is over the gutter.
    fn paint_arrows(&self, ui: &Ui, rect: Rect, response: &Response) {
        let Some(column) = self.columns.folds_span() else {
            return;
        };
        let x = self.x(rect, f32::midpoint(column.start, column.end));
        let hovered = response.hovered();
        for line in self.visible(ui) {
            let Some(fold) = self
                .lines
                .fold(line)
                .filter(|fold| hovered || *fold == Fold::Closed)
            else {
                continue;
            };
            let center = pos2(x, self.center(line));
            let size = 3.5;
            let (points, color) = match fold {
                Fold::Closed => (
                    vec![
                        center + vec2(-size * 0.6, -size),
                        center + vec2(size, 0.0),
                        center + vec2(-size * 0.6, size),
                    ],
                    self.style.colors.accent,
                ),
                Fold::Open => (
                    vec![
                        center + vec2(-size, -size * 0.6),
                        center + vec2(size, -size * 0.6),
                        center + vec2(0.0, size),
                    ],
                    self.style.colors.muted,
                ),
            };
            ui.painter()
                .add(Shape::convex_polygon(points, color, Stroke::NONE));
        }
    }

    /// The marks in view that have a column of their own, and those at the edge with a tooltip,
    /// are buttons, which a screen reader finds by their tooltip; the one that was clicked.
    fn column_marks(&self, ui: &Ui, rect: Rect) -> Option<Event> {
        let visible = self.visible(ui);
        let mut clicked = None;
        for mark in self.marks {
            let Some(action) = mark.action else {
                continue;
            };
            let button = match mark.place {
                Place::Column(_) => true,
                Place::Edge => mark.tooltip.is_some(),
                Place::Line | Place::Button => false,
            };
            let Some(span) = self.columns.reach(mark.place).filter(|_| button) else {
                continue;
            };
            if !visible.contains(&mark.line) {
                continue;
            }
            let middle = self.center(mark.line);
            let half = self.style.row_height / 2.0;
            let area = self
                .across(rect, span)
                .intersect(Rect::everything_below(middle - half))
                .intersect(Rect::everything_above(middle + half));
            let name = self.id.with(("mark", action, mark.line));
            let response = ui
                .interact(area, name, Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            let label = mark.tooltip.clone().unwrap_or_default();
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
            if response.clicked() {
                clicked = Some(Event::Action {
                    line: mark.line,
                    action,
                });
            }
            if !label.is_empty() {
                response.on_hover_text(label);
            }
        }
        clicked
    }

    fn paint_marks(&self, ui: &Ui, rect: Rect) {
        let visible = self.visible(ui);
        for mark in self
            .marks
            .iter()
            .filter(|mark| visible.contains(&mark.line))
        {
            if let Some(offset) = self.columns.center(mark.place) {
                let center = pos2(self.x(rect, offset), self.center(mark.line));
                self.paint_mark(ui, mark, center);
            }
        }
    }

    fn paint_mark(&self, ui: &Ui, mark: &Mark, center: Pos2) {
        let colors = &self.style.colors;
        if mark.place == Place::Button {
            ui.painter().rect(
                Rect::from_center_size(center, Vec2::splat(15.0)),
                4,
                colors.button,
                Stroke::new(1.0, colors.button_border),
                StrokeKind::Inside,
            );
        }
        let color = colors.of(mark.role);
        match mark.icon {
            Icon::Dot => {
                ui.painter()
                    .circle_filled(center, self.style.row_height * 0.22, color);
            }
            Icon::DotBars => {
                let height = self.style.row_height;
                ui.painter().circle_filled(center, height * 0.28, color);
                for side in [-1.0, 1.0] {
                    let y = center.y + side * height * 0.08;
                    let x = Rangef::point(center.x).expand(height * 0.13);
                    ui.painter().hline(x, y, Stroke::new(1.5, colors.on_mark));
                }
            }
            Icon::Diamond => {
                let size = self.style.row_height * 0.28;
                let corners = [(0.0, -size), (size, 0.0), (0.0, size), (-size, 0.0)];
                let corners = corners.map(|(x, y)| center + vec2(x, y)).to_vec();
                ui.painter()
                    .add(Shape::convex_polygon(corners, color, Stroke::NONE));
            }
            Icon::Ring => {
                let size = self.style.row_height * 0.2;
                ui.painter()
                    .circle_stroke(center, size, Stroke::new(1.5, color));
            }
            Icon::Arrow | Icon::DotArrow => {
                let height = self.style.row_height;
                let on_dot = mark.icon == Icon::DotArrow;
                let (size, ink) = if on_dot {
                    ui.painter().circle_filled(center, height * 0.32, color);
                    (height * 0.15, colors.on_mark)
                } else {
                    (height * 0.2, color)
                };
                let tip = center + vec2(size * 0.6, 0.0);
                let line = vec![tip + vec2(-size, -size), tip, tip + vec2(-size, size)];
                ui.painter().line(line, Stroke::new(2.0, ink));
            }
            Icon::Label(glyph) => {
                let size = vec2(26.0, self.style.row_height - 4.0);
                ui.painter()
                    .rect_filled(Rect::from_center_size(center, size), 4, color);
                let font = FontId::proportional(self.style.font.size);
                ui.painter()
                    .text(center, Align2::CENTER_CENTER, glyph, font, colors.on_mark);
            }
            Icon::Glyph(glyph) => {
                let scale = match mark.place {
                    Place::Edge | Place::Column(_) => 0.8,
                    Place::Line => 0.9,
                    Place::Button => 0.6,
                };
                let font = FontId::proportional(self.style.font.size * scale);
                ui.painter()
                    .text(center, Align2::CENTER_CENTER, glyph, font, color);
            }
        }
    }

    fn show_tooltip(&self, rect: Rect, response: &Response) {
        let tooltip = response
            .hover_pos()
            .and_then(|hover| {
                self.columns.mark_at(
                    self.offset(rect, hover.x),
                    self.line_at(hover.y),
                    self.marks,
                )
            })
            .and_then(|mark| mark.tooltip.as_deref());
        if let Some(tooltip) = tooltip {
            response.clone().on_hover_text(tooltip);
        }
    }

    fn clicked(&self, rect: Rect, response: &Response) -> Option<Event> {
        let pointer = response.interact_pointer_pos()?;
        let line = self.line_at(pointer.y);
        if response.secondary_clicked() {
            return Some(Event::Menu { line });
        }
        if !response.clicked() {
            return None;
        }
        Some(self.columns.hit(
            self.offset(rect, pointer.x),
            line,
            self.marks,
            self.lines.fold(line),
        ))
    }

    /// The annotations of the visible lines; the one that was clicked.
    fn show_annotations(&self, ui: &Ui, column: Rect) -> Option<Event> {
        if column.width() <= 0.0 {
            return None;
        }
        let mut clicked = None;
        for line in self.visible(ui) {
            let Some(annotation) = self.lines.annotation(line) else {
                continue;
            };
            let (top, bottom) = self.rows.span(line);
            let y = Rangef::new(self.text_top + top, self.text_top + bottom);
            let row = Rect::from_x_y_ranges(column.x_range(), y);
            self.paint_annotation(ui, row, annotation);
            let response = ui
                .interact(row, self.id.with(("annotation", line)), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_ui(|ui| self.lines.annotation_card(ui, line));
            if response.clicked() {
                clicked = Some(Event::Annotation { line });
            }
        }
        clicked
    }

    fn paint_annotation(&self, ui: &Ui, row: Rect, annotation: Annotation) {
        ui.painter().rect_filled(
            Rect::from_min_size(row.min, vec2(STRIPE, row.height())),
            0.0,
            annotation.stripe,
        );
        let font = FontId::proportional((self.style.font.size * 0.9).round());
        let middle = row.top() + self.style.row_height / 2.0;
        for cell in annotation.cells {
            let left = row.left() + cell.span.start;
            let x = Rangef::new(left, row.left() + cell.span.end);
            ui.painter()
                .with_clip_rect(Rect::from_x_y_ranges(x, row.y_range()))
                .text(
                    pos2(left, middle),
                    Align2::LEFT_CENTER,
                    cell.text,
                    font.clone(),
                    self.style.colors.of(cell.role),
                );
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::{Context, Modifiers, PointerButton, RawInput};

    use super::*;

    const RUN: ActionId = ActionId("run");

    pub(super) fn style() -> Style {
        let gray = Color32::from_gray;
        Style {
            colors: Colors {
                ink: gray(10),
                muted: gray(20),
                accent: gray(30),
                success: gray(40),
                warning: gray(50),
                error: gray(60),
                on_mark: gray(65),
                button: gray(70),
                button_border: gray(80),
                separator: gray(90),
                current_line: gray(100),
            },
            font: FontId::monospace(10.0),
            row_height: 10.0,
            tint: 0.2,
        }
    }

    /// Lines 1 to 3 of a text whose line 2 is hidden in the fold of line 1.
    struct Folded;

    impl Lines for Folded {
        fn number(&self, line: usize) -> usize {
            [1, 3][line.min(1)]
        }

        fn fold(&self, line: usize) -> Option<Fold> {
            (line == 0).then_some(Fold::Closed)
        }

        fn annotation(&self, _line: usize) -> Option<Annotation> {
            Some(Annotation::default())
        }
    }

    /// A gutter from (0, 0) with a line of two rows and one of a single row.
    struct Harness {
        ctx: Context,
        columns: Columns,
        place: Place,
        time: f64,
    }

    impl Harness {
        fn new(side: Side) -> Self {
            let columns = vec![Column::Numbers { width: 40.0 }, Column::Folds];
            Self {
                ctx: Context::default(),
                columns: Columns::new(side, columns).with_annotations(50.0),
                place: Place::Edge,
                time: 0.0,
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> (Option<Event>, Vec<Shape>) {
            self.time += 0.05;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(200.0, 100.0))),
                time: Some(self.time),
                events,
                ..RawInput::default()
            };
            let rows = LineRows::from_rows(
                [(0.0, 10.0, false), (10.0, 20.0, true), (20.0, 30.0, false)],
                10.0,
            );
            let marks = [Mark {
                line: 1,
                icon: Icon::Glyph("x"),
                role: ColorRole::Success,
                place: self.place,
                tooltip: None,
                action: Some(RUN),
            }];
            let mut event = None;
            let mut output = self.ctx.run_ui(input, |ui| {
                let gutter = Gutter {
                    id: Id::unique("gutter"),
                    columns: &self.columns,
                    style: &style(),
                    marks: &marks,
                    lines: &Folded,
                    caret: CaretLine::Barred(1),
                    rows: &rows,
                    text_top: 0.0,
                };
                let size = vec2(self.columns.width(), 30.0);
                event = gutter
                    .show(ui, Rect::from_min_size(Pos2::ZERO, size))
                    .or(event);
            });
            // Nothing is rendered, and egui insists that textures are dropped on purpose.
            output.textures_delta.clear();
            let shapes = output.shapes.into_iter().map(|shape| shape.shape);
            (event, shapes.collect())
        }

        fn click(&mut self, x: f32, y: f32) -> Option<Event> {
            self.press(PointerButton::Primary, x, y)
        }

        fn press(&mut self, button: PointerButton, x: f32, y: f32) -> Option<Event> {
            let pos = pos2(x, y);
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            let mut clicked = None;
            for pressed in [true, false] {
                let button = egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                clicked = clicked.or(self.frame(vec![button]).0);
            }
            clicked
        }
    }

    /// The left and right ends of the texts drawn, with their y.
    fn texts(shapes: &[Shape]) -> Vec<(String, Rect)> {
        shapes
            .iter()
            .filter_map(|shape| match shape {
                Shape::Text(text) => {
                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                    Some((text.galley.text().to_owned(), rect))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn clicks_find_wrapped_and_folded_lines() {
        let mut harness = Harness::new(Side::Left);
        // Both rows of the wrapped line are that line.
        for y in [5.0, 15.0] {
            assert_eq!(harness.click(80.0, y), Some(Event::Line { line: 0 }));
            harness.time += 1.0;
        }
        assert_eq!(harness.click(98.0, 5.0), Some(Event::Fold { line: 0 }));
        let menu = harness.press(PointerButton::Secondary, 98.0, 5.0);
        assert_eq!(menu, Some(Event::Menu { line: 0 }));
        assert_eq!(harness.click(98.0, 25.0), Some(Event::Line { line: 1 }));
        let run = Event::Action {
            line: 1,
            action: RUN,
        };
        assert_eq!(harness.click(55.0, 25.0), Some(run));
        assert_eq!(
            harness.click(20.0, 25.0),
            Some(Event::Annotation { line: 1 })
        );
    }

    #[test]
    fn a_gutter_on_the_right_is_the_mirror_of_one_on_the_left() {
        let mut harness = Harness::new(Side::Right);
        let width = harness.columns.width();
        assert_eq!(
            harness.click(width - 98.0, 5.0),
            Some(Event::Fold { line: 0 })
        );
        let run = Event::Action {
            line: 1,
            action: RUN,
        };
        assert_eq!(harness.click(width - 55.0, 25.0), Some(run));
        assert_eq!(
            harness.click(width - 20.0, 5.0),
            Some(Event::Annotation { line: 0 })
        );
    }

    #[test]
    fn a_mark_in_its_own_column_is_a_button_on_its_line_only() {
        const TAKES: ColumnId = ColumnId("takes");
        let mut harness = Harness::new(Side::Right);
        harness.place = Place::Column(TAKES);
        harness.columns = Columns::new(
            Side::Right,
            vec![
                Column::Marks {
                    id: TAKES,
                    width: 30.0,
                },
                Column::Numbers { width: 40.0 },
            ],
        );
        let run = Event::Action {
            line: 1,
            action: RUN,
        };
        assert_eq!(harness.click(55.0, 25.0), Some(run));
        assert_eq!(harness.click(55.0, 5.0), Some(Event::Line { line: 0 }));
        assert_eq!(harness.click(20.0, 25.0), Some(Event::Line { line: 1 }));
    }

    #[test]
    fn numbers_keep_to_the_side_of_the_text() {
        for side in [Side::Left, Side::Right] {
            let (_, shapes) = Harness::new(side).frame(vec![]);
            let texts = texts(&shapes);
            let labels: Vec<_> = texts.iter().map(|(text, _)| text.as_str()).collect();
            // The hidden line's number is left out.
            assert_eq!(labels, ["1", "3", "x"]);
            for (_, number) in &texts[..2] {
                match side {
                    Side::Left => assert!((number.right() - 88.0).abs() < 1.0, "{number:?}"),
                    Side::Right => assert!((number.left() - 18.0).abs() < 1.0, "{number:?}"),
                }
            }
            // The first row's middle, also of a line that wraps.
            assert!((texts[0].1.center().y - 5.0).abs() < 1.5);
            assert!((texts[1].1.center().y - 25.0).abs() < 1.5);
        }
    }

    #[test]
    fn an_event_moves_to_another_line_and_keeps_its_meaning() {
        let action = Event::Action {
            line: 1,
            action: RUN,
        };
        assert_eq!(
            action.map_line(|line| line + 4),
            Event::Action {
                line: 5,
                action: RUN
            }
        );
        assert_eq!(
            Event::Fold { line: 2 }.map_line(|_| 0),
            Event::Fold { line: 0 }
        );
    }
}
