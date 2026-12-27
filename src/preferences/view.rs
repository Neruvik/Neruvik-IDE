//! The settings view in the editor area: a tree of pages on the left, the chosen page on the
//! right.

use super::widgets::{
    self, COLUMN, Number, button, dropdown, hover_fill, inset_block, note, number_field,
    page_header, password_field, segmented, setting_row, slider, text_field, toggle,
};
use super::{
    AutoSave, FONT_SIZES, INDENTS, LineSpacing, Preferences, matches_search, shortcut_label,
    shortcuts,
};
use crate::chrome::paint_icon;
use crate::{
    App, Context, FontId, Frame, Path, RichText, Stroke, Ui, caption, pal, theme, welcome,
};
use egui::{Align, Layout, Rect, Role, Sense, UiBuilder, WidgetInfo, pos2, vec2};
use std::borrow::Cow;

/// The width of the page with plugins, which has a list beside the details.
const PLUGINS_COLUMN: f32 = 892.0;
/// What the page with plugins has over its lists, with the margins of the page.
const PLUGINS_HEADER: f32 = 160.0;
const LEAST_ROOM: f32 = 420.0;

/// A page of the settings.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Page {
    Language,
    Interface,
    Theme,
    #[default]
    Editor,
    Saving,
    Run,
    Terminal,
    Plugins,
    Proxy,
    History,
    Shortcuts,
    Exclusions,
    Agent,
}

/// Whether a setting holds for every project or for the open one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Global,
    Project,
}

impl Scope {
    fn title(self) -> Cow<'static, str> {
        match self {
            Self::Global => t!("prefs.scope.global"),
            Self::Project => t!("prefs.page.project"),
        }
    }

    /// The name of its half of the switch, which says more than the text drawn there.
    fn label(self) -> Cow<'static, str> {
        match self {
            Self::Global => t!("prefs.scope.global.label"),
            Self::Project => t!("prefs.scope.project.label"),
        }
    }

    fn groups(self) -> &'static [Group] {
        match self {
            Self::Global => &Group::ALL,
            Self::Project => &[],
        }
    }

    /// The pages that are in no group, below the groups.
    fn pages(self) -> &'static [Page] {
        match self {
            Self::Global => &[Page::Terminal, Page::Plugins, Page::Shortcuts],
            Self::Project => &[Page::Run, Page::Exclusions, Page::Agent],
        }
    }

    /// The page shown when the person switches to these settings.
    fn first_page(self) -> Page {
        match self {
            Self::Global => Page::default(),
            Self::Project => Page::Run,
        }
    }
}

/// A branch of the tree of pages.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Appearance,
    Editor,
    Http,
}

impl Group {
    const ALL: [Self; 3] = [Self::Appearance, Self::Editor, Self::Http];

    fn title(self) -> Cow<'static, str> {
        match self {
            Self::Appearance => t!("prefs.page.appearance"),
            Self::Editor => t!("prefs.page.editor"),
            Self::Http => t!("prefs.page.http"),
        }
    }

    fn pages(self) -> &'static [Page] {
        match self {
            Self::Appearance => &[Page::Language, Page::Interface, Page::Theme],
            Self::Editor => &[Page::Editor, Page::Saving],
            Self::Http => &[Page::Proxy, Page::History],
        }
    }
}

impl Page {
    /// Every page, in the order a search lists them.
    const ALL: [Self; 13] = [
        Self::Language,
        Self::Interface,
        Self::Theme,
        Self::Editor,
        Self::Saving,
        Self::Proxy,
        Self::History,
        Self::Terminal,
        Self::Plugins,
        Self::Run,
        Self::Exclusions,
        Self::Agent,
        Self::Shortcuts,
    ];

    fn scope(self) -> Scope {
        if Scope::Project.pages().contains(&self) {
            Scope::Project
        } else {
            Scope::Global
        }
    }

    fn group(self) -> Option<Group> {
        Group::ALL
            .into_iter()
            .find(|group| group.pages().contains(&self))
    }

