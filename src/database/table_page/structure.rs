//! What a table is made of: its columns, indexes, relations and checks, each in a section that
//! folds. Also the statement that makes it.

use super::change::{Dialog, IndexDraft};
use super::read::{Column, Index, IndexKind, Relation, Structure};
use super::rows::Code;
use super::{Action, EDGE, Page};
use crate::button::{ActionButton, IconButton};
use crate::chrome::text_cell;
use crate::empty_state::EmptyState;
use crate::link::Link;
use crate::section::SectionHeader;
use crate::theme::{control, radius, section, text};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::{Ui, pal};
use egui::{
    Color32, CornerRadius, FontId, Frame, Label, Margin, Rect, RichText, Role, Sense, Stroke,
    UiBuilder, WidgetInfo, pos2, vec2,
};

/// A row, also the one with the titles.
const ROW: f32 = 28.0;
/// Where the text begins in a cell.
const CELL: f32 = 12.0;
/// Below the rows of a section.
const SECTION_GAP: f32 = 14.0;
/// The least width of all columns of a section together.
const LEAST: f32 = 480.0;

/// What a cell shows.
enum Cell<'a> {
    Code(&'a str),
    /// The name of a column, with the icon of what it is.
    Named(&'a str, MenuIcon, Color32),
    Text(String),
    /// There is no value.
    Nothing,
    Null,
    /// Opens the other table.
    Link(String),
}

/// What was pressed in the rows of a section.
#[derive(Default)]
struct Pressed {
    link: Option<usize>,
    edit: Option<usize>,
    drop: Option<usize>,
}

/// What the buttons at the end of a row do, where it has them.
#[derive(Clone, Copy, Default)]
struct Buttons {
    edit: bool,
    drop: bool,
}

impl Page {
    pub(super) fn structure_part(&mut self, ui: &mut Ui) -> Option<Action> {
        let Some(structure) = self.structure.take() else {
            self.missing(ui);
            return None;
        };
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt("table-structure")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        self.columns(ui, &structure);
                        self.indexes(ui, &structure.indexes);
                        action = self.relations(ui, &structure.relations);
                        if let Some(checks) = structure.checks.as_deref() {
                            checks_section(ui, checks);
                        }
                    });
            });
        self.structure = Some(structure);
        action
    }

    /// Why there is no structure to show.
    fn missing(&self, ui: &mut Ui) {
        if let Some(error) = self.structure_error.as_ref().filter(|_| self.job.is_none()) {
            EmptyState::failed(t!("database.table.no_structure"))
                .about(error)
                .show(ui);
        } else {
            EmptyState::loading(t!("database.table.reading")).show(ui);
        }
    }

    fn columns(&mut self, ui: &mut Ui, structure: &Structure) {
        let header = SectionHeader::new(t!("database.tree.columns_title"));
        let header = header.count(structure.columns.len());
        self.folded.columns ^= header.show(ui, !self.folded.columns).fold;
        if self.folded.columns {
            return;
        }
        ui.add_space(section::BELOW);
        let linked = |column: &Column| {
            let mut relations = structure.relations.iter().filter(|other| !other.incoming);
            relations.any(|relation| relation.columns.contains(&column.name))
        };
        let titles = [
            (t!("database.table.name"), 1.6),
            (t!("database.table.type"), 1.3),
            (t!("database.table.nullable"), 0.8),
            (t!("database.table.default"), 1.3),
            (t!("database.table.extra"), 1.6),
        ];
        rows(
            ui,
            "table-columns",
            &titles,
            structure.columns.len(),
            |at| {
                let column = &structure.columns[at];
                let (icon, ink) = match (column.key, linked(column)) {
                    (true, _) => (MenuIcon::Key, pal().amber),
                    (false, true) => (MenuIcon::Link, pal().muted),
                    (false, false) => (MenuIcon::Columns, pal().muted),
                };
                let nullable = if column.nullable {
                    t!("database.table.yes")
                } else {
                    t!("database.table.no")
                };
                let cells = vec![
                    Cell::Named(&column.name, icon, ink),
                    Cell::Code(&column.kind),
                    Cell::Text(nullable.into_owned()),
                    match &column.default {
                        Some(value) if value != "NULL" => Cell::Code(value),
                        _ if column.nullable => Cell::Null,
                        _ => Cell::Nothing,
                    },
                    if column.extra.is_empty() {
                        Cell::Nothing
                    } else {
                        Cell::Text(column.extra.to_lowercase())
                    },
                ];
                (cells, Buttons::default())
            },
        );
    }

    fn indexes(&mut self, ui: &mut Ui, indexes: &[Index]) {
        let ready = self.job.is_none() && self.changes.is_empty();
        let mut header = SectionHeader::new(t!("database.table.indexes")).count(indexes.len());
        if self.writable() {
            let new = ActionButton::quiet(t!("database.table.index.new")).icon(MenuIcon::Plus);
            header = header.action(new.enabled(ready));
        }
        let pressed = header.show(ui, !self.folded.indexes);
        self.folded.indexes ^= pressed.fold;
        if pressed.action {
            self.dialog = Some(Dialog::Index(IndexDraft::default()));
        }
        if self.folded.indexes {
            return;
        }
        ui.add_space(section::BELOW);
        if indexes.is_empty() {
            nothing(ui, &t!("database.table.no_indexes"));
            return;
        }
        let writable = self.writable() && ready;
        let titles = [
            (t!("database.table.name"), 1.6),
            (t!("database.tree.columns_title"), 2.1),
            (t!("database.table.index.kind"), 1.3),
            (t!("database.table.index.method"), 1.6),
        ];
        let pressed = rows(ui, "table-indexes", &titles, indexes.len(), |at| {
            let index = &indexes[at];
            let columns = index.columns.iter().map(|(name, down)| {
                if *down {
                    format!("{name} \u{2193}")
                } else {
                    name.clone()
                }
            });
            let kind = match index.kind {
                IndexKind::Plain => t!("database.table.index.plain"),
                IndexKind::Unique => t!("database.table.index.unique_kind"),
                IndexKind::Primary => t!("database.table.index.primary"),
            };
            let cells = vec![
                Cell::Code(&index.name),
                Cell::Text(columns.collect::<Vec<_>>().join(", ")),
                Cell::Text(kind.into_owned()),
                Cell::Text(index.method.clone()),
            ];
            let buttons = Buttons {
                edit: writable && index.simple,
                drop: writable && index.kind != IndexKind::Primary,
            };
            (cells, buttons)
        });
        if let Some(at) = pressed.edit {
            self.dialog = Some(Dialog::Index(IndexDraft::from(&indexes[at])));
        } else if let Some(at) = pressed.drop {
            self.dialog = Some(Dialog::DropIndex(indexes[at].name.clone()));
        }
    }

    fn relations(&mut self, ui: &mut Ui, relations: &[Relation]) -> Option<Action> {
        let own: Vec<&Relation> = relations.iter().filter(|other| !other.incoming).collect();
        let others: Vec<&Relation> = relations.iter().filter(|other| other.incoming).collect();
        let header = SectionHeader::new(t!("database.table.relations")).count(own.len());
        self.folded.relations ^= header.show(ui, !self.folded.relations).fold;
        let mut opened = None;
        if !self.folded.relations {
            ui.add_space(section::BELOW);
            if own.is_empty() {
                nothing(ui, &t!("database.table.no_relations"));
            } else {
                opened = relation_rows(
                    ui,
                    &self.table,
                    "table-relations",
                    &own,
                    &t!("database.table.leads_to"),
                );
            }
        }
        if !others.is_empty() {
            let header = SectionHeader::new(t!("database.table.used_by")).count(others.len());
            let from = t!("database.table.comes_from");
            let other = header.fold(ui, "table-used-by", true, |ui| {
                relation_rows(ui, &self.table, "table-used-by-rows", &others, &from)
            });
            opened = opened.or(other.flatten());
        }
        opened.map(Action::Open)
    }

    /// The statement that makes the table.
    pub(super) fn ddl_part(&self, ui: &mut Ui, code: Code<'_>) {
        let Some(structure) = &self.structure else {
            self.missing(ui);
            return;
        };
        let whole = ui.available_rect_before_wrap();
        egui::ScrollArea::both()
            .id_salt("table-ddl")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new().inner_margin(Margin::same(14)).show(ui, |ui| {
                    ui.add(sql_label(&structure.ddl, code));
                });
            });
        let size = vec2(control::TOOLBAR, control::TOOLBAR);
        let corner = pos2(whole.right() - EDGE - size.x, whole.top() + 8.0);
        let copy = IconButton::new(MenuIcon::Copy, t!("database.table.copy_ddl"));
        let id = ui.scope_id().with("copy-ddl");
        if copy
            .show_at(ui, id, Rect::from_min_size(corner, size))
            .clicked()
        {
            ui.copy_text(structure.ddl.clone());
        }
    }
}

