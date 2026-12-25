use super::{Color32, Context, FontId, Path, PathBuf, Stroke, Ui, fs, git, pal};

pub fn icon_button(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    icon: usize,
    label: &str,
    active: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(31.0, 31.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    if active || response.hovered() || response.has_focus() {
        let border = if response.has_focus() {
            Stroke::new(1.0_f32, pal().accent)
        } else if active {
            Stroke::new(1.0_f32, pal().accent_line)
        } else {
            Stroke::NONE
        };
        ui.painter().rect(
            rect,
            7,
            if active { pal().active } else { pal().hover },
            border,
            egui::StrokeKind::Inside,
        );
    }
    super::chrome::paint_icon(
        ui,
        atlas,
        icon,
        rect.center(),
        15.0,
        if active { pal().accent } else { pal().muted },
    );
    response.on_hover_text(label)
}

pub fn maximize_button(ui: &mut Ui, maximized: bool) -> egui::Response {
    let label = if maximized {
        t!("chrome.panel.restore")
    } else {
        t!("chrome.panel.maximize")
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(31.0, 31.0), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &*label));
    if response.hovered() {
        ui.painter().rect_filled(rect, 6.0, pal().hover);
    }
    let stroke = Stroke::new(1.3_f32, pal().muted);
    let center = rect.center();
    if maximized {
        let back =
            egui::Rect::from_center_size(center + egui::vec2(1.8, -1.8), egui::vec2(8.0, 8.0));
        let front =
            egui::Rect::from_center_size(center + egui::vec2(-1.8, 1.8), egui::vec2(8.0, 8.0));
        ui.painter()
            .rect_stroke(back, 1.0, stroke, egui::StrokeKind::Inside);
        ui.painter().rect_filled(front, 1.0, pal().terminal);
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

pub fn picker(
    ui: &mut Ui,
    id: &str,
    width: f32,
    text: &str,
    dot: Option<Color32>,
    add_contents: impl FnOnce(&mut Ui),
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::click());
    let popup = ui.make_persistent_id(("picker", id));
    let open = egui::Popup::is_id_open(ui.ctx(), popup);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, text));
    let hovered = response.hovered();
    let fill = if open {
        pal().active
    } else if hovered {
        pal().hover
    } else {
        pal().side
    };
    let border = if response.has_focus() {
        pal().accent
    } else if hovered || open {
        pal().accent_line
    } else {
        pal().line
    };
    ui.painter().rect(
        rect,
        9,
        fill,
        Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    let mut left = rect.left() + 10.0;
    if let Some(color) = dot {
        ui.painter()
            .circle_filled(egui::pos2(left + 3.5, rect.center().y), 3.5, color);
        left += 13.0;
    }
    let arrow = egui::pos2(rect.right() - 13.0, rect.center().y);
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), FontId::proportional(12.5), pal().ink);
    let clip = egui::Rect::from_min_max(
        egui::pos2(left, rect.top()),
        egui::pos2(arrow.x - 8.0, rect.bottom()),
    );
    ui.painter().with_clip_rect(clip).galley(
        egui::pos2(left, rect.center().y - galley.size().y / 2.0),
        galley,
        pal().ink,
    );
    ui.painter().add(egui::Shape::line(
        vec![
            arrow + egui::vec2(-3.5, -1.5),
            arrow + egui::vec2(0.0, 2.5),
            arrow + egui::vec2(3.5, -1.5),
        ],
        Stroke::new(1.0_f32, pal().muted),
    ));
    // `from_response` would keep the popup open for good: this one toggles on a click.
    egui::Popup::from_toggle_button_response(&response)
        .id(popup)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        .width(response.rect.width())
        .show(|ui| {
            ui.set_min_width(width - 12.0);
            add_contents(ui);
        });
    response
}

