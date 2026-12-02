use crate::chrome::{paint_clipped, paint_icon, whole};
use crate::{
    byte_at, chrome, file_badge, language, name, pal, preferences, tools, App, CCursor,
    CCursorRange, Color32, Context, Duration, FontId, Frame, HighlightLines, Instant, Key,
    LayoutJob, LinesWithEndings, Operation, Path, RichText, Stroke, SyntaxSet, TextFormat, Ui,
    Value, Workspace,
};

impl App {
    pub(crate) fn selected_text(&self, ctx: &Context) -> Option<String> {
        let tab = self.active.and_then(|index| self.tabs.get(index))?;
        let id = editor_id(self.workspace.as_ref().map(Workspace::root), &tab.relative);
        let range = egui::TextEdit::load_state(ctx, id)?.cursor.char_range()?;
        let (a, b) = (
            range.primary.index.min(range.secondary.index),
            range.primary.index.max(range.secondary.index),
        );
        (a != b).then(|| tab.text.chars().skip(a).take(b - a).collect())
    }

    pub(crate) fn workbench(&mut self, ctx: &Context) {
        egui::CentralPanel::default()
            .frame(Frame::new().fill(pal().base))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if self.dock.is_some() {
                    self.result_panel(ui, ctx);
                }
                if self.tabs.is_empty() && self.tools.is_empty() {
                    self.tool_rect = None;
                    ui.vertical_centered(|ui| {
                        ui.add_space(((ui.available_height() - 150.0) / 2.0).max(0.0));
                        if let Some(logo) = &self.logo {
                            ui.image((logo.id(), egui::vec2(64.0, 64.0)));
                        }
                        ui.add_space(14.0);
                        let project = self.workspace.is_some();
                        let (hint, action) = if project {
                            ("Otwórz plik z projektu", "Szukaj pliku")
                        } else {
                            ("Otwórz katalog, aby zacząć", "Otwórz projekt")
                        };
                        ui.label(RichText::new(hint).size(15.0).color(pal().muted));
                        ui.add_space(12.0);
                        let shortcut = match (project, cfg!(target_os = "macos")) {
                            (false, _) => "",
                            (true, true) => "   ⌘ P",
                            (true, false) => "   Ctrl P",
                        };
                        let button = egui::Button::new(
                            RichText::new(format!("{action}{shortcut}")).color(pal().ink),
                        )
                        .fill(pal().card)
                        .stroke(Stroke::new(1.0_f32, pal().line))
                        .corner_radius(7.0)
                        .min_size(egui::vec2(160.0, 32.0));
                        if ui.add(button).clicked() {
                            if project {
                                self.palette = true;
                                self.palette_focus = true;
                            } else {
                                self.pick_project(ctx);
                            }
                        }
                    });
                    return;
                }

                let TabActions {
                    select,
                    close,
                    search,
                    tool_select,
                    tool_close,
                } = self.editor_tabs(ui);
                if search {
                    self.palette = false;
                    self.search.files = true;
                    self.open_project_search(ctx, None);
                }
                if let Some(tool) = tool_select {
                    self.tool = Some(tool);
                }
                if let Some(tool) = tool_close {
                    self.close_tool(tool);
                }
                if let Some(index) = select {
                    self.tool = None;
                    self.select(index);
                    self.persist_session();
                }
                if let Some(index) = close {
                    self.close_tab(index);
                }
                if self.tool == Some(tools::Tool::Elasticsearch) {
                    self.tool_rect = None;
                    self.elastic_workspace_ui(ui, ctx);
                    return;
                }
                if self.tool.is_some() || self.active.is_none() {
                    self.tool_rect = Some(ui.available_rect_before_wrap());
                    if self.tool.is_none() {
                        self.tool = self.tools.last().copied();
                    }
                    return;
                }
                self.tool_rect = None;
                let Some(index) = self.active else {
                    return;
                };
                let mut request = self.editor_toolbar(ui, index);
                if self.tabs[index]
                    .relative
                    .extension()
                    .and_then(|e| e.to_str())
                    == Some("es")
                {
                    ui.horizontal(|ui| {
                        ui.label(format!("Elasticsearch · {}", self.environment));
                        if ui.button("Wykonaj ⌘/Ctrl+Enter").clicked() {
                            self.execute_elastic_tab(ctx);
                        }
                    });
                }
                if self.tabs[index]
                    .relative
                    .extension()
                    .and_then(|e| e.to_str())
                    == Some("sql")
                {
                    self.sql_bar(ui, ctx);
                }
                if self.tabs[index]
                    .relative
                    .extension()
                    .and_then(|e| e.to_str())
                    == Some("http")
                {
                    ui.horizontal(|ui| {
                        ui.label(format!("HTTP · zmienne środowiska {}", self.environment));
                        if ui
                            .add_enabled(
                                self.http.job.is_none(),
                                egui::Button::new("Wyślij ⌘/Ctrl+Enter"),
                            )
                            .on_hover_text("Wysyła żądanie, w którym stoi kursor")
                            .clicked()
                        {
                            self.execute_http_tab(ctx);
                        }
                    });
                }
                let line_edit = std::mem::take(&mut self.line_edited);
                let tab = &mut self.tabs[index];
                let line_count = tab.text.bytes().filter(|b| *b == b'\n').count() + 1;
                let syntax =
                    self.syntax
                        .find_syntax_by_token(&name(&tab.relative))
                        .or_else(|| {
                            tab.relative
                                .extension()
                                .and_then(|ext| ext.to_str())
                                .and_then(|ext| {
                                    self.syntax.find_syntax_by_extension(ext).or_else(|| {
                                        self.syntax.find_syntax_by_extension(match ext {
                                            "ts" | "tsx" | "jsx" | "mts" | "cts" | "mjs"
                                            | "cjs" => "js",
                                            "vue" | "svelte" => "html",
                                            _ => ext,
                                        })
                                    })
                                })
                        })
                        .unwrap_or_else(|| self.syntax.find_syntax_plain_text());
                let theme = &self.themes.themes["base16-ocean.dark"];
                let syntax_set = &self.syntax;
                let id = editor_id(self.workspace.as_ref().map(Workspace::root), &tab.relative);
                let jump = self.jump.take();
                let jump_end = self.jump_end.take();
                if let Some(jump) = jump {
                    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
                    let end = jump_end.filter(|end| *end > jump).unwrap_or(jump);
                    state.cursor.set_char_range(Some(CCursorRange::two(
                        CCursor::new(jump),
                        CCursor::new(end),
                    )));
                    state.store(ctx, id);
                    tab.cursor = end;
                }
                if std::mem::take(&mut self.focus_editor) {
                    ctx.memory_mut(|mem| mem.request_focus(id));
                }
                let mut changed = false;
                let mut indented = line_edit;
                let mut caret = None;
                let previous_cursor = tab.cursor;
                let show_map = self.preferences.minimap && ui.available_width() > 425.0;
                let font_size = self.preferences.font_size;
                let row_height = self.preferences.row_height();
                let line_numbers = self.preferences.line_numbers;
                let gutter_width = if line_numbers {
                    (font_size * 3.8).round()
                } else {
                    18.0
                };
                if ctx.memory(|memory| memory.has_focus(id)) {
                    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
                    let single = state
                        .cursor
                        .char_range()
                        .is_none_or(|range| range.primary == range.secondary);
                    if single
                        && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Tab))
                    {
                        let insert = preferences::indentation(
                            &tab.text,
                            tab.cursor,
                            self.preferences.indent,
                            preferences::uses_tabs(&tab.text),
                        );
                        let byte = tab
                            .text
                            .char_indices()
                            .nth(tab.cursor)
                            .map_or(tab.text.len(), |(byte, _)| byte);
                        tab.text.insert_str(byte, &insert);
                        tab.cursor += insert.chars().count();
                        state
                            .cursor
                            .set_char_range(Some(CCursorRange::one(CCursor::new(tab.cursor))));
                        state.store(ctx, id);
                        indented = true;
                    }
                }
                let minimap = show_map.then(|| {
                    let rect = ui.available_rect_before_wrap();
                    egui::Rect::from_min_max(
                        egui::pos2(rect.right() - 62.0, rect.top()),
                        rect.right_bottom(),
                    )
                });
                let editor_right = minimap.map_or(ui.max_rect().right(), |rect| rect.left());
                ui.scope(|ui| {
                    ui.set_max_width((editor_right - ui.cursor().left()).max(100.0));
                    egui::ScrollArea::both()
                        .id_salt(id)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add_space(12.0);
                            ui.horizontal_top(|ui| {
                                let font = FontId::monospace(font_size);
                                let width = ui.available_width();
                                let viewport = ui.clip_rect();
                                let (gutter, _) = ui.allocate_exact_size(
                                    egui::vec2(gutter_width, row_height * line_count as f32 + 8.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().vline(
                                    gutter.right(),
                                    viewport.y_range(),
                                    Stroke::new(1.0_f32, pal().soft_line),
                                );
                                let active_row = ui.painter().add(egui::Shape::Noop);
                                ui.add_space(2.0);
                                let mut layout = |ui: &Ui, text: &str, _: f32| {
                                    let highlight =
                                        tab.highlight.get_or_insert_with(Highlight::default);
                                    if highlight.job.text != text {
                                        highlight.update(
                                            text, syntax, syntax_set, theme, &font, row_height,
                                        );
                                    }
                                    ui.fonts(|fonts| fonts.layout_job(highlight.job.clone()))
                                };
                                let output = egui::TextEdit::multiline(&mut tab.text)
                                    .id(id)
                                    .code_editor()
                                    .desired_rows(1)
                                    .desired_width((width - gutter_width - 3.0).max(100.0))
                                    .font(font.clone())
                                    .frame(false)
                                    .layouter(&mut layout)
                                    .show(ui);
                                let start =
                                    whole((viewport.top() - output.galley_pos.y) / row_height);
                                let end = whole(
                                    ((viewport.bottom() - output.galley_pos.y) / row_height).ceil(),
                                )
                                .min(line_count);
                                let active_line = language::position(&tab.text, tab.cursor).line;
                                let top = output.galley_pos.y + row_height * active_line as f32;
                                let row = egui::Rect::from_min_max(
                                    egui::pos2(gutter.left(), top),
                                    egui::pos2(viewport.right(), top + row_height),
                                );
                                ui.painter().set(
                                    active_row,
                                    egui::Shape::rect_filled(row, 0.0, pal().current_line),
                                );
                                ui.painter().vline(
                                    gutter.left() + 9.0,
                                    (top + 4.0)..=(top + row_height - 4.0),
                                    Stroke::new(2.0_f32, pal().accent),
                                );
                                if jump.is_some() {
                                    ui.scroll_to_rect(
                                        egui::Rect::from_min_size(
                                            egui::pos2(output.galley_pos.x, top),
                                            egui::vec2(1.0, row_height),
                                        ),
                                        Some(egui::Align::Center),
                                    );
                                }
                                for line in (start..end).filter(|_| line_numbers) {
                                    ui.painter().text(
                                        egui::pos2(
                                            gutter.right() - 9.0,
                                            output.galley_pos.y + row_height * (line as f32 + 0.5),
                                        ),
                                        egui::Align2::RIGHT_CENTER,
                                        line + 1,
                                        font.clone(),
                                        if line == active_line {
                                            pal().accent
                                        } else {
                                            pal().muted
                                        },
                                    );
                                }
                                if let Some(cursor) = output.cursor_range {
                                    tab.cursor = cursor.primary.ccursor.index;
                                    let scene = output
                                        .galley
                                        .pos_from_cursor(&cursor.primary)
                                        .translate(output.galley_pos.to_vec2());
                                    if viewport.intersects(scene.expand(1.0)) {
                                        caret = Some(scene.left_bottom());
                                    }
                                }
                                changed = output.response.changed() || indented;
                                if !changed
                                    && output.response.clicked()
                                    && (ui.input(|input| input.modifiers.command)
                                        || looks_like_symbol(&tab.text, tab.cursor))
                                {
                                    request = Some(Operation::References);
                                }
                                if !changed && output.response.double_clicked() {
                                    tab.cursor = output.cursor_range.map_or(tab.cursor, |range| {
                                        range.sorted_cursors()[0].ccursor.index
                                    });
                                    request = Some(Operation::References);
                                }
                                output.response.context_menu(|ui| {
                                    for (operation, title) in [
                                        (Operation::References, "Pokaż użycia"),
                                        (Operation::Definition, "Przejdź do definicji"),
                                        (Operation::Hover, "Typ i dokumentacja"),
                                        (Operation::CallHierarchy, "Ślad wykonania"),
                                    ] {
                                        if ui.button(title).clicked() {
                                            request = Some(operation);
                                            ui.close_menu();
                                        }
                                    }
                                });
                            });
                        });
                });
                if let Some(rect) = minimap {
                    if let Some(line) = minimap_view(
                        ui,
                        rect,
                        tab.highlight
                            .as_ref()
                            .map_or(&[], |highlight| highlight.rows.as_slice()),
                        line_count,
                        language::position(&tab.text, tab.cursor).line,
                    ) {
                        self.jump = Some(language::offset(
                            &tab.text,
                            language::Position { line, character: 0 },
                        ));
                        self.focus_editor = true;
                        ctx.request_repaint();
                    }
                }
                if changed {
                    tab.changes += 1;
                }
                if changed || previous_cursor != tab.cursor || request.is_some() {
                    self.reset_suggestions();
                }
                if changed {
                    self.last_edit = Instant::now();
                    self.auto_complete = true;
                    ctx.request_repaint_after(Duration::from_millis(300));
                }
                if let Some(operation) = request {
                    self.request(operation, ctx, false);
                }
                if let Some(caret) = caret {
                    self.language_popup(ctx, caret);
                }
            });
    }

    fn editor_tabs(&self, ui: &mut Ui) -> TabActions {
        let atlas = self.icon_atlas.as_ref();
        let mut select = None;
        let mut close = None;
        let mut search = false;
        let mut tool_select = None;
        let mut tool_close = None;
        let bar = Frame::new().fill(pal().side).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            egui::ScrollArea::horizontal()
                .id_salt("tabs")
                .auto_shrink([false, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        for (index, tab) in self.tabs.iter().enumerate() {
                            let label = name(&tab.relative);
                            let (badge, color) = file_badge(&tab.relative);
                            let text_width = ui
                                .painter()
                                .layout_no_wrap(
                                    label.clone(),
                                    FontId::proportional(13.0),
                                    pal().ink,
                                )
                                .size()
                                .x;
                            let width = (text_width + 72.0).clamp(112.0, 230.0);
                            let (rect, _) = ui
                                .allocate_exact_size(egui::vec2(width, 42.0), egui::Sense::hover());
                            let close_rect = egui::Rect::from_center_size(
                                egui::pos2(rect.right() - 15.0, rect.center().y),
                                egui::vec2(23.0, 23.0),
                            );
                            let open_rect = egui::Rect::from_min_max(
                                rect.min,
                                egui::pos2(close_rect.left(), rect.bottom()),
                            );
                            let open = ui
                                .interact(
                                    open_rect,
                                    ui.id().with(("select", index)),
                                    egui::Sense::click(),
                                )
                                .on_hover_text(tab.relative.display().to_string());
                            let dismiss = ui
                                .interact(
                                    close_rect,
                                    ui.id().with(("close", index)),
                                    egui::Sense::click(),
                                )
                                .on_hover_text("Zamknij kartę");
                            let active = self.active == Some(index) && self.tool.is_none();
                            if active || open.hovered() || dismiss.hovered() {
                                ui.painter().rect_filled(rect, 0.0, pal().card);
                            }
                            open.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::WidgetType::SelectableLabel,
                                    true,
                                    active,
                                    &label,
                                )
                            });
                            dismiss.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::Button,
                                    true,
                                    "Zamknij kartę",
                                )
                            });
                            if dismiss.hovered() {
                                ui.painter().rect_filled(close_rect, 5.0, pal().hover);
                            }
                            let ink = if active { pal().ink } else { pal().muted };
                            paint_clipped(
                                ui,
                                open_rect,
                                12.0,
                                badge,
                                FontId::monospace(10.0),
                                color,
                            );
                            paint_clipped(
                                ui,
                                open_rect,
                                34.0,
                                &label,
                                FontId::proportional(13.0),
                                ink,
                            );
                            if tab.dirty() && !dismiss.hovered() {
                                ui.painter()
                                    .circle_filled(close_rect.center(), 3.0, pal().amber);
                            } else {
                                paint_icon(ui, atlas, 11, close_rect.center(), 11.0, pal().muted);
                            }
                            ui.painter().vline(
                                rect.right(),
                                rect.y_range(),
                                Stroke::new(1.0_f32, pal().soft_line),
                            );
                            if active {
                                chrome::underline(ui, rect, 9.0);
                            }
                            if open.clicked() {
                                select = Some(index);
                            }
                            if dismiss.clicked() || open.middle_clicked() {
                                close = Some(index);
                            }
                        }
                        for &tool in &self.tools {
                            ui.add_space(4.0);
                            let tab = chrome::tab(
                                ui,
                                None,
                                None,
                                tool.title(),
                                self.tool == Some(tool),
                                None,
                            );
                            if tab.clicked() {
                                tool_select = Some(tool);
                            }
                            if tab.middle_clicked()
                                || chrome::icon_button(ui, atlas, 11, "Zamknij kartę", false)
                                    .clicked()
                            {
                                tool_close = Some(tool);
                            }
                        }
                        ui.add_space(5.0);
                        search = chrome::icon_button(
                            ui,
                            atlas,
                            9,
                            "Otwórz plik (szukaj po nazwie)",
                            false,
                        )
                        .clicked();
                    });
                });
        });
        chrome::bottom_border(ui, bar.response.rect, pal().line);
        TabActions {
            select,
            close,
            search,
            tool_select,
            tool_close,
        }
    }

    fn editor_toolbar(&mut self, ui: &mut Ui, index: usize) -> Option<Operation> {
        let mut request = None;
        let mut save = false;
        let mut revert = false;
        let mut attach = false;
        let mut explain = false;
        let mut compare = false;
        let tab = &self.tabs[index];
        let changed = self.git.mark(&tab.relative).is_some_and(|mark| mark != 'U')
            || (tab.dirty() && self.git.status.is_some());
        let path = tab
            .relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("   ›   ");
        let crumbs = self.workspace.as_ref().map_or_else(
            || path.clone(),
            |workspace| format!("{}   ›   {path}", name(workspace.root())),
        );
        let toolbar = Frame::new()
            .inner_margin(egui::Margin::symmetric(14, 0))
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), 39.0),
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            attach = ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Do agenta")
                                            .size(12.5)
                                            .strong()
                                            .color(pal().muted),
                                    )
                                    .frame(false),
                                )
                                .on_hover_text("Dołącz zaznaczenie do rozmowy z agentem")
                                .clicked();
                            explain = ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Wyjaśnij")
                                            .size(12.5)
                                            .strong()
                                            .color(pal().muted),
                                    )
                                    .frame(false),
                                )
                                .on_hover_text("Agent wyjaśnia zaznaczenie (albo cały plik)")
                                .clicked();
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Ślad")
                                            .size(12.5)
                                            .strong()
                                            .color(pal().muted),
                                    )
                                    .frame(false),
                                )
                                .on_hover_text("Drzewo wywołań funkcji pod kursorem (Ctrl+Alt+H)")
                                .clicked()
                            {
                                request = Some(Operation::CallHierarchy);
                            }
                            if changed {
                                compare = chrome::icon_button(
                                    ui,
                                    self.icon_atlas.as_ref(),
                                    2,
                                    "Porównaj z HEAD",
                                    false,
                                )
                                .clicked();
                            }
                            if chrome::tab(
                                ui,
                                self.icon_atlas.as_ref(),
                                Some(5),
                                "Użycia",
                                false,
                                None,
                            )
                            .clicked()
                            {
                                request = Some(Operation::References);
                            }
                            ui.menu_button("Kod", |ui| {
                                for (operation, title) in [
                                    (Operation::Complete, "Podpowiedzi"),
                                    (Operation::References, "Pokaż użycia"),
                                    (Operation::Definition, "Przejdź do definicji"),
                                    (Operation::Hover, "Typ i dokumentacja"),
                                    (Operation::CallHierarchy, "Ślad wykonania (Ctrl+Alt+H)"),
                                ] {
                                    if ui.button(title).clicked() {
                                        request = Some(operation);
                                        ui.close_menu();
                                    }
                                }
                                if ui.button("Zapisz plik").clicked() {
                                    save = true;
                                    ui.close_menu();
                                }
                                if ui.button("Wczytaj plik ponownie").clicked() {
                                    revert = true;
                                    ui.close_menu();
                                }
                            });
                            let (rect, response) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), 39.0),
                                egui::Sense::hover(),
                            );
                            paint_clipped(
                                ui,
                                rect,
                                0.0,
                                &crumbs,
                                FontId::proportional(12.0),
                                pal().muted,
                            );
                            response.on_hover_text(&crumbs);
                        });
                    },
                );
            });
        chrome::bottom_border(ui, toolbar.response.rect, pal().soft_line);
        if save {
            self.save();
        }
        if revert {
            self.revert();
        }
        if attach {
            self.attach_editor(ui.ctx(), index);
        }
        if explain {
            self.explain_selection(index, ui.ctx());
        }
        if compare {
            let path = self.tabs[index].relative.clone();
            self.compare_with_head(&path, ui.ctx());
        }
        if self.find_open {
            Frame::new().inner_margin(8.0).show(ui, |ui| {
                ui.horizontal(|ui| {
                    let input = ui.text_edit_singleline(&mut self.find);
                    if ui.button("Następne").clicked()
                        || (input.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)))
                    {
                        self.find_next();
                    }
                    if ui.small_button("×").clicked() {
                        self.find_open = false;
                    }
                });
            });
        }
        request
    }

    fn language_popup(&mut self, ctx: &Context, caret: egui::Pos2) {
        if self.completions.is_empty() && self.hover.is_none() {
            return;
        }
        if self.completions.is_empty() {
            let mut visible = true;
            egui::Window::new("Dokumentacja")
                .open(&mut visible)
                .id(egui::Id::new("language-popup"))
                .fixed_pos(caret + egui::vec2(0.0, 4.0))
                .constrain(true)
                .collapsible(false)
                .default_width(370.0)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(240.0)
                        .show(ui, |ui| {
                            if let Some(text) = &self.hover {
                                ui.add(egui::Label::new(text).selectable(true).wrap());
                            }
                        });
                });
            if !visible {
                self.reset_suggestions();
            }
            return;
        }

        let mut choose = None;
        let scroll_to_selection = std::mem::take(&mut self.completion_scroll_to_selection);
        egui::Window::new("Podpowiedzi")
            .id(egui::Id::new("completion-popup"))
            .fixed_pos(caret + egui::vec2(0.0, 4.0))
            .constrain(true)
            .title_bar(false)
            .movable(false)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(pal().panel)
                    .corner_radius(10.0)
                    .stroke(Stroke::new(1.0_f32, pal().line))
                    .inner_margin(5.0)
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 6],
                        blur: 18,
                        spread: 0,
                        color: Color32::from_black_alpha(90),
                    }),
            )
            .show(ctx, |ui| {
                ui.set_width(380.0_f32.min((ctx.screen_rect().width() - 24.0).max(100.0)));
                ui.spacing_mut().item_spacing.y = 2.0;
                egui::ScrollArea::vertical()
                    .id_salt("completion-list")
                    .max_height(262.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (index, suggestion) in self.completions.iter().enumerate() {
                            let selected = index == self.completion_index;
                            let response = completion_row(ui, suggestion, selected);
                            if selected && scroll_to_selection {
                                ui.scroll_to_rect(response.rect, None);
                            }
                            if response.clicked() {
                                choose = Some(index);
                            }
                        }
                    });
            });
        if let Some(index) = choose {
            self.insert_completion(index);
        }
    }

    pub(super) fn double_shift(&mut self, ctx: &Context) {
        let (shift, alone, typed) = ctx.input(|input| {
            let modifiers = input.modifiers;
            (
                modifiers.shift,
                !(modifiers.ctrl || modifiers.alt || modifiers.command || modifiers.mac_cmd),
                input.events.iter().any(|event| {
                    matches!(
                        event,
                        egui::Event::Key { .. }
                            | egui::Event::Text(_)
                            | egui::Event::PointerButton { .. }
                    )
                }),
            )
        });
        if typed || !alone {
            self.shift_tap = None;
        }
        if shift && !self.shift_down && alone && !typed {
            if self
                .shift_tap
                .is_some_and(|tap| tap.elapsed() < Duration::from_millis(400))
            {
                self.shift_tap = None;
                self.search.open = false;
                self.palette = true;
                self.palette_focus = true;
            } else {
                self.shift_tap = Some(Instant::now());
            }
        }
        self.shift_down = shift;
    }
}

