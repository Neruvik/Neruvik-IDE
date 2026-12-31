//! The panel of the databases: a tree of sources, their tables and columns.

use super::tree::{Branch, Field, LISTED, Object};
use super::{Kind, Source, TableName, form};
use crate::button::{ActionButton, IconButton, paint_spinner};
use crate::chrome::text_cell;
use crate::drop_down::DropDown;
use crate::empty_state::{EmptyState, open_project};
use crate::list_row::ListRow;
use crate::menu::{self, Item};
use crate::message::Message;
use crate::section::chevron;
use crate::text_field::TextField;
use crate::theme::{control, row, text};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::{App, pal};
use egui::{
    Align, Color32, Context, FontId, Key, Layout, Modifiers, Rect, Response, RichText, Sense, Ui,
    UiBuilder, pos2, vec2,
};

/// The line at the bottom of the panel.
const FOOT: f32 = 44.0;
const EDGE: f32 = 9.0;
/// How far each level of the tree goes in.
const STEP: f32 = 16.0;

/// A row of the tree.
#[derive(Clone, Copy)]
enum Line<'a> {
    Source(&'a Source),
    Table(&'a Source, &'a Object),
    Field(&'a Field),
    /// Something about a source: what is read, or why it cannot be.
    Note(&'a str, bool),
    Elastic,
}

/// What a click in the tree asks for.
enum Action {
    Toggle(Source),
    Open(Source, TableName),
    Preview(Source, TableName),
    Use(String),
    Refresh(Source),
    NewFile(String),
    Workspace(Source),
    Edit(Source),
    Remove(String),
    Elastic,
    EditElastic,
}

/// What a row shows, from left to right.
struct Look<'a> {
    depth: usize,
    open: Option<bool>,
    icon: Option<(MenuIcon, Color32)>,
    name: &'a str,
    code: bool,
    about: &'a str,
    /// Kept free at the right.
    end: f32,
}

impl Look<'_> {
    fn left(&self, rect: Rect) -> f32 {
        rect.left() + 4.0 + STEP * self.depth as f32
    }

    /// Where a click opens or closes the row in place of choosing it.
    fn arrow(&self, rect: Rect) -> Rect {
        Rect::from_min_size(pos2(self.left(rect), rect.top()), vec2(18.0, rect.height()))
    }

    /// Paints it. True when something was cut.
    fn paint(&self, ui: &Ui, rect: Rect, ink: Color32) -> bool {
        let mut left = self.left(rect);
        if let Some(open) = self.open {
            let center = self.arrow(rect).center();
            ui.painter().add(chevron(center, open, pal().muted));
        }
        left += 18.0;
        if let Some((icon, color)) = self.icon {
            let center = pos2(left + control::ICON / 2.0, rect.center().y);
            let place = Rect::from_center_size(center, vec2(control::ICON, control::ICON) * 0.9);
            menu_icons::paint(ui, place, icon, color);
            left += control::ICON + 6.0;
        }
        let right = rect.right() - self.end;
        let font = if self.code {
            FontId::monospace(text::SMALL)
        } else {
            FontId::proportional(text::BODY)
        };
        let galley =
            ui.painter()
                .layout_no_wrap(self.name.to_owned(), font.clone(), Color32::PLACEHOLDER);
        let width = galley.size().x.min(right - left);
        let room = (left, (right - left).max(0.0));
        let cut = text_cell(ui, rect, room, (self.name, font, ink));
        let after = left + width + 8.0;
        if self.about.is_empty() || right - after < 24.0 {
            return cut || !self.about.is_empty();
        }
        let small = FontId::proportional(text::SMALL);
        let about = (self.about, small, pal().muted);
        text_cell(ui, rect, (after, right - after), about) || cut
    }
}