pub fn tab(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    icon: Option<usize>,
    title: &str,
    active: bool,
    count: Option<usize>,
    icons_only: bool,
) -> egui::Response {
    let badge = count.map(|count| Badge {
        count,
        warning: false,
    });
    tab_with_badge(ui, atlas, icon, title, active, badge, icons_only)
}

/// The number beside a tab's title; a warning one is filled with the amber of the palette.
#[derive(Clone, Copy)]
pub struct Badge {
    pub count: usize,
    pub warning: bool,
}

pub fn tab_with_badge(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    icon: Option<usize>,
    title: &str,
    active: bool,
    count: Option<Badge>,
    icons_only: bool,
) -> egui::Response {
    let warning = count.is_some_and(|badge| badge.warning);
    let count = count.map(|badge| badge.count);
    let icons_only = icons_only && atlas.is_some() && icon.is_some();
    let font = FontId::proportional(12.5);
    let galley = ui.painter().layout_no_wrap(
        if icons_only {
            String::new()
        } else {
            title.into()
        },
        font,
        if active { pal().ink } else { pal().muted },
    );
    let (fill, badge_ink) = match (warning, pal().is_light()) {
        (false, _) => (pal().active, pal().ink),
        (true, true) => (pal().amber, Color32::WHITE),
        (true, false) => (pal().amber, pal().base),
    };
    let badge = count.map(|count| {
        ui.painter()
            .layout_no_wrap(count.to_string(), FontId::proportional(10.5), badge_ink)
    });
    let badge_width = badge
        .as_ref()
        .map_or(0.0, |badge| badge.size().x.max(8.0) + 14.0);
    let inset = if icons_only {
        26.0
    } else if icon.is_some() {
        30.0
    } else {
        12.0
    };
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + inset + 12.0 + badge_width, 38.0),
        egui::Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, title));
    if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, pal().card);
    }
    if let Some(icon) = icon {
        super::chrome::paint_icon(
            ui,
            atlas,
            icon,
            egui::pos2(
                rect.left() + if icons_only { 18.0 } else { 16.0 },
                rect.center().y,
            ),
            if icons_only { 16.0 } else { 13.0 },
            pal().muted,
        );
    }
    let y = rect.center().y - galley.size().y / 2.0;
    let text_end = rect.left() + inset + galley.size().x;
    ui.painter()
        .galley(egui::pos2(rect.left() + inset, y), galley, pal().ink);
    if let Some(badge) = badge {
        let pill = egui::Rect::from_min_size(
            egui::pos2(text_end + 6.0, rect.center().y - 8.0),
            egui::vec2(badge_width - 6.0, 16.0),
        );
        ui.painter().rect_filled(pill, 8.0, fill);
        ui.painter()
            .galley(pill.center() - badge.size() / 2.0, badge, badge_ink);
    }
    if active {
        underline(ui, rect, 9.0, pal().accent);
    }
    if icons_only {
        response.on_hover_text(title)
    } else {
        response
    }
}

/// The height of a tab, and the side of the square buttons next to the tabs.
pub const TAB_HEIGHT: f32 = 42.0;

/// The red fill of a close button under the pointer, and while pressed.
pub fn close_fill(pressed: bool) -> Color32 {
    if pressed {
        Color32::from_rgb(241, 112, 122)
    } else {
        Color32::from_rgb(232, 17, 35)
    }
}

/// A flat square button as tall as a tab: red under the pointer for closing, otherwise a faint
/// tint of the text color.
pub fn tab_button(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    icon: usize,
    label: &str,
    closes: bool,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(TAB_HEIGHT, TAB_HEIGHT), egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let hovered = response.hovered();
    if hovered {
        let pressed = response.is_pointer_button_down_on();
        let ink = pal().ink;
        let fill = if closes {
            close_fill(pressed)
        } else {
            Color32::from_rgba_unmultiplied(
                ink.r(),
                ink.g(),
                ink.b(),
                if pressed { 30 } else { 20 },
            )
        };
        ui.painter().rect_filled(rect, 0.0, fill);
    }
    let glyph = if hovered && closes {
        Color32::WHITE
    } else {
        pal().muted
    };
    paint_icon(ui, atlas, icon, rect.center(), 13.0, glyph);
    response.on_hover_text(label)
}

