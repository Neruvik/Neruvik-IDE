//! The icons of the panels around the editor: from the app's icon strip, or drawn as lines.

use crate::chrome::{paint_gear, paint_icon};
use crate::tool_windows::Panel;
use crate::{Color32, Dock, Sidebar, Stream, Stroke, Ui};
use egui::{Pos2, Shape, vec2};

/// Lines and circles of an icon, in a square from -1 to 1.
pub(crate) struct Drawing {
    lines: &'static [&'static [(f32, f32)]],
    circles: &'static [(f32, f32, f32)],
}

#[derive(Clone, Copy)]
pub(crate) enum PanelIcon {
    /// A place in the icon strip.
    Strip(usize),
    Gear,
    Drawn(&'static Drawing),
}

impl PanelIcon {
    pub(crate) fn paint(
        self,
        ui: &Ui,
        atlas: Option<&egui::TextureHandle>,
        center: Pos2,
        size: f32,
        ink: Color32,
    ) {
        match self {
            Self::Strip(index) => paint_icon(ui, atlas, index, center, size, ink),
            Self::Gear => paint_gear(ui, center, size / 16.0, ink),
            Self::Drawn(drawing) => {
                let stroke = Stroke::new((size / 12.0).max(1.1), ink);
                let half = size * 0.44;
                for line in drawing.lines {
                    let points = line.iter().map(|&(x, y)| center + vec2(x, y) * half);
                    ui.painter().add(Shape::line(points.collect(), stroke));
                }
                for &(x, y, radius) in drawing.circles {
                    let at = center + vec2(x, y) * half;
                    ui.painter().circle_stroke(at, radius * half, stroke);
                }
            }
        }
    }
}

/// Two branches with a request to join them.
static REVIEWS: Drawing = Drawing {
    lines: &[
        &[(-0.65, -0.4), (-0.65, 0.4)],
        &[(0.65, 0.4), (0.65, -0.35), (0.35, -0.65), (-0.1, -0.65)],
        &[(0.2, -0.95), (-0.1, -0.65), (0.2, -0.35)],
    ],
    circles: &[
        (-0.65, -0.68, 0.27),
        (-0.65, 0.68, 0.27),
        (0.65, 0.68, 0.27),
    ],
};

/// A list with ticks.
static TASKS: Drawing = Drawing {
    lines: &[
        &[(-0.95, -0.6), (-0.7, -0.35), (-0.3, -0.85)],
        &[(-0.95, 0.5), (-0.7, 0.75), (-0.3, 0.25)],
        &[(0.1, -0.6), (0.95, -0.6)],
        &[(0.1, 0.5), (0.95, 0.5)],
    ],
    circles: &[],
};

/// A cylinder.
static DATABASE: Drawing = Drawing {
    lines: &[
        &[
            (-0.8, -0.65),
            (-0.5, -0.88),
            (0.0, -0.95),
            (0.5, -0.88),
            (0.8, -0.65),
            (0.5, -0.42),
            (0.0, -0.35),
            (-0.5, -0.42),
            (-0.8, -0.65),
            (-0.8, 0.65),
            (-0.5, 0.88),
            (0.0, 0.95),
            (0.5, 0.88),
            (0.8, 0.65),
            (0.8, -0.65),
        ],
        &[
            (-0.8, 0.0),
            (-0.5, 0.23),
            (0.0, 0.3),
            (0.5, 0.23),
            (0.8, 0.0),
        ],
    ],
    circles: &[],
};

/// A pencil over a line.
static SCRATCHES: Drawing = Drawing {
    lines: &[
        &[
            (-0.85, 0.4),
            (0.4, -0.85),
            (0.8, -0.45),
            (-0.45, 0.8),
            (-0.95, 0.9),
            (-0.85, 0.4),
        ],
        &[(0.15, 0.9), (0.95, 0.9)],
    ],
    circles: &[],
};

/// A bug.
static DEBUG: Drawing = Drawing {
    lines: &[
        &[(-0.95, 0.15), (-0.5, 0.15)],
        &[(0.5, 0.15), (0.95, 0.15)],
        &[(-0.85, -0.5), (-0.42, -0.15)],
        &[(0.85, -0.5), (0.42, -0.15)],
        &[(-0.8, 0.85), (-0.4, 0.5)],
        &[(0.8, 0.85), (0.4, 0.5)],
        &[(0.0, -0.3), (0.0, 0.8)],
        &[(-0.4, -0.95), (-0.18, -0.6)],
        &[(0.4, -0.95), (0.18, -0.6)],
    ],
    circles: &[(0.0, 0.2, 0.55)],
};

/// Lines of text.
static OUTPUT: Drawing = Drawing {
    lines: &[
        &[(-0.9, -0.75), (0.9, -0.75)],
        &[(-0.9, -0.25), (0.4, -0.25)],
        &[(-0.9, 0.25), (0.9, 0.25)],
        &[(-0.9, 0.75), (0.1, 0.75)],
    ],
    circles: &[],
};

/// A target.
static USAGES: Drawing = Drawing {
    lines: &[
        &[(0.0, -0.98), (0.0, -0.45)],
        &[(0.0, 0.45), (0.0, 0.98)],
        &[(-0.98, 0.0), (-0.45, 0.0)],
        &[(0.45, 0.0), (0.98, 0.0)],
    ],
    circles: &[(0.0, 0.0, 0.7), (0.0, 0.0, 0.12)],
};

pub(crate) fn panel_icon(panel: Panel) -> PanelIcon {
    use PanelIcon::{Drawn, Strip};
    match panel {
        Panel::Side(Sidebar::Project) => Strip(0),
        Panel::Side(Sidebar::Git) => Strip(2),
        Panel::Side(Sidebar::Reviews) => Drawn(&REVIEWS),
        Panel::Side(Sidebar::Specs) => Drawn(&TASKS),
        Panel::Side(Sidebar::Databases) | Panel::Http => Drawn(&DATABASE),
        Panel::Side(Sidebar::Scratches) => Drawn(&SCRATCHES),
        Panel::Agent => Strip(7),
        Panel::Dock(Dock::Process(Stream::Terminal)) => Strip(4),
        Panel::Dock(Dock::Problems) => Strip(6),
        Panel::Dock(Dock::History | Dock::Branches) => Strip(12),
        // All results share this one.
        Panel::Dock(
            Dock::Tests
            | Dock::Process(Stream::Output)
            | Dock::Elasticsearch
            | Dock::Http
            | Dock::Sql,
        ) => Drawn(&OUTPUT),
        Panel::Dock(Dock::Debug) => Drawn(&DEBUG),
        Panel::Dock(Dock::Make) => Strip(10),
        Panel::Dock(Dock::Search) => Strip(1),
        Panel::Dock(Dock::Usages) => Drawn(&USAGES),
    }
}
