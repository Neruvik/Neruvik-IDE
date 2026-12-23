//! Backgrounds behind whole lines and behind parts of the text.

use std::ops::Range;

use egui::{Color32, Galley, Pos2, Rangef, Rect, Shape, pos2, text::CharIndex};

use super::{ColorRole, LineRows, Style};

/// How thick the edge of [`Extent::Above`] is.
pub const EDGE: f32 = 2.0;

/// What a decoration marks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Extent {
    /// A line of the shown text, counted from zero, across the gutter and the text.
    Line(usize),
    /// The edge above a line, where lines of another text are missing. One past the last line
    /// is the end of the text.
    Above(usize),
    /// Characters of the shown text.
    Text(Range<usize>),
}

/// The background of a decoration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fill {
    /// The band behind the caret's line.
    CurrentLine,
    /// A light shade of a color, such as of an added line.
    Tint(ColorRole),
    /// A color that has no role, such as of the changed words of a comparison.
    Solid(Color32),
}

/// A background behind a line or a range of the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoration {
    pub extent: Extent,
    pub fill: Fill,
}

/// Where the laid-out text is, for the decorations behind it.
#[derive(Clone, Copy, Debug)]
pub struct TextArea<'a> {
    pub galley: &'a Galley,
    /// The top left corner of `galley` on screen.
    pub origin: Pos2,
    pub rows: &'a LineRows,
    /// How far a decorated line reaches from left to right on screen.
    pub band: Rangef,
}

impl Decoration {
    /// What to paint behind the text. The text covers it only when it is painted first, so
    /// reserve its place with [`Shape::Noop`] before laying the text out.
    pub fn shape(&self, style: &Style, area: &TextArea<'_>) -> Shape {
        let color = self.fill.color(style);
        match &self.extent {
            Extent::Line(line) => {
                let (top, bottom) = area.rows.span(*line);
                let y = Rangef::new(area.origin.y + top, area.origin.y + bottom);
                Shape::rect_filled(Rect::from_x_y_ranges(area.band, y), 0.0, color)
            }
            Extent::Above(line) => {
                let y = area.origin.y + area.rows.span(*line).0;
                let y = Rangef::new(y - EDGE / 2.0, y + EDGE / 2.0);
                Shape::rect_filled(Rect::from_x_y_ranges(area.band, y), 0.0, color)
            }
            Extent::Text(range) => Shape::Vec(
                text_rects(area.galley, range)
                    .into_iter()
                    .map(|rect| {
                        Shape::rect_filled(rect.translate(area.origin.to_vec2()), 2.0, color)
                    })
                    .collect(),
            ),
        }
    }
}

impl Fill {
    fn color(self, style: &Style) -> Color32 {
        match self {
            Self::CurrentLine => style.colors.current_line,
            Self::Tint(role) => style.colors.of(role).gamma_multiply(style.tint),
            Self::Solid(color) => color,
        }
    }
}

/// The part of each row that `range` covers, from the galley's origin.
fn text_rects(galley: &Galley, range: &Range<usize>) -> Vec<Rect> {
    let mut rects = Vec::new();
    let mut start = 0;
    for row in &galley.rows {
        let end = start + row.char_count_excluding_newline().0;
        let (from, to) = (range.start.max(start), range.end.min(end));
        if from < to {
            let x = |at: usize| row.pos.x + row.x_offset(CharIndex(at - start));
            let rect = row.rect();
            rects.push(Rect::from_min_max(
                pos2(x(from), rect.top()),
                pos2(x(to), rect.bottom()),
            ));
        }
        start = end + usize::from(row.ends_with_newline);
        if start >= range.end {
            break;
        }
    }
    rects
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use egui::{Context, FontId, RawInput};

    use super::super::tests::style;
    use super::*;

    /// Lays `text` out in a monospace font, wrapped at `wrap` characters.
    fn galley(text: &str, wrap: f32) -> (Arc<Galley>, f32) {
        let mut laid_out = None;
        // The fonts exist only while a frame runs.
        let mut output = Context::default().run_ui(RawInput::default(), |ui| {
            let font = FontId::monospace(10.0);
            let width = ui.fonts_mut(|fonts| fonts.glyph_width(&font, 'a'));
            let galley =
                ui.painter()
                    .layout(text.to_owned(), font, Color32::WHITE, wrap * width + 0.5);
            laid_out = Some((galley, width));
        });
        // Nothing is rendered, and egui insists that textures are dropped on purpose.
        output.textures_delta.clear();
        laid_out.expect("the frame ran")
    }

    #[test]
    fn a_line_is_filled_across_the_band_over_all_its_rows() {
        let (galley, _) = galley("aaaa aaaa\nb", 5.0);
        let rows = LineRows::new(&galley, 10.0);
        let area = TextArea {
            galley: &galley,
            origin: pos2(50.0, 100.0),
            rows: &rows,
            band: Rangef::new(10.0, 300.0),
        };
        let decoration = Decoration {
            extent: Extent::Line(0),
            fill: Fill::CurrentLine,
        };
        let Shape::Rect(shape) = decoration.shape(&style(), &area) else {
            panic!("a line is one rectangle");
        };
        assert_eq!(shape.rect.x_range(), Rangef::new(10.0, 300.0));
        let bottom = 100.0 + galley.rows[1].rect().bottom();
        assert_eq!(shape.rect.y_range(), Rangef::new(100.0, bottom));
        assert_eq!(shape.fill, style().colors.current_line);
    }

    #[test]
    fn an_edge_is_a_thin_band_between_two_lines_or_after_the_last() {
        let (galley, _) = galley("a\nb", 80.0);
        let rows = LineRows::new(&galley, 10.0);
        let area = TextArea {
            galley: &galley,
            origin: pos2(50.0, 100.0),
            rows: &rows,
            band: Rangef::new(10.0, 300.0),
        };
        for (line, y) in [(1, rows.span(1).0), (2, rows.span(1).1)] {
            let decoration = Decoration {
                extent: Extent::Above(line),
                fill: Fill::CurrentLine,
            };
            let Shape::Rect(shape) = decoration.shape(&style(), &area) else {
                panic!("an edge is one rectangle");
            };
            assert!((shape.rect.center().y - 100.0 - y).abs() < 0.01);
            assert!((shape.rect.height() - EDGE).abs() < 0.01);
        }
    }

    #[test]
    fn a_range_over_a_line_break_fills_a_part_of_each_line() {
        let (galley, width) = galley("abcd\nefgh", 80.0);
        let rects = text_rects(&galley, &(2..7));
        let columns: Vec<_> = rects
            .iter()
            .map(|rect| (rect.left() / width, rect.right() / width))
            .map(|(left, right)| (left.round(), right.round()))
            .collect();
        assert_eq!(columns, [(2.0, 4.0), (0.0, 2.0)]);
        assert!(rects[0].bottom() <= rects[1].top());
    }

    #[test]
    fn a_range_over_a_wrapped_line_fills_a_part_of_each_row() {
        let (galley, _) = galley("aaaa bbbb", 5.0);
        assert_eq!(galley.rows.len(), 2, "the line wrapped");
        assert_eq!(text_rects(&galley, &(3..7)).len(), 2);
    }

    #[test]
    fn an_empty_range_and_one_past_the_text_fill_nothing() {
        let (galley, _) = galley("ab", 80.0);
        assert_eq!(text_rects(&galley, &(1..1)), []);
        assert_eq!(text_rects(&galley, &(5..9)), []);
    }
}