pub(crate) fn editor_id(root: Option<&Path>, path: &Path) -> egui::Id {
    egui::Id::new(("document", root, path))
}

fn completion_row(ui: &mut Ui, suggestion: &Value, selected: bool) -> egui::Response {
    let label = suggestion["label"].as_str().unwrap_or_default();
    let detail = suggestion["detail"]
        .as_str()
        .or_else(|| suggestion["labelDetails"]["description"].as_str())
        .unwrap_or_default()
        .lines()
        .next()
        .unwrap_or_default();
    let (badge, color) = match suggestion["kind"].as_u64() {
        Some(2..=4) => ("ƒ", pal().accent),
        Some(7 | 8 | 22 | 25) => ("T", pal().amber),
        Some(5 | 6 | 10 | 12 | 21) => ("v", pal().green),
        Some(9 | 17 | 19) => ("#", pal().muted),
        Some(14 | 15) => ("·", pal().accent),
        _ => ("•", pal().muted),
    };
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 42.0), egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, label)
    });
    let painter = ui.painter();
    if selected || response.hovered() {
        painter.rect_filled(rect, 6.0, if selected { pal().active } else { pal().hover });
    }
    if selected {
        painter.rect_filled(
            egui::Rect::from_min_size(rect.min + egui::vec2(0.0, 9.0), egui::vec2(2.0, 24.0)),
            1.0,
            pal().accent,
        );
    }
    let badge_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 21.0, rect.center().y),
        egui::vec2(24.0, 24.0),
    );
    painter.rect_filled(badge_rect, 6.0, pal().card);
    painter.text(
        badge_rect.center(),
        egui::Align2::CENTER_CENTER,
        badge,
        FontId::proportional(13.0),
        color,
    );
    let text_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 42.0, rect.top()),
        egui::pos2(rect.right() - 8.0, rect.bottom()),
    );
    let text_painter = painter.with_clip_rect(text_rect);
    text_painter.text(
        egui::pos2(
            text_rect.left(),
            rect.center().y - if detail.is_empty() { 0.0 } else { 8.0 },
        ),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::monospace(13.0),
        pal().ink,
    );
    if !detail.is_empty() {
        text_painter.text(
            egui::pos2(text_rect.left(), rect.center().y + 9.0),
            egui::Align2::LEFT_CENTER,
            detail,
            FontId::proportional(11.0),
            pal().muted,
        );
    }
    response
}

