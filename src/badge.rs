//! A number or a word on a pill: a count or a state. Nobody can press it.

use std::sync::Arc;

use egui::epaint::RectShape;
use egui::text::LayoutJob;
use egui::{
    Color32, Galley, Painter, Pos2, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, Ui,
    Widget, WidgetInfo, pos2, vec2,
};

use crate::pal;
use crate::theme::{badge, text};

/// What the color of a badge says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tone {
    /// A fact or a count.
    Neutral,
    /// What is current, such as the branch.
    Accent,
    Success,
    Warning,
    Error,
}

impl Tone {
    /// The fill, the line around it and the text.
    fn colors(self) -> (Color32, Option<Color32>, Color32) {
        let p = pal();
        match self {
            Self::Neutral => (p.soft_line, None, p.ink),
            Self::Accent => (p.active, None, p.active_ink),
            Self::Success => (p.card, Some(p.green), p.green),
            Self::Warning => (p.card, Some(p.amber), p.amber),
            Self::Error => (p.error, None, p.on_accent),
        }
    }
}

#[must_use = "a badge is only drawn when it is added to a `Ui` or painted"]
pub(crate) struct Badge {
    text: String,
    tone: Tone,
    padding: f32,
    widest: f32,
}

impl Badge {
    pub(crate) fn new(text: impl Into<String>, tone: Tone) -> Self {
        Self {
            text: text.into(),
            tone,
            padding: badge::PADDING,
            widest: f32::INFINITY,
        }
    }

    /// The number beside a title, in red for problems. It is a circle at least.
    pub(crate) fn count(text: impl Into<String>, problem: bool) -> Self {
        let tone = if problem { Tone::Error } else { Tone::Neutral };
        Self {
            padding: badge::COUNT_PADDING,
            ..Self::new(text, tone)
        }
    }

    /// Cuts a long text off at this width of the badge.
    pub(crate) fn widest(mut self, width: f32) -> Self {
        self.widest = width;
        self
    }

    /// Lays the text out, for a place in a row that is laid out by hand. What the row says to a
    /// screen reader has to name it.
    pub(crate) fn lay_out(self, painter: &Painter) -> Laid {
        let (_, _, ink) = self.tone.colors();
        let format = text::weighted(text::CAPTION, text::SEMIBOLD, ink);
        let mut job = LayoutJob::single_section(self.text, format);
        job.wrap = egui::text::TextWrapping {
            max_width: self.widest - 2.0 * self.padding,
            max_rows: 1,
            break_anywhere: true,
            ..egui::text::TextWrapping::default()
        };
        Laid {
            text: painter.layout_job(job),
            tone: self.tone,
            padding: self.padding,
        }
    }

    pub(crate) fn width(self, ui: &Ui) -> f32 {
        self.lay_out(ui.painter()).width()
    }
}

/// A badge that knows its width.
pub(crate) struct Laid {
    text: Arc<Galley>,
    tone: Tone,
    padding: f32,
}

impl Laid {
    pub(crate) fn width(&self) -> f32 {
        (self.text.size().x + 2.0 * self.padding).max(badge::HEIGHT)
    }

    /// Paints it from `left`, with its middle at the height `y`.
    pub(crate) fn paint(&self, painter: &Painter, left: f32, y: f32) -> Rect {
        painter.extend(self.shapes(left, y));
        self.place(left, y)
    }

    fn place(&self, left: f32, y: f32) -> Rect {
        let size = vec2(self.width(), badge::HEIGHT);
        Rect::from_min_size(pos2(left, y - size.y / 2.0), size)
    }

    /// The pill and its text, for a component that paints them later.
    pub(crate) fn shapes(&self, left: f32, y: f32) -> [Shape; 2] {
        let rect = self.place(left, y);
        let (fill, line, ink) = self.tone.colors();
        let line = line.map_or(Stroke::NONE, |line| Stroke::new(1.0_f32, line));
        let radius = badge::HEIGHT / 2.0;
        let pill = RectShape::new(rect, radius, fill, line, StrokeKind::Inside);
        let at: Pos2 = rect.center() - self.text.size() / 2.0;
        [pill.into(), Shape::galley(at, Arc::clone(&self.text), ink)]
    }
}

impl Widget for Badge {
    fn ui(self, ui: &mut Ui) -> Response {
        let whole = self.text.clone();
        let laid = self.lay_out(ui.painter());
        let size = vec2(laid.width(), badge::HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(Role::Label, ui.is_enabled(), &whole));
        if ui.is_rect_visible(rect) {
            laid.paint(ui.painter(), rect.left(), rect.center().y);
        }
        if laid.text.elided {
            response.on_hover_text(whole)
        } else {
            response
        }
    }
}

#[cfg(test)]
mod tests;
