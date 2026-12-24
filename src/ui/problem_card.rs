//! The card that stands in for the editor when a file cannot be opened.

use egui::{Align2, Button, Color32, FontId, RichText, Stroke, Ui, vec2};

use crate::file_kind::paint_outline;
use crate::large_file::MAX_LARGE_FILE;
use crate::open_problem::{Kind, OpenProblem, human_size};
use crate::{App, Context, name, pal};

/// What the person picked on the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Reveal,
    CopyPath,
    Retry,
    Reload,
    Close,
}

fn tone(kind: Kind) -> Color32 {
    match kind {
        Kind::Unsupported | Kind::TooLarge | Kind::UnknownEncoding => pal().amber,
        Kind::Binary => pal().blue,
        Kind::Denied | Kind::Missing => pal().error,
    }
}

/// The two buttons of a kind: the one that most likely helps, then the other.
fn choices(kind: Kind) -> [Choice; 2] {
    match kind {
        Kind::Denied => [Choice::Retry, Choice::CopyPath],
        Kind::Missing => [Choice::Reload, Choice::Close],
        _ => [Choice::Reveal, Choice::CopyPath],
    }
}

fn label(choice: Choice) -> String {
    match choice {
        Choice::Reveal => t!("problem.action.reveal").into_owned(),
        Choice::CopyPath => t!("problem.action.copy_path").into_owned(),
        Choice::Retry => t!("problem.action.retry").into_owned(),
        Choice::Reload => t!("problem.action.reload").into_owned(),
        Choice::Close => t!("problem.action.close").into_owned(),
    }
}

/// The picture: a file outline on a round backdrop, with a mark of what went wrong.
fn illustration(ui: &mut Ui, kind: Kind) {
    let (rect, _) = ui.allocate_exact_size(vec2(128.0, 128.0), egui::Sense::hover());
    let color = tone(kind);
    let painter = ui.painter();
    // As in the design: a pale disc with a softer one inside it.
    painter.circle_filled(rect.center(), 64.0, pal().hover);
    painter.circle_filled(rect.center(), 52.0, pal().soft_line.gamma_multiply(0.6));
    let file = rect.center() - vec2(4.0, 2.0);
    paint_outline(ui, file, vec2(44.0, 56.0), color, "");
    let badge = rect.center() + vec2(26.0, 28.0);
    painter.circle_filled(badge, 18.0, pal().base);
    painter.circle_stroke(badge, 18.0, Stroke::new(2.0_f32, color));
    let glyph = match kind {
        Kind::Unsupported => None,
        Kind::Binary => Some("01"),
        Kind::TooLarge | Kind::Denied => Some("!"),
        Kind::UnknownEncoding => Some("?"),
        Kind::Missing => Some("×"),
    };
    if let Some(text) = glyph {
        painter.text(
            badge,
            Align2::CENTER_CENTER,
            text,
            FontId::proportional(16.0),
            color,
        );
    } else {
        let offset = vec2(7.0, 7.0);
        painter.line_segment(
            [badge - offset, badge + offset],
            Stroke::new(2.0_f32, color),
        );
    }
}

const DESCRIPTION_WIDTH: f32 = 420.0;
const CHIP_PADDING: f32 = 8.0;
const CHIP_MARGIN: i8 = 8;
const CHIP_MAX_TEXT: f32 = 260.0;
const ROW_GAP: f32 = 6.0;

fn text_width(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER)
        .size()
        .x
}

/// Put a row of items in the middle of the width left, whatever they say: the row's own
/// width is measured first, since egui lays a row out from its left edge.
fn centered_row(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = ROW_GAP;
        ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
        add(ui);
    });
}

fn chip_font() -> FontId {
    FontId::proportional(11.0)
}

fn chip_width(ui: &Ui, text: &str) -> f32 {
    text_width(ui, text, chip_font()).min(CHIP_MAX_TEXT) + 2.0 * CHIP_PADDING
}

fn chip(ui: &mut Ui, text: &str) {
    egui::Frame::new()
        .fill(pal().soft_line)
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(CHIP_MARGIN, 2))
        .show(ui, |ui| {
            ui.set_max_width(CHIP_MAX_TEXT);
            ui.add(
                egui::Label::new(RichText::new(text).font(chip_font()).color(pal().muted))
                    .truncate(),
            );
        });
}

fn button_font() -> FontId {
    FontId::proportional(12.5)
}

fn button_width(ui: &Ui, text: &str) -> f32 {
    text_width(ui, text, button_font()) + 2.0 * ui.spacing().button_padding.x
}

