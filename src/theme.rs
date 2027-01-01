use super::{Color32, Context, Stroke};
use egui::{FontId, TextStyle};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The sizes of the text. A component uses one of them, never a size of its own.
pub mod text {
    /// The title of a page.
    pub const TITLE: f32 = 20.0;
    /// The title of a dialog or a section.
    pub const HEADING: f32 = 15.0;
    /// Content, buttons, fields and tabs.
    pub const BODY: f32 = 13.0;
    /// Descriptions and small buttons.
    pub const SMALL: f32 = 12.0;
    /// Captions and counts.
    pub const CAPTION: f32 = 11.0;
    /// Code outside the text editor, which has a size of its own in the settings.
    pub const CODE: f32 = 13.0;

    pub const NORMAL: f32 = 400.0;
    /// The weight of names in bars and menus.
    pub const MEDIUM: f32 = 500.0;
    /// The weight of titles and of what stands out.
    pub const SEMIBOLD: f32 = 600.0;

    /// Text of the interface with a weight. A font without that weight shows its normal one.
    pub fn weighted(size: f32, weight: f32, color: egui::Color32) -> egui::TextFormat {
        egui::TextFormat {
            coords: egui::epaint::text::VariationCoords::new([(b"wght", weight)]),
            ..egui::TextFormat::simple(egui::FontId::proportional(size), color)
        }
    }
}

/// The roundings of corners. What is round, such as a badge, uses half of its height.
pub mod radius {
    pub const CHECKBOX: u8 = 4;
    /// Small controls and rows.
    pub const SMALL: u8 = 6;
    /// Buttons and fields.
    pub const CONTROL: u8 = 8;
    /// Dialogs and other windows.
    pub const WINDOW: u8 = 12;
}

/// The heights of the rows of lists.
pub mod row {
    /// One line in a dense list, such as the project tree.
    pub const DENSE: f32 = 26.0;
    /// One line.
    pub const NORMAL: f32 = 32.0;
    /// A name with a description below it.
    pub const TALL: f32 = 44.0;
    /// At the sides of what is on a row.
    pub const PADDING: f32 = 10.0;
}

/// The measures of what a person clicks and types in, shared by the style and the components.
pub mod control {
    /// The normal height, in dialogs and forms.
    pub const HEIGHT: f32 = 32.0;
    /// The height in toolbars.
    pub const TOOLBAR: f32 = 28.0;
    /// The height in rows and cards.
    pub const ROW: f32 = 24.0;
    /// The room above and below the text of a plain `egui` button.
    pub const PADDING_Y: f32 = 4.0;
    /// The room at the sides of a plain `egui` button.
    pub const PADDING: f32 = 9.0;
    /// Between two buttons next to each other.
    pub const GAP: f32 = 8.0;
    /// The square an icon is drawn in.
    pub const ICON: f32 = 16.0;
    /// Between an icon and the text after it.
    pub const ICON_GAP: f32 = 6.0;
    /// How much of its color a disabled control keeps.
    pub const DISABLED: f32 = 0.45;
    /// The width of the ring around the control with the keyboard focus.
    pub const RING: f32 = 2.0;
    /// Between a button and its ring.
    pub const RING_GAP: f32 = 2.0;
}

/// The measures of [`crate::text_field`].
pub mod field {
    /// Between the edge and the text.
    pub const PADDING: f32 = 12.0;
    /// Between the edge and the middle of an icon.
    pub const ICON: f32 = 18.0;
    /// Where the text begins after an icon.
    pub const TEXT_AFTER_ICON: f32 = 34.0;
    /// The room for the button that removes the text.
    pub const CLEAR: f32 = 32.0;
    /// Between the edge and the middle of the chevron of a drop-down.
    pub const CHEVRON: f32 = 19.0;
    /// Between the edge of a drop-down and its text at the right.
    pub const END: f32 = 32.0;
    /// Between the icon of a problem and its message.
    pub const PROBLEM_GAP: f32 = 4.0;
}

/// The measures of the list of a [`crate::drop_down`].
pub mod list {
    /// Between the field and its list.
    pub const GAP: f32 = 4.0;
    /// Around the options.
    pub const INSET: f32 = 4.0;
    pub const ROW: f32 = 26.0;
    /// Where the text of an option begins, and the middle of the tick before it.
    pub const TEXT: f32 = 30.0;
    pub const TICK: f32 = 18.0;
    /// The height of the search above the options.
    pub const SEARCH: f32 = 38.0;
    /// So many options have a search.
    pub const MANY: usize = 10;
    /// So many are seen at once.
    pub const SEEN: f32 = 10.0;
    /// The list grows for long options up to this width.
    pub const WIDEST: f32 = 360.0;
}