impl App {
    pub(crate) fn database_panel(&mut self, ui: &mut Ui, ctx: &Context) {
        if self.workspace.is_none() {
            if open_project(ui) {
                self.pick_project(ctx);
            }
            return;
        }
        let whole = ui.available_rect_before_wrap();
        let (list, foot) = whole.split_top_bottom_at_y(whole.bottom() - FOOT);
        let builder = UiBuilder::new().max_rect(list.shrink2(vec2(EDGE, 0.0)));
        let mut inner = ui.new_child(builder);
        inner.set_clip_rect(list.intersect(ui.clip_rect()));
        inner.add_space(8.0);
        let sources = self.database_sources();
        let some = !sources.is_empty() || self.elastic_available();
        if some {
            self.tree_bar(&mut inner, &sources);
            inner.add_space(6.0);
        }
        if !self.db.message.is_empty() {
            Message::warning(&self.db.message).show(&mut inner);
            inner.add_space(6.0);
        }
        if some {
            self.read_open_sources(&sources, ctx);
            if let Some(action) = self.source_tree(&mut inner, &sources) {
                self.source_action(action, ctx);
            }
        } else {
            let new = ActionButton::primary(t!("database.form.new")).icon(MenuIcon::Plus);
            let empty = EmptyState::new(MenuIcon::Database, t!("database.panel.no_sources"))
                .about(t!("database.panel.no_sources.about"));
            if empty.action(new).show(&mut inner) {
                self.new_source();
            }
        }
        self.environment_foot(ui, foot);
        ui.allocate_rect(whole, Sense::hover());
    }

