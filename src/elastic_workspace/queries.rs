//! The page of searches: a list of queries, the editor of one and below it its result.

mod completion;
mod result;
mod side;

use super::document::SourceJson;
use super::{App, Call, Page, copyable_text, field, index_target, rest, valid_search_target};
use crate::button::{ActionButton, IconButton};
use crate::chrome::bottom_border;
use crate::drop_down::DropDown;
use crate::empty_state::EmptyState;
use crate::menu::{self, Item};
use crate::message::Message;
use crate::section::SectionHeader;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use crate::{
    elasticsearch, pal,
    ui::editor::{Highlight, Source, syntax_for},
};
use egui::{
    Align, Context, FontId, Frame, Key, KeyboardShortcut, Layout, Margin, Modifiers, Rect,
    RichText, Sense, Stroke, Ui, UiBuilder, vec2,
};
pub(super) use result::ResultView;
use result::{Pressed, ResultControls};
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// How high the toolbar is.
const BAR: f32 = 40.0;
/// How wide the list of queries is.
const SIDE: f32 = 208.0;
/// In less width the list of queries is below a button.
const BESIDE: f32 = 640.0;
/// Above the first line of the editor.
const ABOVE: f32 = 8.0;
/// How many queries can be open.
const MOST: usize = 12;
const RUN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Enter);

const MATCH_ALL: &str = r#"{
  "query": { "match_all": {} }
}"#;
const TEMPLATES: [(&str, &str); 4] = [
    ("es.queries.match_all", MATCH_ALL),
    (
        "es.queries.match",
        r#"{"query":{"match":{"title":"Elasticsearch"}}}"#,
    ),
    (
        "es.queries.filter",
        r#"{"query":{"bool":{"filter":[{"term":{"status":"published"}}]}}}"#,
    ),
    (
        "es.queries.aggregation",
        r#"{"size":0,"aggs":{"by_status":{"terms":{"field":"status.keyword"}}}}"#,
    ),
];

struct Draft {
    target: String,
    body: String,
    method: reqwest::Method,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            target: "*".into(),
            body: MATCH_ALL.into(),
            method: reqwest::Method::POST,
        }
    }
}

impl Draft {
    fn request(&self, run: Run) -> Result<Call, String> {
        let target = self.target.trim();
        if !valid_search_target(target) {
            return Err(t!("es.error.search_target").into_owned());
        }
        let mut body: Map<String, Value> = if self.body.trim().is_empty() {
            Map::new()
        } else {
            serde_json::from_str(&self.body)
                .map_err(|error| t!("es.error.query_dsl", error = error).into_owned())?
        };
        let mode = match run {
            Run::Search | Run::More => "query",
            Run::Profile => {
                body.insert("profile".into(), Value::Bool(true));
                "profile"
            }
        };
        Ok((
            self.method.clone(),
            format!("/{target}/_search"),
            pretty(&Value::Object(body)),
            mode,
        ))
    }

    /// As it is in the editor, to tell whether it changed.
    fn text(&self) -> String {
        format!("{} {}\n{}", self.method, self.target, self.body)
    }

    fn from_request(request: &str) -> Option<Self> {
        let (method, path, body) = elasticsearch::parse_query(request).ok()?;
        if !matches!(method, reqwest::Method::GET | reqwest::Method::POST) {
            return None;
        }
        let target = if path == "/_search" {
            "*"
        } else {
            path.strip_prefix('/')?.strip_suffix("/_search")?
        };
        if !valid_search_target(target) {
            return None;
        }
        Some(Self {
            target: target.into(),
            body,
            method,
        })
    }
}

#[derive(Clone, Copy)]
enum Run {
    Search,
    Profile,
    /// The shown search again, with more of its hits.
    More,
}

/// What a click on the page asks of the rest of the workspace.
enum Act {
    Run(Run),
    /// Opens a hit on the page of documents, where it can be changed.
    Document {
        index: String,
        id: String,
    },
}

/// A search that ran.
struct Past {
    request: String,
    /// In milliseconds; none while it runs and when it failed.
    took: Option<u64>,
}

/// The file of a query.
struct Kept {
    path: PathBuf,
    /// What is in the file.
    disk: String,
    /// What the editor had when it was read or written.
    text: String,
}