pub fn underline(ui: &Ui, rect: egui::Rect, inset: f32, color: Color32) {
    ui.painter().rect_filled(
        egui::Rect::from_min_max(
            egui::pos2(rect.left() + inset, rect.bottom() - 2.0),
            egui::pos2(rect.right() - inset, rect.bottom()),
        ),
        2.0,
        color,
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
            t!("chrome.window.close"),
            Color32::from_rgb(224, 121, 116),
            egui::ViewportCommand::Close,
        ),
        (
            t!("chrome.window.minimize"),
            Color32::from_rgb(226, 179, 101),
            egui::ViewportCommand::Minimized(true),
        ),
        (
            t!("chrome.window.resize"),
            Color32::from_rgb(128, 185, 135),
            egui::ViewportCommand::Maximized(!maximized),
        ),
    ] {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(14.0, 26.0), egui::Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &*label));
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

/// Install the interface and code fonts: the system's on macOS and Windows, Inter and Roboto
/// Mono, as in the design, on Linux.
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
    } else if cfg!(windows)
        && let Some(directory) = std::env::var_os("WINDIR")
    {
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
    // On Linux there is no system font to rely on, so the design's fonts go first and the
    // default ones stay behind them for the glyphs they lack. macOS and Windows keep theirs,
    // and the files are not compiled in there.
    #[cfg(target_os = "linux")]
    for (name, bytes, family) in [
        (
            "inter",
            &include_bytes!("../assets/fonts/Inter.ttf")[..],
            egui::FontFamily::Proportional,
        ),
        (
            "roboto-mono",
            &include_bytes!("../assets/fonts/RobotoMono.ttf")[..],
            egui::FontFamily::Monospace,
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), egui::FontData::from_static(bytes).into());
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, name.into());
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
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    if enabled && (response.hovered() || response.has_focus()) {
        ui.painter().rect(
            rect,
            7,
            pal().hover,
            if response.has_focus() {
                Stroke::new(1.0_f32, pal().accent)
            } else {
                Stroke::NONE
            },
            egui::StrokeKind::Inside,
        );
    }
    response.on_hover_text(label)
}

pub(super) fn reveal_button(ui: &mut Ui, enabled: bool) -> egui::Response {
    let response = toolbar_button(ui, &t!("sidebar.project.reveal"), enabled);
    let center = response.rect.center();
    let stroke = Stroke::new(1.4_f32, if enabled { pal().ink } else { pal().muted });
    ui.painter().circle_stroke(center, 5.5, stroke);
    for axis in [egui::Vec2::X, egui::Vec2::Y] {
        for direction in [axis, -axis] {
            ui.painter()
                .line_segment([center + direction * 3.5, center + direction * 8.5], stroke);
        }
    }
    response
}

pub fn run_button(ui: &mut Ui, label: &str, enabled: bool) -> egui::Response {
    let response = toolbar_button(ui, label, enabled);
    let color = if enabled {
        pal().green
    } else {
        pal().muted.gamma_multiply(0.5)
    };
    paint_play(ui, response.rect.center(), 1.0, color);
    response
}

