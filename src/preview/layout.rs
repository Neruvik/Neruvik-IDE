//! Lays out paragraphs of text and images in lines, and draws them.

use super::pictures::Shown;
use super::rich::{Content, Image, Item, Paragraph, Style};
use crate::Ui;
use egui::{Rect, RichText, TextStyle, TextWrapMode, TextureId, Vec2, WidgetText, pos2, vec2};
use std::sync::Arc;

/// The room between two paragraphs of a block.
const GAP: f32 = 11.0;

/// The room between two descriptions, which would read as one if a space was all there is.
const DESCRIPTION_GAP: f32 = 14.0;

/// A part of a line that belongs to one item.
#[derive(Clone, Debug)]
enum Piece<'a> {
    Text(&'a Item, String),
    /// A picture, or the room for one.
    Picture(&'a Item, Option<TextureId>, Vec2),
    /// Room between descriptions of images.
    Gap,
}

/// What stays together when lines are filled.
struct Word<'a> {
    /// The space before it, which is left out at the start of a line.
    space: Option<Piece<'a>>,
    pieces: Vec<Piece<'a>>,
}

enum Token<'a> {
    Word(Word<'a>),
    Break,
}

/// Draws paragraphs in the width that is available. `look` tells what is there of an image.
pub(super) fn draw(ui: &mut Ui, paragraphs: &[Paragraph], look: &dyn Fn(&Image) -> Shown) {
    let column = ui.available_width();
    for (index, paragraph) in paragraphs.iter().enumerate() {
        if index > 0 {
            ui.add_space(GAP);
        }
        for line in lines(ui, paragraph, column, look) {
            draw_line(ui, paragraph, &line, column);
        }
    }
}

/// Fills lines with as many words as fit in `column`.
fn lines<'a>(
    ui: &Ui,
    paragraph: &'a Paragraph,
    column: f32,
    look: &dyn Fn(&Image) -> Shown,
) -> Vec<Vec<Piece<'a>>> {
    let width = |pieces: &[Piece<'_>]| pieces.iter().map(|piece| size(ui, piece).x).sum::<f32>();
    let mut done = Vec::new();
    let mut line: Vec<Piece<'a>> = Vec::new();
    let mut used = 0.0;
    for token in tokens(ui, &paragraph.items, column, look) {
        let Token::Word(word) = token else {
            done.push(std::mem::take(&mut line));
            used = 0.0;
            continue;
        };
        let space = word.space.filter(|_| !line.is_empty());
        let before = width(space.as_slice());
        let own = width(&word.pieces);
        if !line.is_empty() && used + before + own > column + 0.5 {
            done.push(std::mem::take(&mut line));
            used = 0.0;
        } else if let Some(space) = space {
            used += before;
            append(&mut line, space);
        }
        used += own;
        for piece in word.pieces {
            append(&mut line, piece);
        }
    }
    if !line.is_empty() {
        done.push(line);
    }
    done
}

/// Adds a piece to a line, to the one before it if both are text of the same item.
fn append<'a>(line: &mut Vec<Piece<'a>>, piece: Piece<'a>) {
    if let Piece::Text(item, text) = &piece
        && let Some(Piece::Text(last, before)) = line.last_mut()
        && std::ptr::eq(*last, *item)
    {
        before.push_str(text);
        return;
    }
    line.push(piece);
}

/// Cuts items at the places where a line can end: at spaces, and around pictures.
fn tokens<'a>(
    ui: &Ui,
    items: &'a [Item],
    column: f32,
    look: &dyn Fn(&Image) -> Shown,
) -> Vec<Token<'a>> {
    let mut cutter = Cutter::default();
    for item in items {
        match &item.content {
            Content::Text(text, _) => {
                cutter.described &= text.trim().is_empty();
                cutter.text(ui, item, text, column);
            }
            Content::Break => {
                cutter.tokens.push(Token::Break);
                cutter.space = None;
                cutter.joined = false;
                cutter.described = false;
            }
            Content::Image(image) => {
                let (texture, pixels) = match look(image) {
                    Shown::Picture(texture, pixels) => (Some(texture), pixels),
                    Shown::Room(pixels) => (None, pixels),
                    Shown::Description => {
                        if cutter.described && cutter.space.is_some() {
                            cutter.space = Some(Piece::Gap);
                        }
                        cutter.text(ui, item, &image.description, column);
                        cutter.described = true;
                        continue;
                    }
                };
                cutter.joined = false;
                let size = picture_size(image, pixels, column);
                cutter.add(Piece::Picture(item, texture, size));
                cutter.joined = false;
                cutter.described = false;
            }
        }
    }
    cutter.tokens
}

#[derive(Default)]
struct Cutter<'a> {
    tokens: Vec<Token<'a>>,
    /// The space since the last word.
    space: Option<Piece<'a>>,
    /// Whether what comes next belongs to the last word.
    joined: bool,
    /// Whether the last word belongs to the description of an image.
    described: bool,
}

impl<'a> Cutter<'a> {
    fn text(&mut self, ui: &Ui, item: &'a Item, text: &str, column: f32) {
        for (index, word) in text.split(' ').enumerate() {
            if index > 0 {
                self.space = Some(Piece::Text(item, " ".to_owned()));
                self.joined = false;
            }
            if word.is_empty() {
                continue;
            }
            for (index, part) in parts(ui, item, word, column).into_iter().enumerate() {
                self.joined &= index == 0;
                self.add(Piece::Text(item, part));
            }
        }
    }

