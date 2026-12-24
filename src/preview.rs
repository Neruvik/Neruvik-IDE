//! A Markdown file shown rendered in its pane, in place of its text or beside it.

mod blocks;
mod html;
mod layout;
mod pictures;
mod rich;

use crate::documentation;
use crate::file_kind::FileKind;
use crate::panes::{self, Direction, PaneId, Side};
use crate::{App, Document, Ui, pal};
use blocks::Colors;
pub(crate) use blocks::Prepared;
use pictures::Files;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

/// Lines wider than this are hard to read.
const WIDTH: f32 = 860.0;

/// How a Markdown file is shown when it is opened to be read.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum View {
    #[default]
    Text,
    Rendered,
}

impl View {
    pub(crate) const ALL: [Self; 2] = [Self::Text, Self::Rendered];

    pub(crate) fn label(self) -> Cow<'static, str> {
        match self {
            Self::Text => t!("prefs.markdown_view.text"),
            Self::Rendered => t!("prefs.markdown_view.rendered"),
        }
    }
}

/// Whether a file can be shown rendered.
pub(crate) fn offered(path: &Path) -> bool {
    FileKind::of(path) == FileKind::Markdown
}

/// Where a link that is not to a web page leads.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    /// A file, by its path in the project.
    File(PathBuf),
    /// A heading of the same file.
    Heading,
    /// Another kind of address, or a place outside the project.
    Unsupported,
}

impl Target {
    /// Reads a link in the file `from`: relative to that file, or to the project when it
    /// starts with a slash, as on GitHub.
    fn of(from: &Path, link: &str) -> Self {
        if link.starts_with('#') {
            return Self::Heading;
        }
        let address = link.split(['#', '?']).next().unwrap_or_default();
        // Decoded before anything is checked, so that an escape cannot hide a way out.
        percent_encoding::percent_decode_str(address)
            .decode_utf8()
            .ok()
            .and_then(|path| project_path(from, &path))
            .map_or(Self::Unsupported, Self::File)
    }
}

/// The path that `link` names in the project; none for other addresses and for places
/// outside of it.
fn project_path(from: &Path, link: &str) -> Option<PathBuf> {
    if link.is_empty() || link.contains([':', '\\', '\0']) {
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
    /// Opens a file for the person to read. A Markdown file that had no tab is shown the way
    /// the settings say.
    pub(crate) fn open_to_read(&mut self, path: &Path) {
        let open: Vec<PathBuf> = self.tabs.iter().map(|tab| tab.relative.clone()).collect();
        self.open_tab(path);
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        let rendered = self.preferences.markdown_view == View::Rendered
            && offered(&tab.relative)
            && !tab.text.trim().is_empty()
            && !open.contains(&tab.relative);
        if !rendered {
            return;
        }
        let path = tab.relative.clone();
        self.sync_panes();
        if let Some(pane) = self.panes.get_mut(self.panes.focused()) {
            pane.set_preview(&path, true);
        }
        self.preview_changed();
    }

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
        let jumps = self
            .active
            .is_some_and(|index| self.tabs[index].pending_destination().is_some());
        if jumps {
            self.show_previewed_text();
        }
    }

    /// Whether there is a text to find in. The text of a file whose preview has the focus is
    /// shown for it.
    pub(crate) fn text_to_find_in(&mut self) -> bool {
        if self.tool_focused().is_none() && self.show_previewed_text() {
            self.preview_changed();
        }
        self.editor_shown()
    }

    /// Goes from the preview in the pane with the focus to the text of its file. Whether there
    /// was a preview to leave.
    fn show_previewed_text(&mut self) -> bool {
        let Some(path) = self
            .active
            .filter(|_| self.panes.previewing())
            .map(|index| self.tabs[index].relative.clone())
        else {
            return false;
        };
        if let Some(source) = self.panes.source(&path) {
            self.panes.focus(source);
        } else if let Some(pane) = self.panes.get_mut(self.panes.focused()) {
            pane.set_preview(&path, false);
        }
        true
    }

    /// The file of a tab, rendered as it is now, with changes that are not saved.
    pub(crate) fn preview_ui(&mut self, ui: &mut Ui, (index, pane): (usize, PaneId)) {
        let Document {
            preview,
            text,
            relative,
            ..
        } = &mut self.tabs[index];
        let prepared = preview.get_or_insert_default();
        prepared.update(text);
        let colors = Colors {
            syntax: &self.syntax,
            theme: &self.themes.themes["base16-ocean.dark"],
        };
        let files = Files {
            root: self.workspace.as_ref().map(super::Workspace::root),
            from: relative,
        };
        let cache = &mut self.markdown;
        let links = documentation::with_web_links(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("markdown-preview", &*relative))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(24, 16))
                        .show(ui, |ui| {
                            ui.set_max_width(ui.available_width().min(WIDTH));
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
                            if prepared.is_empty() {
                                ui.colored_label(pal().muted, t!("editor.preview.empty"));
                            }
                            prepared.draw(ui, cache, pane, (&colors, files));
                        });
                });
        });
        let from = relative.clone();
        if let Some(link) = links.first() {
            self.follow_link(&from, link);
        }
    }

    /// Opens the project file that a link in `from` leads to, or says why it does not.
    fn follow_link(&mut self, from: &Path, link: &str) {
        match Target::of(from, link) {
            Target::File(path) => self.open_to_read(&path),
            Target::Heading => self.status = t!("editor.preview.heading_link").into_owned(),
            Target::Unsupported => {
                self.status = t!("editor.preview.unsupported_link", link = link).into_owned();
            }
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
            ("next.md", "docs/guide/next.md"),
            ("./next.md#part", "docs/guide/next.md"),
            ("../../README.md", "README.md"),
            ("/src/main.rs", "src/main.rs"),
            ("my%20plan.md", "docs/guide/my plan.md"),
            ("%C5%BC%C3%B3%C5%82w.md#a", "docs/guide/żółw.md"),
            ("a%23b.md", "docs/guide/a#b.md"),
            ("..%2Fnotes.md", "docs/notes.md"),
        ] {
            assert_eq!(Target::of(from, link), Target::File(file.into()), "{link}");
        }
    }

    #[test]
    fn other_links_are_told_apart() {
        let from = Path::new("docs/guide/start.md");
        for link in ["#part", "#", "#a%20b"] {
            assert_eq!(Target::of(from, link), Target::Heading, "{link}");
        }
        for link in [
            "",
            "?query",
            "../../../secret",
            "%2e%2e/%2e%2e/%2e%2e/secret",
            "..%2f..%2f..%2fsecret",
            "file:///etc/passwd",
            "file%3A///etc/passwd",
            "mailto:a@example.com",
            "..\\..\\secret",
            "..%5C..%5Csecret",
            "C:/secret",
            "C%3A/secret",
            "a%00.md",
            "%FF.md",
        ] {
            assert_eq!(Target::of(from, link), Target::Unsupported, "{link}");
        }
    }
}