fn looks_like_symbol(text: &str, cursor: usize) -> bool {
    let byte = byte_at(text, cursor);
    let is_id = |ch: char| ch.is_alphanumeric() || ch == '_';
    let left = text[..byte].trim_end_matches(is_id);
    let right = text[byte..].trim_start_matches(is_id);
    let start = left.len();
    let end = text.len() - right.len();
    if start == end {
        return false;
    }
    right.trim_start().starts_with('(')
        || ["class", "interface", "trait", "struct", "enum", "type"]
            .contains(&left.split_whitespace().next_back().unwrap_or_default())
        || text[start..end]
            .chars()
            .next()
            .is_some_and(char::is_uppercase)
}

#[derive(Default)]
pub(crate) struct Highlight {
    job: LayoutJob,
    rows: Vec<Vec<MapRun>>,
}

struct MapRun {
    start: usize,
    end: usize,
    color: Color32,
}

impl Highlight {
    fn update(
        &mut self,
        text: &str,
        syntax: &syntect::parsing::SyntaxReference,
        syntax_set: &SyntaxSet,
        theme: &syntect::highlighting::Theme,
        font: &FontId,
        row_height: f32,
    ) {
        self.job = LayoutJob {
            first_row_min_height: row_height,
            ..Default::default()
        };
        self.rows.clear();
        let mut highlighter = HighlightLines::new(syntax, theme);
        for line in LinesWithEndings::from(text) {
            let mut row = Vec::new();
            let parts = highlighter.highlight_line(line, syntax_set);
            let mut column = 0;
            let mut add_part = |part: &str, color| {
                self.job.append(
                    part,
                    0.0,
                    TextFormat {
                        font_id: font.clone(),
                        line_height: Some(row_height),
                        color,
                        ..Default::default()
                    },
                );
                if column < 112 && !part.trim().is_empty() {
                    let lead = part
                        .chars()
                        .take_while(|character| character.is_whitespace())
                        .count();
                    let end = column + part.trim_end().chars().count();
                    row.push(MapRun {
                        start: column + lead,
                        end,
                        color,
                    });
                }
                column += part.chars().count();
            };
            if let Ok(parts) = parts {
                for (style, part) in parts {
                    add_part(part, syntax_color(style.foreground));
                }
            } else {
                add_part(line, pal().muted);
            }
            self.rows.push(row);
        }
    }
}

