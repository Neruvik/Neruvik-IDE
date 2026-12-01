use super::*;

pub const INK: Color32 = Color32::from_rgb(232, 234, 244);
pub const CARD: Color32 = Color32::from_rgb(42, 46, 59);
pub const HOVER: Color32 = Color32::from_rgb(51, 56, 73);
pub const ACTIVE: Color32 = Color32::from_rgb(52, 61, 105);
pub const AGENT: Color32 = Color32::from_rgb(31, 34, 45);
pub const PANEL: Color32 = Color32::from_rgb(32, 35, 46);
pub const TERMINAL: Color32 = Color32::from_rgb(24, 27, 36);
pub const SOFT_LINE: Color32 = Color32::from_rgb(43, 48, 61);

pub fn icon_button(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    icon: usize,
    label: &str,
    active: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(31.0, 31.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    if active || response.hovered() {
        ui.painter()
            .rect_filled(rect, 6.0, if active { ACTIVE } else { HOVER });
    }
    super::ui::paint_icon(
        ui,
        atlas,
        icon,
        rect.center(),
        15.0,
        if active { ACCENT } else { MUTED },
    );
    response.on_hover_text(label)
}

pub fn maximize_button(ui: &mut Ui, maximized: bool) -> egui::Response {
    let label = if maximized {
        "Przywróć panel"
    } else {
        "Powiększ panel"
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(31.0, 31.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    if response.hovered() {
        ui.painter().rect_filled(rect, 6.0, HOVER);
    }
    let stroke = Stroke::new(1.3_f32, MUTED);
    let center = rect.center();
    if maximized {
        let back =
            egui::Rect::from_center_size(center + egui::vec2(1.8, -1.8), egui::vec2(8.0, 8.0));
        let front =
            egui::Rect::from_center_size(center + egui::vec2(-1.8, 1.8), egui::vec2(8.0, 8.0));
        ui.painter()
            .rect_stroke(back, 1.0, stroke, egui::StrokeKind::Inside);
        ui.painter().rect_filled(front, 1.0, TERMINAL);
        ui.painter()
            .rect_stroke(front, 1.0, stroke, egui::StrokeKind::Inside);
    } else {
        let frame = egui::Rect::from_center_size(center, egui::vec2(11.0, 11.0));
        ui.painter()
            .rect_stroke(frame, 1.5, stroke, egui::StrokeKind::Inside);
        ui.painter()
            .hline(frame.x_range(), frame.top() + 2.5, stroke);
    }
    response.on_hover_text(label)
}

pub fn tab(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    icon: Option<usize>,
    title: &str,
    active: bool,
    count: Option<usize>,
) -> egui::Response {
    let font = FontId::proportional(12.5);
    let galley = ui
        .painter()
        .layout_no_wrap(title.into(), font, if active { INK } else { MUTED });
    let badge = count.map(|count| {
        ui.painter()
            .layout_no_wrap(count.to_string(), FontId::proportional(10.5), INK)
    });
    let badge_width = badge
        .as_ref()
        .map_or(0.0, |badge| badge.size().x.max(8.0) + 14.0);
    let inset = if icon.is_some() { 30.0 } else { 12.0 };
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + inset + 12.0 + badge_width, 38.0),
        egui::Sense::click(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, active, title)
    });
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, CARD);
    }
    if let Some(icon) = icon {
        super::ui::paint_icon(
            ui,
            atlas,
            icon,
            egui::pos2(rect.left() + 16.0, rect.center().y),
            13.0,
            MUTED,
        );
    }
    let y = rect.center().y - galley.size().y / 2.0;
    let text_end = rect.left() + inset + galley.size().x;
    ui.painter()
        .galley(egui::pos2(rect.left() + inset, y), galley, INK);
    if let Some(badge) = badge {
        let pill = egui::Rect::from_min_size(
            egui::pos2(text_end + 6.0, rect.center().y - 8.0),
            egui::vec2(badge_width - 6.0, 16.0),
        );
        ui.painter().rect_filled(pill, 8.0, ACTIVE);
        ui.painter()
            .galley(pill.center() - badge.size() / 2.0, badge, INK);
    }
    if active {
        underline(ui, rect, 9.0);
    }
    response
}

