//! A Markdown file shown rendered in its pane, in place of its text or beside it.

use crate::documentation::{self, Part};
use crate::file_kind::FileKind;
use crate::panes::{self, Direction, PaneId, Side};
use crate::{App, Document, Ui, pal};
use std::path::{Component, Path, PathBuf};

/// Lines wider than this are hard to read.
const WIDTH: f32 = 860.0;

/// A text made ready to be drawn, for as long as it stays the same.
pub(crate) struct Prepared {
    text: String,
    parts: Vec<Part>,
}

impl Prepared {
    fn new(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            parts: documentation::markdown(text).into_iter().collect(),
        }
    }
}

/// Whether a file can be shown rendered.
pub(crate) fn offered(path: &Path) -> bool {
    FileKind::of(path) == FileKind::Markdown
}

/// The project file that a link in `from` leads to: relative to that file, or to the project
/// when it starts with a slash, as on GitHub. None for other addresses and for places outside
/// the project.
fn linked_file(from: &Path, link: &str) -> Option<PathBuf> {
    let link = link.split(['#', '?']).next().unwrap_or_default();
    if link.is_empty() || link.contains(':') || link.contains('\\') {
        return None;
    }
    let mut path = match link.strip_prefix('/') {
        Some(_) => PathBuf::new(),
        None => from.parent().map_or_else(PathBuf::new, Path::to_path_buf),
    };
    for part in Path::new(link.trim_start_matches('/')).components() {
        match part {
            Component::Normal(name) => path.push(name),
            Component::ParentDir => {
                if !path.pop() {
                    return None;
                }
            }
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!path.as_os_str().is_empty()).then_some(path)
}

impl App {
    /// Shows a file rendered in this pane, or its text again.
    pub(crate) fn toggle_preview(&mut self, index: usize, pane: PaneId) {
        let path = &self.tabs[index].relative;
        if let Some(pane) = self.panes.get_mut(pane) {
            let preview = !pane.previews(path);
            pane.set_preview(path, preview);
        }
        self.preview_changed();
    }

    /// Shows a file rendered in the pane after this one, which is made if there is none. The
    /// text stays in this pane, with the focus.
    pub(crate) fn preview_beside(&mut self, index: usize, pane: PaneId) {
        let path = self.tabs[index].relative.clone();
        let shown = self.panes.all().iter().any(|other| {
            other.id() != pane && other.front() == Some(&path) && other.previews(&path)
        });
        if !shown {
            if self.panes.is_split() {
                self.panes.focus(self.panes.step(true));
                self.panes.show(&path);
            } else {
                let drawn = self.pane_rects.iter().find(|(id, _)| *id == pane);
                if drawn.is_some_and(|(_, rect)| !panes::has_room(*rect, Direction::Right)) {
                    self.status = t!("panes.no_room").into_owned();
                    return;
                }
                self.panes.split_at(pane, Side::Right, Some(&path));
            }
            let beside = self.panes.focused();
            if let Some(beside) = self.panes.get_mut(beside) {
                beside.set_preview(&path, true);
            }
            self.panes.focus(pane);
        }
        if let Some(pane) = self.panes.get_mut(pane) {
            pane.set_preview(&path, false);
        }
        self.preview_changed();
    }

    fn preview_changed(&mut self) {
        self.find.open = false;
        self.focus_editor = true;
        self.reset_suggestions();
        self.persist_session();
    }

    /// A jump into a file goes to its text: to the pane that has it in front, or to this one in
    /// place of what is rendered.
    pub(crate) fn leave_preview_for_jump(&mut self) {
        let jump = self
            .active
            .map(|index| &self.tabs[index])
            .filter(|tab| tab.pending_destination().is_some());
        let Some(path) = jump
            .filter(|_| self.panes.previewing())
            .map(|tab| tab.relative.clone())
        else {
            return;
        };
        if let Some(source) = self.panes.source(&path) {
            self.panes.focus(source);
        } else if let Some(pane) = self.panes.get_mut(self.panes.focused()) {
            pane.set_preview(&path, false);
        }
    }

    /// The file of a tab, rendered as it is now, with changes that are not saved.
    pub(crate) fn preview_ui(&mut self, ui: &mut Ui, index: usize) {
        let Document {
            preview,
            text,
            relative,
            ..
        } = &mut self.tabs[index];
        if preview.as_ref().is_none_or(|made| made.text != *text) {
            *preview = Some(Prepared::new(text));
        }
        let parts = preview.as_ref().map_or(&[][..], |made| &made.parts);
        let cache = &mut self.markdown;
        let links = egui::ScrollArea::vertical()
            .id_salt(("markdown-preview", &*relative))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(24, 16))
                    .show(ui, |ui| {
                        ui.set_max_width(ui.available_width().min(WIDTH));
                        // The panes are drawn without room between their parts.
                        ui.spacing_mut().item_spacing.y = 6.0;
                        // The viewer sizes headings between these two.
                        let styles = &mut ui.style_mut().text_styles;
                        for (style, size) in [
                            (egui::TextStyle::Heading, 28.0),
                            (egui::TextStyle::Body, 14.5),
                        ] {
                            if let Some(font) = styles.get_mut(&style) {
                                font.size = size;
                            }
                        }
                        if parts.is_empty() {
                            ui.colored_label(pal().muted, t!("editor.preview.empty"));
                        }
                        documentation::show(ui, cache, parts)
                    })
                    .inner
            })
            .inner;
        let from = relative.clone();
        if let Some(path) = links.iter().find_map(|link| linked_file(&from, link)) {
            self.open_tab(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_lead_to_files_of_the_project() {
        let from = Path::new("docs/guide/start.md");
        for (link, file) in [
            ("next.md", Some("docs/guide/next.md")),
            ("./next.md#part", Some("docs/guide/next.md")),
            ("../../README.md", Some("README.md")),
            ("/src/main.rs", Some("src/main.rs")),
            ("../../../secret", None),
            ("#part", None),
            ("file:///etc/passwd", None),
            ("mailto:a@example.com", None),
            ("..\\..\\secret", None),
            ("C:/secret", None),
        ] {
            assert_eq!(linked_file(from, link), file.map(PathBuf::from), "{link}");
        }
    }
}
