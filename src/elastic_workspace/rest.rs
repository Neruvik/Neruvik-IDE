use super::{card, field, primary, section_title};
use crate::{pal, MAX_FILE};
use egui::{RichText, Ui};
use std::collections::VecDeque;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

const EXAMPLES: [(&str, &str); 4] = [
    ("cluster_health", "GET /_cluster/health"),
    ("nodes", "GET /_cat/nodes?format=json"),
    ("indices", "GET /_cat/indices?format=json"),
    ("aliases", "GET /_cat/aliases?format=json"),
];

fn example_title(id: &str) -> String {
    t!(format!("es_rest.example.{id}")).into_owned()
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Library {
    #[default]
    Examples,
    Saved,
    History,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum ResponseTab {
    #[default]
    Json,
    Curl,
    Headers,
}

pub(super) struct Console {
    method: reqwest::Method,
    path: String,
    body: String,
    name: String,
    pub(super) status: String,
    history: VecDeque<String>,
    response: Option<crate::elasticsearch::HttpResponse>,
    curl: String,
    library: Library,
    tab: ResponseTab,
}

impl Default for Console {
    fn default() -> Self {
        Self {
            method: reqwest::Method::GET,
            path: "/_cluster/health".into(),
            body: String::new(),
            name: String::new(),
            status: String::new(),
            history: VecDeque::new(),
            response: None,
            curl: String::new(),
            library: Library::default(),
            tab: ResponseTab::default(),
        }
    }
}

impl Console {
    pub(super) fn set_query(&mut self, query: &str) -> Result<(), String> {
        (self.method, self.path, self.body) = crate::elasticsearch::parse_query(query)?;
        Ok(())
    }

    fn query(&self) -> String {
        format!("{} {}\n{}", self.method, self.path.trim(), self.body)
    }

    pub(super) fn show(&mut self, ui: &mut Ui, root: Option<&Path>, busy: bool) -> Option<String> {
        let run = if ui.available_width() >= 720.0 {
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(215.0, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| self.library(ui, root),
                );
                ui.vertical(|ui| {
                    let run = self.request(ui, root, busy);
                    self.response(ui);
                    run
                })
                .inner
            })
            .inner
        } else {
            self.library(ui, root);
            let run = self.request(ui, root, busy);
            self.response(ui);
            run
        };
        run.then(|| self.query())
    }

    fn request(&mut self, ui: &mut Ui, root: Option<&Path>, busy: bool) -> bool {
        card(ui, |ui| {
            section_title(ui, &t!("es_rest.request"));
            let run = ui
                .horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("elastic-rest-method")
                        .selected_text(self.method.as_str())
                        .show_ui(ui, |ui| {
                            for method in [
                                reqwest::Method::GET,
                                reqwest::Method::POST,
                                reqwest::Method::PUT,
                                reqwest::Method::DELETE,
                                reqwest::Method::HEAD,
                            ] {
                                let name = method.as_str().to_owned();
                                ui.selectable_value(&mut self.method, method, name);
                            }
                        });
                    let width = (ui.available_width() - 115.0).clamp(170.0, 740.0);
                    ui.add(field(&mut self.path, "/_cluster/health", width));
                    ui.add_enabled_ui(!busy, |ui| primary(ui, &t!("es_rest.run")))
                        .inner
                        .clicked()
                })
                .inner;
            ui.add(
                crate::theme::textarea(&mut self.body)
                    .font(egui::TextStyle::Monospace)
                    .hint_text(t!("es_rest.body"))
                    .desired_rows(5)
                    .desired_width(f32::INFINITY),
            );
            if let Some(root) = root {
                ui.horizontal_wrapped(|ui| {
                    ui.add(field(&mut self.name, &t!("es_rest.query_name"), 150.0));
                    if ui.button(t!("es_rest.save_es")).clicked() {
                        self.status = save_query(root, self.name.trim(), &self.query())
                            .err()
                            .unwrap_or_else(|| t!("es_rest.saved").into_owned());
                    }
                });
            }
            run
        })
    }

    fn response(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                section_title(ui, &t!("es_rest.response"));
                ui.label(RichText::new(&self.status).color(pal().muted));
            });
            let Some(response) = &self.response else {
                ui.label(t!("es_rest.response_empty"));
                return;
            };
            ui.horizontal(|ui| {
                for (tab, label) in [
                    (ResponseTab::Json, "JSON".into()),
                    (ResponseTab::Curl, "cURL".into()),
                    (ResponseTab::Headers, t!("es_rest.headers")),
                ] {
                    ui.selectable_value(&mut self.tab, tab, label);
                }
            });
            match self.tab {
                ResponseTab::Json => super::copyable_text(ui, "rest-json", &response.body),
                ResponseTab::Curl => super::copyable_text(ui, "rest-curl", &self.curl),
                ResponseTab::Headers => {
                    let headers = response
                        .headers
                        .iter()
                        .map(|(key, value)| format!("{key}: {value}"))
                        .collect::<Vec<_>>()
                        .join("\n");
                    super::copyable_text(ui, "rest-headers", &headers);
                }
            }
        });
    }

    fn library(&mut self, ui: &mut Ui, root: Option<&Path>) {
        let query = card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (tab, label) in [
                    (Library::Examples, t!("es_rest.examples")),
                    (Library::Saved, t!("es_rest.saved_short")),
                    (Library::History, t!("es_rest.history_short")),
                ] {
                    ui.selectable_value(&mut self.library, tab, label);
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("elastic-rest-library")
                .max_height(380.0)
                .show(ui, |ui| match self.library {
                    Library::Examples => EXAMPLES.iter().find_map(|(id, query)| {
                        ui.button(example_title(id))
                            .on_hover_text(*query)
                            .clicked()
                            .then(|| (*query).into())
                    }),
                    Library::Saved => {
                        let paths = root.map_or_default(saved_queries);
                        if paths.is_empty() {
                            ui.label(t!("es_rest.no_saved"));
                        }
                        paths.iter().find_map(|path| {
                            let label = path.file_name().unwrap_or_default().to_string_lossy();
                            if ui.add(egui::Button::new(label).truncate()).clicked() {
                                match read_query(path) {
                                    Ok(query) => return Some(query),
                                    Err(error) => {
                                        self.status =
                                            t!("es_rest.read_error", error = error).into_owned();
                                    }
                                }
                            }
                            None
                        })
                    }
                    Library::History => {
                        if self.history.is_empty() {
                            ui.label(t!("es_rest.no_history"));
                        }
                        self.history.iter().find_map(|query| {
                            let label = query.trim().lines().next().unwrap_or_default();
                            ui.add(egui::Button::new(label).truncate())
                                .clicked()
                                .then(|| query.clone())
                        })
                    }
                })
                .inner
        });
        if let Some(query) = query {
            if let Err(error) = self.set_query(&query) {
                self.status = error;
            }
        }
    }

    pub(super) fn complete(&mut self, response: crate::elasticsearch::HttpResponse, elapsed: u128) {
        self.status = format!("HTTP {} · {elapsed} ms", response.code);
        self.response = Some(response);
    }

    pub(super) fn record(&mut self, query: String, curl: String) {
        record_history(&mut self.history, query);
        self.response = None;
        self.curl = curl;
        self.status = t!("es_rest.running").into_owned();
    }
}

