//! The editor's location results and the handoff from references to the Usages dock.

use crate::button::ActionButton;
use crate::empty_state::EmptyState;
use crate::theme::row;
use crate::tool_window::{self, ToolWindow};
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Dock, Document, FileText, Location, MAX_FILE, byte_at, language, search};
use egui::{Context, Pos2, Ui};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::HashMap,
    path::{Path, PathBuf},
};

pub(crate) struct Peek {
    kind: Kind,
    hits: Vec<Hit>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Usages,
    Implementations,
}

/// A place in the code, with its line once that was shown.
pub(crate) struct Hit {
    pub(crate) location: Location,
    path: PathBuf,
    snippet: Option<[String; 3]>,
}

enum Action {
    Open(usize),
    Pin,
}

impl App {
    pub(crate) fn dismiss_references(&mut self) {
        self.references = None;
        self.requests.retain(|request| {
            !matches!(
                request.operation,
                crate::Operation::References | crate::Operation::Implementation
            )
        });
    }

    pub(crate) fn receive_locations(&mut self, kind: Kind, result: &Value) {
        if self.workspace.is_some() {
            let hits = self.hits(language::locations(result));
            self.references = Some(Peek { kind, hits });
        }
    }

    /// Lists places in the panel of usages, without the window in the editor.
    pub(crate) fn list_locations(&mut self, locations: Vec<Location>) {
        self.usages = self.hits(locations.into_iter());
        self.panels.show(Dock::Usages);
    }

    fn hits(&self, locations: impl Iterator<Item = Location>) -> Vec<Hit> {
        let Some(workspace) = &self.workspace else {
            return Vec::new();
        };
        let root = workspace.root();
        let file_uri_root = language::uri(root)
            .ok()
            .and_then(|uri| uri.to_file_path().ok());
        let display_root = file_uri_root.as_deref().unwrap_or(root);
        locations
            .filter_map(|location| {
                let path = location.uri.to_file_path().ok()?;
                let path = match path.strip_prefix(display_root) {
                    Ok(relative) => relative.to_path_buf(),
                    Err(_) => path,
                };
                Some(Hit {
                    location,
                    path,
                    snippet: None,
                })
            })
            .collect()
    }

    pub(crate) fn pin_references(&mut self) {
        if let Some(peek) = self.references.take_if(|peek| peek.kind == Kind::Usages) {
            self.usages = peek.hits;
            self.panels.show(Dock::Usages);
            self.focus_editor = true;
        }
    }

    /// The panel of usages. Returns the place that was pressed.
    pub(super) fn usages_view(&mut self, ui: &mut Ui) -> Option<Location> {
        if self.usages.is_empty() {
            EmptyState::new(MenuIcon::Search, t!("dock.usages.none"))
                .about(t!("dock.usages.empty"))
                .show(ui);
            return None;
        }
        let area = egui::ScrollArea::vertical()
            .id_salt("usages")
            .auto_shrink([false, false]);
        let pressed = rows(ui, area, &mut self.usages, &self.tabs)?;
        Some(self.usages[pressed].location.clone())
    }

    fn open_reference(&mut self, index: usize) {
        if let Some(hit) = self
            .references
            .take()
            .and_then(|peek| peek.hits.into_iter().nth(index))
        {
            self.navigate(&hit.location);
        }
    }

    pub(super) fn references_popup(&mut self, ctx: &Context, anchor: Pos2) {
        let Some(peek) = &mut self.references else {
            return;
        };
        let mut visible = true;
        let screen = ctx.content_rect();
        let width = (screen.width() - 24.0).clamp(100.0, 480.0);
        let tabs = &self.tabs;
        let title = match peek.kind {
            Kind::Usages => t!("editor.references.title"),
            Kind::Implementations => t!("editor.implementations.title"),
        };
        let window = ToolWindow::new("references-peek", title, width).caret(anchor);
        let action = window
            .show(ctx, &mut visible, |ui| {
                peek.show(ui, (screen.height() * 0.4).min(275.0), tabs)
            })
            .flatten();
        if action.is_some() || !visible {
            ctx.request_repaint();
        }
        match action {
            Some(Action::Open(index)) => self.open_reference(index),
            Some(Action::Pin) => self.pin_references(),
            None if !visible => self.dismiss_references(),
            None => {}
        }
    }
}

impl Peek {
    pub(crate) fn is_empty(&self) -> bool {
        self.hits.is_empty()
    }

