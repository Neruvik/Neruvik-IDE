//! The settings page with what the project leaves out: a field to add a path or a pattern, and
//! the lists of both with a button to remove each.

use super::widgets::{COLUMN, button, hover_fill, inset_block, note, text_field};
use crate::chrome::paint_icon;
use crate::exclusions::{Change, Exclusion, Kind};
use crate::file_kind::{self, FileKind};
use crate::{App, Color32, Context, FontId, RichText, Stroke, Ui, Workspace, caption, pal};
use egui::{Rect, Role, Sense, Vec2, WidgetInfo, pos2, vec2};

/// The height of a line of the lists.
const ROW: f32 = 36.0;
/// The side of the button that removes a line, as large as the line allows with some room around.
const REMOVE: f32 = 30.0;

/// What a line has in front of its name.
enum Icon {
    None,
    Directory,
    File(FileKind),
}

/// A line of a list as it is drawn.
struct Row {
    exclusion: Exclusion,
    name: String,
    icon: Icon,
    detail: Option<(String, Color32)>,
}

impl App {
    pub(super) fn exclusions_page(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            ui.label(RichText::new(t!("prefs.project.none")).color(pal().muted));
            return;
        };
        let (paths, patterns) = (path_rows(workspace), pattern_rows(workspace));
        note(ui, &t!("exclusions.help"));
        ui.add_space(24.0);
        if self.exclusion_field(ui) {
            self.add_typed_exclusion(ctx);
        }
        ui.add_space(24.0);
        let mut removed = None;
        if paths.is_empty() && patterns.is_empty() {
            inset_block(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(RichText::new(t!("exclusions.empty")).size(13.0));
                let hint = RichText::new(t!("exclusions.empty.hint")).size(12.0);
                ui.label(hint.color(pal().muted));
            });
            ui.add_space(24.0);
        }
        for (title, rows) in [
            (t!("exclusions.paths"), paths),
            (t!("exclusions.patterns"), patterns),
        ] {
            if rows.is_empty() {
                continue;
            }
            caption(ui, &title);
            ui.add_space(10.0);
            removed = self.exclusion_list(ui, rows).or(removed);
            ui.add_space(24.0);
        }
        // The old name of Neruvik's own folder would only raise questions.
        let always: Vec<&str> = neruvik::HIDDEN_DIRECTORIES
            .into_iter()
            .filter(|name| *name != neruvik::LEGACY_DATA_DIR)
            .collect();
        let always = always.join(", ");
        let always = t!("exclusions.always", names = always);
        ui.label(RichText::new(always).size(12.0).color(pal().muted));
        if let Some(exclusion) = removed {
            self.change_exclusions(Change::Remove(exclusion), ctx);
        }
    }

    /// The field with its button, and the hint or the error under them. True when what is typed
    /// is to be added.
    fn exclusion_field(&mut self, ui: &mut Ui) -> bool {
        let form = &mut self.exclusion_form;
        let mut add = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let label = t!("exclusions.add");
            let font = FontId::proportional(13.0);
            let text = ui
                .painter()
                .layout_no_wrap(label.clone().into_owned(), font, pal().ink);
            let width = ui.available_width().min(COLUMN) - text.size().x - 28.0 - 10.0;
            let field = text_field(ui, &mut form.text, width, &t!("exclusions.hint"));
            if field.changed() {
                form.refusal = None;
            }
            if form.refusal.is_some() {
                let stroke = Stroke::new(1.0_f32, pal().error);
                ui.painter()
                    .rect_stroke(field.rect, 8.0, stroke, egui::StrokeKind::Inside);
            }
            let entered =
                field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            add = button(ui, &label).clicked() || entered;
            if entered {
                field.request_focus();
            }
        });
        ui.add_space(6.0);
        let (text, color) = match form.refusal {
            Some(refusal) => (refusal.to_string(), pal().error),
            None => (t!("exclusions.syntax").into_owned(), pal().muted),
        };
        ui.label(RichText::new(text).size(12.0).color(color));
        add
    }

    /// One list in a frame. Returns the line whose button was clicked.
    fn exclusion_list(&self, ui: &mut Ui, rows: Vec<Row>) -> Option<Exclusion> {
        let width = ui.available_width().min(COLUMN);
        let line = Stroke::new(1.0_f32, pal().line);
        let size = vec2(width, ROW * rows.len() as f32);
        let (frame, _) = ui.allocate_exact_size(size, Sense::hover());
        ui.painter()
            .rect(frame, 8.0, pal().rail, line, egui::StrokeKind::Inside);
        let mut removed = None;
        for (index, row) in rows.into_iter().enumerate() {
            let top = frame.top() + ROW * index as f32;
            let rect = Rect::from_min_size(pos2(frame.left(), top), vec2(width, ROW));
            if index > 0 {
                let soft = Stroke::new(1.0_f32, pal().soft_line);
                ui.painter().hline(rect.x_range().shrink(1.0), top, soft);
            }
            if self.exclusion_row(ui, rect, &row) {
                removed = Some(row.exclusion);
            }
        }
        removed
    }

    /// One line of a list. True when its button was clicked.
    fn exclusion_row(&self, ui: &Ui, rect: Rect, row: &Row) -> bool {
        let middle = rect.center().y;
        let remove = Rect::from_center_size(pos2(rect.right() - 21.0, middle), Vec2::splat(REMOVE));
        let id = ui.scope_id().with(("remove-exclusion", &row.name));
        let response = ui.interact(remove, id, Sense::click());
        let label = t!("exclusions.remove", name = row.name);
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &*label));
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(remove, 6.0, hover_fill());
        }
        if response.has_focus() {
            let ring = Stroke::new(1.5_f32, pal().accent);
            ui.painter()
                .rect_stroke(remove, 6.0, ring, egui::StrokeKind::Inside);
        }
        let ink = if response.hovered() || response.has_focus() {
            pal().ink
        } else {
            pal().muted
        };
        let atlas = self.icon_atlas.as_ref();
        paint_icon(ui, atlas, 11, remove.center(), 14.0, ink);
        let mut right = remove.left() - 6.0;
        if let Some((detail, color)) = &row.detail {
            let font = FontId::proportional(12.0);
            let anchor = egui::Align2::RIGHT_CENTER;
            let drawn = ui
                .painter()
                .text(pos2(right, middle), anchor, detail, font, *color);
            right = drawn.left() - 16.0;
        }
        let mut left = rect.left() + 14.0;
        let place = Rect::from_center_size(pos2(left + 7.0, middle), vec2(14.0, 14.0));
        match row.icon {
            Icon::None => {}
            Icon::Directory => paint_icon(ui, atlas, 8, place.center(), 14.0, pal().muted),
            Icon::File(kind) => file_kind::paint(ui, place.center(), kind, 1.0),
        }
        if !matches!(row.icon, Icon::None) {
            left += 24.0;
        }
        let mut job = egui::text::LayoutJob::simple_singleline(
            row.name.clone(),
            FontId::monospace(13.0),
            pal().ink,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(0.0));
        let galley = ui.painter().layout_job(job);
        let text = Rect::from_min_size(pos2(left, middle - galley.size().y / 2.0), galley.size());
        let shown = ui.interact(text, id.with("name"), Sense::hover());
        shown.widget_info(|| WidgetInfo::labeled(Role::Label, true, &row.name));
        if galley.elided {
            shown.on_hover_text(&row.name);
        }
        ui.painter().galley(text.min, galley, pal().ink);
        response
            .on_hover_text(t!("exclusions.remove.tooltip"))
            .clicked()
    }
}