/// SQL in its colors.
pub(super) fn sql_label(sql: &str, code: Code<'_>) -> Label {
    let label = match code {
        Some(code) => Label::new(crate::ui::colored_text(sql, code, text::SMALL)),
        None => Label::new(RichText::new(sql).monospace().size(text::SMALL)),
    };
    label.selectable(true).extend()
}

fn nothing(ui: &mut Ui, what: &str) {
    Frame::new()
        .inner_margin(Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.label(RichText::new(what).size(text::SMALL).color(pal().muted));
        });
}

fn checks_section(ui: &mut Ui, checks: &[(String, String)]) {
    let header = SectionHeader::new(t!("database.table.checks")).count(checks.len());
    header.fold(ui, "table-checks", true, |ui| {
        if checks.is_empty() {
            nothing(ui, &t!("database.table.no_checks"));
            return;
        }
        let titles = [
            (t!("database.table.name"), 1.6),
            (t!("database.table.condition"), 5.0),
        ];
        rows(ui, "table-check-rows", &titles, checks.len(), |at| {
            let (name, condition) = &checks[at];
            let cells = vec![Cell::Code(name), Cell::Code(condition)];
            (cells, Buttons::default())
        });
    });
}

/// The relations, with links to the other tables. Gives back the one to open.
fn relation_rows(
    ui: &mut Ui,
    page: &super::TableName,
    id: &str,
    relations: &[&Relation],
    other: &str,
) -> Option<super::TableName> {
    let titles = [
        (t!("database.table.name"), 1.6),
        (t!("database.tree.columns_title"), 2.1),
        (other.into(), 2.0),
        (t!("database.table.rules"), 2.0),
    ];
    let pressed = rows(ui, id, &titles, relations.len(), |at| {
        let relation = relations[at];
        // The schema of both goes without saying.
        let mut place = if relation.table.schema == page.schema {
            relation.table.name.clone()
        } else {
            relation.table.display()
        };
        match relation.others.as_slice() {
            [] => {}
            [column] => place = format!("{place}.{column}"),
            columns => place = format!("{place} ({})", columns.join(", ")),
        }
        let cells = vec![
            Cell::Code(&relation.name),
            Cell::Text(relation.columns.join(", ")),
            Cell::Link(place),
            Cell::Text(relation.rules.clone()),
        ];
        (cells, Buttons::default())
    });
    pressed.link.map(|at| relations[at].table.clone())
}