    fn title(self) -> Cow<'static, str> {
        match self {
            Self::Language => t!("prefs.nav.language"),
            Self::Interface => t!("prefs.nav.interface"),
            Self::Theme => t!("prefs.nav.theme"),
            Self::Editor => t!("prefs.nav.editor"),
            Self::Saving => t!("prefs.nav.saving"),
            Self::Run => t!("prefs.nav.run"),
            Self::Terminal => t!("prefs.nav.terminal"),
            Self::Plugins => t!("sidebar.plugins.title"),
            Self::Proxy => t!("prefs.nav.proxy"),
            Self::History => t!("prefs.nav.history"),
            Self::Shortcuts => t!("prefs.page.shortcuts"),
            Self::Exclusions => t!("exclusions.title"),
            Self::Agent => t!("prefs.nav.agent"),
        }
    }

    fn subtitle(self) -> Cow<'static, str> {
        match self {
            Self::Language => t!("prefs.sub.language"),
            Self::Interface => t!("prefs.sub.interface"),
            Self::Theme => t!("prefs.sub.theme"),
            Self::Editor => t!("prefs.sub.editor"),
            Self::Saving => t!("prefs.sub.saving"),
            Self::Run => t!("prefs.sub.run"),
            Self::Terminal => t!("prefs.sub.terminal"),
            Self::Plugins => t!("plugins.subtitle"),
            Self::Proxy => t!("prefs.sub.proxy"),
            Self::History => t!("prefs.sub.history"),
            Self::Shortcuts => t!("prefs.sub.shortcuts"),
            Self::Exclusions => t!("exclusions.subtitle"),
            Self::Agent => t!("prefs.sub.agent"),
        }
    }

    /// The texts a search looks through to find the page.
    fn keys(self) -> &'static [&'static str] {
        match self {
            Self::Language => &[
                "prefs.nav.language",
                "prefs.language",
                "prefs.page.appearance",
            ],
            Self::Interface => &[
                "prefs.nav.interface",
                "prefs.navigation_icons_only",
                "prefs.agent_in_tab",
                "prefs.wide_bottom_panel",
                "prefs.confirm_quit",
                "prefs.max_tabs",
                "prefs.highlight_current_line",
                "prefs.spacing",
                "prefs.spacing.compact",
                "prefs.spacing.normal",
                "prefs.spacing.relaxed",
                "prefs.page.appearance",
            ],
            Self::Theme => &["prefs.nav.theme", "prefs.theme", "prefs.page.appearance"],
            Self::Editor => &[
                "prefs.nav.editor",
                "prefs.font_size",
                "prefs.indent",
                "prefs.line_numbers",
                "prefs.minimap",
                "prefs.wrap",
                "prefs.markdown_view",
                "prefs.markdown_view.text",
                "prefs.markdown_view.rendered",
                "prefs.reset",
                "prefs.page.editor",
            ],
            Self::Saving => &[
                "prefs.nav.saving",
                "prefs.format_on_save",
                "prefs.auto_save",
                "prefs.auto_save.focus_loss",
                "prefs.auto_save.delay",
                "prefs.page.editor",
            ],
            Self::Run => &[
                "prefs.nav.run",
                "prefs.environment",
                "prefs.run_config",
                "prefs.edit_runs",
                "prefs.open_config",
                "sidebar.plugins.allow_lsp",
                "prefs.http.help",
                "prefs.page.project",
            ],
            Self::Terminal => &["prefs.nav.terminal", "prefs.terminal_shell"],
            Self::Exclusions => &[
                "exclusions.title",
                "exclusions.subtitle",
                "exclusions.paths",
                "exclusions.patterns",
                "prefs.page.project",
            ],
            Self::Agent => &[
                "prefs.nav.agent",
                "prefs.agent_budget",
                "prefs.page.project",
            ],
            Self::Plugins => &[
                "sidebar.plugins.title",
                "plugins.subtitle",
                "plugins.tab.catalog",
                "plugins.tab.sources",
                "extension.heading",
            ],
            Self::Proxy => &[
                "prefs.nav.proxy",
                "prefs.http.title",
                "prefs.http.proxy",
                "prefs.page.http",
            ],
            Self::History => &[
                "prefs.nav.history",
                "prefs.http.history_limit",
                "prefs.http.history_size",
                "prefs.http.script_limit",
                "prefs.http.cookies",
                "prefs.page.http",
            ],
            Self::Shortcuts => &[],
        }
    }

    /// Whether `query` (lower case) leads to the page.
    fn matches(self, query: &str) -> bool {
        self.keys()
            .iter()
            .any(|key| matches_search(query, &t!(*key)))
            || match self {
                Self::Language => crate::i18n::Language::ALL
                    .iter()
                    .any(|language| matches_search(query, &language.label())),
                Self::Theme => theme::PALETTES
                    .iter()
                    .any(|palette| matches_search(query, &palette.title())),
                _ => false,
            }
    }
}

/// What a page asks the app to do once it is drawn.
#[derive(Default)]
struct Actions {
    edit_runs: bool,
    open_config: bool,
    session: bool,
}