fn minimap_view(
    ui: &mut Ui,
    rect: egui::Rect,
    rows: &[Vec<MapRun>],
    lines: usize,
    active: usize,
) -> Option<usize> {
    let painter = ui.painter().with_clip_rect(rect);
    let response = ui.interact(rect, ui.id().with("minimap"), egui::Sense::click());
    painter.rect_filled(rect, 0.0, pal().base);
    painter.vline(
        rect.left(),
        rect.y_range(),
        Stroke::new(1.0_f32, pal().soft_line),
    );
    let spacing = ((rect.height() - 20.0).max(1.0) / lines.max(1) as f32).min(3.0);
    let stride = whole((1.0 / spacing).ceil()).max(1);
    let top = rect.top() + 10.0;
    for (line, runs) in rows.iter().enumerate().step_by(stride) {
        let y = top + line as f32 * spacing;
        let x = rect.left() + 6.0;
        for run in runs {
            let start = x + run.start as f32 * 0.46;
            let end = (x + run.end as f32 * 0.46).min(rect.right() - 5.0);
            if end > start {
                painter.hline(
                    start..=end,
                    y,
                    Stroke::new(1.0_f32, run.color.gamma_multiply(0.52)),
                );
            }
        }
    }
    let y = top + active as f32 * spacing;
    painter.hline(
        rect.left() + 2.0..=rect.right() - 2.0,
        y,
        Stroke::new(1.0_f32, pal().accent),
    );
    response
        .interact_pointer_pos()
        .filter(|_| response.clicked())
        .map(|pos| whole((pos.y - top) / spacing).min(lines.saturating_sub(1)))
}