fn button(ui: &mut Ui, text: &str, primary: bool) -> bool {
    let (fill, ink) = if primary {
        (pal().accent, pal().on_accent)
    } else {
        (pal().card, pal().ink)
    };
    let stroke = if primary { pal().accent } else { pal().line };
    ui.add(
        Button::new(RichText::new(text).font(button_font()).strong().color(ink))
            .fill(fill)
            .stroke(Stroke::new(1.0_f32, stroke))
            .corner_radius(6.0)
            .min_size(vec2(0.0, 32.0)),
    )
    .clicked()
}

fn chips(ui: &mut Ui, problem: &OpenProblem) {
    let mut texts = vec![name(&problem.path)];
    texts.extend(problem.size.map(human_size));
    let width = texts.iter().map(|text| chip_width(ui, text)).sum::<f32>()
        + ROW_GAP * texts.len().saturating_sub(1) as f32;
    centered_row(ui, width, |ui| {
        for text in &texts {
            chip(ui, text);
        }
    });
}

fn actions(ui: &mut Ui, kind: Kind) -> Option<Choice> {
    let labels: Vec<_> = choices(kind)
        .into_iter()
        .map(|choice| (choice, label(choice)))
        .collect();
    let width = labels
        .iter()
        .map(|(_, text)| button_width(ui, text))
        .sum::<f32>()
        + ROW_GAP * labels.len().saturating_sub(1) as f32;
    let mut chosen = None;
    centered_row(ui, width, |ui| {
        for (index, (choice, text)) in labels.iter().enumerate() {
            if button(ui, text, index == 0) {
                chosen = Some(*choice);
            }
        }
    });
    chosen
}