impl App {
    /// The settings view, in the area of the editor.
    pub(crate) fn settings_view(&mut self, ui: &mut Ui, ctx: &Context) {
        let before = self.preferences.clone();
        let mut changed = false;
        egui::Panel::left("settings-nav")
            .exact_size(232.0)
            .resizable(false)
            .frame(Frame::new().fill(pal().side).inner_margin(12.0))
            .show(ui, |ui| changed = self.settings_nav(ui));
        let mut actions = Actions::default();
        // In a narrow pane the page scrolls sideways rather than fold up.
        let mut scroll = egui::ScrollArea::both()
            .id_salt("preferences-content")
            .auto_shrink([false, false]);
        if changed {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        // The lists of the page with plugins scroll on their own, under its header.
        let room = (ui.available_height() - PLUGINS_HEADER).max(LEAST_ROOM);
        let column = if self.preferences_page == Page::Plugins {
            PLUGINS_COLUMN
        } else {
            COLUMN
        };
        scroll.show(ui, |ui| {
            Frame::new()
                .inner_margin(egui::Margin {
                    left: 40,
                    right: 40,
                    top: 28,
                    bottom: 28,
                })
                .show(ui, |ui| {
                    ui.set_max_width(
                        ui.available_width()
                            .clamp(super::widgets::NARROWEST, column),
                    );
                    ui.spacing_mut().item_spacing.y = 0.0;
                    actions = self.settings_page(ui, ctx, room);
                });
        });
        self.after_settings(ctx, &before, &actions);
    }

    /// Reacts to what the settings changed or asked for.
    fn after_settings(&mut self, ctx: &Context, before: &Preferences, actions: &Actions) {
        if self.preferences.theme != before.theme {
            theme::apply(ctx, &self.preferences.theme);
        }
        if self.preferences.suggestions != before.suggestions
            || self.preferences.suggestion_model != before.suggestion_model
        {
            // Turning suggestions on again retries a CLI that failed.
            self.suggest.stop();
        }
        if self.preferences.language != before.language {
            crate::i18n::apply(self.preferences.language);
            ctx.request_repaint();
        }
        if self.preferences != *before {
            for tab in &mut self.tabs {
                tab.view.forget_colors();
            }
            self.save_preferences();
        }
        if actions.session {
            self.persist_session();
        }
        if actions.edit_runs {
            self.preferences_open = false;
            self.open_run_editor();
        }
        if actions.open_config {
            self.preferences_open = false;
            self.open_tab(Path::new(".neruvik/config.json"));
        }
    }

    /// The tree on the left: the search field and the pages. True when the page changed.
    fn settings_nav(&mut self, ui: &mut Ui) -> bool {
        let mut changed = self.nav_search(ui);
        ui.add_space(8.0);
        let scope = self.preferences_page.scope();
        if let Some(chosen) = scope_switch(ui, scope) {
            self.select_page(chosen.first_page());
            changed = true;
        }
        let scope = self.preferences_page.scope();
        let searching = !self.preferences_search.trim().is_empty();
        egui::ScrollArea::vertical()
            .id_salt("settings-nav")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.add_space(8.0);
                for &group in scope.groups() {
                    changed |= self.nav_group(ui, group, searching);
                }
                // Without groups there are no chevrons to leave room for.
                let row = if scope.groups().is_empty() {
                    NavRow::Alone
                } else {
                    NavRow::BesideGroups
                };
                for &page in scope.pages() {
                    let selected = !searching && self.preferences_page == page;
                    if nav_row(ui, &page.title(), row, selected).clicked() {
                        self.select_page(page);
                        changed = true;
                    }
                }
            });
        changed
    }

    fn select_page(&mut self, page: Page) {
        self.preferences_search.clear();
        self.preferences_page = page;
    }

    /// The search field on top of the tree.
    fn nav_search(&mut self, ui: &mut Ui) -> bool {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
        ui.painter().rect(
            rect,
            7.0,
            pal().card,
            Stroke::new(1.0_f32, pal().line),
            egui::StrokeKind::Inside,
        );
        paint_icon(
            ui,
            self.icon_atlas.as_ref(),
            1,
            pos2(rect.left() + 17.0, rect.center().y),
            14.0,
            pal().muted,
        );
        let clear =
            Rect::from_center_size(pos2(rect.right() - 16.0, rect.center().y), vec2(24.0, 24.0));
        let field = Rect::from_min_max(
            pos2(rect.left() + 32.0, rect.top()),
            pos2(
                rect.right()
                    - if self.preferences_search.is_empty() {
                        10.0
                    } else {
                        30.0
                    },
                rect.bottom(),
            ),
        );
        let mut changed = ui
            .put(
                field,
                egui::TextEdit::singleline(&mut self.preferences_search)
                    .frame(Frame::NONE)
                    .font(FontId::proportional(12.0))
                    .align(egui::Align2::LEFT_CENTER)
                    .hint_text(RichText::new(t!("prefs.search")).color(pal().muted)),
            )
            .changed();
        if !self.preferences_search.is_empty() {
            let response = ui.interact(clear, ui.scope_id().with("clear-search"), Sense::click());
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, t!("prefs.clear")));
            if response.hovered() {
                ui.painter().rect_filled(clear, 6.0, hover_fill());
            }
            paint_icon(
                ui,
                self.icon_atlas.as_ref(),
                11,
                clear.center(),
                11.0,
                pal().muted,
            );
            if response.on_hover_text(t!("prefs.clear")).clicked() {
                self.preferences_search.clear();
                changed = true;
            }
        }
        changed
    }

    /// One branch: its title and, unless it is folded, its pages.
    fn nav_group(&mut self, ui: &mut Ui, group: Group, searching: bool) -> bool {
        let id = ui.scope_id().with(("settings-group", group.title()));
        let open = ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(true);
        let mut changed = false;
        if nav_row(ui, &group.title(), NavRow::Group { open }, false).clicked() {
            ui.data_mut(|data| data.insert_temp(id, !open));
        }
        if !open {
            return false;
        }
        let top = ui.cursor().top();
        for &page in group.pages() {
            let selected = !searching && self.preferences_page == page;
            if nav_row(ui, &page.title(), NavRow::InGroup, selected).clicked() {
                self.select_page(page);
                changed = true;
            }
        }
        let left = ui.max_rect().left() + 15.0;
        ui.painter().vline(
            left,
            top..=ui.cursor().top() - 2.0,
            Stroke::new(1.0_f32, pal().soft_line),
        );
        changed
    }

    /// The page, or every page the search finds.
    fn settings_page(&mut self, ui: &mut Ui, ctx: &Context, room: f32) -> Actions {
        let query = self.preferences_search.trim().to_lowercase();
        if query.is_empty() {
            let page = self.preferences_page;
            let mut crumbs = vec![t!("rail.settings").into_owned()];
            if page.scope() == Scope::Project {
                crumbs.push(Scope::Project.title().into_owned());
            } else if let Some(group) = page.group() {
                crumbs.push(group.title().into_owned());
            }
            if crumbs.last().map(String::as_str) != Some(&*page.title()) {
                crumbs.push(page.title().into_owned());
            }
            page_header(ui, &crumbs, &page.title(), &page.subtitle());
            ui.add_space(24.0);
            return self.page_body(ui, ctx, page, "", room);
        }
        let mut found = false;
        let mut actions = Actions::default();
        for page in Page::ALL {
            let shortcut_hits = page == Page::Shortcuts && shortcuts_found(ui, &query);
            if !(page.matches(&query) || shortcut_hits) {
                continue;
            }
            if found {
                ui.add_space(24.0);
            }
            found = true;
            let title = match page.scope() {
                Scope::Global => page.title().into_owned(),
                Scope::Project => format!("{} · {}", Scope::Project.title(), page.title()),
            };
            caption(ui, &title.to_uppercase());
            ui.add_space(10.0);
            let page_actions = self.page_body(ui, ctx, page, &query, room);
            actions.edit_runs |= page_actions.edit_runs;
            actions.open_config |= page_actions.open_config;
            actions.session |= page_actions.session;
        }
        if !found {
            ui.label(t!("prefs.no_matches"));
        }
        actions
    }

    fn page_body(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        page: Page,
        query: &str,
        room: f32,
    ) -> Actions {
        match page {
            Page::Language => self.language_page(ui),
            Page::Interface => self.interface_page(ui),
            Page::Theme => self.theme_page(ui),
            Page::Editor => self.editor_page(ui),
            Page::Saving => self.saving_page(ui),
            Page::Run => return self.run_page(ui),
            Page::Terminal => self.terminal_page(ui),
            Page::Exclusions => self.exclusions_page(ui, ctx),
            Page::Agent => self.agent_page(ui),
            Page::Plugins => self.plugins_view(ui, ctx, room),
            Page::Proxy => self.proxy_page(ui),
            Page::History => self.history_page(ui),
            Page::Shortcuts => shortcuts_table(ui, query),
        }
        Actions::default()
    }

    fn language_page(&mut self, ui: &mut Ui) {
        let language = &mut self.preferences.language;
        let current = language.label();
        setting_row(
            ui,
            &t!("prefs.language.interface"),
            Some(&t!("prefs.language.hint")),
            32.0,
            |ui| {
                dropdown(ui, "language", &current, 200.0, |ui| {
                    for choice in crate::i18n::Language::ALL {
                        ui.selectable_value(language, choice, choice.label());
                    }
                });
            },
        );
    }

    fn interface_page(&mut self, ui: &mut Ui) {
        let prefs = &mut self.preferences;
        let label = t!("prefs.navigation_icons_only");
        setting_row(ui, &label, None, 22.0, |ui| {
            toggle(ui, &mut prefs.navigation_icons_only, &label);
        });
        let label = t!("prefs.agent_in_tab");
        setting_row(ui, &label, None, 22.0, |ui| {
            toggle(ui, &mut prefs.agent_in_tab, &label);
        });
        let label = t!("prefs.wide_bottom_panel");
        let hint = t!("prefs.wide_bottom_panel.hint");
        setting_row(ui, &label, Some(&hint), 22.0, |ui| {
            toggle(ui, &mut prefs.wide_bottom_panel, &label);
        });
        let label = t!("prefs.confirm_quit");
        setting_row(ui, &label, None, 22.0, |ui| {
            toggle(ui, &mut prefs.confirm_quit, &label);
        });
        setting_row(
            ui,
            &t!("prefs.max_tabs"),
            Some(&t!("prefs.max_tabs.tooltip")),
            32.0,
            |ui| {
                let spec = Number {
                    id: "max-tabs",
                    min: 1,
                    max: super::MAX_TABS,
                    decimals: 0,
                    suffix: "",
                    width: 96.0,
                    pad: 12,
                };
                number_field(ui, &spec, &mut prefs.max_tabs);
            },
        );
        let label = t!("prefs.highlight_current_line");
        setting_row(ui, &label, None, 22.0, |ui| {
            toggle(ui, &mut prefs.highlight_current_line, &label);
        });
        setting_row(ui, &t!("prefs.spacing"), None, 32.0, |ui| {
            let options = [
                LineSpacing::Compact,
                LineSpacing::Normal,
                LineSpacing::Relaxed,
            ]
            .map(|spacing| (spacing, spacing.label().into_owned()));
            segmented(ui, &mut prefs.line_spacing, &options);
        });
        ui.add_space(24.0);
        self.editor_preview(ui);
    }

    fn theme_page(&mut self, ui: &mut Ui) {
        for (index, palette) in theme::PALETTES.iter().enumerate() {
            if index > 0 {
                ui.add_space(12.0);
            }
            let selected = self.preferences.theme == palette.id;
            let title = palette.title();
            let response = Frame::new()
                .fill(palette.base)
                .corner_radius(8.0)
                .stroke(if selected {
                    Stroke::new(2.0_f32, pal().accent)
                } else {
                    Stroke::new(1.0_f32, pal().line)
                })
                .inner_margin(egui::Margin::symmetric(18, 16))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.spacing_mut().interact_size.y = 16.0;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&*title).size(13.0).color(palette.ink));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            for color in [
                                palette.comment,
                                palette.blue,
                                palette.purple,
                                palette.green,
                                palette.amber,
                                palette.accent,
                            ] {
                                let (rect, _) =
                                    ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                                ui.painter().circle_filled(rect.center(), 6.0, color);
                            }
                        });
                    });
                    ui.label(
                        RichText::new("fn main() { println!(\"Neruvik\"); }")
                            .size(13.0)
                            .monospace()
                            .color(palette.muted),
                    );
                })
                .response
                .interact(Sense::click());
            response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &*title));
            if response.clicked() {
                self.preferences.theme = palette.id.into();
            }
        }
    }

    fn editor_page(&mut self, ui: &mut Ui) {
        let prefs = &mut self.preferences;
        let label = t!("prefs.font_size");
        setting_row(ui, &label, None, 28.0, |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let spec = Number {
                id: "font-size",
                min: *FONT_SIZES.start(),
                max: *FONT_SIZES.end(),
                decimals: 0,
                suffix: " px",
                width: 52.0,
                pad: 8,
            };
            let (_, typed) = number_field(ui, &spec, &mut prefs.font_size);
            if typed {
                prefs.font_size = prefs.font_size.round();
            }
            slider(ui, &label, &mut prefs.font_size, FONT_SIZES);
        });
        setting_row(
            ui,
            &t!("prefs.indent"),
            Some(&t!("prefs.tab_note")),
            32.0,
            |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.label(
                    RichText::new(t!("prefs.indent.spaces"))
                        .size(13.0)
                        .color(pal().muted),
                );
                let options = INDENTS.map(|width| (width, width.to_string()));
                segmented(ui, &mut prefs.indent, &options);
            },
        );
        for (label, value) in [
            (t!("prefs.line_numbers"), &mut prefs.line_numbers),
            (t!("prefs.minimap"), &mut prefs.minimap),
            (t!("prefs.wrap"), &mut prefs.wrap),
        ] {
            setting_row(ui, &label, None, 22.0, |ui| {
                toggle(ui, value, &label);
            });
        }
        setting_row(
            ui,
            &t!("prefs.markdown_view"),
            Some(&t!("prefs.markdown_view.tooltip")),
            32.0,
            |ui| {
                let options =
                    crate::preview::View::ALL.map(|view| (view, view.label().into_owned()));
                segmented(ui, &mut prefs.markdown_view, &options);
            },
        );
        let label = t!("prefs.suggestions");
        setting_row(
            ui,
            &label,
            Some(&t!("prefs.suggestions.tooltip")),
            22.0,
            |ui| {
                toggle(ui, &mut prefs.suggestions, &label);
            },
        );
        setting_row(ui, &t!("prefs.suggestion_model"), None, 32.0, |ui| {
            ui.add_enabled_ui(prefs.suggestions, |ui| {
                let options =
                    crate::suggest::Model::ALL.map(|model| (model, model.label().into_owned()));
                segmented(ui, &mut prefs.suggestion_model, &options);
            });
        });
        ui.add_space(24.0);
        self.editor_preview(ui);
        ui.add_space(24.0);
        if button(ui, &t!("prefs.reset")).clicked() {
            self.preferences = Preferences::default();
        }
    }

    fn saving_page(&mut self, ui: &mut Ui) {
        let prefs = &mut self.preferences;
        let label = t!("prefs.format_on_save");
        setting_row(
            ui,
            &label,
            Some(&t!("prefs.format_on_save.tooltip")),
            22.0,
            |ui| {
                toggle(ui, &mut prefs.format_on_save, &label);
            },
        );
        let current = prefs.auto_save.label();
        setting_row(ui, &t!("prefs.auto_save"), None, 32.0, |ui| {
            dropdown(ui, "auto-save", &current, 220.0, |ui| {
                for mode in [AutoSave::Off, AutoSave::OnFocusLoss, AutoSave::AfterDelay] {
                    ui.selectable_value(&mut prefs.auto_save, mode, mode.label());
                }
            });
        });
    }

    /// The editor in small: the font, the indentation, the line numbers and the current line.
    fn editor_preview(&self, ui: &mut Ui) {
        caption(ui, &t!("prefs.preview"));
        ui.add_space(10.0);
        let font = FontId::monospace(self.preferences.font_size);
        let row = self.preferences.row_height();
        let indent = " ".repeat(self.preferences.indent);
        Frame::new()
            .fill(pal().rail)
            .stroke(Stroke::new(1.0_f32, pal().line))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::symmetric(0, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = vec2(16.0, 0.0);
                ui.spacing_mut().interact_size.y = 0.0;
                for (number, line, color) in [
                    (1, "fn main() {".to_owned(), pal().amber),
                    (2, format!("{indent}println!(\"Neruvik\");"), pal().green),
                    (3, "}".to_owned(), pal().ink),
                ] {
                    ui.horizontal(|ui| {
                        ui.set_height(row.max(22.0));
                        if number == 2 && self.preferences.highlight_current_line {
                            ui.painter()
                                .rect_filled(ui.max_rect(), 0.0, pal().current_line);
                        }
                        ui.add_space(14.0);
                        if self.preferences.line_numbers {
                            ui.label(
                                RichText::new(number.to_string())
                                    .font(font.clone())
                                    .color(pal().muted),
                            );
                        }
                        ui.label(RichText::new(line).font(font.clone()).color(color));
                    });
                }
            });
    }

    fn run_page(&mut self, ui: &mut Ui) -> Actions {
        let mut actions = Actions::default();
        let Some(workspace) = &self.workspace else {
            ui.label(t!("prefs.project.none"));
            return actions;
        };
        let has_servers = !workspace.settings.language_servers.is_empty();
        inset_block(ui, |ui| {
            ui.label(
                RichText::new(welcome::display_path(workspace.root()))
                    .size(13.0)
                    .monospace()
                    .color(pal().muted),
            );
        });
        ui.add_space(24.0);
        setting_row(ui, &t!("prefs.environment"), None, 32.0, |ui| {
            dropdown(
                ui,
                "preferences-environment",
                &self.environment.clone(),
                220.0,
                |ui| {
                    for name in workspace.settings.environment_names() {
                        actions.session |= ui
                            .selectable_value(&mut self.environment, name.clone(), name)
                            .changed();
                    }
                },
            );
        });
        let current = workspace.runs.get(self.task).map_or_else(
            || t!("prefs.run_config.none"),
            |config| config.name.as_str().into(),
        );
        setting_row(ui, &t!("prefs.run_config"), None, 32.0, |ui| {
            dropdown(ui, "preferences-run", &current, 220.0, |ui| {
                for (index, config) in workspace.runs.iter().enumerate() {
                    if ui
                        .selectable_value(&mut self.task, index, &config.name)
                        .changed()
                    {
                        self.wanted_run = None;
                        actions.session = true;
                    }
                }
            });
        });
        if has_servers {
            let label = t!("sidebar.plugins.allow_lsp");
            let hint = t!("prefs.allow_lsp.hint");
            let mut changed = false;
            setting_row(ui, &label, Some(&hint), 22.0, |ui| {
                changed = toggle(ui, &mut self.custom_lsp, &label).changed();
            });
            if changed {
                self.servers_changed();
            }
        }
        ui.add_space(24.0);
        note(ui, &t!("prefs.http.help"));
        ui.add_space(24.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            actions.edit_runs = button(ui, &t!("prefs.edit_runs")).clicked();
            actions.open_config = button(ui, &t!("prefs.open_config"))
                .on_hover_text(t!("prefs.open_config.tooltip"))
                .clicked();
        });
        actions
    }

    fn terminal_page(&mut self, ui: &mut Ui) {
        let shell = &mut self.preferences.terminal_shell;
        let current = shell.label();
        setting_row(ui, &t!("prefs.terminal_shell"), None, 32.0, |ui| {
            dropdown(ui, "terminal-shell", &current, 220.0, |ui| {
                for &choice in crate::pty::ShellChoice::OPTIONS {
                    ui.selectable_value(shell, choice, choice.label());
                }
            });
        });
    }

    fn agent_page(&mut self, ui: &mut Ui) {
        let Some(workspace) = &self.workspace else {
            ui.label(RichText::new(t!("prefs.project.none")).color(pal().muted));
            return;
        };
        let mut budget = workspace.settings.agent_budget;
        let mut committed = false;
        let today = t!("prefs.agent_today", usage = self.usage_today.label());
        setting_row(
            ui,
            &t!("prefs.agent_budget"),
            Some(&t!("prefs.agent_budget.tooltip")),
            32.0,
            |ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.label(RichText::new(&*today).size(13.0).color(pal().muted));
                let spec = Number {
                    id: "agent-budget",
                    min: 0.0,
                    max: 1000.0,
                    decimals: 2,
                    suffix: " $",
                    width: 96.0,
                    pad: 12,
                };
                let (response, _) = number_field(ui, &spec, &mut budget);
                committed = response.lost_focus();
            },
        );
        let current = workspace.settings.agent_budget;
        if committed && (budget - current).abs() > f64::EPSILON {
            self.set_agent_budget(budget);
        }
    }

    fn proxy_page(&mut self, ui: &mut Ui) {
        use crate::http::network::ProxyMode;
        let mut settings = self.preferences.http.clone();
        let mut password = std::mem::take(&mut self.http.proxy_password);
        let mut save_password = false;
        let modes = [
            (ProxyMode::System, t!("prefs.http.proxy.system")),
            (ProxyMode::Direct, t!("prefs.http.proxy.direct")),
            (ProxyMode::Manual, t!("prefs.http.proxy.manual")),
        ];
        let current = modes
            .iter()
            .find(|(mode, _)| *mode == settings.proxy_mode)
            .map_or_else(Cow::default, |(_, label)| label.clone());
        setting_row(ui, &t!("prefs.http.proxy"), None, 32.0, |ui| {
            dropdown(ui, "http-proxy-mode", &current, 220.0, |ui| {
                for (mode, label) in &modes {
                    ui.selectable_value(&mut settings.proxy_mode, *mode, &**label);
                }
            });
        });
        if settings.proxy_mode == ProxyMode::Manual {
            setting_row(ui, &t!("prefs.http.proxy.host"), None, 32.0, |ui| {
                let spec = Number {
                    id: "proxy-port",
                    min: 1,
                    max: u16::MAX,
                    decimals: 0,
                    suffix: "",
                    width: 70.0,
                    pad: 12,
                };
                number_field(ui, &spec, &mut settings.proxy_port);
                ui.label(RichText::new(":").size(13.0).color(pal().muted));
                text_field(ui, &mut settings.proxy_host, 190.0, "proxy.example.org");
            });
            setting_row(ui, &t!("prefs.http.proxy.user"), None, 32.0, |ui| {
                text_field(
                    ui,
                    &mut settings.proxy_user,
                    270.0,
                    &t!("prefs.http.proxy.user.hint"),
                );
            });
            setting_row(ui, &t!("prefs.http.proxy.password"), None, 32.0, |ui| {
                save_password = button(ui, &t!("prefs.http.proxy.save")).clicked();
                password_field(
                    ui,
                    &mut password,
                    200.0,
                    &t!("prefs.http.proxy.password.hint"),
                );
            });
        }
        ui.add_space(24.0);
        note(ui, &t!("prefs.http.network.help"));
        self.save_proxy_password(&mut password, save_password);
        self.http.proxy_password = password;
        self.preferences.http = settings;
    }

    fn history_page(&mut self, ui: &mut Ui) {
        let mut settings = self.preferences.http.clone();
        let jar = self.http_jar();
        let count = jar.as_ref().map_or(0, |(jar, _)| jar.len());
        let empty = jar.as_ref().is_none_or(|(jar, _)| jar.is_empty());
        let mut clear = false;
        setting_row(ui, &t!("prefs.http.history_limit"), None, 32.0, |ui| {
            let spec = Number {
                id: "history-limit",
                min: 1,
                max: crate::http::settings::MAX_HISTORY_LIMIT,
                decimals: 0,
                suffix: "",
                width: 96.0,
                pad: 12,
            };
            number_field(ui, &spec, &mut settings.history_limit);
        });
        setting_row(ui, &t!("prefs.http.history_size"), None, 32.0, |ui| {
            let spec = Number {
                id: "history-size",
                min: 0,
                max: crate::http::settings::MAX_HISTORY_MEGABYTES,
                decimals: 0,
                suffix: " MB",
                width: 110.0,
                pad: 12,
            };
            number_field(ui, &spec, &mut settings.history_megabytes);
        });
        setting_row(ui, &t!("prefs.http.script_limit"), None, 32.0, |ui| {
            let spec = Number {
                id: "script-limit",
                min: 1,
                max: 60,
                decimals: 0,
                suffix: " s",
                width: 96.0,
                pad: 12,
            };
            number_field(ui, &spec, &mut settings.script_time_limit);
        });
        setting_row(ui, &t!("prefs.http.cookies"), None, 32.0, |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.add_enabled_ui(!empty, |ui| {
                clear = button(ui, &t!("http.cookies.clear")).clicked();
            });
            ui.label(
                RichText::new(t!("prefs.http.cookies.count", count = count))
                    .size(13.0)
                    .color(pal().muted),
            );
        });
        if clear {
            self.clear_http_cookies("");
        }
        self.preferences.http = settings;
    }
}