pub(super) fn record_history(history: &mut VecDeque<String>, query: String) {
    history.retain(|entry| entry != &query);
    history.push_front(query);
    history.truncate(20);
}

pub(super) fn read_query(path: &Path) -> io::Result<String> {
    use std::io::Read as _;

    let mut query = String::new();
    fs::File::open(path)?
        .take(MAX_FILE + 1)
        .read_to_string(&mut query)?;
    if query.len() as u64 > MAX_FILE {
        return Err(io::Error::other(t!("es_rest.error.too_large").into_owned()));
    }
    Ok(query)
}

pub(super) fn save_query(root: &Path, name: &str, query: &str) -> Result<(), String> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
    {
        return Err(t!("es_rest.error.name").into_owned());
    }
    crate::elasticsearch::parse_query(query)?;
    if query.len() as u64 > MAX_FILE {
        return Err(t!("es_rest.error.too_large").into_owned());
    }
    let directory = root.join(".neruvik/elasticsearch");
    match fs::symlink_metadata(&directory) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(t!("es_rest.error.directory").into_owned()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(&directory).map_err(|error| error.to_string())?;
        }
        Err(error) => return Err(error.to_string()),
    }
    let path = directory.join(format!("{name}.es"));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| error.to_string())?;
    if let Err(error) = file.write_all(query.as_bytes()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error.to_string());
    }
    Ok(())
}