/// The triangle that stands for running.
pub fn paint_play(ui: &Ui, center: egui::Pos2, scale: f32, color: Color32) {
    let points = [(-3.5, -5.5), (5.5, 0.0), (-3.5, 5.5)];
    let points = points.map(|(x, y)| center + scale * egui::vec2(x, y));
    let triangle = egui::Shape::convex_polygon(points.to_vec(), color, Stroke::NONE);
    ui.painter().add(triangle);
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
    if !response.has_focus() {
        ui.painter().rect_stroke(
            response.rect,
            7,
            Stroke::new(
                1.0_f32,
                if response.hovered() {
                    pal().accent_line
                } else {
                    pal().line
                },
            ),
            egui::StrokeKind::Inside,
        );
    }
    let c = response.rect.center();
    let stroke = Stroke::new(1.4_f32, pal().muted);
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
    let stroke = Stroke::new(1.4_f32, pal().muted);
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

/// Gives the borderless Windows window the system shadow, as a decorated one has. Extending the
/// frame by one pixel into the client area makes the compositor draw it; other platforms already
/// get it from the compositor or draw their own outline.
#[cfg(windows)]
pub fn enable_window_shadow(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
    use windows_sys::Win32::UI::Controls::MARGINS;

    let Ok(handle) = cc.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(window) = handle.as_raw() else {
        return;
    };
    let margins = MARGINS {
        cxLeftWidth: 1,
        cxRightWidth: 1,
        cyTopHeight: 1,
        cyBottomHeight: 1,
    };
    // SAFETY: the handle belongs to the live window being created, and `margins` outlives the call.
    unsafe { DwmExtendFrameIntoClientArea(window.hwnd.get() as _, &raw const margins) };
}

#[cfg(not(windows))]
pub fn enable_window_shadow(_: &eframe::CreationContext<'_>) {}

/// Whether Neruvik draws its own window frame and buttons instead of the system's.
pub const fn custom_frame() -> bool {
    cfg!(any(windows, target_os = "linux"))
}

pub fn windows_controls(ui: &mut Ui, ctx: &Context) {
    if !custom_frame() {
        return;
    }
    let maximized = ctx.input(|input| input.viewport().maximized.unwrap_or(false));
    let screen = ctx.content_rect();
    // The title bar's full height: the content area plus the margin of its frame on both sides.
    let (bar_top, bar_bottom) = (
        ui.max_rect().top() - TITLE_BAR_MARGIN,
        ui.max_rect().bottom() + TITLE_BAR_MARGIN,
    );
    for (index, (label, command)) in [
        (t!("chrome.window.close"), egui::ViewportCommand::Close),
        (
            if maximized {
                t!("chrome.window.restore")
            } else {
                t!("chrome.window.maximize")
            },
            egui::ViewportCommand::Maximized(!maximized),
        ),
        (
            t!("chrome.window.minimize"),
            egui::ViewportCommand::Minimized(true),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let close = matches!(command, egui::ViewportCommand::Close);
        // The close button's last stretch lies in the margin of the title bar's frame.
        let width = if close {
            CONTROL_WIDTH - TITLE_BAR_MARGIN
        } else {
            CONTROL_WIDTH
        };
        let (slot, _) = ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::hover());
        // The button fills the whole title bar height, and the close button also the corner
        // that the bar's inner margin leaves free, like the buttons of a native window.
        let rect = egui::Rect::from_min_max(
            egui::pos2(slot.left(), bar_top),
            egui::pos2(
                if close { screen.right() } else { slot.right() },
                bar_bottom,
            ),
        );
        let response = ui
            .interact(
                rect,
                ui.scope_id().with(("window-control", index)),
                egui::Sense::click(),
            )
            .on_hover_text(&*label);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &*label));
        let pressed = response.is_pointer_button_down_on();
        if response.hovered() || pressed {
            ui.painter()
                .rect_filled(rect, 0.0, control_fill(close, pressed));
        }
        let glyph = if close && response.hovered() {
            Color32::WHITE
        } else {
            pal().ink
        };
        paint_control_glyph(
            ui,
            &command,
            maximized,
            egui::pos2(rect.center().x, slot.center().y),
            Stroke::new(1.0_f32, glyph),
        );
        if response.clicked() {
            ctx.send_viewport_cmd(command);
        }
    }
    ui.add_space(6.0);
}