/// The switch between the settings of every project and those of the open one, as wide as the
/// tree below it. Returns the half that was chosen anew.
fn scope_switch(ui: &mut Ui, current: Scope) -> Option<Scope> {
    let (frame, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    widgets::segment_frame(ui, frame);
    let inner = frame.shrink(3.0);
    let half = (inner.width() - 2.0) / 2.0;
    let mut chosen = None;
    for (index, scope) in [Scope::Global, Scope::Project].into_iter().enumerate() {
        let left = inner.left() + index as f32 * (half + 2.0);
        let rect = Rect::from_min_size(pos2(left, inner.top()), vec2(half, inner.height()));
        let selected = scope == current;
        let response = widgets::segment(ui, rect, &scope.title(), &scope.label(), selected);
        if response.clicked() && !selected {
            chosen = Some(scope);
        }
    }
    chosen
}

/// What a row of the tree stands for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NavRow {
    /// The title of a branch.
    Group { open: bool },
    /// A page of a branch.
    InGroup,
    /// A page in line with the titles of branches.
    BesideGroups,
    /// A page of a tree that has no branches.
    Alone,
}

/// One row of the tree: a branch title with its chevron, or a page.
fn nav_row(ui: &mut Ui, label: &str, row: NavRow, selected: bool) -> egui::Response {
    let (full, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let inside = row == NavRow::InGroup;
    let indent = if inside { 16.0 } else { 0.0 };
    let rect = Rect::from_min_max(pos2(full.left() + indent, full.top()), full.max);
    let response = ui.interact(
        rect,
        ui.scope_id().with(("nav", label, inside)),
        Sense::click(),
    );
    // A branch says whether it is open, which also keeps its name apart from its page's.
    let name = match row {
        NavRow::Group { open: true } => t!("prefs.group.expanded", title = label).into_owned(),
        NavRow::Group { open: false } => t!("prefs.group.collapsed", title = label).into_owned(),
        _ => label.to_owned(),
    };
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &name));
    if selected {
        ui.painter().rect_filled(rect, 6.0, pal().active);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 6.0, hover_fill());
    }
    let ink = match (selected, inside) {
        (true, _) => pal().active_ink,
        (false, false) => pal().ink,
        (false, true) => pal().muted,
    };
    let x = rect.left()
        + match row {
            NavRow::Group { .. } | NavRow::BesideGroups => 28.0,
            NavRow::InGroup => 18.0,
            NavRow::Alone => 12.0,
        };
    if let NavRow::Group { open } = row {
        let center = pos2(rect.left() + 15.0, rect.center().y);
        if open {
            widgets::paint_chevron(ui, center, pal().muted);
        } else {
            let stroke = Stroke::new(1.2_f32, pal().muted);
            ui.painter()
                .line_segment([center + vec2(-1.5, -3.5), center + vec2(2.0, 0.0)], stroke);
            ui.painter()
                .line_segment([center + vec2(2.0, 0.0), center + vec2(-1.5, 3.5)], stroke);
        }
    }
    let anchor = pos2(x, rect.center().y);
    if !inside || selected {
        widgets::paint_semibold(
            ui,
            anchor,
            egui::Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.0),
            ink,
        );
    } else {
        ui.painter().text(
            anchor,
            egui::Align2::LEFT_CENTER,
            label,
            FontId::proportional(13.0),
            ink,
        );
    }
    response
}