pub fn underline(ui: &Ui, rect: egui::Rect, inset: f32) {
    ui.painter().rect_filled(
        egui::Rect::from_min_max(
            egui::pos2(rect.left() + inset, rect.bottom() - 2.0),
            egui::pos2(rect.right() - inset, rect.bottom()),
        ),
        2.0,
        ACCENT,
    );
}

pub fn bottom_border(ui: &Ui, rect: egui::Rect, color: Color32) {
    ui.painter()
        .hline(rect.x_range(), rect.bottom(), Stroke::new(1.0_f32, color));
}

pub fn window_buttons(ui: &mut Ui, ctx: &Context) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
    for (label, color, command) in [
        (
            "Zamknij okno",
            Color32::from_rgb(224, 121, 116),
            egui::ViewportCommand::Close,
        ),
        (
            "Minimalizuj",
            Color32::from_rgb(226, 179, 101),
            egui::ViewportCommand::Minimized(true),
        ),
        (
            "Zmień rozmiar okna",
            Color32::from_rgb(128, 185, 135),
            egui::ViewportCommand::Maximized(!maximized),
        ),
    ] {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(14.0, 26.0), egui::Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        ui.painter().circle_filled(
            rect.center(),
            5.5,
            if response.hovered() {
                color.gamma_multiply(0.82)
            } else {
                color
            },
        );
        if response.on_hover_text(label).clicked() {
            ctx.send_viewport_cmd(command);
        }
    }
    ui.add_space(13.0);
}

pub fn install_native_fonts(ctx: &Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut insert = |name: &str, path: &Path, family| {
        if let Ok(bytes) = fs::read(path) {
            fonts
                .font_data
                .insert(name.into(), egui::FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, name.into());
        }
    };
    if cfg!(target_os = "macos") {
        insert(
            "mac-interface",
            Path::new("/System/Library/Fonts/SFNS.ttf"),
            egui::FontFamily::Proportional,
        );
        insert(
            "mac-code",
            Path::new("/System/Library/Fonts/SFNSMono.ttf"),
            egui::FontFamily::Monospace,
        );
    } else if cfg!(windows) {
        if let Some(directory) = std::env::var_os("WINDIR") {
            let folder = PathBuf::from(directory).join("Fonts");
            insert(
                "win-interface",
                &folder.join("segoeui.ttf"),
                egui::FontFamily::Proportional,
            );
            insert(
                "win-code",
                &folder.join("consola.ttf"),
                egui::FontFamily::Monospace,
            );
        }
    }
    ctx.set_fonts(fonts);
}

fn toolbar_button(ui: &mut Ui, label: &str, enabled: bool) -> egui::Response {
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    if enabled && response.hovered() {
        ui.painter().rect_filled(rect, 6.0, HOVER);
    }
    response.on_hover_text(label)
}

pub fn run_button(ui: &mut Ui, label: &str, enabled: bool) -> egui::Response {
    let response = toolbar_button(ui, label, enabled);
    let c = response.rect.center();
    let color = if enabled {
        GREEN
    } else {
        MUTED.gamma_multiply(0.5)
    };
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(c.x - 3.5, c.y - 5.5),
            egui::pos2(c.x + 5.5, c.y),
            egui::pos2(c.x - 3.5, c.y + 5.5),
        ],
        color,
        Stroke::NONE,
    ));
    response
}

pub fn stop_button(ui: &mut Ui, label: &str) -> egui::Response {
    let response = toolbar_button(ui, label, true);
    ui.painter().rect_filled(
        egui::Rect::from_center_size(response.rect.center(), egui::vec2(9.0, 9.0)),
        2.0,
        Color32::from_rgb(224, 121, 116),
    );
    response
}