    /// The search and the buttons above the tree.
    fn tree_bar(&mut self, ui: &mut Ui, sources: &[Source]) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let field = TextField::search(&mut self.db.search)
                .hint(t!("database.panel.search"))
                .width((ui.available_width() - 64.0).max(60.0));
            ui.add(field);
            let refresh = IconButton::new(MenuIcon::Refresh, t!("database.panel.refresh"));
            if ui.add(refresh).clicked() {
                self.db.message.clear();
                for source in sources {
                    let key = format!("{}/{}", self.environment, source.name);
                    self.db.branch(&key, source).refresh();
                    // The suggestions in the editor are read again too.
                    self.db.catalog.invalidate(&key);
                }
            }
            let new = IconButton::new(MenuIcon::Plus, t!("database.form.new"));
            if ui.add(new).clicked() {
                self.new_source();
            }
        });
    }

    fn read_open_sources(&mut self, sources: &[Source], ctx: &Context) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        for source in sources {
            let key = format!("{}/{}", self.environment, source.name);
            self.db.branch(&key, source);
            self.db.read_tree(&key, (&root, &self.environment), ctx);
        }
    }

    fn source_tree(&self, ui: &mut Ui, sources: &[Source]) -> Option<Action> {
        let query = self.db.search.trim().to_lowercase();
        let reading = t!("database.panel.reading");
        let cut = t!("database.message.tables_shown", count = LISTED);
        let empty = t!("database.panel.no_tables");
        let disabled: Vec<String> = sources
            .iter()
            .map(|source| {
                let driver = source.kind.title();
                t!("database.error.engine_disabled", driver = driver).into_owned()
            })
            .collect();
        let mut lines = Vec::new();
        for (source, disabled) in sources.iter().zip(&disabled) {
            lines.push(Line::Source(source));
            if !self.db.engine_enabled(source.kind) {
                lines.push(Line::Note(disabled, false));
                continue;
            }
            let Some(branch) = self.branch_of(source) else {
                continue;
            };
            if !branch.open && query.is_empty() {
                continue;
            }
            if let Some(error) = &branch.error {
                lines.push(Line::Note(error, true));
            }
            let Some(objects) = &branch.objects else {
                if branch.is_reading() {
                    lines.push(Line::Note(&reading, false));
                }
                continue;
            };
            for object in objects {
                let name = object.shown();
                if !query.is_empty() && !name.to_lowercase().contains(&query) {
                    continue;
                }
                lines.push(Line::Table(source, object));
                if branch.opened.contains(&object.name) {
                    let fields = branch.fields.get(&object.name);
                    lines.extend(fields.into_iter().flatten().map(Line::Field));
                }
            }
            if objects.is_empty() {
                lines.push(Line::Note(&empty, false));
            }
            if branch.cut {
                lines.push(Line::Note(&cut, false));
            }
        }
        if self.elastic_available() {
            lines.push(Line::Elastic);
        }
        let mut action = None;
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt("data-sources")
            .auto_shrink([false, false])
            .show_rows(ui, row::DENSE, lines.len(), |ui, range| {
                for line in &lines[range] {
                    action = self.tree_line(ui, *line).or(action.take());
                }
            });
        action
    }

    fn branch_of(&self, source: &Source) -> Option<&Branch> {
        let key = format!("{}/{}", self.environment, source.name);
        self.db.tree.get(&key)
    }

    fn tree_line(&self, ui: &mut Ui, line: Line<'_>) -> Option<Action> {
        match line {
            Line::Source(source) => self.source_line(ui, source),
            Line::Table(source, object) => self.table_line(ui, source, object),
            Line::Elastic => self.elastic_line(ui),
            Line::Field(field) => {
                let look = Look {
                    depth: 2,
                    open: None,
                    icon: Some(if field.key {
                        (MenuIcon::Key, pal().amber)
                    } else {
                        (MenuIcon::Columns, pal().muted)
                    }),
                    name: &field.name,
                    code: true,
                    about: &field.kind,
                    end: 4.0,
                };
                let name = if field.key {
                    t!("database.tree.key", name = field.name, kind = field.kind).into_owned()
                } else {
                    format!("{}, {}", field.name, field.kind)
                };
                plain_line(ui, &look, pal().ink, &name);
                None
            }
            Line::Note(note, failed) => {
                let look = Look {
                    depth: 1,
                    open: None,
                    icon: failed.then(|| (MenuIcon::CircleAlert, pal().error)),
                    name: note,
                    code: false,
                    about: "",
                    end: 4.0,
                };
                let ink = if failed { pal().error } else { pal().muted };
                plain_line(ui, &look, ink, note);
                None
            }
        }
    }

    fn source_line(&self, ui: &mut Ui, source: &Source) -> Option<Action> {
        let enabled = self.db.engine_enabled(source.kind);
        let branch = self.branch_of(source);
        let open = enabled && branch.is_some_and(|branch| branch.open);
        let version = self.db.versions.get(&source.name).filter(|_| enabled);
        let about = match version {
            Some(version) => format!("{} {version}", source.kind.title()),
            None => source.kind.title().to_owned(),
        };
        let chosen = self
            .selected_source_ref()
            .is_some_and(|selected| selected.name == source.name);
        let look = Look {
            depth: 0,
            open: enabled.then_some(open),
            icon: Some((MenuIcon::Database, pal().muted)),
            name: &source.name,
            code: false,
            about: &about,
            end: 44.0,
        };
        let list = ListRow::new().expanded(open).quiet(!enabled);
        let named = format!("{}, {}", source.name, source.kind.title());
        let (rect, response) = list.show(ui, &named);
        let cut = look.paint(ui, rect, list.ink());
        let state = match (version, chosen) {
            (Some(_), true) => t!("database.tree.connected_used", about = about),
            (Some(_), false) => t!("database.tree.connected", about = about),
            (None, true) => t!("database.tree.used", about = about),
            (None, false) => about.as_str().into(),
        };
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_description(&*state));
        let mut action = None;
        let more = more_button(ui, rect, &response, &source.name, chosen);
        let at = state_place(rect, more.is_some());
        if branch.is_some_and(Branch::is_reading) {
            paint_spinner(ui, at, pal().muted);
        } else if version.is_some() {
            ui.painter().circle_filled(at, 4.0, pal().green);
        }
        for place in more
            .iter()
            .map(menu::below)
            .chain([menu::context(&response)])
        {
            place.show(|ui| action = source_menu(ui, source, enabled, chosen).or(action.take()));
        }
        if enabled && (response.clicked() || toggles(ui, &response, open)) {
            action = Some(Action::Toggle(source.clone()));
        }
        let hint = if cut {
            format!("{}\n{state}", source.name)
        } else {
            state.into_owned()
        };
        response.on_hover_text(hint);
        action
    }

    fn table_line(&self, ui: &mut Ui, source: &Source, object: &Object) -> Option<Action> {
        let branch = self.branch_of(source)?;
        let name = object.shown();
        let open = branch.opened.contains(&object.name);
        let chosen = match &self.db.result {
            Some(Ok(output)) => {
                output.from.as_ref() == Some(&object.name)
                    && output.key == format!("{}/{}", self.environment, source.name)
            }
            _ => false,
        };
        let about = match (object.view, object.rows) {
            (true, _) => t!("database.tree.view").into_owned(),
            (false, Some(rows)) => format!("~{rows}"),
            (false, None) => String::new(),
        };
        let icon = if object.view {
            MenuIcon::Eye
        } else {
            MenuIcon::Table
        };
        let list = ListRow::new().expanded(open).selected(chosen);
        let tint = if chosen { list.ink() } else { pal().muted };
        let look = Look {
            depth: 1,
            open: Some(open),
            icon: Some((icon, tint)),
            name: &name,
            code: false,
            about: &about,
            end: 4.0,
        };
        let (rect, response) = list.show(ui, &name);
        look.paint(ui, rect, list.ink());
        let hint = match object.rows.filter(|_| !object.view) {
            Some(rows) => {
                let rows = crate::i18n::plural("database.rows", rows);
                t!("database.tree.about_rows", name = name, rows = rows).into_owned()
            }
            None => format!("{name}\n{}", t!("database.source.preview.tooltip")),
        };
        let target = || (source.clone(), object.name.clone());
        let mut action = None;
        menu::context(&response).show(|ui| {
            let (source, table) = target();
            if menu::item(ui, t!("database.tree.preview")).clicked() {
                action = Some(Action::Preview(source, table));
            } else if menu::item(ui, t!("database.tree.columns")).clicked() {
                action = Some(Action::Open(source, table));
            }
            if menu::item(ui, t!("database.tree.copy_name")).clicked() {
                ui.copy_text(object.name.display());
            }
        });
        let on_arrow = response
            .interact_pointer_pos()
            .is_some_and(|at| look.arrow(rect).contains(at));
        if (response.clicked() && on_arrow) || toggles(ui, &response, open) {
            let (source, table) = target();
            action = Some(Action::Open(source, table));
        } else if response.clicked() {
            let (source, table) = target();
            action = Some(Action::Preview(source, table));
        }
        response.on_hover_text(hint);
        action
    }

    /// Elasticsearch opens in a tab of its own.
    fn elastic_line(&self, ui: &mut Ui) -> Option<Action> {
        let config = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.settings.elasticsearch.get(&self.environment));
        let version = self.elastic_version();
        let about = match (&version, config) {
            (Some(version), _) => version.clone(),
            (None, Some(config)) => {
                let url = config.url.as_str();
                url.split_once("://")
                    .map_or(url, |(_, host)| host)
                    .to_owned()
            }
            (None, None) => t!("database.tree.not_set_up").into_owned(),
        };
        let look = Look {
            depth: 0,
            open: None,
            icon: Some((MenuIcon::Search, pal().muted)),
            name: "Elasticsearch",
            code: false,
            about: &about,
            end: 44.0,
        };
        let list = ListRow::new();
        let (rect, response) = list.show(ui, &t!("database.panel.elasticsearch"));
        look.paint(ui, rect, list.ink());
        let more = more_button(ui, rect, &response, "Elasticsearch", false);
        if version.is_some() {
            let at = state_place(rect, more.is_some());
            ui.painter().circle_filled(at, 4.0, pal().green);
        }
        let mut action = None;
        for place in more
            .iter()
            .map(menu::below)
            .chain([menu::context(&response)])
        {
            place.show(|ui| {
                if menu::item(ui, t!("database.panel.elasticsearch")).clicked() {
                    action = Some(Action::Elastic);
                }
                let edit = Item::new(t!("database.source.edit")).icon(MenuIcon::Pencil);
                if edit.chosen(ui) {
                    action = Some(Action::EditElastic);
                }
            });
        }
        if response.clicked() {
            action = Some(Action::Elastic);
        }
        response.on_hover_text(format!("{}\n{about}", t!("database.panel.elasticsearch")));
        action
    }

    fn source_action(&mut self, action: Action, ctx: &Context) {
        let key = |source: &Source| format!("{}/{}", self.environment, source.name);
        match action {
            Action::Toggle(source) => {
                let key = key(&source);
                let branch = self.db.branch(&key, &source);
                branch.open = !branch.open;
                if branch.open {
                    // Another try, if the last one failed.
                    branch.error = None;
                    self.db.selected = Some(source.name);
                }
            }
            Action::Open(source, table) => {
                let key = key(&source);
                self.db.branch(&key, &source).toggle(&table);
            }
            Action::Preview(source, table) => {
                self.db.selected = Some(source.name.clone());
                self.preview_table(&source, &table, ctx);
            }
            Action::Use(name) => self.db.selected = Some(name),
            Action::Refresh(source) => {
                let key = key(&source);
                self.db.catalog.invalidate(&key);
                let branch = self.db.branch(&key, &source);
                branch.open = true;
                branch.refresh();
            }
            Action::NewFile(name) => {
                self.db.selected = Some(name);
                self.new_sql_file();
            }
            Action::Workspace(source) => self.open_mysql_workspace(&source, ctx),
            Action::Edit(source) => self.db.form = Some(form::Form::edit(&source)),
            Action::Remove(name) => self.db.removing = Some(name),
            Action::Elastic => self.open_elastic_workspace(ctx),
            Action::EditElastic => self.edit_elastic(ctx),
        }
    }

    /// The environment, whose sources are shown.
    fn environment_foot(&mut self, ui: &mut Ui, rect: Rect) {
        let line = egui::Stroke::new(1.0_f32, pal().line);
        ui.painter().hline(rect.x_range(), rect.top(), line);
        let names = self
            .workspace
            .as_ref()
            .map_or_else(Vec::new, |workspace| workspace.settings.environment_names());
        let builder = UiBuilder::new()
            .max_rect(rect.shrink2(vec2(EDGE, 0.0)))
            .layout(Layout::right_to_left(Align::Center));
        let mut ui = ui.new_child(builder);
        let mut chosen = self.environment.clone();
        let title = t!("database.panel.environment");
        let options = names.into_iter().map(|name| (name.clone(), name));
        let list = DropDown::new(title.clone(), options)
            .toolbar()
            .shown(self.environment.clone());
        if list.show(&mut ui, &mut chosen) {
            self.environment = chosen;
            self.db.message.clear();
            self.persist_session();
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let title = RichText::new(&*title).size(text::SMALL).color(pal().muted);
            ui.add(egui::Label::new(title).truncate().selectable(false));
        });
    }
}