fn path_rows(workspace: &Workspace) -> Vec<Row> {
    let row = |path: &std::path::PathBuf| {
        // Nothing is said until the project has been read with the exclusion.
        let kind = workspace.exclusions.paths.get(path);
        let detail = kind.map(|kind| match kind {
            Kind::Directory => (t!("exclusions.kind.directory").into_owned(), pal().muted),
            Kind::File => (t!("exclusions.kind.file").into_owned(), pal().muted),
            Kind::Missing => (t!("exclusions.kind.missing").into_owned(), pal().amber),
        });
        Row {
            exclusion: Exclusion::Path(path.clone()),
            name: path.display().to_string(),
            icon: match kind {
                Some(Kind::File) => Icon::File(FileKind::of(path)),
                _ => Icon::Directory,
            },
            detail,
        }
    };
    workspace.settings.excluded_paths.iter().map(row).collect()
}

fn pattern_rows(workspace: &Workspace) -> Vec<Row> {
    let row = |pattern: &String| Row {
        exclusion: Exclusion::Pattern(pattern.clone()),
        name: pattern.clone(),
        icon: Icon::None,
        detail: workspace.exclusions.patterns.get(pattern).map(|count| {
            let text = t!("exclusions.matches", count = count).into_owned();
            (
                text,
                if *count == 0 {
                    pal().amber
                } else {
                    pal().muted
                },
            )
        }),
    };
    let patterns = &workspace.settings.excluded_patterns;
    patterns.iter().map(row).collect()
}
