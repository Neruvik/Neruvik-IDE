use super::{App, Context, Path, PathBuf, RichText, caption, fs, io, pal, workspace};
use crate::button::{ActionButton, IconButton};
use crate::dialog::{Answer, Confirm};
use crate::empty_state::EmptyState;
use crate::i18n::plural;
use crate::list_row::ListRow;
use crate::text_field::TextField;
use crate::theme::{control, row, text};
use crate::tool_window::{self, ToolWindow};
use crate::ui::menu_icons::MenuIcon;
use crate::ui::parts;
use egui::{Align, FontId, Layout, Sense, TextFormat, Ui, UiBuilder, vec2};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

const DIR: &str = ".neruvik/shelves";

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Shelf {
    pub name: String,
    pub created: u64,
    pub active: Option<PathBuf>,
    pub files: Vec<Entry>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Entry {
    pub path: PathBuf,
    pub text: String,
    pub base: String,
    pub cursor: usize,
}

pub struct Stored {
    pub file: PathBuf,
    pub shelf: Shelf,
}

#[derive(Debug, PartialEq)]
pub enum Restore {
    Open {
        path: PathBuf,
        text: Option<String>,
        cursor: usize,
    },
    Conflict {
        path: PathBuf,
        copy: PathBuf,
        cursor: usize,
    },
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs())
}

pub fn list(root: &Path) -> Vec<Stored> {
    let mut shelves: Vec<Stored> = fs::read_dir(root.join(DIR))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|file| {
            let shelf = workspace::read_json(&file).ok()?;
            Some(Stored { file, shelf })
        })
        .collect();
    shelves.sort_by_key(|stored| std::cmp::Reverse(stored.shelf.created));
    shelves
}

fn slug(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "polka".into()
    } else {
        slug.chars().take(40).collect()
    }
}

pub fn save(root: &Path, shelf: &Shelf) -> io::Result<PathBuf> {
    let dir = root.join(DIR);
    fs::create_dir_all(&dir)?;
    let stem = format!("{}-{}", shelf.created, slug(&shelf.name));
    let mut file = dir.join(format!("{stem}.json"));
    let mut index = 2;
    while file.exists() {
        file = dir.join(format!("{stem}-{index}.json"));
        index += 1;
    }
    workspace::write_json(&file, shelf)?;
    Ok(file)
}

pub fn delete(stored: &Stored) -> io::Result<()> {
    fs::remove_file(&stored.file)?;
    let copies = stored.file.with_extension("");
    if copies.is_dir() {
        fs::remove_dir_all(copies)?;
    }
    Ok(())
}

pub fn plan(
    root: &Path,
    stored: &Stored,
    open: impl Fn(&Path) -> Option<String>,
) -> io::Result<Vec<Restore>> {
    let mut steps = Vec::new();
    for entry in &stored.shelf.files {
        if entry.path.is_absolute()
            || entry
                .path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            continue;
        }
        let disk = crate::FileText::read(&root.join(&entry.path))
            .ok()
            .map(|file| file.text);
        let edited = entry.text != entry.base;
        let open_differs = open(&entry.path).is_some_and(|current| current != entry.text);
        let disk_moved = disk.as_ref().is_none_or(|disk| *disk != entry.base);
        if open_differs || (edited && disk_moved) || disk.is_none() {
            let copy = stored.file.with_extension("").join(&entry.path);
            if let Some(parent) = copy.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&copy, &entry.text)?;
            let copy = copy
                .strip_prefix(root)
                .map_or(copy.clone(), Path::to_path_buf);
            steps.push(Restore::Conflict {
                path: entry.path.clone(),
                copy,
                cursor: entry.cursor,
            });
        } else {
            steps.push(Restore::Open {
                path: entry.path.clone(),
                text: disk
                    .is_some_and(|disk| disk != entry.text)
                    .then(|| entry.text.clone()),
                cursor: entry.cursor,
            });
        }
    }
    Ok(steps)
}