struct Editor {
    draft: Draft,
    file: Option<Kept>,
    result: Option<ResultView>,
    error: Option<Failure>,
    title: String,
    highlight: Highlight,
    id: usize,
    /// The field with its text, once it was drawn.
    field: Option<egui::Id>,
}

struct Failure {
    message: String,
    /// The whole answer of the server, if there was one.
    answer: String,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            draft: Draft::default(),
            file: None,
            result: None,
            error: None,
            title: t!("es.queries.new").into_owned(),
            highlight: Highlight::default(),
            id: 0,
            field: None,
        }
    }
}

impl Editor {
    fn unsaved(&self) -> bool {
        let file = self.file.as_ref();
        file.is_some_and(|file| file.text != self.draft.text())
    }
}

/// Retain the exact response independently of subsequent runs and closed queries.
struct Answer {
    title: String,
    raw: Rc<str>,
    shown: SourceJson,
    active: bool,
}

pub(super) struct Workbench {
    mapping: completion::Mapping,
    answer: Option<Answer>,
    editors: Vec<Editor>,
    active: usize,
    name: String,
    search: String,
    results: ResultControls,
    history: VecDeque<Past>,
    notice: String,
    next_id: usize,
    saved_paths: Option<Vec<PathBuf>>,
    /// The keys that run the query were pressed.
    run_wanted: bool,
}

impl Default for Workbench {
    fn default() -> Self {
        Self {
            mapping: completion::Mapping::default(),
            answer: None,
            editors: vec![Editor::default()],
            active: 0,
            name: String::new(),
            search: String::new(),
            results: ResultControls::default(),
            history: VecDeque::new(),
            notice: String::new(),
            next_id: 1,
            saved_paths: None,
            run_wanted: false,
        }
    }
}

impl Workbench {
    pub(super) fn remember_mapping(&mut self, index: &str, mapping: &Value) {
        self.mapping = completion::Mapping::new(index, mapping);
    }

    /// The search failed. `answer` is what the server said, if it did.
    pub(super) fn fail(&mut self, message: String, answer: String) {
        let editor = &mut self.editors[self.active];
        editor.result = None;
        editor.error = Some(Failure { message, answer });
    }

    pub(super) fn complete(&mut self, result: ResultView) {
        if let Some(past) = self.history.front_mut() {
            past.took.get_or_insert(result.took());
        }
        let editor = &mut self.editors[self.active];
        // More hits of the same search leave the chosen one where it is.
        self.results.arrived(editor.result.as_ref(), &result);
        editor.error = None;
        editor.result = Some(result);
    }

    pub(super) fn reload_saved(&mut self) {
        self.saved_paths = None;
    }

    /// Runs the query on the next frame when the caret is in it.
    pub(super) fn run_by_keys(&mut self, ctx: &Context) {
        let field = self.editors[self.active].field;
        self.run_wanted = field.is_some_and(|id| ctx.memory(|memory| memory.has_focus(id)));
    }

    fn record(&mut self, request: String) {
        self.history.retain(|past| past.request != request);
        self.history.push_front(Past {
            request,
            took: None,
        });
        self.history.truncate(20);
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        root: &Path,
        (indices, status): (&[&str], &str),
        source: &Source<'_>,
    ) -> Option<Act> {
        ui.spacing_mut().item_spacing.y = 0.0;
        let area = ui.available_rect_before_wrap();
        let wide = area.width() >= BESIDE;
        let (side, main) = area.split_left_right_at_x(area.left() + if wide { SIDE } else { 0.0 });
        if wide {
            ui.painter().rect_filled(side, 0.0, pal().panel);
            ui.painter().vline(
                side.right(),
                side.y_range(),
                Stroke::new(1.0_f32, pal().line),
            );
            let place = UiBuilder::new().id_salt("es-side").max_rect(side);
            ui.scope_builder(place, |ui| self.side(ui, root));
        }
        let place = UiBuilder::new().id_salt("es-main").max_rect(main);
        let act = ui.scope_builder(place, |ui| {
            if let Some(answer) = &mut self.answer
                && answer.active
            {
                answer.show(ui, source);
                return None;
            }
            let bar = self.toolbar(ui, root, indices, wide);
            let result = egui::Panel::bottom("es-result")
                .frame(Frame::new().fill(pal().base))
                .resizable(true)
                .show_separator_line(false)
                .default_size(ui.available_height() * 0.55)
                .size_range(90.0..=(ui.available_height() - 90.0).max(91.0))
                .show(ui, |ui| {
                    // Its height is what the person chose, whatever is in it.
                    ui.set_min_height(ui.available_height());
                    self.result(ui, status, source)
                });
            let edge = result.response.rect;
            ui.painter()
                .hline(edge.x_range(), edge.top(), Stroke::new(1.0_f32, pal().line));
            let typed = self.body(ui, source);
            bar.or(typed).map(Act::Run).or(result.inner)
        });
        ui.allocate_rect(area, Sense::hover());
        act.inner
    }