/// A table that is as high as its rows, in the page that scrolls. The widths are shares of the
/// room.
fn rows<'a, T: AsRef<str>>(
    ui: &mut Ui,
    id: &str,
    titles: &[(T, f32)],
    count: usize,
    cells: impl Fn(usize) -> (Vec<Cell<'a>>, Buttons),
) -> Pressed {
    let mut pressed = Pressed::default();
    ui.add_space(2.0);
    let id = ui.scope_id().with(id);
    let mut draw = |ui: &mut Ui| {
        let width = ui.available_width().max(LEAST);
        let all: f32 = titles.iter().map(|(_, share)| share).sum();
        let places: Vec<(f32, f32)> = titles
            .iter()
            .scan(0.0, |left, (_, share)| {
                let own = width * share / all;
                let place = (*left, own);
                *left += own;
                Some(place)
            })
            .collect();
        let size = vec2(width, ROW * (count + 1) as f32);
        let (whole, _) = ui.allocate_exact_size(size, Sense::hover());
        let (head, _) = whole.split_top_bottom_at_y(whole.top() + ROW);
        let round = radius::SMALL;
        let top = CornerRadius {
            sw: 0,
            se: 0,
            ..CornerRadius::same(round)
        };
        ui.painter().rect_filled(head, top, pal().side);
        for ((title, _), (left, width)) in titles.iter().zip(&places) {
            let format = text::weighted(text::CAPTION, text::SEMIBOLD, pal().ink);
            let title = egui::text::LayoutJob::single_section(title.as_ref().to_owned(), format);
            let cell = cell_rect(head, *left, *width);
            let place = UiBuilder::new()
                .max_rect(cell)
                .layout(egui::Layout::left_to_right(egui::Align::Center));
            ui.new_child(place).add(Label::new(title).truncate());
        }
        for at in 0..count {
            let line = whole.top() + ROW * (at + 1) as f32;
            let rect = Rect::from_min_size(pos2(whole.left(), line), vec2(width, ROW));
            let (cells, buttons) = cells(at);
            let id = id.with(at);
            row(ui, id, rect, (&cells, &places), buttons, at, &mut pressed);
            ui.painter()
                .hline(rect.x_range(), line, Stroke::new(1.0_f32, pal().soft_line));
        }
        let line = Stroke::new(1.0_f32, pal().line);
        let inside = egui::StrokeKind::Inside;
        ui.painter().rect_stroke(whole, round, line, inside);
    };
    if ui.available_width() < LEAST {
        egui::ScrollArea::horizontal().id_salt(id).show(ui, draw);
    } else {
        draw(ui);
    }
    ui.add_space(SECTION_GAP);
    pressed
}

