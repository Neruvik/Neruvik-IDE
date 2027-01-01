//! The list at the side: the open queries, the saved ones, the templates and what ran before.

use super::{Draft, Editor, MOST, TEMPLATES, Workbench, pretty, rest, stem};
use crate::button::IconButton;
use crate::chrome::text_cell;
use crate::list_row::ListRow;
use crate::pal;
use crate::section::SectionHeader;
use crate::text_field::TextField;
use crate::theme::{control, text};
use crate::ui::menu_icons::{self, MenuIcon};
use egui::{FontId, Frame, Margin, Rect, Response, RichText, Ui, pos2, vec2};
use std::path::{Path, PathBuf};

/// A row of the list.
struct Entry<'a> {
    title: &'a str,
    /// What a screen reader says: queries in two sections can have the same name.
    name: &'a str,
    icon: MenuIcon,
    note: &'a str,
    chosen: bool,
    unsaved: bool,
}

impl Entry<'_> {
    /// Draws it, with a cross in place of the note when it can be closed. Gives back the row, and
    /// whether the cross was pressed.
    fn show(self, ui: &mut Ui, close: Option<&str>) -> (Response, bool) {
        let look = ListRow::new().selected(self.chosen);
        let (rect, response) = look.show(ui, self.name);
        let middle = rect.center().y;
        let icon = Rect::from_center_size(pos2(rect.left() + 16.0, middle), vec2(14.0, 14.0));
        let ink = if self.chosen { look.ink() } else { pal().muted };
        menu_icons::paint(ui, icon, self.icon, ink);
        let mut right = rect.right() - 8.0;
        let mut closed = false;
        let close = close.filter(|_| self.chosen || ui.rect_contains_pointer(rect));
        if let Some(close) = close {
            let size = vec2(control::ROW, control::ROW);
            let place = Rect::from_center_size(pos2(right - control::ROW / 2.0, middle), size);
            let id = response.id.with("close");
            closed = IconButton::close(close)
                .row()
                .show_at(ui, id, place)
                .clicked();
            right = place.left() - 4.0;
        } else if !self.note.is_empty() {
            let font = FontId::proportional(text::SMALL);
            let note = ui
                .painter()
                .layout_no_wrap(self.note.to_owned(), font, pal().muted);
            let at = pos2(right - note.size().x, middle - note.size().y / 2.0);
            right = at.x - 8.0;
            ui.painter().galley(at, note, pal().muted);
        }
        if self.unsaved {
            let dot = pos2(right - 4.0, middle);
            ui.painter().circle_filled(dot, 3.5, pal().accent);
            right -= 14.0;
        }
        let left = rect.left() + 30.0;
        let title = (self.title, FontId::proportional(text::BODY), look.ink());
        let response = if text_cell(ui, rect, (left, right - left), title) {
            response.on_hover_text(self.title)
        } else {
            response
        };
        (response, closed)
    }
}

fn nothing(ui: &mut Ui, what: &str) {
    let what = RichText::new(what).size(text::SMALL).color(pal().muted);
    Frame::new()
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| ui.label(what));
}