    /// What is sent, and what can be done with it.
    fn toolbar(&mut self, ui: &mut Ui, root: &Path, indices: &[&str], wide: bool) -> Option<Run> {
        let size = vec2(ui.available_width(), BAR);
        let (bar, _) = ui.allocate_exact_size(size, Sense::hover());
        bottom_border(ui, bar, pal().line);
        let roomy = bar.width() >= 620.0;
        let mut run = None;
        let place = UiBuilder::new()
            .max_rect(bar.shrink2(vec2(10.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(place, |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if !wide {
                ActionButton::secondary(t!("es.library"))
                    .toolbar()
                    .form(ui, |ui| {
                        ui.set_width(SIDE);
                        ui.set_height(320.0);
                        if self.side(ui, root) {
                            ui.close();
                        }
                    });
            }
            let draft = &mut self.editors[self.active].draft;
            let methods = [reqwest::Method::POST, reqwest::Method::GET];
            let methods = methods.map(|method| (method.clone(), method.to_string()));
            DropDown::new(t!("es.queries.method"), methods)
                .toolbar()
                .show(ui, &mut draft.method);
            let width = if roomy { 150.0 } else { 96.0 };
            index_target(ui, &mut draft.target, indices.iter().copied(), width);
            if roomy {
                let path = RichText::new("/_search").monospace().size(text::SMALL);
                ui.label(path.color(pal().muted));
            }
            let button = ActionButton::primary(t!("es_rest.run"))
                .toolbar()
                .icon(MenuIcon::Play);
            let keys = ui.ctx().format_shortcut(&RUN);
            if ui.add(button).on_hover_text(keys).clicked() {
                run = Some(Run::Search);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let dots = ui.add(IconButton::new(MenuIcon::Dots, t!("es.queries.more")));
                menu::below(&dots).show(|ui| {
                    if !roomy && menu::item(ui, t!("es.queries.profile")).clicked() {
                        run = Some(Run::Profile);
                    }
                    self.file_menu(ui, root);
                });
                self.save_button(ui, root);
                if roomy {
                    let profile = ActionButton::quiet(t!("es.queries.profile")).toolbar();
                    if ui.add(profile).clicked() {
                        run = Some(Run::Profile);
                    }
                }
            });
        });
        if !self.notice.is_empty() {
            Frame::new()
                .inner_margin(Margin::symmetric(12, 4))
                .show(ui, |ui| {
                    ui.label(RichText::new(&self.notice).color(pal().muted));
                });
        }
        run
    }

    fn file_menu(&mut self, ui: &mut Ui, root: &Path) {
        let open = Item::new(t!("query_file.open")).icon(MenuIcon::OpenFile);
        if open.chosen(ui)
            && let Some(file) = crate::query_files::pick(ui.ctx(), root, "es", false)
            && let Some(editor) = self.read_editor(&file)
        {
            self.notice.clear();
            self.open(editor);
        }
        if Item::new(t!("query_file.save_as")).chosen(ui) {
            let saved = self
                .request_text()
                .and_then(|text| Ok((rest::save_as(ui, root, &text)?, text)));
            match saved {
                Ok((Some(file), text)) => self.saved_to(file, text),
                Ok((None, _)) => {}
                Err(error) => self.notice = error,
            }
        }
    }

    /// Saves the query to its file, or asks for a name when it has none.
    fn save_button(&mut self, ui: &mut Ui, root: &Path) {
        let button = ActionButton::quiet(t!("common.save")).toolbar();
        if let Some(file) = &self.editors[self.active].file {
            let path = file.path.display().to_string();
            if ui.add(button).on_hover_text(path).clicked() {
                self.save();
            }
            return;
        }
        button.form(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.label(t!("es_rest.query_name"));
            let name = ui.add(field(&mut self.name, "", 180.0));
            let entered = name.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            let save = ActionButton::primary(t!("es_rest.save_es")).toolbar();
            if ui.add(save).clicked() || entered {
                let saved = self
                    .request_text()
                    .and_then(|text| Ok((rest::save_query(root, self.name.trim(), &text)?, text)));
                match saved {
                    Ok((file, text)) => {
                        self.name.clear();
                        self.saved_to(file, text);
                    }
                    Err(error) => self.notice = error,
                }
                ui.close();
            }
        });
    }