pub fn shelf_button(ui: &mut Ui, label: &str) -> egui::Response {
    let response = toolbar_button(ui, label, true);
    let c = response.rect.center();
    let stroke = Stroke::new(1.4_f32, MUTED);
    let painter = ui.painter();
    painter.line_segment(
        [c + egui::vec2(-7.0, 5.0), c + egui::vec2(7.0, 5.0)],
        stroke,
    );
    painter.line_segment(
        [c + egui::vec2(-7.0, 5.0), c + egui::vec2(-7.0, -1.0)],
        stroke,
    );
    painter.line_segment(
        [c + egui::vec2(7.0, 5.0), c + egui::vec2(7.0, -1.0)],
        stroke,
    );
    painter.rect_stroke(
        egui::Rect::from_center_size(c + egui::vec2(-2.0, -1.0), egui::vec2(5.0, 6.0)),
        1.0,
        stroke,
        egui::StrokeKind::Inside,
    );
    painter.rect_stroke(
        egui::Rect::from_center_size(c + egui::vec2(3.5, 0.0), egui::vec2(4.0, 4.0)),
        1.0,
        stroke,
        egui::StrokeKind::Inside,
    );
    response
}

pub fn settings_button(ui: &mut Ui, label: &str) -> egui::Response {
    let response = toolbar_button(ui, label, true);
    let c = response.rect.center();
    let stroke = Stroke::new(1.4_f32, MUTED);
    for step in 0..8 {
        let angle = step as f32 * std::f32::consts::FRAC_PI_4;
        let (sin, cos) = angle.sin_cos();
        ui.painter().line_segment(
            [
                egui::pos2(c.x + cos * 4.5, c.y + sin * 4.5),
                egui::pos2(c.x + cos * 7.0, c.y + sin * 7.0),
            ],
            stroke,
        );
    }
    ui.painter().circle_stroke(c, 4.5, stroke);
    ui.painter().circle_stroke(c, 1.8, stroke);
    response
}

