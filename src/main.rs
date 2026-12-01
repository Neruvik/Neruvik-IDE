use eframe::egui::{self, text::LayoutJob, Color32, FontId, TextFormat};
use kern::Project;
use std::{
    fs,
    path::{Path, PathBuf},
};
use syntect::{
    easy::HighlightLines, highlighting::ThemeSet, parsing::SyntaxSet, util::LinesWithEndings,
};

const BASE: Color32 = Color32::from_rgb(23, 25, 34);
const CHROME: Color32 = Color32::from_rgb(39, 43, 56);
const SIDE: Color32 = Color32::from_rgb(33, 37, 48);
const ACCENT: Color32 = Color32::from_rgb(189, 197, 255);

fn file_tree(
    ui: &mut egui::Ui,
    root: &Path,
    entries: &[PathBuf],
    prefix: &Path,
) -> Option<PathBuf> {
    let mut groups = std::collections::BTreeMap::<std::ffi::OsString, Vec<PathBuf>>::new();
    for path in entries {
        if let Ok(rest) = path.strip_prefix(prefix) {
            if let Some(first) = rest.components().next() {
                groups
                    .entry(first.as_os_str().to_os_string())
                    .or_default()
                    .push(path.clone());
            }
        }
    }
    let mut selected = None;
    for (name, paths) in groups {
        let next = prefix.join(&name);
        if paths.len() == 1 && paths[0] == next {
            if ui.selectable_label(false, name.to_string_lossy()).clicked() {
                selected = Some(root.join(&next));
            }
        } else {
            egui::CollapsingHeader::new(name.to_string_lossy())
                .id_salt(&next)
                .show(ui, |ui| {
                    if let Some(path) = file_tree(ui, root, &paths, &next) {
                        selected = Some(path);
                    }
                });
        }
    }
    selected
}

struct Editor {
    project: Option<Project>,
    files: Vec<PathBuf>,
    recent: Vec<PathBuf>,
    query: String,
    file: Option<PathBuf>,
    text: String,
    saved: String,
    error: String,
    scratch_name: String,
    syntaxes: SyntaxSet,
    themes: ThemeSet,
}

impl Editor {
    fn new() -> Self {
        let recent = Self::recent_path()
            .and_then(|p| fs::read(p).ok())
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_default();
        Self {
            project: None,
            files: vec![],
            recent,
            query: String::new(),
            file: None,
            text: String::new(),
            saved: String::new(),
            error: String::new(),
            scratch_name: "scratch.rs".into(),
            syntaxes: SyntaxSet::load_defaults_newlines(),
            themes: ThemeSet::load_defaults(),
        }
    }
    fn recent_path() -> Option<PathBuf> {
        directories::ProjectDirs::from("", "Kern", "Kern")
            .map(|d| d.config_dir().join("recent.json"))
    }
    fn open_project(&mut self, path: &Path) {
        if self.text != self.saved {
            self.error = "Zapisz bieżący plik przed zmianą projektu.".into();
            return;
        }
        match Project::open(path) {
            Ok(project) => {
                self.recent.retain(|p| p != project.root());
                self.recent.insert(0, project.root().to_path_buf());
                self.recent.truncate(20);
                if let Some(path) = Self::recent_path() {
                    if let Some(parent) = path.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    if let Ok(data) = serde_json::to_vec(&self.recent) {
                        let _ = fs::write(path, data);
                    }
                }
                self.files = project.find_files("").unwrap_or_default();
                self.project = Some(project);
                self.file = None;
                self.text.clear();
                self.saved.clear();
                self.error.clear();
            }
            Err(e) => self.error = e.to_string(),
        }
    }
    fn open_file(&mut self, path: PathBuf) {
        if self.text != self.saved {
            self.error = "Zapisz bieżący plik przed otwarciem kolejnego.".into();
            return;
        }
        match fs::read_to_string(&path) {
            Ok(text) => {
                self.saved = text.clone();
                self.text = text;
                self.file = Some(path);
                self.error.clear();
            }
            Err(e) => self.error = e.to_string(),
        }
    }
    fn save(&mut self) {
        if let Some(path) = &self.file {
            match fs::write(path, &self.text) {
                Ok(()) => {
                    self.saved = self.text.clone();
                    self.error.clear();
                }
                Err(e) => self.error = e.to_string(),
            }
        }
    }
}

