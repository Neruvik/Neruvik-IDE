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

pub(super) struct Console {
    pub(super) query: String,
    name: String,
    pub(super) response: String,
    pub(super) status: String,
    history: VecDeque<String>,
}

impl Default for Console {
    fn default() -> Self {
        Self {
            query: EXAMPLES[0].1.into(),
            name: String::new(),
            response: String::new(),
            status: String::new(),
            history: VecDeque::new(),
        }
    }
}

impl Console {
    pub(super) fn show(&mut self, ui: &mut Ui, root: Option<&Path>, busy: bool) -> Option<String> {
        let run = if ui.available_width() >= 710.0 {
            ui.columns(2, |columns| {
                let run = self.request(&mut columns[0], root, busy);
                self.response(&mut columns[1]);
                run
            })
        } else {
            let run = self.request(ui, root, busy);
            self.response(ui);
            run
        };
        run.then(|| self.query.clone())
    }

    fn request(&mut self, ui: &mut Ui, root: Option<&Path>, busy: bool) -> bool {
        card(ui, |ui| {
            section_title(ui, &t!("es_rest.request"));
            ui.add(
                crate::theme::textarea(&mut self.query)
                    .font(egui::TextStyle::Monospace)
                    .hint_text("GET /_cluster/health")
                    .desired_rows(12)
                    .desired_width(f32::INFINITY),
            );
            let run = ui
                .add_enabled_ui(!busy, |ui| primary(ui, &t!("es_rest.run")).clicked())
                .inner;
            if let Some(root) = root {
                self.library(ui, root);
            }
            run
        })
    }

    fn response(&self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                section_title(ui, &t!("es_rest.response"));
                if !self.response.is_empty() && ui.button(t!("common.copy")).clicked() {
                    ui.ctx().copy_text(self.response.clone());
                }
            });
            ui.label(RichText::new(&self.status).color(pal().muted));
            if self.response.is_empty() {
                ui.label(t!("es_rest.response_empty"));
            } else {
                egui::ScrollArea::both()
                    .id_salt("elastic-rest-response")
                    .max_height(510.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(&self.response).monospace())
                                .selectable(true)
                                .extend(),
                        );
                    });
            }
        });
    }

    fn library(&mut self, ui: &mut Ui, root: &Path) {
        ui.separator();
        section_title(ui, &t!("es_rest.library"));
        ui.horizontal_wrapped(|ui| {
            ui.add(field(&mut self.name, &t!("es_rest.query_name"), 150.0));
            if ui.button(t!("es_rest.save_es")).clicked() {
                self.status = save_query(root, self.name.trim(), &self.query)
                    .err()
                    .unwrap_or_else(|| t!("es_rest.saved").into_owned());
            }
        });
        egui::CollapsingHeader::new(t!("es_rest.saved_queries"))
            .id_salt("es_saved_queries")
            .show(ui, |ui| {
                let paths = saved_queries(root);
                if paths.is_empty() {
                    ui.label(t!("es_rest.no_saved"));
                }
                for path in paths {
                    let label = path.file_name().unwrap_or_default().to_string_lossy();
                    if ui.button(label).clicked() {
                        match fs::read_to_string(&path) {
                            Ok(query) => self.query = query,
                            Err(error) => {
                                self.status = t!("es_rest.read_error", error = error).into_owned();
                            }
                        }
                    }
                }
            });
        egui::CollapsingHeader::new(t!("es_rest.history"))
            .id_salt("es_session_history")
            .show(ui, |ui| {
                if self.history.is_empty() {
                    ui.label(t!("es_rest.no_history"));
                }
                for query in &self.history {
                    let label = query.trim().lines().next().unwrap_or_default();
                    if ui.add(egui::Button::new(label).truncate()).clicked() {
                        self.query.clone_from(query);
                    }
                }
            });
        egui::CollapsingHeader::new(t!("es_rest.examples"))
            .id_salt("es_examples")
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (id, query) in EXAMPLES {
                        if ui.button(example_title(id)).clicked() {
                            self.query = query.into();
                        }
                    }
                });
            });
    }

    pub(super) fn record(&mut self, query: String) {
        self.history.retain(|entry| entry != &query);
        self.history.push_front(query);
        self.history.truncate(20);
        self.response.clear();
        self.status = t!("es_rest.running").into_owned();
    }
}

fn save_query(root: &Path, name: &str, query: &str) -> Result<(), String> {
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

fn saved_queries(root: &Path) -> Vec<PathBuf> {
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
            response: "old".into(),
            ..Console::default()
        };
        for index in 0..25 {
            console.record(format!("GET /index{index}"));
        }
        console.record("GET /index20".into());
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
        assert_eq!(console.response, "");
    }

    #[test]
    fn examples_parse_as_queries() {
        for (_, query) in EXAMPLES {
            assert!(crate::elasticsearch::parse_query(query).is_ok(), "{query}");
        }
    }
}