/// The measures of [`crate::menu`].
pub mod menu {
    /// Between what opens a menu and the menu.
    pub const GAP: f32 = 4.0;
    /// Around the entries, with the line around the menu.
    pub const INSET: f32 = 4.0;
    /// The height of an entry of one line.
    pub const ROW: f32 = 28.0;
    /// The middle of the icon, or of the tick in its place.
    pub const ICON: f32 = 17.0;
    /// Where the text begins, also of an entry without an icon.
    pub const TEXT: f32 = 34.0;
    /// Between what is at the end of an entry and its edge.
    pub const END: f32 = 10.0;
    /// The square of the arrow of an entry that opens a menu beside it.
    pub const ARROW: f32 = 14.0;
    /// The height of the name of a group.
    pub const CAPTION: f32 = 24.0;
    /// The height of a separator, and the room at the sides of its line.
    pub const SEPARATOR: f32 = 9.0;
    pub const SEPARATOR_SIDE: f32 = 8.0;
    /// A menu is as wide as its entries, between these two.
    pub const NARROWEST: f32 = 180.0;
    pub const WIDEST: f32 = 360.0;
    /// The entries of a higher one scroll.
    pub const TALLEST: f32 = 320.0;
}

/// The measures of [`crate::badge`].
pub mod badge {
    /// The height, and the least width.
    pub const HEIGHT: f32 = 18.0;
    /// At the sides of the text.
    pub const PADDING: f32 = 7.0;
    /// At the sides of the number beside a title.
    pub const COUNT_PADDING: f32 = 5.0;
}

/// The measures of [`crate::chip`].
pub mod chip {
    pub const HEIGHT: f32 = 24.0;
    /// Before the text, between it and the cross, and after the cross.
    pub const PADDING: f32 = 8.0;
    pub const GAP: f32 = 6.0;
    pub const END: f32 = 6.0;
    /// The square behind the cross while the pointer is on it, and the ring around it.
    pub const HOVER: f32 = 18.0;
    pub const RING: f32 = 20.0;
}

/// The measures of [`crate::section`].
pub mod section {
    /// From the edge to the middle of the arrow, and to the title.
    pub const CHEVRON: f32 = 13.0;
    pub const TITLE: f32 = 26.0;
    /// Between the title, the count and what is at the right.
    pub const GAP: f32 = 8.0;
    pub const END: f32 = 8.0;
    /// With less room than this a note is left out.
    pub const LEAST_NOTE: f32 = 24.0;
    /// Above and below what is in a section.
    pub const BELOW: f32 = 4.0;
}

/// The measures of [`crate::card`].
pub mod card {
    /// Around the content, and the same in a panel.
    pub const PADDING: i8 = 16;
    pub const DENSE: i8 = 10;
}

/// The measures of [`crate::message`].
pub mod message {
    /// The strip with the color of the tone.
    pub const STRIP: f32 = 4.0;
    /// From the edge to the icon, and above and below the text.
    pub const EDGE: i8 = 16;
    pub const ABOVE: i8 = 12;
    pub const ICON_GAP: f32 = 10.0;
    /// The height of the first line.
    pub const LINE: f32 = 18.0;
    /// Where the text begins, and the room after it and after the action.
    pub const TEXT: f32 = 42.0;
    pub const PADDING: f32 = 14.0;
    /// Between the title and the text.
    pub const GAP: f32 = 4.0;
    /// With less room than this for the text, the action is below it.
    pub const LEAST_TEXT: f32 = 220.0;
}

/// The measures of [`crate::empty_state`].
pub mod empty {
    /// The circle around the icon, and the icon.
    pub const CIRCLE: f32 = 44.0;
    pub const ICON: f32 = 20.0;
    /// How much of the color of quiet text the circle has, so that it shows on any surface.
    pub const TINT: f32 = 0.14;
    pub const BELOW_ICON: f32 = 12.0;
    /// Between the title and the text.
    pub const GAP: f32 = 4.0;
    pub const ABOVE_BUTTON: f32 = 12.0;
    /// Above and below one that is as high as its content.
    pub const AROUND: f32 = 16.0;
    /// The widest lines, and the least room beside them.
    pub const WIDTH: f32 = 320.0;
    /// The same in a low and wide panel.
    pub(crate) const WIDE: f32 = 480.0;
    pub const SIDE: f32 = 12.0;
    /// How long something is read before it says so, in seconds.
    pub const DELAY: f64 = 0.5;
}