const CONTROL_WIDTH: f32 = 46.0;
/// The height of the title bar's content, inside the margin of its frame.
pub const TITLE_BAR_HEIGHT: f32 = 53.0;
/// The inner margin of the title bar's frame, as in `bar` in `main.rs`.
const TITLE_BAR_MARGIN: f32 = 8.0;

/// The hover and pressed backgrounds: red for closing, a faint tint of the text color for the
/// rest, which stays visible on both light and dark themes.
fn control_fill(close: bool, pressed: bool) -> Color32 {
    if close {
        return if pressed {
            Color32::from_rgb(241, 112, 122)
        } else {
            Color32::from_rgb(232, 17, 35)
        };
    }
    let ink = pal().ink;
    Color32::from_rgba_unmultiplied(ink.r(), ink.g(), ink.b(), if pressed { 30 } else { 20 })
}

fn paint_control_glyph(
    ui: &Ui,
    command: &egui::ViewportCommand,
    maximized: bool,
    c: egui::Pos2,
    stroke: Stroke,
) {
    let painter = ui.painter();
    match command {
        egui::ViewportCommand::Close => {
            painter.line_segment(
                [c + egui::vec2(-5.0, -5.0), c + egui::vec2(5.0, 5.0)],
                stroke,
            );
            painter.line_segment(
                [c + egui::vec2(5.0, -5.0), c + egui::vec2(-5.0, 5.0)],
                stroke,
            );
        }
        egui::ViewportCommand::Minimized(_) => {
            painter.hline(c.x - 5.0..=c.x + 5.0, c.y, stroke);
        }
        _ if maximized => {
            // Restore: a square in front of the corner of another one.
            let front = egui::Rect::from_min_size(c + egui::vec2(-5.0, -2.0), egui::vec2(7.0, 7.0));
            painter.rect_stroke(front, 0.0, stroke, egui::StrokeKind::Inside);
            let (left, right) = (c.x - 2.0, c.x + 5.0);
            let (top, bottom) = (c.y - 5.0, c.y + 2.0);
            painter.line_segment([egui::pos2(left, top), egui::pos2(right, top)], stroke);
            painter.line_segment([egui::pos2(right, top), egui::pos2(right, bottom)], stroke);
            painter.line_segment(
                [egui::pos2(left, top), egui::pos2(left, front.top())],
                stroke,
            );
            painter.line_segment(
                [egui::pos2(right, bottom), egui::pos2(front.right(), bottom)],
                stroke,
            );
        }
        _ => {
            painter.rect_stroke(
                egui::Rect::from_center_size(c, egui::vec2(10.0, 10.0)),
                0.0,
                stroke,
                egui::StrokeKind::Inside,
            );
        }
    }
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
        () if (north && west_corner) || (west && north_corner) => NorthWest,
        () if (north && east_corner) || (east && north_corner) => NorthEast,
        () if (south && west_corner) || (west && south_corner) => SouthWest,
        () if (south && east_corner) || (east && south_corner) => SouthEast,
        () if north => North,
        () if south => South,
        () if west => West,
        () if east => East,
        () => return None,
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

// Without system decorations Windows and Wayland give the window no resize border, so the edges are handled here.
pub fn resize_edges(ctx: &Context) {
    let (maximized, fullscreen) = ctx.input(|input| {
        let viewport = input.viewport();
        (
            viewport.maximized.unwrap_or(false),
            viewport.fullscreen.unwrap_or(false),
        )
    });
    if !custom_frame() || maximized || fullscreen {
        return;
    }
    window_border(ctx);
    edge_areas(ctx);
}

/// A thin outline around the window: without system decorations Windows and Wayland draw none, and the
/// window would blend into whatever is behind it.
fn window_border(ctx: &Context) {
    if !custom_frame() {
        return;
    }
    let ink = pal().ink;
    ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("window-border"),
    ))
    .rect_stroke(
        ctx.content_rect(),
        0.0,
        Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(ink.r(), ink.g(), ink.b(), 70),
        ),
        egui::StrokeKind::Inside,
    );
}