    /// The active query as it is kept in a file.
    fn request_text(&self) -> Result<String, String> {
        let (method, path, body, _) = self.editors[self.active].draft.request(Run::Search)?;
        Ok(format!("{method} {path}\n{body}"))
    }

    fn saved_to(&mut self, path: PathBuf, disk: String) {
        let editor = &mut self.editors[self.active];
        editor.title = stem(&path);
        let text = editor.draft.text();
        editor.file = Some(Kept { path, disk, text });
        self.reload_saved();
        self.notice = t!("es_rest.saved").into_owned();
    }

    /// Writes the query to the file it is from, unless something else changed the file.
    fn save(&mut self) {
        let request = self.request_text();
        let Some(file) = &self.editors[self.active].file else {
            return;
        };
        let path = file.path.clone();
        let saved = request.and_then(|request| {
            let now = rest::read_query(&path).map_err(|error| error.to_string())?;
            if now != file.disk {
                return Err(t!("es.queries.changed_on_disk").into_owned());
            }
            rest::validate(&request)?;
            crate::workspace::write_atomic(&path, request.as_bytes())
                .map_err(|error| error.to_string())?;
            Ok(request)
        });
        match saved {
            Ok(disk) => self.saved_to(path, disk),
            Err(error) => self.notice = error,
        }
    }

    /// The editor of the query, in all the room that is left.
    fn body(&mut self, ui: &mut Ui, source: &Source<'_>) -> Option<Run> {
        let editor = &mut self.editors[self.active];
        let run = std::mem::take(&mut self.run_wanted);
        let area = ui.available_rect_before_wrap();
        let edit = editor.text_edit(ui, source);
        editor.field = Some(edit.response.id);
        completion::show(
            ui,
            edit,
            &mut editor.draft.body,
            self.mapping.fields(&editor.draft.target),
            area,
        );
        run.then_some(Run::Search)
    }

    fn result(&mut self, ui: &mut Ui, status: &str, source: &Source<'_>) -> Option<Act> {
        let editor = &mut self.editors[self.active];
        if let Some(error) = &editor.error {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    Frame::new().inner_margin(Margin::same(12)).show(ui, |ui| {
                        Message::error(&error.message).show(ui);
                        if !error.answer.is_empty() {
                            ui.add_space(8.0);
                            let details = SectionHeader::new(t!("es.error_details"));
                            details.fold(ui, "es-query-error", false, |ui| {
                                copyable_text(ui, "es-query-error-text", &error.answer);
                            });
                        }
                    });
                });
            return None;
        }
        let Some(result) = &editor.result else {
            let empty = if ui.is_enabled() {
                EmptyState::new(MenuIcon::Search, t!("es.queries.not_run"))
            } else {
                EmptyState::loading(t!("es_rest.running"))
            };
            empty.about(status).show(ui);
            return None;
        };
        match result.show(ui, &mut self.results, source)? {
            Pressed::More => Some(Act::Run(Run::More)),
            Pressed::Document { index, id } => Some(Act::Document { index, id }),
            Pressed::Answer => {
                self.answer = Some(Answer {
                    title: t!("es.queries.response", target = result.target).into_owned(),
                    raw: Rc::clone(&result.raw),
                    shown: result.shown_json(),
                    active: true,
                });
                None
            }
        }
    }

    fn select(&mut self, position: usize) {
        if let Some(answer) = &mut self.answer {
            answer.active = false;
        }
        if self.active != position {
            self.results.forget();
            self.notice.clear();
        }
        self.active = position;
    }

    fn close(&mut self, position: usize) {
        self.editors.remove(position);
        if position == self.active {
            self.results.forget();
            self.notice.clear();
        }
        if position < self.active {
            self.active -= 1;
        }
        self.active = self.active.min(self.editors.len() - 1);
    }

    /// Opens a query, or goes to the one that already has its file.
    fn open(&mut self, mut editor: Editor) {
        let path = |editor: &Editor| editor.file.as_ref().map(|file| file.path.clone());
        if let Some(wanted) = path(&editor)
            && let Some(here) = self
                .editors
                .iter()
                .position(|other| path(other).as_ref() == Some(&wanted))
        {
            self.select(here);
        } else if self.editors.len() < MOST {
            editor.id = self.next_id;
            self.next_id += 1;
            self.editors.push(editor);
            self.select(self.editors.len() - 1);
        } else {
            self.notice = t!("es.queries.close_tab").into_owned();
        }
    }

    fn read_editor(&mut self, path: &Path) -> Option<Editor> {
        match rest::read_query(path) {
            Ok(disk) => {
                if let Some(draft) = Draft::from_request(&disk) {
                    let text = draft.text();
                    return Some(Editor {
                        draft,
                        title: stem(path),
                        file: Some(Kept {
                            path: path.to_owned(),
                            disk,
                            text,
                        }),
                        ..Editor::default()
                    });
                }
                self.notice = t!("es.queries.search_only").into_owned();
                self.reload_saved();
            }
            Err(error) => {
                self.notice = t!("es_rest.read_error", error = error).into_owned();
                self.reload_saved();
            }
        }
        None
    }
}