pub(super) fn saved_queries(root: &Path) -> Vec<PathBuf> {
    let directory = root.join(".neruvik/elasticsearch");
    if !fs::symlink_metadata(&directory).is_ok_and(|meta| meta.is_dir()) {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension().is_some_and(|ext| ext == "es")
                && fs::symlink_metadata(path)
                    .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_FILE)
        })
        .collect();
    paths.sort_unstable();
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUERY: &str = "GET /_cluster/health";

    fn max_file() -> usize {
        usize::try_from(MAX_FILE).expect("the limit fits in memory")
    }

    fn names(paths: &[PathBuf]) -> Vec<String> {
        paths
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn names_must_be_letters_digits_dashes_or_underscores() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let refused = Err(t!("es_rest.error.name").into_owned());
        for name in ["", "../escape", "a b", "dir/name", "name.es"] {
            assert_eq!(save_query(temp.path(), name, QUERY), refused, "{name:?}");
        }
        assert!(!temp.path().join(".neruvik").exists());
        Ok(())
    }

    #[test]
    fn a_saved_query_is_listed_and_kept_as_written() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir(temp.path().join(".neruvik"))?;
        save_query(temp.path(), "zdrowie_klastra-1", QUERY).unwrap();
        save_query(temp.path(), "aliases", "GET /_cat/aliases").unwrap();
        let saved = saved_queries(temp.path());
        assert_eq!(names(&saved), ["aliases.es", "zdrowie_klastra-1.es"]);
        assert_eq!(fs::read_to_string(&saved[1])?, QUERY);
        Ok(())
    }

    #[test]
    fn saving_never_overwrites_a_query() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir(temp.path().join(".neruvik"))?;
        save_query(temp.path(), "health", QUERY).unwrap();
        assert!(save_query(temp.path(), "health", "GET /_cat/nodes").is_err());
        let path = temp.path().join(".neruvik/elasticsearch/health.es");
        assert_eq!(fs::read_to_string(path)?, QUERY);
        Ok(())
    }

    #[test]
    fn invalid_or_large_queries_are_not_saved() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir(temp.path().join(".neruvik"))?;
        assert!(save_query(temp.path(), "empty", "").is_err());
        let large = format!("POST /_search\n{}", " ".repeat(max_file()));
        assert_eq!(
            save_query(temp.path(), "large", &large),
            Err(t!("es_rest.error.too_large").into_owned())
        );
        assert_eq!(saved_queries(temp.path()), Vec::<PathBuf>::new());
        Ok(())
    }

    #[test]
    fn a_file_in_place_of_the_folder_is_refused() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir(temp.path().join(".neruvik"))?;
        fs::write(temp.path().join(".neruvik/elasticsearch"), "")?;
        assert_eq!(
            save_query(temp.path(), "health", QUERY),
            Err(t!("es_rest.error.directory").into_owned())
        );
        assert_eq!(saved_queries(temp.path()), Vec::<PathBuf>::new());
        Ok(())
    }

    #[test]
    fn only_small_es_files_are_listed() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let directory = temp.path().join(".neruvik/elasticsearch");
        fs::create_dir_all(directory.join("folder.es"))?;
        fs::write(directory.join("notes.txt"), QUERY)?;
        fs::write(directory.join("b.es"), QUERY)?;
        fs::write(directory.join("a.es"), QUERY)?;
        fs::write(directory.join("huge.es"), vec![b' '; max_file() + 1])?;
        assert_eq!(names(&saved_queries(temp.path())), ["a.es", "b.es"]);
        Ok(())
    }

    #[test]
    fn history_keeps_the_last_twenty_distinct_queries() {
        let mut console = Console {
            ..Console::default()
        };
        for index in 0..25 {
            record_history(&mut console.history, format!("GET /index{index}"));
        }
        record_history(&mut console.history, "GET /index20".into());
        assert_eq!(console.history.len(), 20);
        assert_eq!(console.history[0], "GET /index20");
        assert_eq!(console.history[1], "GET /index24");
        assert_eq!(
            console
                .history
                .iter()
                .filter(|query| *query == "GET /index20")
                .count(),
            1
        );
        assert!(console.response.is_none());
    }

    #[test]
    fn examples_parse_as_queries() {
        for (_, query) in EXAMPLES {
            assert!(crate::elasticsearch::parse_query(query).is_ok(), "{query}");
        }
    }
}