pub fn windows_controls(ui: &mut Ui, ctx: &Context) {
    if !cfg!(windows) {
        return;
    }
    let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
    let stroke = Stroke::new(1.0_f32, INK);
    for (label, command) in [
        ("Zamknij okno", egui::ViewportCommand::Close),
        (
            if maximized {
                "Przywróć"
            } else {
                "Maksymalizuj"
            },
            egui::ViewportCommand::Maximized(!maximized),
        ),
        ("Minimalizuj", egui::ViewportCommand::Minimized(true)),
    ] {
        let close = matches!(command, egui::ViewportCommand::Close);
        let (rect, response) = ui.allocate_exact_size(egui::vec2(44.0, 30.0), egui::Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        if response.hovered() {
            ui.painter().rect_filled(
                rect,
                4.0,
                if close {
                    Color32::from_rgb(196, 43, 28)
                } else {
                    HOVER
                },
            );
        }
        let c = rect.center();
        match command {
            egui::ViewportCommand::Close => {
                ui.painter().line_segment(
                    [
                        egui::pos2(c.x - 5.0, c.y - 5.0),
                        egui::pos2(c.x + 5.0, c.y + 5.0),
                    ],
                    stroke,
                );
                ui.painter().line_segment(
                    [
                        egui::pos2(c.x + 5.0, c.y - 5.0),
                        egui::pos2(c.x - 5.0, c.y + 5.0),
                    ],
                    stroke,
                );
            }
            egui::ViewportCommand::Minimized(_) => {
                ui.painter().hline(c.x - 5.0..=c.x + 5.0, c.y, stroke);
            }
            _ => {
                ui.painter().rect_stroke(
                    egui::Rect::from_center_size(c, egui::vec2(10.0, 10.0)),
                    1.0,
                    stroke,
                    egui::StrokeKind::Inside,
                );
            }
        }
        if response.on_hover_text(label).clicked() {
            ctx.send_viewport_cmd(command);
        }
    }
    ui.add_space(6.0);
}

const EDGE: f32 = 5.0;
const CORNER: f32 = 14.0;

fn resize_direction(window: egui::Rect, pointer: egui::Pos2) -> Option<egui::ResizeDirection> {
    use egui::ResizeDirection::*;
    if !window.contains(pointer) {
        return None;
    }
    let near = |distance: f32, limit: f32| distance <= limit;
    let west = near(pointer.x - window.left(), EDGE);
    let east = near(window.right() - pointer.x, EDGE);
    let north = near(pointer.y - window.top(), EDGE);
    let south = near(window.bottom() - pointer.y, EDGE);
    let west_corner = near(pointer.x - window.left(), CORNER);
    let east_corner = near(window.right() - pointer.x, CORNER);
    let north_corner = near(pointer.y - window.top(), CORNER);
    let south_corner = near(window.bottom() - pointer.y, CORNER);
    Some(match () {
        _ if (north && west_corner) || (west && north_corner) => NorthWest,
        _ if (north && east_corner) || (east && north_corner) => NorthEast,
        _ if (south && west_corner) || (west && south_corner) => SouthWest,
        _ if (south && east_corner) || (east && south_corner) => SouthEast,
        _ if north => North,
        _ if south => South,
        _ if west => West,
        _ if east => East,
        _ => return None,
    })
}

fn resize_cursor(direction: egui::ResizeDirection) -> egui::CursorIcon {
    use egui::{CursorIcon, ResizeDirection::*};
    match direction {
        North => CursorIcon::ResizeNorth,
        South => CursorIcon::ResizeSouth,
        West => CursorIcon::ResizeWest,
        East => CursorIcon::ResizeEast,
        NorthWest => CursorIcon::ResizeNorthWest,
        NorthEast => CursorIcon::ResizeNorthEast,
        SouthWest => CursorIcon::ResizeSouthWest,
        SouthEast => CursorIcon::ResizeSouthEast,
    }
}

// Without system decorations Windows gives the window no resize border, so the edges are handled here.
pub fn resize_edges(ctx: &Context) {
    let (maximized, fullscreen) = ctx.input(|input| {
        let viewport = input.viewport();
        (
            viewport.maximized.unwrap_or(false),
            viewport.fullscreen.unwrap_or(false),
        )
    });
    if !cfg!(windows) || maximized || fullscreen {
        return;
    }
    edge_areas(ctx);
}

fn edge_areas(ctx: &Context) {
    let window = ctx.screen_rect();
    let (pointer, pressed) =
        ctx.input(|input| (input.pointer.hover_pos(), input.pointer.primary_pressed()));
    let Some(direction) = pointer.and_then(|pointer| resize_direction(window, pointer)) else {
        return;
    };
    ctx.set_cursor_icon(resize_cursor(direction));
    if pressed {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
    }
}

#[cfg(test)]
mod resize_tests {
    use super::*;
    use egui::ResizeDirection::*;

    #[test]
    fn edges_and_corners_map_to_resize_directions() {
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0));
        for (x, y, expected) in [
            (450.0, 1.0, Some(North)),
            (450.0, 599.0, Some(South)),
            (1.0, 300.0, Some(West)),
            (899.0, 300.0, Some(East)),
            (2.0, 2.0, Some(NorthWest)),
            (10.0, 2.0, Some(NorthWest)),
            (898.0, 12.0, Some(NorthEast)),
            (3.0, 590.0, Some(SouthWest)),
            (895.0, 599.0, Some(SouthEast)),
            (450.0, 300.0, None),
            (950.0, 300.0, None),
        ] {
            assert_eq!(
                resize_direction(window, egui::pos2(x, y)),
                expected,
                "{x},{y}"
            );
        }
    }

    #[test]
    fn resize_edges_leave_the_window_clickable() {
        let ctx = Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::PointerMoved(egui::pos2(1398.0, 450.0))],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |_| {});
                edge_areas(ctx);
            });
        }
        for point in [(1300.0, 450.0), (700.0, 850.0), (1397.0, 897.0), (2.0, 2.0)] {
            let layer = ctx.layer_id_at(egui::pos2(point.0, point.1));
            assert_eq!(
                layer.map(|layer| layer.order),
                Some(egui::Order::Background)
            );
        }
    }
}