fn stem(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default();
    stem.to_string_lossy().into_owned()
}

impl Answer {
    /// The whole answer, in place of the query and its result.
    fn show(&mut self, ui: &mut Ui, source: &Source<'_>) {
        let size = vec2(ui.available_width(), BAR);
        let (bar, _) = ui.allocate_exact_size(size, Sense::hover());
        bottom_border(ui, bar, pal().line);
        let place = UiBuilder::new()
            .max_rect(bar.shrink2(vec2(12.0, 0.0)))
            .layout(Layout::right_to_left(Align::Center));
        ui.scope_builder(place, |ui| {
            let copy = ActionButton::secondary(t!("common.copy")).toolbar();
            if ui.add(copy).clicked() {
                ui.ctx().copy_text(self.raw.to_string());
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let title = text::weighted(text::BODY, text::SEMIBOLD, pal().ink);
                let title = egui::text::LayoutJob::single_section(self.title.clone(), title);
                ui.add(egui::Label::new(title).truncate());
            });
        });
        self.shown.fill(ui, source, true);
    }
}

impl Editor {
    fn text_edit(&mut self, ui: &mut Ui, source: &Source<'_>) -> egui::text_edit::TextEditOutput {
        let size = ui.available_size();
        egui::ScrollArea::both()
            .id_salt(("es-query-editor", self.id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let line = ui.painter().add(egui::Shape::Noop);
                let across = ui.clip_rect().x_range();
                ui.add_space(ABOVE);
                let edit = ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    ui.add_space(0.0);
                    let lines = self.draft.body.bytes().filter(|byte| *byte == b'\n');
                    let numbers = (1..=lines.count() + 1)
                        .map(|line| format!("{line:>3}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let numbers = RichText::new(numbers)
                        .font(source.font.clone())
                        .color(pal().muted);
                    ui.add(egui::Label::new(numbers).extend().selectable(false));
                    let highlight = &mut self.highlight;
                    let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, _: f32| {
                        highlight.galley(ui, text.as_str(), source)
                    };
                    #[expect(
                        clippy::disallowed_methods,
                        reason = "an editor of code with colors and completion"
                    )]
                    let edit = egui::TextEdit::multiline(&mut self.draft.body)
                        .hint_text("Query DSL")
                        .id_salt(self.id)
                        .font(source.font.clone())
                        .frame(egui::Frame::NONE)
                        .margin(Margin::ZERO)
                        .desired_rows(1)
                        .desired_width(ui.available_width())
                        .min_size(vec2(0.0, size.y - ABOVE))
                        .layouter(&mut layouter);
                    edit.show(ui)
                });
                let edit = edit.inner;
                if edit.response.has_focus()
                    && let Some(range) = edit.cursor_range
                {
                    let caret = edit.galley.pos_from_cursor(range.primary);
                    let rows = caret.y_range();
                    let rows = rows.min + edit.galley_pos.y..=rows.max + edit.galley_pos.y;
                    let fill = pal().accent.gamma_multiply(0.07);
                    let row = Rect::from_x_y_ranges(across, rows);
                    let row = egui::epaint::RectShape::filled(row, 0.0, fill);
                    ui.painter().set(line, row);
                }
                edit
            })
            .inner
    }
}

