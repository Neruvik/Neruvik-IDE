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

pub fn tab(
    ui: &mut Ui,
    atlas: Option<&egui::TextureHandle>,
    icon: Option<usize>,
    title: &str,
    active: bool,
) -> egui::Response {
    let font = FontId::proportional(12.5);
    let galley = ui
        .painter()
        .layout_no_wrap(title.into(), font, if active { INK } else { MUTED });
    let inset = if icon.is_some() { 30.0 } else { 12.0 };
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + inset + 12.0, 38.0),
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
    ui.painter()
        .galley(egui::pos2(rect.left() + inset, y), galley, INK);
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