impl eframe::App for Editor {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if ctx.input(|i| i.viewport().close_requested()) && self.text != self.saved {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.error = "Zapisz bieżący plik przed zamknięciem okna.".into();
        }
        if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) {
            self.save();
        }
        egui::TopBottomPanel::top("title").show(ctx, |ui| {
            ui.set_min_height(42.0);
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.colored_label(ACCENT, egui::RichText::new("◆  Kern").strong().size(17.0));
                ui.label(egui::RichText::new("IDE").weak());
                ui.separator();
                if ui.button("Otwórz projekt").clicked() {
                    if let Some(path) = rfd::FileDialog::new().pick_folder() {
                        self.open_project(&path);
                    }
                }
                if let Some(p) = &self.project {
                    ui.label(p.root().file_name().unwrap_or_default().to_string_lossy());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Zapisz ⌘S").clicked() {
                        self.save();
                    }
                });
            });
        });
        egui::SidePanel::left("rail")
            .resizable(false)
            .exact_width(77.0)
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(29, 32, 42))
                    .inner_margin(6.0),
            )
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(10.0);
                    ui.colored_label(ACCENT, "▣");
                    ui.small("Projekt");
                });
            });
        egui::SidePanel::left("project")
            .default_width(250.0)
            .frame(egui::Frame::new().fill(SIDE).inner_margin(10.0))
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new("PROJEKT")
                        .size(12.0)
                        .strong()
                        .color(Color32::GRAY),
                );
                ui.add_space(10.0);
                if self.project.is_none() {
                    ui.label("Ostatnie projekty");
                    for path in self.recent.clone() {
                        if ui.button(path.display().to_string()).clicked() {
                            self.open_project(&path);
                        }
                    }
                } else {
                    ui.add(egui::TextEdit::singleline(&mut self.query).hint_text("Szukaj plików"));
                    if ui.button("Odśwież pliki").clicked() {
                        if let Some(p) = &self.project {
                            match p.find_files("") {
                                Ok(f) => self.files = f,
                                Err(e) => self.error = e.to_string(),
                            }
                        }
                    }
                    ui.separator();
                    ui.label("SCRATCHES");
                    ui.horizontal(|ui| {
                        ui.text_edit_singleline(&mut self.scratch_name);
                        if ui.button("+").clicked() {
                            if self.text != self.saved {
                                self.error =
                                    "Zapisz bieżący plik przed utworzeniem scratcha.".into();
                                return;
                            }
                            if let Some(p) = &self.project {
                                match p.create_scratch(&self.scratch_name) {
                                    Ok(path) => {
                                        self.open_file(path);
                                    }
                                    Err(e) => self.error = e.to_string(),
                                }
                            }
                        }
                    });
                    if let Some(p) = &self.project {
                        let scratch_dir = p.root().join(".kern/scratches");
                        if let Ok(entries) = fs::read_dir(scratch_dir) {
                            let paths: Vec<_> = entries
                                .flatten()
                                .map(|e| e.path())
                                .filter(|p| p.is_file())
                                .collect();
                            for path in paths {
                                if ui
                                    .button(path.file_name().unwrap_or_default().to_string_lossy())
                                    .clicked()
                                {
                                    self.open_file(path);
                                }
                            }
                        }
                    }
                    ui.separator();
                    ui.label("PLIKI");
                    let query = self.query.to_lowercase();
                    let root = self
                        .project
                        .as_ref()
                        .map(|p| p.root().to_path_buf())
                        .unwrap_or_default();
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        let files: Vec<_> = self
                            .files
                            .iter()
                            .filter(|p| p.to_string_lossy().to_lowercase().contains(&query))
                            .cloned()
                            .collect();
                        if let Some(path) = file_tree(ui, &root, &files, Path::new("")) {
                            self.open_file(path);
                        }
                    });
                }
            });
        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if !self.error.is_empty() {
                    ui.colored_label(Color32::LIGHT_RED, &self.error);
                } else {
                    ui.label(if self.text != self.saved {
                        "Niezapisane zmiany"
                    } else {
                        "Gotowe"
                    });
                }
            });
        });
        egui::CentralPanel::default().show(ctx, |ui| {
            if let Some(path) = &self.file {
                egui::Frame::new()
                    .fill(SIDE)
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ui.colored_label(
                            ACCENT,
                            format!(
                                "{}{}",
                                path.file_name().unwrap_or_default().to_string_lossy(),
                                if self.text != self.saved { "  ●" } else { "" }
                            ),
                        );
                    });
                ui.add_space(5.0);
                ui.label(
                    egui::RichText::new(path.display().to_string())
                        .small()
                        .weak(),
                );
                ui.separator();
                let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
                let syntax = self
                    .syntaxes
                    .find_syntax_by_extension(ext)
                    .unwrap_or_else(|| self.syntaxes.find_syntax_plain_text());
                let theme = &self.themes.themes["base16-ocean.dark"];
                let mut layouter = |ui: &egui::Ui, text: &str, wrap_width: f32| {
                    let mut highlighter = HighlightLines::new(syntax, theme);
                    let mut job = LayoutJob::default();
                    for line in LinesWithEndings::from(text) {
                        if let Ok(regions) = highlighter.highlight_line(line, &self.syntaxes) {
                            for (style, part) in regions {
                                job.append(
                                    part,
                                    0.0,
                                    TextFormat {
                                        font_id: FontId::monospace(14.0),
                                        color: Color32::from_rgb(
                                            style.foreground.r,
                                            style.foreground.g,
                                            style.foreground.b,
                                        ),
                                        ..Default::default()
                                    },
                                );
                            }
                        }
                    }
                    job.wrap.max_width = wrap_width;
                    ui.fonts(|f| f.layout_job(job))
                };
                egui::ScrollArea::both().show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.text)
                            .font(FontId::monospace(14.0))
                            .desired_width(f32::INFINITY)
                            .desired_rows(40)
                            .layouter(&mut layouter),
                    );
                });
            } else {
                ui.heading("Kern IDE");
                ui.label("Otwórz projekt i wybierz plik z panelu po lewej.");
            }
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([800.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Kern IDE",
        options,
        Box::new(|cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.panel_fill = BASE;
            visuals.window_fill = CHROME;
            visuals.extreme_bg_color = BASE;
            visuals.widgets.noninteractive.bg_fill = CHROME;
            visuals.selection.bg_fill = Color32::from_rgb(83, 95, 148);
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(Editor::new()))
        }),
    )
}