/// The middle of the sign of a source: at the end, or before the button that is there.
fn state_place(rect: Rect, button: bool) -> egui::Pos2 {
    let end = if button { 36.0 } else { 14.0 };
    pos2(rect.right() - end, rect.center().y)
}

/// A row that only says something.
fn plain_line(ui: &mut Ui, look: &Look<'_>, ink: Color32, name: &str) {
    let size = vec2(ui.available_width(), row::DENSE);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let info = || egui::WidgetInfo::labeled(egui::Role::Label, true, name);
    response.widget_info(info);
    if look.paint(ui, rect, ink) {
        response.on_hover_text(name);
    }
}

/// The button with the menu of a source, while the source is used, hovered or has the focus.
fn more_button(
    ui: &mut Ui,
    rect: Rect,
    response: &Response,
    name: &str,
    always: bool,
) -> Option<Response> {
    let size = vec2(control::ROW, control::ROW);
    let place = Rect::from_center_size(pos2(rect.right() - 14.0, rect.center().y), size);
    let id = response.id.with("more");
    let near = ui.rect_contains_pointer(rect);
    let kept = ui.memory(|memory| memory.has_focus(id))
        || egui::Popup::is_id_open(ui.ctx(), id.with("popup"));
    if !(always || near || response.has_focus() || kept) {
        return None;
    }
    let button = IconButton::new(MenuIcon::Dots, t!("database.source.more", name = name)).row();
    Some(button.show_at(ui, id, place))
}