fn edge_areas(ctx: &Context) {
    let window = ctx.content_rect();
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

/// The rows of a long list, of which only the ones in sight are laid out. They follow each other
/// without a gap: `ScrollArea::show_rows` counts the rows that fit with the spacing `ui` has when
/// it is called, so a list that drops the spacing only inside would leave the end of the view
/// empty.
pub fn show_rows<R>(
    ui: &mut Ui,
    area: egui::ScrollArea,
    height: f32,
    count: usize,
    add_rows: impl FnOnce(&mut Ui, std::ops::Range<usize>) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    let spacing = std::mem::take(&mut ui.spacing_mut().item_spacing.y);
    let output = area.show_rows(ui, height, count, add_rows);
    ui.spacing_mut().item_spacing.y = spacing;
    output
}

/// `text` on one line, ending in `…` when it is wider than `width`.
pub fn cut_text(
    ui: &Ui,
    text: &str,
    width: f32,
    font: FontId,
    color: Color32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

/// Paints `text` in the row `rect`, from `left` and at most `width` wide; whether it was cut.
pub fn text_cell(
    ui: &Ui,
    rect: egui::Rect,
    (left, width): (f32, f32),
    (text, font, color): (&str, FontId, Color32),
) -> bool {
    let galley = cut_text(ui, text, width, font, color);
    let elided = galley.elided;
    let at = egui::pos2(left, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, color);
    elided
}

pub fn paint_clipped(
    ui: &Ui,
    rect: egui::Rect,
    inset: f32,
    text: &str,
    font: FontId,
    color: Color32,
) {
    let clip = egui::Rect::from_min_max(rect.min, rect.max - egui::vec2(4.0, 0.0))
        .intersect(ui.clip_rect());
    ui.painter().with_clip_rect(clip).text(
        egui::pos2(rect.left() + inset, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        font,
        color,
    );
}

pub struct TreeStyle<'a> {
    pub atlas: Option<&'a egui::TextureHandle>,
    pub depth: usize,
}

pub(super) struct FolderRow {
    pub rect: egui::Rect,
    pub toggle: bool,
    pub search: bool,
    /// The row itself, which the context menu opens on.
    pub row: egui::Response,
}

/// How a row differs from an ordinary one.
#[derive(Clone, Copy, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is an independent way a row is drawn"
)]
pub struct RowLook {
    /// Waiting to be pasted somewhere else.
    pub cut: bool,
    /// Left out of listings and search.
    pub excluded: bool,
    /// The system refused to list it.
    pub unreadable: bool,
    /// The row the tree's keyboard shortcuts act on.
    pub picked: bool,
}

impl RowLook {
    fn tint(self) -> f32 {
        if self.cut || self.excluded { 0.55 } else { 1.0 }
    }
}