/// The measures of [`crate::table`].
pub mod table {
    /// The rows and the header, without the room around the cells: 28 with it.
    pub const ROW: f32 = 24.0;
    /// The room for the arrow of the order.
    pub const ARROW: f32 = 16.0;
    pub const DOT: f32 = 8.0;
    pub const DOT_GAP: f32 = 8.0;
    /// Before a note in a title, and the least room to show one.
    pub const NOTE_GAP: f32 = 6.0;
    pub const LEAST_NOTE: f32 = 20.0;
}

/// The measures of [`crate::panel_header`].
pub mod panel {
    pub const HEADER: f32 = 40.0;
    /// Where the title begins.
    pub const TITLE: f32 = 14.0;
    /// Beside the title.
    pub const GAP: f32 = 12.0;
    /// From the last button to the edge.
    pub const BUTTON_EDGE: f32 = 6.0;
    /// At the sides of the content of a panel.
    pub const SIDE: i8 = 9;
}

/// The measures of [`crate::editor_banner`].
pub mod banner {
    /// The height with one line of text.
    pub const HEIGHT: f32 = 40.0;
    /// The middle of the icon.
    pub const ICON: f32 = 20.0;
    /// Where the text begins.
    pub const TEXT: f32 = 38.0;
    /// Above and below a longer text.
    pub const ABOVE: f32 = 8.0;
    /// With less room for the text, the buttons go below it.
    pub const LEAST_TEXT: f32 = 200.0;
}

/// The measures of [`crate::number_field`].
pub mod number {
    /// Between the number and its unit.
    pub const UNIT_GAP: f32 = 5.0;
    /// Room for the caret after the longest number.
    pub const FREE: f32 = 8.0;
    /// The two steps at the end.
    pub const STEPS: f32 = 24.0;
    /// The square of the arrow of a step.
    pub const CHEVRON: f32 = 12.0;
}

/// The measures of [`crate::slider`].
pub mod slider {
    pub const WIDTH: f32 = 160.0;
    pub const HEIGHT: f32 = 24.0;
    /// How thick the line is.
    pub const TRACK: f32 = 4.0;
    /// The radius of what is dragged.
    pub const KNOB: f32 = 8.0;
}

/// The measures of [`crate::checkbox`].
pub mod checkbox {
    use egui::Vec2;

    pub const BOX: f32 = 16.0;
    /// The least height, with the room for a line of text.
    pub const HEIGHT: f32 = 20.0;
    /// Where the text begins.
    pub const TEXT: f32 = 24.0;
    /// How far the tick stays from the sides of the box.
    pub const TICK: f32 = 2.0;
    pub const SWITCH: Vec2 = Vec2::new(40.0, 22.0);
    /// Half of its height.
    pub const SWITCH_RADIUS: u8 = 11;
}

/// The measures of [`crate::bars`].
pub mod bar {
    use egui::Vec2;

    /// The width of a bar at a side with labels and without, and the height of the one at the
    /// bottom, each with the room around its buttons.
    pub const WIDE: f32 = 74.0;
    pub const NARROW: f32 = 52.0;
    pub const HEIGHT: f32 = 32.0;
    pub const MARGIN: [i8; 3] = [7, 6, 3];
    /// A button at a side with a label and without.
    pub const LABELED: Vec2 = Vec2::new(60.0, 48.0);
    pub const ICON: Vec2 = Vec2::new(40.0, 36.0);
    /// The height of a button at the bottom.
    pub const BUTTON: f32 = 26.0;
    /// Between two buttons.
    pub const SPACING: f32 = 4.0;
    /// The room of the line between two groups.
    pub const LINE_ROOM: f32 = 9.0;
    /// Between the icon, the title and the number.
    pub const GAP: f32 = 6.0;
    /// The line of a button whose panel is open.
    pub const MARK: f32 = 2.0;
    /// The dot that says that something is new.
    pub const DOT: f32 = 7.0;
    /// The least size of a number.
    pub const BADGE: Vec2 = Vec2::new(20.0, 18.0);
}