fn date(seconds: u64) -> String {
    let days = i64::try_from(seconds / 86_400).unwrap_or(i64::MAX);
    let (hour, minute) = (seconds % 86_400 / 3600, seconds % 3600 / 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

impl App {
    pub(super) fn open_shelves(&mut self) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        self.shelves = list(workspace.root());
        self.shelves_open = true;
    }

    fn shelve(&mut self) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        if self.tabs.is_empty() {
            return;
        }
        if self
            .tabs
            .iter()
            .any(|tab| tab.saving() || tab.pending_save.is_some())
        {
            self.status = t!("app.status.saving").into_owned();
            return;
        }
        if self.closing != crate::Closing::No {
            return;
        }
        let created = now();
        let name = match self.shelf_name.trim() {
            "" => t!("shelves.default_name", date = date(created)).into_owned(),
            name => name.to_owned(),
        };
        let shelf = Shelf {
            name,
            created,
            active: self.active.map(|index| self.tabs[index].relative.clone()),
            files: self
                .tabs
                .iter()
                .map(|tab| Entry {
                    path: tab.relative.clone(),
                    text: tab.text.clone(),
                    base: tab.saved.clone(),
                    cursor: tab.view.cursor,
                })
                .collect(),
        };
        match save(&root, &shelf) {
            Ok(_) => {
                self.remove_files(0..self.tabs.len());
                self.shelf_name.clear();
                self.status = t!(
                    "shelves.status.shelved",
                    count = plural("common.files", shelf.files.len())
                )
                .into_owned();
                self.shelves = list(&root);
            }
            Err(error) => self.status = t!("shelves.status.error", error = error).into_owned(),
        }
    }

    fn unshelve(&mut self, index: usize) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let Some(stored) = self.shelves.get(index) else {
            return;
        };
        let tabs = &self.tabs;
        let steps = match plan(&root, stored, |path| {
            tabs.iter()
                .find(|tab| tab.relative == path && tab.dirty())
                .map(|tab| tab.text.clone())
        }) {
            Ok(steps) => steps,
            Err(error) => {
                self.status = t!("shelves.status.error", error = error).into_owned();
                return;
            }
        };
        let active = stored.shelf.active.clone();
        let mut conflicts = 0;
        let mut failed = Vec::new();
        let mut focus = None;
        for step in steps {
            let (path, opened, cursor) = match step {
                Restore::Open { path, text, cursor } => {
                    let opened = self.load_tab(&path);
                    if opened
                        && let (Some(text), Some(tab)) =
                            (text, self.active.map(|index| &mut self.tabs[index]))
                    {
                        tab.text = text;
                        tab.changes += 1;
                        tab.view.highlight = None;
                    }
                    (path, opened, cursor)
                }
                Restore::Conflict { path, copy, cursor } => {
                    conflicts += 1;
                    (path, self.load_tab(&copy), cursor)
                }
            };
            if !opened {
                failed.push(std::mem::take(&mut self.status));
            }
            if let Some(index) = self.active.filter(|_| opened) {
                let tab = &mut self.tabs[index];
                tab.view.cursor = cursor.min(tab.text.chars().count());
                if active.as_ref() == Some(&path) {
                    focus = Some(index);
                }
            }
        }
        if let Some(index) = focus {
            self.select(index);
            let tab = &mut self.tabs[index];
            tab.jump_to(tab.view.cursor);
            self.focus_editor = true;
        }
        self.persist_session();
        self.status = if conflicts == 0 {
            t!("shelves.status.restored").into_owned()
        } else {
            t!(
                "shelves.status.restored_conflicts",
                n = conflicts,
                dir = DIR
            )
            .into_owned()
        };
        if !failed.is_empty() {
            self.status = t!(
                "shelves.status.not_opened",
                status = self.status,
                files = failed.join("; ")
            )
            .into_owned();
        }
    }

    /// The name of a new shelf, and the button that makes it. True when that was pressed.
    fn shelve_row(&mut self, ui: &mut Ui) -> bool {
        let files = self.tabs.len();
        let label = t!("shelves.shelve", count = plural("common.files", files));
        let button = ActionButton::primary(label).enabled(files > 0);
        ui.horizontal(|ui| {
            ui.add(
                TextField::new(&mut self.shelf_name)
                    .hint(t!("shelves.name.hint"))
                    .width(ui.available_width() - button.width(ui).ceil() - control::GAP),
            );
            ui.add(button)
                .on_hover_text(t!("shelves.shelve.tooltip"))
                .clicked()
        })
        .inner
    }

    /// Asks before a shelf is deleted, whose changes are nowhere else. The one to delete.
    fn confirm_delete(&mut self, ctx: &Context) -> Option<usize> {
        let index = self.shelf_to_delete?;
        let Some(stored) = self.shelves.get(index) else {
            self.shelf_to_delete = None;
            return None;
        };
        let title = t!("shelves.delete.title", name = stored.shelf.name);
        let answer = Confirm::new("delete-shelf", title, t!("shelves.delete"))
            .danger()
            .show(ctx, |ui| {
                ui.label(RichText::new(t!("shelves.delete.text")).color(pal().muted));
            })?;
        self.shelf_to_delete = None;
        (answer == Answer::Confirm).then_some(index)
    }

    pub(super) fn shelves_window(&mut self, ctx: &Context) {
        if !self.shelves_open {
            return;
        }
        let mut open = true;
        let mut shelve = false;
        let mut restore = None;
        let mut remove: Option<usize> = None;
        let window = ToolWindow::new("shelves", t!("shelves.title"), 560.0);
        let window = if self.shelves.is_empty() {
            window
        } else {
            window.beside(self.shelves.len().to_string())
        };
        window.show(ctx, &mut open, |ui| {
            shelve = self.shelve_row(ui);
            tool_window::rule(ui);
            if self.shelves.is_empty() {
                EmptyState::new(MenuIcon::Shelves, t!("shelves.none"))
                    .about(t!("shelves.empty"))
                    .inline()
                    .show(ui);
                return;
            }
            caption(ui, &t!("shelves.saved_caption"));
            egui::ScrollArea::vertical()
                .id_salt("shelves")
                .max_height(LIST)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (index, stored) in self.shelves.iter().enumerate() {
                        match shelf_row(ui, index, &stored.shelf) {
                            Some(Click::Restore) => restore = Some(index),
                            Some(Click::Delete) => self.shelf_to_delete = Some(index),
                            None => {}
                        }
                    }
                });
        });
        remove = self.confirm_delete(ctx).or(remove);
        if shelve {
            self.shelve();
        }
        if let Some(index) = restore {
            self.unshelve(index);
            open = false;
        }
        if let Some(index) = remove {
            if let Err(error) = delete(&self.shelves[index]) {
                self.status = t!("shelves.status.error", error = error).into_owned();
            }
            if let Some(workspace) = &self.workspace {
                self.shelves = list(workspace.root());
            }
        }
        self.shelves_open = open;
    }
}