    fn show(&mut self, ui: &mut Ui, height: f32, tabs: &[Document]) -> Option<Action> {
        if self.is_empty() {
            let title = match self.kind {
                Kind::Usages => t!("editor.references.empty"),
                Kind::Implementations => t!("editor.implementations.empty"),
            };
            EmptyState::new(MenuIcon::Search, title).inline().show(ui);
            return None;
        }
        if self.kind == Kind::Usages {
            if ui
                .add(ActionButton::secondary(t!("editor.references.pin")).toolbar())
                .clicked()
            {
                return Some(Action::Pin);
            }
            tool_window::rule(ui);
        }
        let area = egui::ScrollArea::vertical()
            .max_height(height)
            .auto_shrink([false, true]);
        rows(ui, area, &mut self.hits, tabs).map(Action::Open)
    }
}

/// The places with their lines of code. Returns the one that was pressed.
fn rows(ui: &mut Ui, area: egui::ScrollArea, hits: &mut [Hit], tabs: &[Document]) -> Option<usize> {
    ui.spacing_mut().item_spacing.y = 2.0;
    let mut pressed = None;
    let mut sources = HashMap::new();
    area.show_rows(ui, row::TALL, hits.len(), |ui, rows| {
        for index in rows {
            if hits[index].row(ui, tabs, &mut sources).clicked() {
                pressed = Some(index);
            }
        }
    });
    pressed
}

impl Hit {
    fn row<'a>(
        &mut self,
        ui: &mut Ui,
        tabs: &'a [Document],
        sources: &mut HashMap<PathBuf, Option<Source<'a>>>,
    ) -> egui::Response {
        let range = self.location.range;
        let preview = self.snippet.get_or_insert_with(|| {
            let source = sources
                .entry(self.path.clone())
                .or_insert_with(|| source(tabs, &self.path, &self.location));
            source
                .as_ref()
                .and_then(|source| source.line(range.start.line))
                .map_or_else(
                    || {
                        [
                            t!("editor.references.preview_unavailable").into_owned(),
                            String::new(),
                            String::new(),
                        ]
                    },
                    |line| snippet(line, range),
                )
        });
        search::code_result_row(
            ui,
            &self.path,
            range.start,
            preview.each_ref().map(String::as_str),
            false,
        )
    }
}

fn source<'a>(tabs: &'a [Document], displayed: &Path, location: &Location) -> Option<Source<'a>> {
    if let Some(tab) = tabs.iter().filter(|tab| tab.editable()).find(|tab| {
        tab.relative == displayed
            || (tab.external()
                && language::uri(&tab.relative)
                    .as_ref()
                    .is_ok_and(|uri| *uri == location.uri))
    }) {
        return Some(Source::new(Cow::Borrowed(&tab.text)));
    }
    let path = location.uri.to_file_path().ok()?;
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE {
        return None;
    }
    let file = FileText::read(&path).ok()?;
    Some(Source::new(Cow::Owned(file.text)))
}

struct Source<'a> {
    text: Cow<'a, str>,
    starts: Vec<usize>,
}

impl<'a> Source<'a> {
    fn new(text: Cow<'a, str>) -> Self {
        let starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(index, _)| index + 1))
            .collect();
        Self { text, starts }
    }

    fn line(&self, index: usize) -> Option<&str> {
        let start = *self.starts.get(index)?;
        let end = self
            .starts
            .get(index + 1)
            .map_or(self.text.len(), |next| next - 1);
        Some(self.text[start..end].trim_end_matches('\r'))
    }
}