/// Whether any shortcut matches the search.
fn shortcuts_found(ui: &Ui, query: &str) -> bool {
    let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
    matches_search(query, &t!("prefs.shortcuts"))
        || shortcuts(mac).any(|(combo, action)| {
            matches_search(query, &shortcut_label(combo, mac)) || matches_search(query, &t!(action))
        })
}

/// The shortcuts that match the search, or all of them, as a table of alternating rows.
fn shortcuts_table(ui: &mut Ui, query: &str) {
    let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
    let all = query.is_empty() || matches_search(query, &t!("prefs.shortcuts"));
    let rows: Vec<_> = shortcuts(mac)
        .filter_map(|(combo, action)| {
            let keys = shortcut_label(combo, mac);
            let label = t!(action);
            (all || matches_search(query, &keys) || matches_search(query, &label))
                .then_some((keys, label))
        })
        .collect();
    let width = ui.available_width().min(COLUMN);
    let (table, _) = ui.allocate_exact_size(vec2(width, 30.0 * rows.len() as f32), Sense::hover());
    let last = rows.len().saturating_sub(1);
    for (index, (keys, label)) in rows.iter().enumerate() {
        let row = Rect::from_min_size(
            pos2(table.left(), table.top() + 30.0 * index as f32),
            vec2(width, 30.0),
        );
        let top = if index == 0 { 8 } else { 0 };
        let bottom = if index == last { 8 } else { 0 };
        let fill = if index % 2 == 0 {
            pal().rail
        } else {
            pal().base
        };
        ui.painter().rect_filled(
            row,
            egui::CornerRadius {
                nw: top,
                ne: top,
                sw: bottom,
                se: bottom,
            },
            fill,
        );
        for (x, text, size, color, mono) in [
            (16.0, keys.as_str(), 12.0, pal().accent, true),
            (240.0, &**label, 13.0, pal().ink, false),
        ] {
            let cell = Rect::from_min_max(pos2(row.left() + x, row.top()), row.max);
            let mut child = ui.new_child(
                UiBuilder::new()
                    .id_salt(("shortcut", index, mono))
                    .max_rect(cell)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            let text = RichText::new(text).size(size).color(color);
            child.label(if mono { text.monospace() } else { text });
        }
    }
    ui.painter().rect_stroke(
        table,
        8.0,
        Stroke::new(1.0_f32, pal().line),
        egui::StrokeKind::Inside,
    );
}
