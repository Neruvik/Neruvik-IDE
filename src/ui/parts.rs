//! What the controls of the title bar and the rows of its menus are put together from: icons,
//! texts, dots and progress, laid out in one line.

use super::menu_icons::{self, MenuIcon};
use crate::{pal, theme};
use egui::text::{LayoutJob, TextWrapping};
use egui::{Align2, Color32, Galley, Pos2, Rect, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use std::f32::consts::TAU;
use std::sync::Arc;
use std::time::Duration;

/// The square of an icon that goes with a count.
const COUNT_ICON: f32 = 12.0;
/// The square of the tile with the first letter of a project, in the bar.
pub(super) const TILE: f32 = 20.0;
/// How long the circle of what runs without a known end takes to turn once, in seconds.
const TURN: f64 = 1.2;

/// One line of text that ends with "…" where it does not fit in `width`.
pub(super) fn text(ui: &Ui, text: &str, format: egui::TextFormat, width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), format);
    job.wrap = TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

/// A text in the normal weight.
pub(super) fn plain(ui: &Ui, content: &str, size: f32, color: Color32) -> Arc<Galley> {
    let format = egui::TextFormat::simple(egui::FontId::proportional(size), color);
    text(ui, content, format, f32::INFINITY)
}

/// A name, which stands out from the plain texts beside it.
pub(super) fn name(ui: &Ui, content: &str, color: Color32, width: f32) -> Arc<Galley> {
    let format = theme::text::weighted(theme::text::BODY, theme::text::MEDIUM, color);
    text(ui, content, format, width)
}

pub(super) enum Part {
    Icon(MenuIcon, Color32),
    Text(Arc<Galley>),
    /// A small icon with a number, such as the commits to push.
    Count(MenuIcon, Arc<Galley>, Color32),
    Dot(Color32, f32),
    /// The circle of what runs, filled as far as it got when that is known.
    Ring(Option<f32>, Color32),
    /// The first letter of a project on its color, in a square of this size.
    Tile(Arc<Galley>, Color32, f32),
    /// A number or a word on a color of its own.
    Badge(Arc<Galley>, Color32),
}

impl Part {
    /// The first letter of a project, always on the same color, to tell projects apart.
    pub(super) fn tile(ui: &Ui, project: &str, size: f32, faded: bool) -> Self {
        let letter = project.chars().next().map_or_default(|first| {
            let upper: String = first.to_uppercase().collect();
            upper
        });
        let format = theme::text::weighted(theme::text::CAPTION, theme::text::SEMIBOLD, pal().base);
        let fill = if faded {
            pal().muted
        } else {
            tile_color(project)
        };
        Self::Tile(text(ui, &letter, format, size), fill, size)
    }

    pub(super) fn badge(ui: &Ui, content: &str, fill: Color32, ink: Color32) -> Self {
        let format = theme::text::weighted(theme::text::CAPTION, theme::text::SEMIBOLD, ink);
        Self::Badge(text(ui, content, format, f32::INFINITY), fill)
    }

    pub(super) fn width(&self) -> f32 {
        match self {
            Self::Icon(..) | Self::Ring(..) => theme::control::ICON,
            Self::Text(galley) => galley.size().x,
            Self::Count(_, galley, _) => COUNT_ICON + 2.0 + galley.size().x,
            Self::Dot(_, size) | Self::Tile(_, _, size) => *size,
            Self::Badge(galley, _) => (galley.size().x + 10.0).max(16.0),
        }
    }