/// The arrows open and close a row that has the focus.
fn toggles(ui: &Ui, response: &Response, open: bool) -> bool {
    let key = if open {
        Key::ArrowLeft
    } else {
        Key::ArrowRight
    };
    response.has_focus() && ui.input_mut(|input| input.consume_key(Modifiers::NONE, key))
}

fn source_menu(ui: &mut Ui, source: &Source, enabled: bool, chosen: bool) -> Option<Action> {
    let mut action = None;
    let off = (!enabled).then(|| {
        let driver = source.kind.title();
        t!("database.error.engine_disabled", driver = driver).into_owned()
    });
    let choose = Item::new(t!("database.source.use"))
        .option(chosen)
        .unless(off.clone());
    if choose.chosen(ui) {
        action = Some(Action::Use(source.name.clone()));
    }
    let file = Item::new(t!("database.panel.new_file")).icon(MenuIcon::FilePlus);
    if file.chosen(ui) {
        action = Some(Action::NewFile(source.name.clone()));
    }
    if source.kind == Kind::Mysql {
        let open = Item::new(t!("database.source.workspace")).icon(MenuIcon::Table);
        if open.unless(off.clone()).chosen(ui) {
            action = Some(Action::Workspace(source.clone()));
        }
    }
    let refresh = Item::new(t!("database.source.refresh")).icon(MenuIcon::Refresh);
    if refresh.unless(off).chosen(ui) {
        action = Some(Action::Refresh(source.clone()));
    }
    menu::separator(ui);
    let edit = Item::new(t!("database.source.edit")).icon(MenuIcon::Pencil);
    if edit.chosen(ui) {
        action = Some(Action::Edit(source.clone()));
    }
    let remove = Item::new(t!("database.source.remove"))
        .icon(MenuIcon::Trash)
        .danger();
    if remove.chosen(ui) {
        action = Some(Action::Remove(source.name.clone()));
    }
    action
}