pub(super) fn hits(body: &Value) -> &[Value] {
    body["hits"]["hits"].as_array().map_or(&[], Vec::as_slice)
}

pub(super) fn scalar(value: &Value) -> String {
    match value {
        Value::Null => "—".into(),
        Value::String(value) => value.clone(),
        value => value.to_string(),
    }
}

pub(super) fn millis(value: Option<u64>) -> String {
    value.map_or_else(|| "—".into(), |value| format!("{value} ms"))
}

pub(super) fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

impl App {
    pub(super) fn elastic_queries_ui(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let font = FontId::monospace(text::SMALL);
        let source = Source {
            syntax: syntax_for(&self.syntax, Path::new("query.json")),
            syntax_set: &self.syntax,
            theme: &self.themes.themes["base16-ocean.dark"],
            font: &font,
            row_height: ui.fonts_mut(|fonts| fonts.row_height(&font)),
            gaps: &[],
            wrap: f32::INFINITY,
        };
        let panel = &mut self.elastic_workspace;
        let indices: Vec<_> = panel.dashboard.index_names().collect();
        let act = ui
            .add_enabled_ui(panel.job.is_none(), |ui| {
                let about = (indices.as_slice(), panel.status.as_str());
                panel.queries.show(ui, workspace.root(), about, &source)
            })
            .inner;
        let run = match act {
            Some(Act::Run(run)) => run,
            Some(Act::Document { index, id }) => {
                self.open_elastic_document(ctx, index, &id);
                return;
            }
            None => return,
        };
        let editor = &panel.queries.editors[panel.queries.active];
        if matches!(run, Run::More) {
            if let Some(call) = editor.result.as_ref().and_then(ResultView::more) {
                self.run_elastic_query(ctx, call);
            }
            return;
        }
        {
            let draft = &panel.queries.editors[panel.queries.active].draft;
            match draft.request(run) {
                Ok(call) => {
                    panel.queries.notice.clear();
                    let request = format!("{} {}\n{}", call.0, call.1, call.2);
                    panel.queries.record(request);
                    if matches!(run, Run::Profile) {
                        self.select_elastic_page(Page::Analysis, ctx);
                        self.elastic_workspace.analysis.queue_profile(
                            call.1.trim_matches('/').trim_end_matches("/_search"),
                            &call.2,
                            call.0,
                        );
                    } else {
                        let queries = &mut self.elastic_workspace.queries;
                        queries.editors[queries.active].result = None;
                        self.run_elastic_query(ctx, call);
                    }
                }
                Err(error) => panel.queries.fail(error, String::new()),
            }
        }
    }

    pub(super) fn run_elastic_query(&mut self, ctx: &Context, call: Call) {
        let panel = &mut self.elastic_workspace;
        if call.3 == "query" {
            let editor = &mut panel.queries.editors[panel.queries.active];
            editor.error = None;
        }
        panel.query_curl = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.settings.elasticsearch.get(&panel.environment))
            .and_then(|config| elasticsearch::curl(config, &call.0, &call.1, &call.2).ok())
            .unwrap_or_default();
        panel.query_call = Some(call.clone());
        self.elastic_workspace_request(ctx, call.0, call.1, call.2, call.3);
        if self.elastic_workspace.job.is_none() {
            self.elastic_workspace.query_call = None;
        }
    }
}

pub(super) fn query_clause(sent: &Value) -> Value {
    sent.get("query")
        .cloned()
        .unwrap_or_else(|| json!({"match_all": {}}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_files_round_trip_outside_the_library() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("my search.es");
        let body = r#"{"query":{"match_all":{}}}"#;
        let query = format!("POST /products/_search\n{body}");
        crate::query_files::create(&file, "es", query.as_bytes())?;
        let mut bench = Workbench::default();
        let editor = bench.read_editor(&file).expect("search request");
        assert_eq!(editor.file.as_ref().map(|kept| &kept.path), Some(&file));
        assert_eq!(editor.title, "my search");
        assert_eq!(editor.draft.target, "products");
        assert_eq!(editor.draft.method, reqwest::Method::POST);
        assert_eq!(editor.draft.body, body);

        std::fs::write(&file, "GET /_cluster/health")?;
        assert!(bench.read_editor(&file).is_none());
        assert_eq!(bench.editors.len(), 1);
        Ok(())
    }
}