fn snippet(line: &str, range: language::Range) -> [String; 3] {
    let char_at = |character| language::offset(line, language::Position { line: 0, character });
    let start = char_at(range.start.character);
    let end = if range.end.line == range.start.line {
        char_at(range.end.character).clamp(start, start + 80)
    } else {
        line.chars().count().min(start + 80)
    };
    let start_byte = byte_at(line, start);
    let end_byte = byte_at(line, end);
    let before = &line[byte_at(line, start.saturating_sub(30))..start_byte];
    let found = &line[start_byte..end_byte];
    let after = &line[end_byte..byte_at(line, end + 80)];
    [before.trim_start().into(), found.into(), after.into()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunUiQuiet as _;
    use crate::{Operation, Request};
    use serde_json::json;
    use std::{fs, io};

    #[test]
    fn reference_reply_peeks_source_then_navigates_or_pins() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        let origin = Path::new("origin.rs");
        let target = Path::new("target.rs");
        fs::write(project.path().join(origin), "fn symbol() {}\n")?;
        fs::write(
            project.path().join(target),
            "// disk\r\n  disk_symbol();\r\n",
        )?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(project.path(), &ctx);
        app.open_tab(target);
        app.tabs[0].text = "// unsaved\n  /*🦀*/ symbol();\n".into();
        app.open_tab(origin);
        let root = app.workspace.as_ref().expect("project open").root();
        let uri = language::uri(&root.join(target))?;
        let reply = json!({"result":[{"uri":uri,"range":{
            "start":{"line":1,"character":9},"end":{"line":1,"character":15}
        }}]});
        let request = Request {
            id: 1,
            server: "rust-analyzer".into(),
            operation: Operation::References,
            path: origin.into(),
            place: crate::ui::editor::Place::default(),
            changes: 0,
            cursor: 0,
            sent: crate::Instant::now(),
        };
        app.panels.show(Dock::Problems);
        app.response(&request, &reply);
        let _ = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
            let ctx = &ui.ctx().clone();
            app.references_popup(ctx, Pos2::new(120.0, 100.0));
        });
        let peek = app.references.as_ref().expect("references popup");
        assert_eq!(peek.hits[0].path, target);
        assert_eq!(
            peek.hits[0].snippet.as_ref().expect("visible code snippet"),
            &["/*🦀*/ ", "symbol", "();"]
        );
        assert!(app.panels.shows(Dock::Problems));
        assert!(app.usages.is_empty());

        app.open_reference(0);
        assert!(app.references.is_none());
        assert_eq!(app.active, Some(0));
        assert_eq!(
            app.tabs[0].pending_destination().map(|jump| jump.start),
            Some("// unsaved\n  /*🦀*/ ".chars().count())
        );

        app.open_tab(origin);
        app.response(&request, &reply);
        app.pin_references();
        assert!(app.panels.shows(Dock::Usages));
        assert_eq!(app.usages[0].location.uri, uri);
        // The panel shows the line of code as the window did, also one that was not in view there.
        app.usages[0].snippet = None;
        let _ = ctx.run_ui_quiet(egui::RawInput::default(), |ui| {
            assert!(app.usages_view(ui).is_none());
        });
        assert_eq!(
            app.usages[0].snippet.as_ref().expect("a line of code"),
            &["/*🦀*/ ", "symbol", "();"]
        );
        assert!(app.references.is_none());

        app.response(&request, &json!({"result":null}));
        assert!(
            app.references
                .as_ref()
                .expect("empty popup")
                .hits
                .is_empty()
        );
        assert_eq!(app.usages.len(), 1);
        Ok(())
    }

    #[test]
    fn implementation_results_open_the_selected_location() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        let origin = Path::new("interface.go");
        let target = Path::new("implementation.go");
        fs::write(project.path().join(origin), "type Reader interface{}\n")?;
        fs::write(project.path().join(target), "\ntype File struct{}\n")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(project.path(), &ctx);
        app.open_tab(origin);
        let root = app.workspace.as_ref().expect("project open").root();
        let origin_uri = language::uri(&root.join(origin))?;
        let target_uri = language::uri(&root.join(target))?;
        let request = Request {
            id: 1,
            server: "gopls".into(),
            operation: Operation::Implementation,
            path: origin.into(),
            place: crate::ui::editor::Place::default(),
            changes: 0,
            cursor: 0,
            sent: crate::Instant::now(),
        };

        app.response(&request, &json!({"result": null}));
        let peek = app
            .references
            .as_ref()
            .expect("empty implementations popup");
        assert_eq!(peek.kind, Kind::Implementations);
        assert!(peek.is_empty());

        let declaration = json!({"line": 1, "character": 0});
        let name = json!({"line": 1, "character": 5});
        app.response(&request, &json!({"result": [
            {"uri": origin_uri, "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 4}}},
            {"targetUri": target_uri, "targetRange": {"start": declaration, "end": {"line": 1, "character": 18}},
             "targetSelectionRange": {"start": name, "end": {"line": 1, "character": 9}}}
        ]}));
        let peek = app.references.as_ref().expect("implementations popup");
        assert_eq!(peek.hits.len(), 2);
        assert_eq!(peek.hits[1].path, target);
        app.open_reference(1);
        assert!(app.references.is_none());
        let opened = &app.tabs[app.active.expect("opened implementation")];
        assert_eq!(opened.relative, target);
        assert_eq!(opened.pending_destination().map(|jump| jump.start), Some(6));
        assert!(app.usages.is_empty());
        Ok(())
    }
}