    fn add(&mut self, piece: Piece<'a>) {
        if self.joined
            && let Some(Token::Word(word)) = self.tokens.last_mut()
        {
            word.pieces.push(piece);
        } else {
            self.tokens.push(Token::Word(Word {
                space: self.space.take(),
                pieces: vec![piece],
            }));
        }
        self.joined = true;
    }
}

/// A word, cut into parts if it is wider than the column, as an address can be.
fn parts(ui: &Ui, item: &Item, word: &str, column: f32) -> Vec<String> {
    let whole = galley(ui, item, word);
    if whole.size().x <= column {
        return vec![word.to_owned()];
    }
    let mut job = (*whole.job).clone();
    job.wrap.max_width = column;
    job.wrap.break_anywhere = true;
    let cut = ui.fonts_mut(|fonts| fonts.layout_job(job));
    cut.rows.iter().map(|row| row.text()).collect()
}

/// The size to show a picture in: the one its image asks for, with the proportions of the
/// picture, and no wider than the column.
fn picture_size(image: &Image, pixels: [u32; 2], column: f32) -> Vec2 {
    #[expect(clippy::cast_precision_loss, reason = "no picture has so many pixels")]
    let own = vec2(pixels[0].max(1) as f32, pixels[1].max(1) as f32);
    let scale = match (image.width, image.height) {
        (Some(width), Some(height)) => (width / own.x).min(height / own.y),
        (Some(width), None) => width / own.x,
        (None, Some(height)) => height / own.y,
        (None, None) => 1.0,
    };
    own * scale.min(column / own.x)
}

fn rich(item: &Item, text: &str) -> RichText {
    let style = match item.content {
        Content::Text(_, style) => style,
        Content::Image(_) | Content::Break => Style::default(),
    };
    let mut rich = RichText::new(text);
    // Strong text has a color of its own, which would hide that it is a link.
    if style.strong && item.link.is_none() {
        rich = rich.strong();
    }
    if style.emphasis {
        rich = rich.italics();
    }
    if style.code {
        rich = rich.code();
    }
    rich
}

fn galley(ui: &Ui, item: &Item, text: &str) -> Arc<egui::Galley> {
    WidgetText::from(rich(item, text)).into_galley(
        ui,
        Some(TextWrapMode::Extend),
        f32::INFINITY,
        TextStyle::Body,
    )
}

fn size(ui: &Ui, piece: &Piece<'_>) -> Vec2 {
    match piece {
        Piece::Text(item, text) => galley(ui, item, text).size(),
        Piece::Picture(_, _, size) => *size,
        Piece::Gap => vec2(DESCRIPTION_GAP, 0.0),
    }
}

/// Draws the pieces of a line side by side, on one base.
fn draw_line(ui: &mut Ui, paragraph: &Paragraph, line: &[Piece<'_>], column: f32) {
    let sizes: Vec<Vec2> = line.iter().map(|piece| size(ui, piece)).collect();
    let width: f32 = sizes.iter().map(|size| size.x).sum();
    let height = sizes
        .iter()
        .map(|size| size.y)
        .fold(ui.text_style_height(&TextStyle::Body), f32::max);
    let (_, area) = ui.allocate_space(vec2(column, height));
    let mut left = area.left() + paragraph.align.to_factor() * (column - width).max(0.0);
    for (piece, size) in line.iter().zip(sizes) {
        let place = Rect::from_min_size(pos2(left, area.bottom() - size.y), size);
        left += size.x;
        match piece {
            Piece::Text(item, text) => draw_text(ui, item, text, place),
            Piece::Picture(item, texture, _) => draw_picture(ui, item, *texture, place),
            Piece::Gap => {}
        }
    }
}

fn draw_text(ui: &mut Ui, item: &Item, text: &str, place: Rect) {
    if text.trim().is_empty() {
        return;
    }
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(place));
    ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
    #[expect(
        clippy::disallowed_methods,
        reason = "a link in a document has the text of that document"
    )]
    match &item.link {
        Some(link) => ui.hyperlink_to(rich(item, text), &**link),
        None => ui.add(egui::Label::new(rich(item, text)).selectable(true)),
    };
}

fn draw_picture(ui: &mut Ui, item: &Item, texture: Option<TextureId>, place: Rect) {
    let Content::Image(image) = &item.content else {
        return;
    };
    if let Some(texture) = texture {
        egui::Image::from_texture((texture, place.size())).paint_at(ui, place);
    }
    let (sense, role) = match item.link {
        Some(_) => (egui::Sense::click(), egui::Role::Link),
        None => (egui::Sense::hover(), egui::Role::Image),
    };
    let mut response = ui.allocate_rect(place, sense);
    response.widget_info(|| egui::WidgetInfo::labeled(role, true, &image.description));
    if let Some(link) = &item.link {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            ui.open_url(egui::OpenUrl::same_tab(link));
        }
    }
    if !image.description.is_empty() {
        response.on_hover_text(&image.description);
    }
}