/// The measures of [`crate::tabs`].
pub mod tab {
    pub const HEIGHT: f32 = 36.0;
    /// At the sides of a tab.
    pub const PADDING: f32 = 12.0;
    /// At the sides where all tabs do not fit otherwise.
    pub const TIGHT: f32 = 6.0;
    /// The line below the selected tab, and how far it stays from the sides of the tab.
    pub const LINE: f32 = 2.0;
    pub const LINE_INSET: f32 = 8.0;
    pub const BADGE_GAP: f32 = 8.0;
    /// Between an icon and the title.
    pub const ICON_GAP: f32 = 8.0;
    /// Between the title and the button that closes the tab, and how much less than the padding
    /// follows after it.
    pub const CLOSE_GAP: f32 = 10.0;
    pub const CLOSE_OUT: f32 = 2.0;
    /// The square behind the button that closes the tab, while the pointer is on it, and the
    /// larger one that takes the click.
    pub const CLOSE: f32 = 20.0;
    pub const CLOSE_TARGET: f32 = 24.0;
    pub const CLOSE_RADIUS: u8 = 4;
    /// How much of `ink` the square has under the pointer, and while it is pressed.
    pub const CLOSE_HOVER: f32 = 0.14;
    pub const CLOSE_PRESSED: f32 = 0.26;
    /// The widest title. A longer one is cut and shown whole over the pointer.
    pub const TITLE: f32 = 170.0;
}

#[derive(Clone, Copy)]
pub struct Palette {
    /// The name in English; show [`Palette::title`].
    pub name: &'static str,
    pub id: &'static str,
    pub base: Color32,
    pub chrome: Color32,
    pub side: Color32,
    pub rail: Color32,
    pub line: Color32,
    pub accent: Color32,
    pub accent_line: Color32,
    pub on_accent: Color32,
    pub muted: Color32,
    pub amber: Color32,
    pub green: Color32,
    pub error: Color32,
    pub ink: Color32,
    pub card: Color32,
    pub hover: Color32,
    pub active: Color32,
    /// The text on the `active` fill.
    pub active_ink: Color32,
    pub agent: Color32,
    pub panel: Color32,
    pub terminal: Color32,
    pub soft_line: Color32,
    pub purple: Color32,
    pub blue: Color32,
    pub comment: Color32,
    pub current_line: Color32,
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

pub const PALETTES: [Palette; 4] = [
    Palette {
        name: "Material",
        id: "material",
        base: rgb(23, 25, 34),
        chrome: rgb(39, 43, 56),
        side: rgb(33, 37, 48),
        rail: rgb(29, 32, 42),
        line: rgb(58, 64, 80),
        accent: rgb(189, 197, 255),
        accent_line: rgb(83, 95, 148),
        on_accent: rgb(30, 40, 86),
        muted: rgb(167, 173, 191),
        amber: rgb(235, 189, 139),
        green: rgb(165, 214, 189),
        error: rgb(224, 121, 116),
        ink: rgb(232, 234, 244),
        card: rgb(42, 46, 59),
        hover: rgb(51, 56, 73),
        active: rgb(52, 61, 105),
        active_ink: rgb(189, 197, 255),
        agent: rgb(31, 34, 45),
        panel: rgb(32, 35, 46),
        terminal: rgb(24, 27, 36),
        soft_line: rgb(43, 48, 61),
        purple: rgb(196, 181, 239),
        blue: rgb(168, 201, 243),
        comment: rgb(145, 155, 174),
        current_line: rgb(33, 38, 58),
    },
    Palette {
        name: "Warm Graphite",
        id: "warm-graphite",
        base: rgb(28, 27, 26),
        chrome: rgb(43, 41, 39),
        side: rgb(36, 34, 32),
        rail: rgb(32, 30, 29),
        line: rgb(66, 62, 58),
        accent: rgb(236, 180, 146),
        accent_line: rgb(138, 104, 85),
        on_accent: rgb(41, 26, 21),
        muted: rgb(178, 170, 160),
        amber: rgb(231, 192, 122),
        green: rgb(172, 203, 152),
        error: rgb(224, 122, 106),
        ink: rgb(239, 234, 227),
        card: rgb(46, 44, 41),
        hover: rgb(57, 54, 50),
        active: rgb(86, 66, 54),
        active_ink: rgb(236, 180, 146),
        agent: rgb(33, 31, 30),
        panel: rgb(37, 35, 33),
        terminal: rgb(25, 24, 23),
        soft_line: rgb(49, 47, 44),
        purple: rgb(206, 172, 214),
        blue: rgb(163, 196, 214),
        comment: rgb(151, 143, 133),
        current_line: rgb(44, 40, 36),
    },
    Palette {
        name: "Darcula",
        id: "darcula",
        base: rgb(43, 43, 43),
        chrome: rgb(60, 63, 65),
        side: rgb(56, 58, 60),
        rail: rgb(49, 51, 53),
        line: rgb(81, 81, 81),
        accent: rgb(138, 174, 202),
        accent_line: rgb(80, 110, 142),
        on_accent: rgb(21, 28, 36),
        muted: rgb(170, 170, 170),
        amber: rgb(218, 156, 104),
        green: rgb(152, 177, 137),
        error: rgb(255, 135, 133),
        ink: rgb(187, 187, 187),
        card: rgb(60, 63, 65),
        hover: rgb(75, 80, 82),
        active: rgb(33, 66, 131),
        active_ink: rgb(148, 182, 207),
        agent: rgb(49, 51, 53),
        panel: rgb(55, 57, 59),
        terminal: rgb(43, 43, 43),
        soft_line: rgb(55, 55, 55),
        purple: rgb(152, 118, 170),
        blue: rgb(255, 198, 109),
        comment: rgb(154, 154, 154),
        current_line: rgb(50, 50, 50),
    },
    Palette {
        name: "Light",
        id: "light",
        base: rgb(255, 255, 255),
        chrome: rgb(238, 240, 245),
        side: rgb(247, 248, 250),
        rail: rgb(242, 243, 247),
        line: rgb(213, 217, 226),
        accent: rgb(47, 91, 234),
        accent_line: rgb(159, 178, 242),
        on_accent: rgb(255, 255, 255),
        muted: rgb(95, 103, 120),
        amber: rgb(158, 94, 16),
        green: rgb(27, 125, 69),
        error: rgb(200, 54, 54),
        ink: rgb(31, 36, 48),
        card: rgb(255, 255, 255),
        hover: rgb(238, 242, 255),
        active: rgb(220, 228, 255),
        active_ink: rgb(37, 72, 208),
        agent: rgb(247, 248, 250),
        panel: rgb(247, 248, 250),
        terminal: rgb(255, 255, 255),
        soft_line: rgb(228, 231, 238),
        purple: rgb(122, 63, 194),
        blue: rgb(31, 111, 181),
        comment: rgb(101, 110, 130),
        current_line: rgb(238, 242, 255),
    },
];

static CURRENT: AtomicUsize = AtomicUsize::new(0);

pub fn pal() -> &'static Palette {
    &PALETTES[CURRENT.load(Ordering::Relaxed).min(PALETTES.len() - 1)]
}

