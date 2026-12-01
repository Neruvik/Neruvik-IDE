use super::*;
use regex::{Regex, RegexBuilder};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

pub const LIMIT: usize = 1000;
const PREVIEW: usize = 80;

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Options {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

pub struct Hit {
    pub path: PathBuf,
    pub position: language::Position,
    pub before: String,
    pub found: String,
    pub after: String,
}

pub enum Event {
    Hits(Vec<Hit>),
    Done { truncated: bool, elapsed: Duration },
}

pub struct Search {
    events: Receiver<Event>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub fn pattern(query: &str, options: Options) -> Result<Regex, regex::Error> {
    let body = if options.regex {
        query.to_owned()
    } else {
        regex::escape(query)
    };
    let body = if options.whole_word {
        format!(r"\b(?:{body})\b")
    } else {
        body
    };
    RegexBuilder::new(&body)
        .case_insensitive(!options.case_sensitive)
        .size_limit(1 << 20)
        .build()
}

pub fn masks(input: &str) -> Vec<String> {
    input
        .split(',')
        .map(|mask| mask.trim().replace('\\', "/").to_lowercase())
        .filter(|mask| !mask.is_empty())
        .collect()
}

pub fn matches_mask(masks: &[String], path: &Path) -> bool {
    if masks.is_empty() {
        return true;
    }
    let full = path.to_string_lossy().replace('\\', "/").to_lowercase();
    let file = full.rsplit('/').next().unwrap_or(&full);
    masks.iter().any(|mask| {
        let target = if mask.contains('/') { &full } else { file };
        glob(mask.as_bytes(), target.as_bytes())
    })
}

fn glob(pattern: &[u8], text: &[u8]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some((b'*', rest)) => (0..=text.len()).any(|skip| glob(rest, &text[skip..])),
        Some((&head, rest)) => text
            .split_first()
            .is_some_and(|(&c, tail)| (head == b'?' || head == c) && glob(rest, tail)),
    }
}

fn search_text(pattern: &Regex, path: &Path, text: &str, hits: &mut Vec<Hit>, room: usize) {
    for (line, content) in text.lines().enumerate() {
        for found in pattern.find_iter(content) {
            if hits.len() >= room {
                return;
            }
            if found.is_empty() {
                continue;
            }
            let before = &content[..found.start()];
            let shown: String = before
                .trim_start()
                .chars()
                .rev()
                .take(PREVIEW / 2)
                .collect();
            hits.push(Hit {
                path: path.to_path_buf(),
                position: language::Position {
                    line,
                    character: before.encode_utf16().count(),
                },
                before: shown.chars().rev().collect(),
                found: found.as_str().chars().take(PREVIEW).collect(),
                after: content[found.end()..].chars().take(PREVIEW).collect(),
            });
        }
    }
}

fn read(path: &Path) -> Option<String> {
    if path.metadata().ok()?.len() > MAX_FILE {
        return None;
    }
    fs::read_to_string(path)
        .ok()
        .filter(|text| !text.contains('\0'))
}

pub fn start(
    root: PathBuf,
    files: Vec<PathBuf>,
    open: HashMap<PathBuf, String>,
    pattern: Regex,
    masks: Vec<String>,
    ctx: Context,
) -> Search {
    let (sender, events) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    std::thread::spawn(move || {
        let started = Instant::now();
        let mut total = 0;
        for path in files {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            if !matches_mask(&masks, &path) {
                continue;
            }
            let Some(text) = open.get(&path).cloned().or_else(|| read(&root.join(&path))) else {
                continue;
            };
            let mut hits = Vec::new();
            search_text(&pattern, &path, &text, &mut hits, LIMIT + 1 - total);
            total += hits.len();
            if !hits.is_empty() && sender.send(Event::Hits(hits)).is_err() {
                return;
            }
            ctx.request_repaint();
            if total > LIMIT {
                break;
            }
        }
        let _ = sender.send(Event::Done {
            truncated: total > LIMIT,
            elapsed: started.elapsed(),
        });
        ctx.request_repaint();
    });
    Search { events, cancel }
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    pub focus: bool,
    pub files: bool,
    pub query: String,
    pub masks: String,
    pub open_tabs: bool,
    pub options: Options,
    pub hits: Vec<Hit>,
    pub paths: Vec<PathBuf>,
    pub selected: usize,
    pub running: Option<Search>,
    pub error: Option<String>,
    pub finished: Option<(bool, Duration)>,
}

impl Panel {
    fn count(&self) -> usize {
        if self.files {
            self.paths.len()
        } else {
            self.hits.len().min(LIMIT)
        }
    }

    fn status(&self, indexing: bool) -> String {
        if let Some(error) = &self.error {
            return error.clone();
        }
        if self.query.trim().is_empty() {
            return if self.files {
                "Wpisz część nazwy lub ścieżki".into()
            } else {
                "Wpisz fragment kodu".into()
            };
        }
        if indexing {
            return "Indeksowanie plików…".into();
        }
        if self.running.is_some() {
            return format!("Wyszukiwanie… {}", self.count());
        }
        match self.finished {
            _ if self.count() == 0 => "Brak wyników".into(),
            Some((truncated, elapsed)) => format!(
                "{}{} · {} ms",
                self.count(),
                if truncated { "+" } else { "" },
                elapsed.as_millis()
            ),
            None => self.count().to_string(),
        }
    }
}

impl App {
    pub(super) fn open_project_search(&mut self, ctx: &Context, query: Option<String>) {
        self.search.open = true;
        self.search.focus = true;
        if let Some(query) = query {
            self.search.query = query;
            self.search.files = false;
        }
        self.restart_search(ctx);
    }

    pub(super) fn restart_search(&mut self, ctx: &Context) {
        let panel = &mut self.search;
        panel.running = None;
        panel.hits.clear();
        panel.paths.clear();
        panel.error = None;
        panel.finished = None;
        panel.selected = 0;
        let Some(workspace) = &self.workspace else {
            return;
        };
        if panel.query.trim().is_empty() {
            return;
        }
        let masks = masks(&panel.masks);
        let candidates: Vec<PathBuf> = if panel.open_tabs {
            self.tabs.iter().map(|tab| tab.relative.clone()).collect()
        } else {
            workspace.files.clone()
        };
        if panel.files {
            let started = Instant::now();
            let query = panel.query.trim().to_lowercase();
            let mut paths: Vec<_> = candidates
                .into_iter()
                .filter(|path| {
                    matches_mask(&masks, path)
                        && path.to_string_lossy().to_lowercase().contains(&query)
                })
                .collect();
            paths.sort_by_cached_key(|path| {
                (
                    !name(path).to_lowercase().starts_with(&query),
                    path.components().count(),
                    path.clone(),
                )
            });
            let truncated = paths.len() > LIMIT;
            paths.truncate(LIMIT);
            panel.paths = paths;
            panel.finished = Some((truncated, started.elapsed()));
            return;
        }
        match pattern(&panel.query, panel.options) {
            Ok(regex) => {
                let open = self
                    .tabs
                    .iter()
                    .map(|tab| (tab.relative.clone(), tab.text.clone()))
                    .collect();
                panel.running = Some(start(
                    workspace.root().to_path_buf(),
                    candidates,
                    open,
                    regex,
                    masks,
                    ctx.clone(),
                ));
            }
            Err(_) => panel.error = Some("Nieprawidłowe wyrażenie regularne".into()),
        }
    }

    fn poll_search(&mut self) {
        let panel = &mut self.search;
        let Some(running) = &panel.running else {
            return;
        };
        loop {
            match running.events.try_recv() {
                Ok(Event::Hits(hits)) => panel.hits.extend(hits),
                Ok(Event::Done { truncated, elapsed }) => {
                    panel.finished = Some((truncated, elapsed));
                    panel.running = None;
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    panel.running = None;
                    return;
                }
            }
        }
    }

    fn open_search_result(&mut self, index: usize) {
        if self.search.files {
            if let Some(path) = self.search.paths.get(index).cloned() {
                self.search.open = false;
                self.open_tab(&path);
            }
        } else if let Some(hit) = self.search.hits.get(index) {
            let (path, position, length) =
                (hit.path.clone(), hit.position, hit.found.chars().count());
            self.search.open = false;
            self.open_at(&path, position);
            self.jump_end = self.jump.map(|start| start + length);
        }
    }

    pub(super) fn project_search(&mut self, ctx: &Context) {
        if !self.search.open {
            return;
        }
        self.poll_search();
        let mut visible = true;
        let mut chosen = None;
        egui::Window::new("Wyszukiwanie w projekcie")
            .open(&mut visible)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 98.0])
            .default_width(720.0)
            .collapsible(false)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(pal().panel)
                    .corner_radius(12.0)
                    .stroke(Stroke::new(1.0_f32, pal().line))
                    .inner_margin(10.0),
            )
            .show(ctx, |ui| chosen = self.search_body(ui, ctx));
        self.search.open &= visible;
        if !self.search.open {
            self.search.running = None;
        }
        if let Some(index) = chosen {
            self.open_search_result(index);
        }
    }

    fn search_body(&mut self, ui: &mut Ui, ctx: &Context) -> Option<usize> {
        let icons = self.icon_atlas.clone();
        let atlas = icons.as_ref();
        let panel = &mut self.search;
        let mut changed = false;
        ui.horizontal(|ui| {
            for (files, label) in [(false, "Kod"), (true, "Pliki")] {
                if ui.selectable_label(panel.files == files, label).clicked()
                    && panel.files != files
                {
                    panel.files = files;
                    panel.focus = true;
                    changed = true;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new(if cfg!(target_os = "macos") {
                        "⌘ Shift F"
                    } else {
                        "Ctrl Shift F"
                    })
                    .size(11.0)
                    .color(pal().muted),
                );
            });
        });
        ui.add_space(6.0);
        let input = ui
            .horizontal(|ui| {
                ui::paint_small_icon(ui, atlas, 1);
                ui.add(
                    egui::TextEdit::singleline(&mut panel.query)
                        .hint_text(if panel.files {
                            "Nazwa pliku lub ścieżka"
                        } else {
                            "Szukany fragment kodu"
                        })
                        .frame(false)
                        .desired_width(f32::INFINITY)
                        .font(if panel.files {
                            FontId::proportional(14.0)
                        } else {
                            FontId::monospace(14.0)
                        }),
                )
            })
            .inner;
        if std::mem::take(&mut panel.focus) {
            input.request_focus();
        }
        changed |= input.changed();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let scope = panel.open_tabs;
            egui::ComboBox::from_id_salt("search-scope")
                .width(130.0)
                .selected_text(if panel.open_tabs {
                    "Otwarte karty"
                } else {
                    "Cały projekt"
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut panel.open_tabs, false, "Cały projekt");
                    ui.selectable_value(&mut panel.open_tabs, true, "Otwarte karty");
                });
            changed |= scope != panel.open_tabs;
            changed |= ui
                .add(
                    egui::TextEdit::singleline(&mut panel.masks)
                        .hint_text("np. *.php")
                        .desired_width(150.0),
                )
                .on_hover_text("Maski plików po przecinku, np. *.php,*.rs")
                .changed();
            if !panel.files {
                let options = &mut panel.options;
                for (flag, label, hint) in [
                    (
                        &mut options.case_sensitive,
                        "Aa",
                        "Uwzględnij wielkość liter",
                    ),
                    (&mut options.whole_word, "W", "Całe słowo"),
                    (&mut options.regex, ".*", "Wyrażenie regularne"),
                ] {
                    if ui
                        .selectable_label(*flag, RichText::new(label).monospace())
                        .on_hover_text(hint)
                        .clicked()
                    {
                        *flag = !*flag;
                        changed = true;
                    }
                }
            }
        });
        ui.separator();
        if changed {
            self.restart_search(ctx);
        }
        let indexing = self
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.indexing.is_some());
        let panel = &mut self.search;
        let count = panel.count();
        panel.selected = panel.selected.min(count.saturating_sub(1));
        let mut scroll = false;
        let mut chosen = None;
        if count > 0 {
            ui.input_mut(|input| {
                if input.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
                    panel.selected = (panel.selected + 1) % count;
                    scroll = true;
                } else if input.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
                    panel.selected = (panel.selected + count - 1) % count;
                    scroll = true;
                }
                if input.key_pressed(Key::Enter) {
                    chosen = Some(panel.selected);
                }
            });
        }
        egui::ScrollArea::vertical()
            .id_salt("project-search-results")
            .max_height(420.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for index in 0..count {
                    let selected = panel.selected == index;
                    let response = if panel.files {
                        let path = &panel.paths[index];
                        ui::TreeStyle { atlas, depth: 0 }.file(
                            ui,
                            path,
                            &path.display().to_string(),
                            selected,
                            None,
                        )
                    } else {
                        hit_row(ui, &panel.hits[index], selected)
                    };
                    if selected && scroll {
                        response.scroll_to_me(Some(egui::Align::Center));
                    }
                    if response.clicked() {
                        chosen = Some(index);
                    }
                }
            });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(panel.status(indexing))
                    .size(11.0)
                    .color(pal().muted),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("Enter otwiera wynik")
                        .size(11.0)
                        .color(pal().muted),
                );
            });
        });
        chosen
    }
}