impl Workbench {
    /// Draws the list. True when it changed what is shown.
    pub(super) fn side(&mut self, ui: &mut Ui, root: &Path) -> bool {
        let mut changed = false;
        ui.spacing_mut().item_spacing.y = 0.0;
        Frame::new()
            .inner_margin(Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let width = ui.available_width() - control::TOOLBAR - 4.0;
                    let search = TextField::search(&mut self.search).toolbar().width(width);
                    ui.add(search.hint(t!("es.queries.find")));
                    let add = IconButton::new(MenuIcon::Plus, t!("es.queries.add"));
                    if ui.add(add.enabled(self.editors.len() < MOST)).clicked() {
                        self.open(Editor::default());
                        changed = true;
                    }
                });
            });
        egui::ScrollArea::vertical()
            .id_salt("es-queries-side")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .inner_margin(Margin::symmetric(6, 0))
                    .show(ui, |ui| {
                        changed |= self.open_section(ui);
                        ui.add_space(6.0);
                        let saved = self.saved_section(ui, root);
                        ui.add_space(6.0);
                        let template = self.template_section(ui);
                        ui.add_space(6.0);
                        let past = self.history_section(ui);
                        if let Some(editor) = saved.or(template).or(past) {
                            self.open(editor);
                            changed = true;
                        }
                    });
            });
        changed
    }

    fn is_found(&self, title: &str) -> bool {
        let wanted = self.search.trim().to_lowercase();
        title.to_lowercase().contains(&wanted)
    }

    fn open_section(&mut self, ui: &mut Ui) -> bool {
        let answer = self.answer.as_ref().is_some_and(|answer| answer.active);
        let (mut select, mut close) = (None, None);
        let (mut answer_select, mut answer_close) = (false, false);
        let count = self.editors.len() + usize::from(self.answer.is_some());
        let header = SectionHeader::new(t!("es.queries.open")).count(count);
        header.fold(ui, "es-side-open", true, |ui| {
            for (at, editor) in self.editors.iter().enumerate() {
                if !self.is_found(&editor.title) {
                    continue;
                }
                let entry = Entry {
                    title: &editor.title,
                    name: &editor.title,
                    icon: MenuIcon::Search,
                    note: "",
                    chosen: at == self.active && !answer,
                    unsaved: editor.unsaved(),
                };
                let cross = t!("tabs.close", name = editor.title);
                let cross = (self.editors.len() > 1).then_some(&*cross);
                let (row, closed) = ui.push_id(editor.id, |ui| entry.show(ui, cross)).inner;
                if closed {
                    close = Some(at);
                } else if row.clicked() {
                    select = Some(at);
                }
            }
            if let Some(open) = &self.answer {
                let entry = Entry {
                    title: &open.title,
                    name: &open.title,
                    icon: MenuIcon::OpenFile,
                    note: "",
                    chosen: open.active,
                    unsaved: false,
                };
                let cross = t!("tabs.close", name = open.title);
                let (row, closed) = ui
                    .push_id("answer", |ui| entry.show(ui, Some(&cross)))
                    .inner;
                answer_close = closed;
                answer_select = row.clicked() && !closed;
            }
        });
        if answer_close {
            self.answer = None;
        } else if answer_select && let Some(answer) = &mut self.answer {
            answer.active = true;
        }
        if let Some(at) = close {
            self.close(at);
        } else if let Some(at) = select {
            self.select(at);
        }
        answer_select || select.is_some()
    }

    fn saved_section(&mut self, ui: &mut Ui, root: &Path) -> Option<Editor> {
        if self.saved_paths.is_none() {
            let mut paths = rest::saved_queries(root);
            paths.retain(|path| {
                let request = rest::read_query(path).ok();
                request.is_some_and(|request| Draft::from_request(&request).is_some())
            });
            self.saved_paths = Some(paths);
        }
        let paths = self.saved_paths.as_deref().unwrap_or_default();
        let mut picked: Option<PathBuf> = None;
        let section = t!("es_rest.saved_short");
        let header = SectionHeader::new(&*section).count(paths.len());
        header.fold(ui, "es-side-saved", true, |ui| {
            if paths.is_empty() {
                nothing(ui, &t!("es_rest.no_saved"));
            }
            for path in paths {
                let title = stem(path);
                if self.is_found(&title) {
                    let entry = Entry {
                        title: &title,
                        name: &format!("{title}, {section}"),
                        icon: MenuIcon::Search,
                        note: "",
                        chosen: false,
                        unsaved: false,
                    };
                    if entry.show(ui, None).0.clicked() {
                        picked = Some(path.clone());
                    }
                }
            }
        });
        self.read_editor(&picked?)
    }

    fn template_section(&self, ui: &mut Ui) -> Option<Editor> {
        let mut picked = None;
        let section = t!("es.queries.templates");
        let header = SectionHeader::new(&*section).count(TEMPLATES.len());
        header.fold(ui, "es-side-templates", true, |ui| {
            for (key, body) in TEMPLATES {
                let title = t!(key);
                if !self.is_found(&title) {
                    continue;
                }
                let entry = Entry {
                    title: &title,
                    name: &format!("{title}, {section}"),
                    icon: MenuIcon::Layers,
                    note: "",
                    chosen: false,
                    unsaved: false,
                };
                if entry.show(ui, None).0.clicked() {
                    picked = Some(Editor {
                        title: title.into_owned(),
                        draft: Draft {
                            body: pretty(&serde_json::from_str(body).unwrap_or_default()),
                            ..Draft::default()
                        },
                        ..Editor::default()
                    });
                }
            }
        });
        picked
    }

    fn history_section(&self, ui: &mut Ui) -> Option<Editor> {
        let mut picked = None;
        let section = t!("es_rest.history_short");
        let header = SectionHeader::new(&*section).count(self.history.len());
        header.fold(ui, "es-side-history", true, |ui| {
            if self.history.is_empty() {
                nothing(ui, &t!("es_rest.no_history"));
            }
            for (at, past) in self.history.iter().enumerate() {
                let line = past.request.lines().next().unwrap_or_default();
                let path = line.split_once(" /").map_or(line, |(_, path)| path);
                if !self.is_found(path) {
                    continue;
                }
                let note = past.took.map(|took| format!("{took} ms"));
                let entry = Entry {
                    title: path,
                    name: &format!("{path}, {section}"),
                    icon: MenuIcon::History,
                    note: note.as_deref().unwrap_or_default(),
                    chosen: false,
                    unsaved: false,
                };
                let row = ui.push_id(at, |ui| entry.show(ui, None).0).inner;
                // Searches of one index differ only in their bodies.
                if row.on_hover_text(&past.request).clicked() {
                    picked = Draft::from_request(&past.request).map(|draft| Editor {
                        draft,
                        title: path.into(),
                        ..Editor::default()
                    });
                }
            }
        });
        picked
    }
}