impl Palette {
    /// Whether the background is brighter than the text.
    pub fn is_light(&self) -> bool {
        let sum = |c: Color32| u32::from(c.r()) + u32::from(c.g()) + u32::from(c.b());
        sum(self.base) > sum(self.ink)
    }

    /// The name to show, in the current language.
    pub fn title(&self) -> std::borrow::Cow<'static, str> {
        if self.id == "warm-graphite" {
            t!("theme.warm_graphite")
        } else {
            std::borrow::Cow::Borrowed(self.name)
        }
    }
}

pub fn index(id: &str) -> usize {
    PALETTES
        .iter()
        .position(|palette| palette.id == id)
        .unwrap_or(0)
}

pub fn apply(ctx: &Context, id: &str) {
    let index = index(id);
    CURRENT.store(index, Ordering::Relaxed);
    let p = &PALETTES[index];
    let mut visuals = if p.is_light() {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    visuals.panel_fill = p.base;
    visuals.table = egui::style::TableStyle {
        // A soft line under each row is enough.
        striped: false,
        header_fill: p.rail,
        hovered_row_fill: Some(p.hover),
        selected_row_fill: Some(p.active),
        header_stroke: Stroke::new(1.0_f32, p.line),
        row_stroke: Stroke::new(1.0_f32, p.soft_line),
        resize_stroke: Some(Stroke::new(1.0_f32, p.line)),
        cell_margin: egui::Margin::symmetric(8, 2),
        ..egui::style::TableStyle::default()
    };
    // Menus, popups and dialogs sit on the lightest surface: near white in the light theme.
    visuals.window_fill = p.card;
    visuals.window_stroke = Stroke::new(1.0_f32, p.line);
    visuals.menu_corner_radius = radius::CONTROL.into();
    visuals.popup_shadow = egui::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(if p.is_light() { 40 } else { 90 }),
    };
    visuals.extreme_bg_color = p.base;
    let widgets = &mut visuals.widgets;
    for (widget, fill, border, ink) in [
        (&mut widgets.noninteractive, p.side, p.line, p.ink),
        (&mut widgets.inactive, p.card, p.line, p.ink),
        (&mut widgets.hovered, p.hover, p.accent_line, p.ink),
        (&mut widgets.active, p.active, p.accent, p.ink),
        (&mut widgets.open, p.active, p.accent_line, p.ink),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0_f32, border);
        widget.fg_stroke.color = ink;
        widget.corner_radius = radius::CONTROL.into();
        widget.expansion = 0.0;
    }
    // The hints of empty fields.
    visuals.weak_text_color = Some(p.muted);
    visuals.hyperlink_color = p.accent;
    visuals.selection.bg_fill = p.active;
    // Also the text of a selected row.
    visuals.selection.stroke = Stroke::new(1.0_f32, p.active_ink);
    visuals.text_cursor.stroke.color = p.accent;
    visuals.disabled_alpha = control::DISABLED;
    ctx.set_theme(if p.is_light() {
        egui::Theme::Light
    } else {
        egui::Theme::Dark
    });
    ctx.global_style_mut(|style| {
        style.visuals = visuals;
        style.spacing.button_padding = egui::vec2(control::PADDING, control::PADDING_Y);
        style.spacing.interact_size.y = control::HEIGHT;
        for (name, font) in [
            (TextStyle::Heading, FontId::proportional(text::HEADING)),
            (TextStyle::Body, FontId::proportional(text::BODY)),
            (TextStyle::Button, FontId::proportional(text::BODY)),
            (TextStyle::Small, FontId::proportional(text::CAPTION)),
            (TextStyle::Monospace, FontId::monospace(text::CODE)),
        ] {
            style.text_styles.insert(name, font);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_theme_falls_back_to_material() {
        assert_eq!(index("darcula"), 2);
        assert_eq!(PALETTES[index("nope")].name, "Material");
        assert_eq!(index("nope"), 0);
        assert_eq!(index("light"), 3);
        assert!(PALETTES[3].is_light());
        assert!(PALETTES[..3].iter().all(|p| !p.is_light()));
        let ids: std::collections::HashSet<_> = PALETTES.iter().map(|p| p.id).collect();
        assert_eq!(ids.len(), PALETTES.len());
    }

    /// The contrast of two colors, from 1 to 21, as WCAG measures it.
    fn contrast(first: Color32, second: Color32) -> f32 {
        let light = |color: Color32| {
            let color = egui::Rgba::from(color);
            0.2126 * color.r() + 0.7152 * color.g() + 0.0722 * color.b() + 0.05
        };
        let (first, second) = (light(first), light(second));
        first.max(second) / first.min(second)
    }

    #[test]
    fn text_can_be_read_on_the_surfaces_it_is_used_on() {
        let mut low = Vec::new();
        for p in &PALETTES {
            for (name, ink, surfaces) in [
                ("ink", p.ink, [p.base, p.chrome]),
                ("muted", p.muted, [p.base, p.chrome]),
                ("accent", p.accent, [p.base, p.chrome]),
                ("green", p.green, [p.base, p.chrome]),
                ("amber", p.amber, [p.base, p.chrome]),
                ("error", p.error, [p.base, p.chrome]),
                ("comment", p.comment, [p.base, p.current_line]),
                ("active_ink", p.active_ink, [p.active, p.active]),
            ] {
                for surface in surfaces {
                    let contrast = contrast(ink, surface);
                    if contrast < 4.45 {
                        low.push(format!("{} {name}: {contrast:.2}", p.name));
                    }
                }
            }
        }
        assert!(low.is_empty(), "{low:#?}");
    }

    /// The editor and the preview have a size that the person sets, and tests may use any.
    #[test]
    fn sizes_of_text_come_from_here() {
        let literal =
            regex::Regex::new(r"\.size\([0-9.]+\)|FontId::\w+\([0-9.]+\)").expect("regex");
        let tests = regex::Regex::new(r"#\[cfg\(test\)\]\s+mod \w+ \{").expect("regex");
        let mut found = Vec::new();
        let mut stack = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).expect("source directory") {
                let path = entry.expect("source entry").path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path
                    .file_stem()
                    .is_some_and(|name| name.to_string_lossy().ends_with("tests"))
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).expect("source file");
                let code = tests.split(&text).next().unwrap_or_default();
                for (number, line) in code.lines().enumerate() {
                    if literal.is_match(line) {
                        found.push(format!("{}:{}", path.display(), number + 1));
                    }
                }
            }
        }
        assert!(found.is_empty(), "use theme::text:\n{}", found.join("\n"));
    }
}