fn hit_row(ui: &mut Ui, hit: &Hit, selected: bool) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 44.0), egui::Sense::click());
    let file = name(&hit.path);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, &file)
    });
    if selected || response.hovered() {
        ui.painter()
            .rect_filled(rect, 7.0, if selected { pal().active } else { pal().card });
    }
    let painter = ui
        .painter()
        .with_clip_rect(rect.shrink(4.0).intersect(ui.clip_rect()));
    let top = rect.top() + 13.0;
    let (badge, color) = file_badge(&hit.path);
    painter.text(
        egui::pos2(rect.left() + 10.0, top),
        egui::Align2::LEFT_CENTER,
        badge,
        FontId::monospace(10.0),
        color,
    );
    let title = painter.text(
        egui::pos2(rect.left() + 36.0, top),
        egui::Align2::LEFT_CENTER,
        &file,
        FontId::proportional(13.0),
        pal().ink,
    );
    if let Some(folder) = hit.path.parent().filter(|p| !p.as_os_str().is_empty()) {
        painter.text(
            egui::pos2(title.right() + 8.0, top),
            egui::Align2::LEFT_CENTER,
            folder.display().to_string(),
            FontId::proportional(11.0),
            pal().muted,
        );
    }
    painter.text(
        egui::pos2(rect.right() - 10.0, top),
        egui::Align2::RIGHT_CENTER,
        format!("{}:{}", hit.position.line + 1, hit.position.character + 1),
        FontId::proportional(11.0),
        pal().muted,
    );
    let mut job = LayoutJob::default();
    let font = FontId::monospace(12.0);
    let plain = TextFormat::simple(font.clone(), pal().muted);
    job.append(&hit.before, 0.0, plain.clone());
    job.append(
        &hit.found,
        0.0,
        TextFormat {
            background: pal().hover,
            ..TextFormat::simple(font, pal().ink)
        },
    );
    job.append(&hit.after, 0.0, plain);
    let galley = ui.fonts(|fonts| fonts.layout_job(job));
    painter.galley(
        egui::pos2(rect.left() + 36.0, rect.bottom() - 21.0),
        galley,
        pal().ink,
    );
    response.on_hover_text(hit.path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(search: Search) -> (Vec<Hit>, bool) {
        let mut hits = Vec::new();
        loop {
            match search.events.recv_timeout(Duration::from_secs(10)).unwrap() {
                Event::Hits(batch) => hits.extend(batch),
                Event::Done { truncated, .. } => return (hits, truncated),
            }
        }
    }

    #[test]
    fn patterns_follow_the_search_flags() {
        let literal = pattern("a.b", Options::default()).unwrap();
        assert!(literal.is_match("x A.B y"));
        assert!(!literal.is_match("axb"));
        let case = pattern(
            "Product",
            Options {
                case_sensitive: true,
                ..Options::default()
            },
        )
        .unwrap();
        assert!(case.is_match("Product"));
        assert!(!case.is_match("product"));
        let word = pattern(
            "find",
            Options {
                whole_word: true,
                ..Options::default()
            },
        )
        .unwrap();
        assert!(word.is_match("$this->find()"));
        assert!(!word.is_match("finder"));
        let regex = Options {
            regex: true,
            ..Options::default()
        };
        assert!(pattern(r"products_v\d+", regex)
            .unwrap()
            .is_match("products_v3"));
        assert!(pattern("(", regex).is_err());
    }

    #[test]
    fn masks_match_names_and_paths() {
        let list = masks(" *.php, src/*.rs ,");
        assert!(matches_mask(&list, Path::new("app/Search/Product.PHP")));
        assert!(matches_mask(&list, Path::new("src/main.rs")));
        assert!(!matches_mask(&list, Path::new("crates/a/main.rs")));
        assert!(!matches_mask(&list, Path::new("README.md")));
        assert!(matches_mask(&masks(""), Path::new("README.md")));
        assert!(matches_mask(&masks("?ain.rs"), Path::new("main.rs")));
    }

    #[test]
    fn background_search_reads_disk_and_unsaved_tabs() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("src"))?;
        fs::write(root.join("src/a.php"), "<?php\n// ó😺 needle here\n")?;
        fs::write(root.join("src/b.rs"), "fn needle() {}\n")?;
        fs::write(root.join("src/c.php"), "saved text\n")?;
        fs::write(root.join("src/bin.php"), "needle\0")?;
        let files = ["src/a.php", "src/b.rs", "src/c.php", "src/bin.php"].map(PathBuf::from);
        let open = HashMap::from([(PathBuf::from("src/c.php"), "unsaved needle\n".to_owned())]);
        let ctx = Context::default();
        let search = start(
            root.to_path_buf(),
            files.to_vec(),
            open,
            pattern("NEEDLE", Options::default()).unwrap(),
            masks("*.php"),
            ctx,
        );
        let (hits, truncated) = run(search);
        assert!(!truncated);
        let found: Vec<_> = hits.iter().map(|hit| hit.path.clone()).collect();
        assert_eq!(found, ["src/a.php", "src/c.php"].map(PathBuf::from));
        assert_eq!(hits[0].position.line, 1);
        assert_eq!(hits[0].position.character, 7);
        assert_eq!(hits[0].before, "// ó😺 ");
        assert_eq!(hits[0].found, "needle");
        assert_eq!(hits[0].after, " here");
        Ok(())
    }

    #[test]
    fn results_open_the_file_at_the_match() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("src"))?;
        fs::write(
            root.join("src/Search.php"),
            "<?php\n\n$index = 'products_v3';\n",
        )?;
        fs::write(root.join("src/Other.php"), "<?php\n")?;
        let ctx = Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(root, &ctx);
        let deadline = Instant::now() + Duration::from_secs(10);
        while editor
            .workspace
            .as_ref()
            .is_some_and(|workspace| workspace.indexing.is_some())
        {
            assert!(Instant::now() < deadline);
            editor.poll(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }

        editor.open_project_search(&ctx, Some("PRODUCTS_V3".into()));
        while editor.search.running.is_some() {
            assert!(Instant::now() < deadline);
            editor.poll_search();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(editor.search.hits.len(), 1);
        editor.open_search_result(0);
        assert!(!editor.search.open);
        let active = editor.active.expect("result opens a tab");
        assert_eq!(
            editor.tabs[active].relative,
            PathBuf::from("src/Search.php")
        );
        assert_eq!(editor.jump, Some("<?php\n\n$index = '".chars().count()));

        editor.search.files = true;
        editor.search.query = "other".into();
        editor.restart_search(&ctx);
        assert_eq!(editor.search.paths, [PathBuf::from("src/Other.php")]);
        editor.search.open_tabs = true;
        editor.restart_search(&ctx);
        assert!(editor.search.paths.is_empty());
        Ok(())
    }

    #[test]
    fn background_search_stops_at_the_limit() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        fs::write(temp.path().join("many.txt"), "x\n".repeat(LIMIT + 50))?;
        let search = start(
            temp.path().to_path_buf(),
            vec![PathBuf::from("many.txt")],
            HashMap::new(),
            pattern("x", Options::default()).unwrap(),
            Vec::new(),
            Context::default(),
        );
        let (hits, truncated) = run(search);
        assert!(truncated);
        assert_eq!(hits.len(), LIMIT + 1);
        Ok(())
    }
}