fn syntax_color(color: syntect::highlighting::Color) -> Color32 {
    match (color.r, color.g, color.b) {
        (180, 142, 173) | (208, 135, 112) => pal().amber,
        (191, 97, 106) => pal().purple,
        (163, 190, 140) => pal().green,
        (143, 161, 179) | (235, 203, 139) => pal().blue,
        (101, 115, 126) => pal().comment,
        _ => Color32::from_rgb(color.r, color.g, color.b),
    }
}

struct TabActions {
    select: Option<usize>,
    close: Option<usize>,
    search: bool,
    tool_select: Option<tools::Tool>,
    tool_close: Option<tools::Tool>,
}

#[cfg(test)]
mod completion_tests {
    use super::*;
    use serde_json::json;
    use std::{fs, io};

    #[test]
    fn keyboard_can_choose_a_completion_beyond_the_visible_rows() -> io::Result<()> {
        let project = tempfile::tempdir()?;
        fs::write(project.path().join("main.rs"), "sy")?;
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(project.path(), &ctx);
        app.open_tab(Path::new("main.rs"));
        app.tabs[0].cursor = 2;
        app.completions = (0..12)
            .map(|index| json!({"label": format!("symbol{index}"), "kind": 3}))
            .collect();
        let editor = editor_id(
            app.workspace.as_ref().map(Workspace::root),
            Path::new("main.rs"),
        );

        for key in [Key::ArrowUp, Key::Enter] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 580.0),
                )),
                events: vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                ctx.memory_mut(|memory| memory.request_focus(editor));
                app.shortcuts(ctx);
                app.language_popup(ctx, egui::pos2(200.0, 200.0));
            });
            if key == Key::ArrowUp {
                assert_eq!(app.completion_index, 11);
            }
        }

        assert_eq!(app.tabs[0].text, "symbol11");
        assert!(app.completions.is_empty(), "{:?}", app.completions);
        Ok(())
    }
}