impl App {
    /// Show why the file could not be opened, in the place the editor would be.
    pub(crate) fn problem_card(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(problem) = self.open_problem.clone() else {
            return;
        };
        let mut chosen = None;
        let limit = human_size(MAX_LARGE_FILE);
        let size = problem.size.map_or_default(human_size);
        ui.vertical_centered(|ui| {
            ui.add_space(((ui.available_height() - 330.0) / 2.0).max(16.0));
            illustration(ui, problem.kind);
            ui.add_space(14.0);
            ui.label(
                RichText::new(problem.kind.title())
                    .size(18.0)
                    .strong()
                    .color(pal().ink),
            );
            ui.add_space(6.0);
            ui.scope(|ui| {
                ui.set_width(DESCRIPTION_WIDTH);
                ui.add(
                    egui::Label::new(
                        RichText::new(problem.kind.description(&limit, &size))
                            .size(13.0)
                            .color(pal().muted),
                    )
                    .halign(egui::Align::Center),
                );
            });
            ui.add_space(10.0);
            chips(ui, &problem);
            ui.add_space(12.0);
            chosen = actions(ui, problem.kind);
        });
        let Some(choice) = chosen else {
            return;
        };
        match choice {
            Choice::Reveal => self.reveal(&problem.path, ctx),
            Choice::CopyPath => {
                if let Some(workspace) = &self.workspace {
                    ctx.copy_text(workspace.root().join(&problem.path).display().to_string());
                }
            }
            Choice::Retry => self.open_tab(&problem.path),
            Choice::Reload => {
                self.reload_project(ctx);
                self.open_problem = None;
            }
            Choice::Close => self.open_problem = None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use super::*;
    use crate::RunUiQuiet as _;

    fn project() -> (tempfile::TempDir, App, Context) {
        let dir = tempfile::tempdir().expect("temporary project");
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(dir.path(), &ctx);
        (dir, app, ctx)
    }

    fn problem_of(app: &App) -> Option<(Kind, Option<u64>)> {
        app.open_problem
            .as_ref()
            .map(|problem| (problem.kind, problem.size))
    }

    #[test]
    fn each_way_a_file_fails_to_open_is_told_apart() {
        let (dir, mut app, _) = project();
        let big = fs::File::create(dir.path().join("big.txt")).expect("file");
        big.set_len(MAX_LARGE_FILE + 1).expect("size");
        fs::write(dir.path().join("logo.psd"), [0, 1, 2]).expect("file");
        fs::write(dir.path().join("blob"), [0xFF, 0, 1]).expect("file");
        fs::write(dir.path().join("latin.txt"), [b'z', 0x81]).expect("file");
        for (file, kind, size) in [
            ("big.txt", Kind::TooLarge, Some(MAX_LARGE_FILE + 1)),
            ("logo.psd", Kind::Unsupported, Some(3)),
            ("blob", Kind::Binary, Some(3)),
            ("latin.txt", Kind::UnknownEncoding, Some(2)),
            ("gone.txt", Kind::Missing, None),
        ] {
            app.open_tab(Path::new(file));
            assert_eq!(problem_of(&app), Some((kind, size)), "{file}");
            assert!(app.tabs.is_empty(), "{file} must not open a tab");
        }
    }

    #[test]
    fn opening_a_file_that_works_clears_the_card() {
        let (dir, mut app, _) = project();
        fs::write(dir.path().join("a.rs"), "fn a() {}").expect("file");
        app.open_tab(Path::new("missing.rs"));
        assert!(app.open_problem.is_some());
        app.open_tab(Path::new("a.rs"));
        assert!(app.open_problem.is_none());
        assert_eq!(app.tabs.len(), 1);
    }

    #[test]
    fn picking_another_tab_closes_the_card() {
        let (dir, mut app, _) = project();
        fs::write(dir.path().join("a.rs"), "fn a() {}").expect("file");
        app.open_tab(Path::new("a.rs"));
        app.open_tab(Path::new("missing.rs"));
        assert!(app.open_problem.is_some());
        app.select(0);
        assert!(app.open_problem.is_none());
    }

    #[test]
    fn the_card_takes_the_place_of_the_editor_with_a_title_a_description_and_buttons() {
        let (dir, mut app, ctx) = project();
        fs::write(dir.path().join("logo.psd"), [0, 1, 2]).expect("file");
        app.open_tab(Path::new("logo.psd"));
        let output = ctx.run_ui_quiet(egui::RawInput::default(), |ui| app.workbench(ui));
        let texts: Vec<String> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        for expected in [
            Kind::Unsupported.title().into_owned(),
            label(Choice::Reveal),
            label(Choice::CopyPath),
            "logo.psd".to_owned(),
        ] {
            assert!(texts.contains(&expected), "{expected:?} not in {texts:?}");
        }
    }

    #[test]
    fn a_card_for_a_missing_file_offers_to_reload_and_to_close() {
        assert_eq!(choices(Kind::Missing), [Choice::Reload, Choice::Close]);
        assert_eq!(choices(Kind::Denied)[0], Choice::Retry);
        assert_eq!(choices(Kind::TooLarge)[0], Choice::Reveal);
    }

    /// The middle of what a text-drawing shape covers, from its left edge to its right.
    fn horizontal_span(shape: &egui::Shape) -> Option<(f32, f32)> {
        match shape {
            // A centered text is anchored at its middle: its galley reaches to both sides.
            egui::Shape::Text(text) => Some((
                text.pos.x + text.galley.rect.min.x,
                text.pos.x + text.galley.rect.max.x,
            )),
            _ => None,
        }
    }

    #[test]
    fn the_description_chips_and_buttons_are_centered_on_the_card() {
        let (dir, mut app, ctx) = project();
        let long = "A very long name of a presentation about the school application.psd";
        fs::write(dir.path().join(long), [0, 1, 2]).expect("file");
        app.open_tab(Path::new(long));
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 600.0),
            )),
            ..Default::default()
        };
        let output = ctx.run_ui_quiet(input, |ui| app.workbench(ui));
        let spans = |texts: &[String]| -> (f32, f32) {
            let found: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if texts.iter().any(|t| text.galley.text() == t) => {
                        horizontal_span(&shape.shape)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(found.len(), texts.len(), "{texts:?}");
            let left = found.iter().map(|span| span.0).fold(f32::MAX, f32::min);
            let right = found.iter().map(|span| span.1).fold(f32::MIN, f32::max);
            (left, right)
        };
        let title = spans(&[Kind::Unsupported.title().into_owned()]);
        let buttons = spans(&[label(Choice::Reveal), label(Choice::CopyPath)]);
        let middle = f32::midpoint(title.0, title.1);
        let buttons_middle = f32::midpoint(buttons.0, buttons.1);
        assert!(
            (middle - buttons_middle).abs() < 3.0,
            "title at {middle}, buttons at {buttons_middle}"
        );
        let description = spans(&[Kind::Unsupported.description("", "").into_owned()]);
        let description_middle = f32::midpoint(description.0, description.1);
        assert!(
            (middle - description_middle).abs() < 3.0,
            "title at {middle}, description at {description_middle}"
        );
    }

    #[test]
    fn the_tree_marks_the_file_that_failed_to_open_not_the_one_open_before() {
        let (dir, mut app, _) = project();
        fs::write(dir.path().join("a.rs"), "fn a() {}").expect("file");
        app.open_tab(Path::new("a.rs"));
        let marked = |app: &App| {
            crate::ui::sidebar::marked_file(app.open_problem.as_ref(), &app.tabs, app.active)
                .map(Path::to_path_buf)
        };
        assert_eq!(marked(&app), Some(PathBuf::from("a.rs")));
        app.open_tab(Path::new("missing.psd"));
        assert_eq!(marked(&app), Some(PathBuf::from("missing.psd")));
        app.select(0);
        assert_eq!(marked(&app), Some(PathBuf::from("a.rs")));
    }
}