impl TreeStyle<'_> {
    pub fn row(ui: &mut Ui, selected: bool, label: &str) -> (egui::Rect, egui::Response) {
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), 29.0),
            egui::Sense::click_and_drag(),
        );
        response
            .widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
        if selected || response.hovered() {
            ui.painter()
                .rect_filled(rect, 7.0, if selected { pal().active } else { pal().card });
        }
        (rect, response.on_hover_text(label))
    }

    /// Draw separate hit targets for expanding a directory and searching inside it.
    pub(super) fn folder(
        &self,
        ui: &mut Ui,
        id: egui::Id,
        label: &str,
        expanded: bool,
        look: RowLook,
    ) -> FolderRow {
        let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), 29.0));
        let split = (rect.right() - 29.0).max(rect.left());
        let body = egui::Rect::from_min_max(rect.min, egui::pos2(split, rect.bottom()));
        let action = egui::Rect::from_min_max(egui::pos2(split, rect.top()), rect.max);
        let row = ui
            .interact(body, id, egui::Sense::click_and_drag())
            .on_hover_text(label);
        row.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, expanded, label));
        let search = ui.interact(action, id.with("search"), egui::Sense::click());
        let search_label = t!("sidebar.search_folder");
        search.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &search_label));
        if look.picked {
            ui.painter().rect_filled(rect, 7.0, pal().hover);
        } else if row.hovered()
            || search.contains_pointer()
            || row.has_focus()
            || search.has_focus()
        {
            ui.painter().rect_filled(rect, 7.0, pal().card);
        }
        if row.hovered() || search.contains_pointer() || row.has_focus() || search.has_focus() {
            let color = if search.hovered() || search.has_focus() {
                ui.painter()
                    .rect_filled(action.shrink(2.0), 5.0, pal().hover);
                pal().ink
            } else {
                pal().muted
            };
            paint_icon(ui, self.atlas, 1, action.center(), 15.0, color);
            search.clone().on_hover_text(search_label);
        }
        let x = (rect.left() + 12.0 + self.depth.min(12) as f32 * 15.0)
            .min(body.right() - 55.0)
            .max(rect.left() + 12.0);
        let y = rect.center().y;
        let points = if expanded {
            [[-2.5, -1.0], [0.0, 1.5], [2.5, -1.0]]
        } else {
            [[-1.0, -2.5], [1.5, 0.0], [-1.0, 2.5]]
        };
        ui.painter().add(egui::Shape::line(
            points
                .into_iter()
                .map(|point| egui::pos2(x + point[0], y + point[1]))
                .collect(),
            Stroke::new(1.0_f32, pal().muted),
        ));
        let icon = if look.unreadable {
            pal().error
        } else {
            pal().muted
        };
        paint_icon(
            ui,
            self.atlas,
            8,
            egui::pos2(x + 19.0, y),
            14.0,
            icon.gamma_multiply(look.tint()),
        );
        let ink = if look.unreadable {
            pal().error
        } else {
            pal().ink
        };
        paint_clipped(
            ui,
            body,
            x + 33.0 - rect.left(),
            label,
            FontId::proportional(13.0),
            ink.gamma_multiply(look.tint()),
        );
        if look.excluded {
            paint_pill(ui, body, &t!("tree.excluded"));
        } else if look.unreadable {
            paint_pill(ui, body, &t!("tree.unreadable"));
        }
        FolderRow {
            rect,
            toggle: row.clicked(),
            search: search.clicked(),
            row,
        }
    }

    pub fn file(
        &self,
        ui: &mut Ui,
        path: &Path,
        label: &str,
        selected: bool,
        mark: Option<char>,
    ) -> egui::Response {
        self.file_with(ui, path, label, selected, mark, RowLook::default())
    }

    pub fn file_with(
        &self,
        ui: &mut Ui,
        path: &Path,
        label: &str,
        selected: bool,
        mark: Option<char>,
        look: RowLook,
    ) -> egui::Response {
        let (mut rect, response) = Self::row(ui, selected, label);
        if look.picked && !selected {
            ui.painter().rect_filled(rect, 7.0, pal().hover);
        }
        if let Some(mark) = mark {
            ui.painter().text(
                egui::pos2(rect.right() - 12.0, rect.center().y),
                egui::Align2::CENTER_CENTER,
                mark,
                FontId::monospace(11.0),
                git::mark_color(mark),
            );
            rect.max.x -= 20.0;
        }
        if look.excluded {
            paint_pill(ui, rect, &t!("tree.excluded"));
        }
        let x = 14.0 + self.depth.min(12) as f32 * 15.0;
        crate::file_kind::paint(
            ui,
            egui::pos2(
                rect.left() + x + crate::file_kind::ICON_CENTER,
                rect.center().y,
            ),
            crate::file_kind::FileKind::of(path),
            look.tint(),
        );
        // Where a folder's name starts, so files and folders read as one column.
        paint_clipped(
            ui,
            rect,
            x + 31.0,
            label,
            FontId::proportional(13.0),
            pal().ink.gamma_multiply(look.tint()),
        );
        response
    }
}