fn cell_rect(row: Rect, left: f32, width: f32) -> Rect {
    let left = row.left() + left + CELL;
    Rect::from_min_max(
        pos2(left, row.top()),
        pos2(left + (width - CELL).max(0.0), row.bottom()),
    )
}

fn row(
    ui: &mut Ui,
    id: egui::Id,
    rect: Rect,
    (cells, places): (&[Cell<'_>], &[(f32, f32)]),
    buttons: Buttons,
    at: usize,
    pressed: &mut Pressed,
) {
    let response = ui.interact(rect, id, Sense::hover());
    let name = match cells.first() {
        Some(Cell::Code(name) | Cell::Named(name, ..)) => *name,
        _ => "",
    };
    response.widget_info(|| {
        let said: Vec<&str> = cells.iter().map(Cell::said).collect();
        WidgetInfo::labeled(Role::Row, true, said.join(", "))
    });
    let edit = id.with("edit");
    let drop = id.with("drop");
    let any = buttons.edit || buttons.drop;
    let near = any
        && (ui.rect_contains_pointer(rect)
            || ui.memory(|memory| memory.has_focus(edit) || memory.has_focus(drop)));
    if near {
        ui.painter().rect_filled(rect, 0.0, pal().hover);
    }
    for (cell, (left, width)) in cells.iter().zip(places) {
        if cell.paint(ui, id, cell_rect(rect, *left, *width)) {
            pressed.link = Some(at);
        }
    }
    if !any {
        return;
    }
    // They are always there for the keyboard, and seen when the pointer or the focus is near.
    let mut place = |icon, title: String, button: egui::Id, right: f32, on: bool| {
        let center = pos2(rect.right() - right, rect.center().y);
        let place = Rect::from_center_size(center, vec2(control::ROW, control::ROW));
        let tint = if near {
            pal().muted
        } else {
            Color32::TRANSPARENT
        };
        let button_ui = IconButton::new(icon, title).row().tint(tint);
        on && button_ui.show_at(ui, button, place).clicked()
    };
    let change = t!("database.table.index.change_one", name = name).into_owned();
    if place(MenuIcon::Pencil, change, edit, 44.0, buttons.edit) {
        pressed.edit = Some(at);
    }
    let remove = t!("database.table.index.drop_one", name = name).into_owned();
    if place(MenuIcon::Trash, remove, drop, 18.0, buttons.drop) {
        pressed.drop = Some(at);
    }
}

impl Cell<'_> {
    fn said(&self) -> &str {
        match self {
            Self::Code(text) | Self::Named(text, ..) => text,
            Self::Text(text) | Self::Link(text) => text,
            Self::Nothing => "\u{2014}",
            Self::Null => "NULL",
        }
    }

    /// Draws it. True when it is a link that was pressed.
    fn paint(&self, ui: &mut Ui, id: egui::Id, rect: Rect) -> bool {
        let code = FontId::monospace(text::SMALL);
        let plain = FontId::proportional(text::SMALL);
        let (mut left, mut room) = (rect.left(), rect.width());
        let (text, font, ink) = match self {
            Self::Link(text) => {
                let place = UiBuilder::new()
                    .max_rect(rect)
                    .id_salt(id)
                    .layout(egui::Layout::left_to_right(egui::Align::Center));
                return ui.new_child(place).add(Link::new(text).code()).clicked();
            }
            Self::Named(text, icon, ink) => {
                let size = vec2(14.0, 14.0);
                let icon_rect = Rect::from_center_size(pos2(left + 7.0, rect.center().y), size);
                menu_icons::paint(ui, icon_rect, *icon, *ink);
                left += 22.0;
                room -= 22.0;
                (*text, code, pal().ink)
            }
            Self::Code(text) => (*text, code, pal().ink),
            Self::Text(text) => (text.as_str(), plain, pal().ink),
            Self::Nothing => (self.said(), plain, pal().muted),
            Self::Null => (self.said(), code, pal().muted),
        };
        if text_cell(ui, rect, (left, room.max(0.0)), (text, font, ink)) {
            let whole = ui.interact(rect, id.with(text), Sense::hover());
            whole.on_hover_text(text);
        }
        false
    }
}