/// The height of the list of shelves, before it scrolls.
const LIST: f32 = 280.0;

enum Click {
    Restore,
    Delete,
}

fn shelf_row(ui: &mut Ui, index: usize, shelf: &Shelf) -> Option<Click> {
    let look = ListRow::new().height(row::TALL).sense(Sense::hover());
    let (rect, _) = look.show(ui, &shelf.name);
    let mut line = ui.new_child(
        UiBuilder::new()
            .id_salt(("shelf", index))
            .max_rect(rect.shrink2(vec2(row::PADDING, 0.0)))
            .layout(Layout::right_to_left(Align::Center)),
    );
    let mut click = None;
    let delete = IconButton::new(MenuIcon::Trash, t!("shelves.delete")).row();
    if line.add(delete).clicked() {
        click = Some(Click::Delete);
    }
    let restore = ActionButton::secondary(t!("shelves.unshelve")).row();
    if line.add(restore).clicked() {
        click = Some(Click::Restore);
    }
    let changed = |entry: &&Entry| entry.text != entry.base;
    let about = t!(
        "shelves.summary",
        date = date(shelf.created),
        count = plural("common.files", shelf.files.len()),
        edited = shelf.files.iter().filter(changed).count()
    );
    let room = line.available_width();
    for (content, size, color, y) in [
        (shelf.name.as_str(), text::BODY, pal().ink, -8.0),
        (&*about, text::SMALL, pal().muted, 9.0),
    ] {
        let format = TextFormat::simple(FontId::proportional(size), color);
        let shown = parts::text(ui, content, format, room);
        let left = rect.left() + row::PADDING;
        parts::paint_text(ui, &shown, left, rect.center().y + y);
    }
    click
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, text: &str, base: &str) -> Entry {
        Entry {
            path: path.into(),
            text: text.into(),
            base: base.into(),
            cursor: 1,
        }
    }

    #[test]
    fn shelves_round_trip_newest_first() {
        let temp = tempfile::tempdir().unwrap();
        for (created, name) in [(10, "Stara"), (20, "Nowa półka!")] {
            let shelf = Shelf {
                name: name.into(),
                created,
                ..Shelf::default()
            };
            save(temp.path(), &shelf).unwrap();
        }
        let shelves = list(temp.path());
        assert_eq!(shelves.len(), 2);
        assert_eq!(shelves[0].shelf.name, "Nowa półka!");
        assert!(shelves[0].file.ends_with("20-nowa-półka.json"));
        delete(&shelves[1]).unwrap();
        assert_eq!(list(temp.path()).len(), 1);
    }

    #[test]
    fn restore_opens_clean_files_and_separates_conflicts() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(root.join("same.rs"), "a").unwrap();
        fs::write(root.join("edited.rs"), "base").unwrap();
        fs::write(root.join("moved.rs"), "changed on disk").unwrap();
        fs::write(root.join("open.rs"), "x").unwrap();
        let shelf = Shelf {
            name: "test".into(),
            created: 1,
            active: None,
            files: vec![
                entry("same.rs", "a", "a"),
                entry("edited.rs", "base + edit", "base"),
                entry("moved.rs", "my edit", "base"),
                entry("open.rs", "x", "x"),
                entry("gone.rs", "lost", "lost"),
                entry("../outside.rs", "no", "no"),
            ],
        };
        let file = save(root, &shelf).unwrap();
        let stored = Stored { file, shelf };
        let steps = plan(root, &stored, |path| {
            (path == Path::new("open.rs")).then(|| "other unsaved".to_owned())
        })
        .unwrap();
        assert_eq!(
            steps[0],
            Restore::Open {
                path: "same.rs".into(),
                text: None,
                cursor: 1
            }
        );
        assert_eq!(
            steps[1],
            Restore::Open {
                path: "edited.rs".into(),
                text: Some("base + edit".into()),
                cursor: 1
            }
        );
        let conflicts: Vec<_> = steps[2..]
            .iter()
            .map(|step| match step {
                Restore::Conflict { path, copy, .. } => {
                    assert_eq!(
                        fs::read_to_string(root.join(copy)).unwrap(),
                        stored
                            .shelf
                            .files
                            .iter()
                            .find(|e| &e.path == path)
                            .unwrap()
                            .text
                    );
                    path.to_str().unwrap()
                }
                Restore::Open { .. } => panic!("expected a conflict: {step:?}"),
            })
            .collect();
        assert_eq!(conflicts, ["moved.rs", "open.rs", "gone.rs"]);
    }

    /// A shelved file that no longer opens, here a link that now leads outside the
    /// project, is named in the message instead of being dropped silently.
    #[cfg(unix)]
    #[test]
    fn restoring_a_shelf_reports_files_that_do_not_open() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        fs::create_dir_all(&root).unwrap();
        fs::write(temp.path().join("outside.txt"), "x").unwrap();
        std::os::unix::fs::symlink("../outside.txt", root.join("link.txt")).unwrap();
        fs::write(root.join("kept.txt"), "k").unwrap();
        let ctx = egui::Context::default();
        let mut editor = App::new(&ctx, None);
        editor.recent_path = None;
        editor.open_project(&root, &ctx);
        let shelf = Shelf {
            name: "test".into(),
            created: 1,
            active: None,
            files: vec![entry("link.txt", "x", "x"), entry("kept.txt", "k", "k")],
        };
        save(&dunce::canonicalize(&root).unwrap(), &shelf).unwrap();
        editor.shelves = list(&dunce::canonicalize(&root).unwrap());

        editor.unshelve(0);
        assert_eq!(editor.tabs.len(), 1);
        assert!(
            editor.status.starts_with("Restored the shelf"),
            "{}",
            editor.status
        );
        assert!(editor.status.contains("link.txt"), "{}", editor.status);
    }

    #[test]
    fn dates_are_readable() {
        assert_eq!(date(0), "1970-01-01 00:00 UTC");
        assert_eq!(date(1_796_168_400), "2026-12-01 23:40 UTC");
    }
}