/// A small label at the right end of a row, left of where the row's own button shows.
fn paint_pill(ui: &Ui, row: egui::Rect, text: &str) {
    let font = FontId::proportional(10.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, pal().muted);
    let size = galley.size() + egui::vec2(12.0, 4.0);
    let rect = egui::Rect::from_center_size(
        egui::pos2(row.right() - size.x / 2.0 - 8.0, row.center().y),
        size,
    );
    if rect.left() > row.left() + 90.0 {
        ui.painter().rect_filled(rect, size.y / 2.0, pal().hover);
        ui.painter()
            .galley(rect.center() - galley.size() / 2.0, galley, pal().muted);
    }
}

pub fn paint_icon(
    ui: &Ui,
    atlas: Option<&egui::TextureHandle>,
    index: usize,
    center: egui::Pos2,
    size: f32,
    tint: Color32,
) {
    if let Some(atlas) = atlas {
        let start = index as f32 / 13.0;
        let end = (index + 1) as f32 / 13.0;
        ui.painter().image(
            atlas.id(),
            egui::Rect::from_center_size(center, egui::vec2(size, size)),
            egui::Rect::from_min_max(egui::pos2(start, 0.0), egui::pos2(end, 1.0)),
            tint,
        );
    }
}

/// The gear of the settings: a hub, a ring and eight teeth, centered on `center`.
pub fn paint_gear(ui: &Ui, center: egui::Pos2, scale: f32, ink: Color32) {
    let stroke = Stroke::new(1.4_f32, ink);
    ui.painter().circle_stroke(center, 2.4 * scale, stroke);
    ui.painter().circle_stroke(center, 5.2 * scale, stroke);
    for step in 0..8 {
        let direction = egui::Vec2::angled(step as f32 * std::f32::consts::FRAC_PI_4);
        ui.painter().line_segment(
            [
                center + direction * 5.2 * scale,
                center + direction * 7.6 * scale,
            ],
            stroke,
        );
    }
}

pub fn paint_small_icon(ui: &mut Ui, atlas: Option<&egui::TextureHandle>, icon: usize) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
    paint_icon(ui, atlas, icon, rect.center(), 13.0, pal().muted);
}

pub fn search_field(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    field: egui::TextEdit<'_>,
    size: egui::Vec2,
) -> egui::Response {
    let width = size.x.min(ui.available_width());
    let mut frame = egui::Frame::new()
        .fill(pal().base)
        .stroke(Stroke::new(1.0_f32, pal().line))
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(10, 4))
        .begin(ui);
    let margin = frame.frame.total_margin().sum();
    frame.content_ui.set_width((width - margin.x).max(0.0));
    let response = frame
        .content_ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 9.0;
            paint_small_icon(ui, atlas, 1);
            ui.add(
                field
                    .frame(egui::Frame::NONE)
                    .min_size(egui::vec2(0.0, size.y - margin.y))
                    .align(egui::Align2::LEFT_CENTER)
                    .desired_width(f32::INFINITY),
            )
        })
        .inner;
    if response.has_focus() {
        frame.frame.stroke.color = pal().accent;
    } else if response.hovered() {
        frame.frame.stroke.color = pal().accent_line;
    }
    frame.end(ui);
    response
}

/// A non-negative screen measure, such as rows that fit, as a whole count.
/// Negative values and NaN become 0; fractions are dropped.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to zero or more; screen measures stay far below usize::MAX"
)]
pub fn whole(value: f32) -> usize {
    value.max(0.0) as usize
}

#[cfg(test)]
mod resize_tests {
    use super::*;
    use crate::RunUiQuiet as _;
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
            let _ = ctx.run_ui_quiet(input, |ui| {
                let ctx = &ui.ctx().clone();
                egui::CentralPanel::default().show(ui, |_| {});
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