    pub(super) fn paint(&self, ui: &Ui, left: f32, y: f32) {
        let width = self.width();
        let center = pos2(left + width / 2.0, y);
        match self {
            Self::Icon(icon, color) => {
                menu_icons::paint(ui, square(center, theme::control::ICON), *icon, *color);
            }
            Self::Text(galley) => paint_text(ui, galley, left, y),
            Self::Count(icon, galley, color) => {
                let at = pos2(left + COUNT_ICON / 2.0, y);
                menu_icons::paint(ui, square(at, COUNT_ICON), *icon, *color);
                paint_text(ui, galley, left + COUNT_ICON + 2.0, y);
            }
            Self::Dot(color, size) => {
                ui.painter().circle_filled(center, size / 2.0, *color);
            }
            Self::Ring(progress, color) => paint_ring(ui, center, *progress, *color),
            Self::Tile(letter, fill, size) => {
                let rect = square(center, *size);
                ui.painter().rect_filled(rect, theme::radius::SMALL, *fill);
                paint_text(ui, letter, center.x - letter.size().x / 2.0, y);
            }
            Self::Badge(galley, fill) => {
                let rect = Rect::from_center_size(center, vec2(width, 16.0));
                ui.painter().rect_filled(rect, 8.0, *fill);
                paint_text(ui, galley, center.x - galley.size().x / 2.0, y);
            }
        }
    }
}

fn square(center: Pos2, size: f32) -> Rect {
    Rect::from_center_size(center, Vec2::splat(size))
}

pub(super) fn paint_text(ui: &Ui, galley: &Arc<Galley>, left: f32, y: f32) {
    let rect = Align2::LEFT_CENTER.anchor_size(pos2(left, y), galley.size());
    ui.painter()
        .galley(rect.min, Arc::clone(galley), Color32::PLACEHOLDER);
}

fn tile_color(project: &str) -> Color32 {
    let p = pal();
    let colors = [p.purple, p.green, p.blue, p.accent, p.amber];
    // FNV-1a, which spreads names that differ in a letter and stays the same in every version.
    let sum = project
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |sum, byte| {
            (sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    let index = usize::try_from(sum % colors.len() as u64).unwrap_or_default();
    colors[index]
}

fn paint_ring(ui: &Ui, center: Pos2, progress: Option<f32>, color: Color32) {
    const RADIUS: f32 = 5.5;
    let track = Stroke::new(2.0_f32, color.gamma_multiply(0.28));
    ui.painter().circle_stroke(center, RADIUS, track);
    let (from, part) = if let Some(progress) = progress {
        (0.0, progress.clamp(0.0, 1.0))
    } else {
        #[expect(clippy::cast_possible_truncation, reason = "a part of one turn")]
        let turn = (ui.input(|input| input.time) / TURN).fract() as f32;
        ui.ctx().request_repaint_after(Duration::from_millis(33));
        (turn, 0.3)
    };
    // It starts at the top.
    let points = (0_u8..=32).map(|step| {
        let at = from + part * f32::from(step) / 32.0 - 0.25;
        center + RADIUS * Vec2::angled(at * TAU)
    });
    let line = Shape::line(points.collect(), Stroke::new(2.0_f32, color));
    ui.painter().add(line);
}

/// Parts beside each other.
pub(super) struct Strip {
    pub parts: Vec<Part>,
    pub gap: f32,
}

impl Strip {
    pub(super) fn width(&self) -> f32 {
        let gaps = self.parts.len().saturating_sub(1) as f32 * self.gap;
        self.parts.iter().map(Part::width).sum::<f32>() + gaps
    }

    pub(super) fn paint(&self, ui: &Ui, mut left: f32, y: f32) {
        for part in &self.parts {
            part.paint(ui, left, y);
            left += part.width() + self.gap;
        }
    }
}

/// The ring of a control that lies in a bar or a list, where one around it would be cut.
pub(super) fn inner_ring(ui: &Ui, response: &egui::Response, radius: u8) {
    if response.has_focus() {
        let ring = Stroke::new(theme::control::RING, pal().accent);
        ui.painter()
            .rect_stroke(response.rect, radius, ring, StrokeKind::Inside);
    }
}

/// Tells a screen reader what the control shows besides its name.
pub(super) fn describe(ui: &Ui, response: &egui::Response, state: &str) {
    if !state.is_empty() {
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_description(state));
    }
}
