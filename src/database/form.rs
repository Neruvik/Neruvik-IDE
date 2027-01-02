//! The dialog of a source: a new one, or the settings of one that is there.

use super::catalog::{Secret, catalog_connection};
use super::{Kind, Source, Tls, entry, stored_password, tree};
use crate::button::{ActionButton, IconButton};
use crate::card::Card;
use crate::checkbox::Checkbox;
use crate::dialog::{Answer, Confirm, PADDING, Surface, footer, from_right, heading};
use crate::drop_down::DropDown;
use crate::message::Message;
use crate::text_field::TextField;
use crate::theme::{control, text};
use crate::ui::menu_icons::{self, MenuIcon};
use crate::{App, pal, workspace};
use egui::{Align, Context, Layout, Margin, RichText, Stroke, Ui, vec2};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

const WIDTH: f32 = 560.0;
/// Between two fields beside each other.
const GAP: f32 = 12.0;

/// What a check of the connection found: the server, or why there is none.
pub(crate) type Checked = Result<String, String>;

#[derive(Default)]
pub(super) struct Form {
    /// The name that the source has now. A new one has none.
    original: Option<String>,
    pub(super) draft: Source,
    secret: String,
    /// The settings are those of Elasticsearch, which its workspace keeps.
    elastic: bool,
    error: Option<String>,
    check: Option<Receiver<Checked>>,
    checked: Option<Checked>,
}

#[derive(Clone, Copy, PartialEq)]
enum Ends {
    Close,
    Check,
    Save,
}

impl Form {
    pub(super) fn new(kind: Kind) -> Self {
        Self {
            draft: Source {
                kind,
                ..Source::default()
            },
            ..Self::default()
        }
    }

    pub(super) fn edit(source: &Source) -> Self {
        Self {
            original: Some(source.name.clone()),
            draft: source.clone(),
            ..Self::default()
        }
    }

    fn poll(&mut self) {
        let Some(check) = &self.check else {
            return;
        };
        let result = match check.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(t!("database.error.no_result").into_owned()),
        };
        self.check = None;
        self.checked = Some(result);
    }

    fn fields(&mut self, ui: &mut Ui, form: &mut crate::dialog::Form) {
        let before = (self.draft.clone(), self.secret.clone());
        let whole = ui.available_width();
        let half = (whole - GAP) / 2.0;
        let draft = &mut self.draft;
        labelled(ui, &t!("database.form.name"), whole, |ui, name, width| {
            let field = TextField::new(&mut draft.name).width(width).name(name);
            let field = ui.add(field.id(egui::Id::unique("source-name")));
            form.first(&field);
        });
        if draft.kind == Kind::Sqlite {
            labelled(ui, &t!("database.form.file"), whole, |ui, name, width| {
                let field = TextField::new(&mut draft.path).width(width).name(name);
                ui.add(field.hint("data/app.db"));
            });
            note(ui, &t!("database.form.file.note"));
        } else {
            let port = if draft.kind == Kind::Mysql {
                "3306"
            } else {
                "5432"
            };
            row(ui, |ui| {
                let wide = whole - GAP - 108.0;
                labelled(ui, &t!("database.form.host"), wide, |ui, name, width| {
                    let field = TextField::new(&mut draft.host).width(width).name(name);
                    ui.add(field.hint("localhost"));
                });
                labelled(ui, &t!("database.form.port"), 108.0, |ui, name, width| {
                    let field = TextField::new(&mut draft.port).width(width).name(name);
                    ui.add(field.hint(port));
                });
            });
            row(ui, |ui| {
                labelled(ui, &t!("database.form.user"), half, |ui, name, width| {
                    ui.add(TextField::new(&mut draft.user).width(width).name(name));
                });
                labelled(
                    ui,
                    &t!("database.form.database"),
                    half,
                    |ui, name, width| {
                        ui.add(TextField::new(&mut draft.database).width(width).name(name));
                    },
                );
            });
            row(ui, |ui| {
                labelled(
                    ui,
                    &t!("database.form.password"),
                    half,
                    |ui, name, width| {
                        let field = TextField::new(&mut self.secret).width(width).name(name);
                        let field = field.secret(true);
                        let hint = if self.original.is_some() {
                            t!("database.form.password.hint")
                        } else {
                            "".into()
                        };
                        ui.add(field.hint(hint));
                    },
                );
                labelled(ui, &t!("database.form.tls"), half, |ui, name, width| {
                    // Saving the form keeps the mode shown, so it no longer depends on the
                    // environment.
                    let mut tls = draft.encryption();
                    DropDown::new(name, Tls::ALL.map(|mode| (mode, mode.title())))
                        .width(width)
                        .show(ui, &mut tls);
                    draft.tls = Some(tls);
                });
            });
            if draft.kind == Kind::Mysql {
                let label = t!("database.form.read_only");
                ui.add(Checkbox::new(&mut draft.read_only, label));
                ui.add_space(8.0);
            }
            note(ui, &t!("database.form.password.note"));
        }
        let encryption = |source: &Source| source.encryption();
        let same = before.1 == self.secret
            && encryption(&before.0) == encryption(&self.draft)
            && Source {
                tls: self.draft.tls,
                ..before.0
            } == self.draft;
        if !same {
            self.checked = None;
            self.error = None;
        }
    }
}

/// A field with its name above it. `add` gets the name and the width.
fn labelled(ui: &mut Ui, name: &str, width: f32, add: impl FnOnce(&mut Ui, &str, f32)) {
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        let format = text::weighted(text::SMALL, text::MEDIUM, pal().ink);
        ui.label(egui::text::LayoutJob::single_section(
            name.to_owned(),
            format,
        ));
        ui.add_space(5.0);
        add(ui, name, width);
        ui.add_space(12.0);
    });
}

fn row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        add(ui);
    });
}

fn note(ui: &mut Ui, about: &str) {
    let about = RichText::new(about).size(text::SMALL).color(pal().muted);
    ui.add(egui::Label::new(about).wrap());
}

/// A kind of source to choose.
fn kind_card(ui: &mut Ui, title: &str, icon: MenuIcon, chosen: bool) -> bool {
    let card = Card::new().dense().selected(chosen).press(ui, title, |ui| {
        let ink = if chosen { pal().active_ink } else { pal().ink };
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let size = vec2(control::ICON, control::ICON);
            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            menu_icons::paint(ui, rect, icon, if chosen { ink } else { pal().muted });
            let format = text::weighted(text::SMALL, text::MEDIUM, ink);
            let title = egui::text::LayoutJob::single_section(title.to_owned(), format);
            ui.add(egui::Label::new(title).truncate().selectable(false));
        });
    });
    card.response.clicked()
}

impl App {
    /// Opens the dialog for a new source, of the first kind that can be used.
    pub(super) fn new_source(&mut self) {
        let kind = KINDS
            .into_iter()
            .find(|kind| self.db.engine_enabled(*kind))
            .unwrap_or_default();
        self.db.form = Some(Form::new(kind));
    }

    /// Opens the dialog with the settings of Elasticsearch.
    pub(super) fn edit_elastic(&mut self, ctx: &Context) {
        self.prepare_elastic_form(ctx);
        self.db.form = Some(Form {
            original: Some("Elasticsearch".into()),
            elastic: true,
            ..Form::default()
        });
    }

    fn kind_cards(&mut self, ui: &mut Ui, form: &mut Form, ctx: &Context) {
        let mut kinds: Vec<Option<Kind>> = KINDS
            .into_iter()
            .filter(|kind| *kind == form.draft.kind || self.db.engine_enabled(*kind))
            .map(Some)
            .collect();
        if form.original.is_none() && self.elastic_available() {
            kinds.push(None);
        }
        let mut picked = None;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.columns(kinds.len(), |columns| {
                for (ui, kind) in columns.iter_mut().zip(&kinds) {
                    let (title, icon, chosen) = match kind {
                        Some(kind) => (
                            kind.title(),
                            MenuIcon::Database,
                            !form.elastic && form.draft.kind == *kind,
                        ),
                        None => ("Elasticsearch", MenuIcon::Search, form.elastic),
                    };
                    if kind_card(ui, title, icon, chosen) {
                        picked = Some(*kind);
                    }
                }
            });
        });
        ui.add_space(14.0);
        let Some(kind) = picked else {
            return;
        };
        form.checked = None;
        form.error = None;
        form.elastic = kind.is_none();
        match kind {
            Some(kind) => form.draft.kind = kind,
            None => self.prepare_elastic_form(ctx),
        }
    }

    /// The dialogs of the panel.
    pub(crate) fn database_dialogs(&mut self, ctx: &Context) {
        self.remove_source_dialog(ctx);
        let Some(mut form) = self.db.form.take() else {
            return;
        };
        form.poll();
        if self.workspace.is_none() {
            return;
        }
        let title = if let Some(name) = &form.original {
            t!("database.form.edit", name = name)
        } else {
            t!("database.form.new")
        };
        let surface = Surface::new("data-source", WIDTH)
            .name(title.clone())
            .flush()
            .sticky();
        let ends = surface.show(ctx, Ends::Close, |ui, dialog| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut close = false;
            let margin = Margin::same(PADDING);
            egui::Frame::new().inner_margin(margin).show(ui, |ui| {
                ui.horizontal(|ui| {
                    heading(ui, &title);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        close = ui.add(IconButton::close(t!("common.close"))).clicked();
                    });
                });
                ui.add_space(12.0);
                if form.original.is_none() || !form.elastic {
                    self.kind_cards(ui, &mut form, ctx);
                }
                if form.elastic {
                    self.elastic_fields(ui);
                } else {
                    form.fields(ui, dialog);
                }
                if let Some(error) = &form.error {
                    ui.add_space(12.0);
                    Message::error(error).show(ui);
                }
            });
            let checking = if form.elastic {
                self.elastic_checking()
            } else {
                form.check.is_some()
            };
            let checked = if form.elastic {
                self.elastic_checked()
            } else {
                form.checked.clone()
            };
            foot(ui, checking, checked.as_ref()).or(close.then_some(Ends::Close))
        });
        match ends {
            Some(Ends::Close) => return,
            Some(Ends::Check) if form.elastic => self.check_elastic(ctx),
            Some(Ends::Check) => self.check_source(&mut form, ctx),
            Some(Ends::Save) => {
                let saved = if form.elastic {
                    self.save_elastic(ctx)
                } else {
                    self.save_source(&form)
                };
                match saved {
                    Ok(()) => {
                        self.source_saved(&form, ctx);
                        return;
                    }
                    Err(error) => form.error = Some(error),
                }
            }
            None => {}
        }
        self.db.form = Some(form);
    }

    fn source_saved(&mut self, form: &Form, ctx: &Context) {
        self.status = t!("database.message.saved").into_owned();
        if form.elastic {
            return;
        }
        let source = form.draft.clone();
        let key = format!("{}/{}", self.environment, source.name);
        self.db.branch(&key, &source).open = true;
        self.db.selected = Some(source.name.clone());
        let before = form.original.as_deref().unwrap_or(&source.name);
        self.source_changed(before, &source, ctx);
    }

    /// Connects with what the form has, and says to what.
    fn check_source(&self, form: &mut Form, ctx: &Context) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        form.checked = None;
        let source = form.draft.clone();
        let secret: Secret = if form.secret.is_empty() {
            let name = form.original.as_deref().unwrap_or(&source.name);
            stored_password(&root, &self.environment, name)
        } else {
            let secret = form.secret.clone();
            Box::new(move || Some(secret.clone()))
        };
        let client = self.db.engine_host(source.kind).client();
        let (sender, check) = mpsc::channel();
        form.check = Some(check);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = tree::exists(&source, &root).and_then(|()| {
                let started = Instant::now();
                let mut open = catalog_connection(client, &root, &source, secret)()?;
                let version = open.version().unwrap_or_default();
                let server = format!("{} {version}", source.kind.title());
                let time = milliseconds(started.elapsed());
                Ok(format!("{} \u{b7} {time}", server.trim()))
            });
            // The dialog may be closed by now.
            let _ = sender.send(result);
            ctx.request_repaint();
        });
    }

    pub(super) fn save_source(&mut self, form: &Form) -> Result<(), String> {
        let mut draft = form.draft.clone();
        draft.name = draft.name.trim().to_owned();
        if draft.name.is_empty() {
            return Err(t!("database.error.name_missing").into_owned());
        }
        if draft.kind == Kind::Sqlite && draft.path.trim().is_empty() {
            return Err(t!("database.error.sqlite_path_missing").into_owned());
        }
        let environment = self.environment.clone();
        let workspace = self
            .workspace
            .as_mut()
            .ok_or_else(|| t!("database.error.no_project").into_owned())?;
        let mut settings = workspace.settings.clone();
        let sources = settings.databases.entry(environment.clone()).or_default();
        let original = form.original.as_deref();
        let taken = |source: &Source| source.name == draft.name && Some(&*source.name) != original;
        if sources.iter().any(taken) {
            return Err(t!("database.error.name_taken", name = draft.name).into_owned());
        }
        let root = workspace.root().to_path_buf();
        let renamed = original.filter(|name| *name != draft.name);
        // The password goes with the source to its new name.
        let secret = if form.secret.is_empty() {
            renamed.and_then(|name| super::password(&root, &environment, name))
        } else {
            Some(form.secret.clone())
        };
        if let Some(secret) = &secret {
            entry(&root, &environment, &draft.name)?
                .set_password(secret)
                .map_err(|e| t!("database.error.credentials", error = e).into_owned())?;
        }
        // The password may have changed: connect again on the next query, also when the
        // settings below cannot be saved.
        for name in original.into_iter().chain([&*draft.name]) {
            self.db.unlink(&format!("{environment}/{name}"));
            self.db.versions.remove(name);
        }
        let place = sources
            .iter()
            .position(|source| Some(&*source.name) == original);
        let name = draft.name.clone();
        match place {
            Some(place) => sources[place] = draft,
            None => sources.push(draft),
        }
        workspace::write_json(&root.join(".neruvik/config.json"), &settings)
            .map_err(|e| t!("database.error.settings", error = e).into_owned())?;
        workspace.settings = settings;
        if let Some(old) = renamed {
            if secret.is_some()
                && let Ok(entry) = entry(&root, &environment, old)
            {
                // It is saved under the new name. An old copy does no harm.
                let _ = entry.delete_credential();
            }
            self.db.tree.remove(&format!("{environment}/{old}"));
            if self.db.selected.as_deref() == Some(old) {
                self.db.selected = Some(name);
            }
        }
        Ok(())
    }

    fn remove_source_dialog(&mut self, ctx: &Context) {
        let Some(name) = self.db.removing.clone() else {
            return;
        };
        let title = t!("database.remove.title", name = name);
        let confirm = Confirm::new("remove-source", title, t!("database.panel.remove"));
        let answer = confirm.danger().show(ctx, |ui| {
            ui.label(t!("database.remove.about"));
        });
        if let Some(answer) = answer {
            self.db.removing = None;
            if answer == Answer::Confirm {
                self.status = match self.remove_source(&name) {
                    Ok(()) => {
                        self.source_gone(&name);
                        t!("database.message.removed").into_owned()
                    }
                    Err(error) => error,
                };
            }
        }
    }

    fn remove_source(&mut self, name: &str) -> Result<(), String> {
        let environment = self.environment.clone();
        let workspace = self
            .workspace
            .as_mut()
            .ok_or_else(|| t!("database.error.no_project").into_owned())?;
        let mut settings = workspace.settings.clone();
        if let Some(sources) = settings.databases.get_mut(&environment) {
            sources.retain(|source| source.name != name);
        }
        workspace::write_json(&workspace.root().join(".neruvik/config.json"), &settings)
            .map_err(|e| t!("database.error.settings", error = e).into_owned())?;
        workspace.settings = settings;
        let key = format!("{environment}/{name}");
        self.db.unlink(&key);
        self.db.tree.remove(&key);
        self.db.versions.remove(name);
        self.db
            .selected
            .take_if(|selected| selected.as_str() == name);
        Ok(())
    }
}

/// The order in which kinds are offered.
const KINDS: [Kind; 3] = [Kind::Postgres, Kind::Mysql, Kind::Sqlite];

fn milliseconds(time: Duration) -> String {
    format!("{} ms", time.as_millis())
}

/// The bottom row: the check at the left with what it found, and the two buttons.
fn foot(ui: &mut Ui, checking: bool, checked: Option<&Checked>) -> Option<Ends> {
    if let Some(Err(error)) = checked {
        let margin = Margin {
            bottom: 12,
            ..Margin::symmetric(PADDING, 0)
        };
        egui::Frame::new().inner_margin(margin).show(ui, |ui| {
            Message::error(error)
                .title(t!("database.form.check_failed"))
                .highest(140.0)
                .show(ui);
        });
    }
    let line = Stroke::new(1.0_f32, pal().line);
    ui.painter()
        .hline(ui.max_rect().x_range(), ui.cursor().top(), line);
    let mut ends = None;
    footer(ui, |ui| {
        let check = ActionButton::secondary(t!("database.form.check")).busy(checking);
        if ui.add(check).clicked() {
            ends = Some(Ends::Check);
        }
        let found = checked.and_then(|checked| checked.as_ref().ok());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            for saves in from_right(ui.ctx(), [true, false]) {
                let button = if saves {
                    ActionButton::primary(t!("database.panel.save_source"))
                } else {
                    ActionButton::secondary(t!("common.cancel"))
                };
                if ui.add(button).clicked() {
                    ends = Some(if saves { Ends::Save } else { Ends::Close });
                }
            }
            if let Some(found) = found {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let size = vec2(control::ICON, control::ICON);
                    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                    menu_icons::paint(ui, rect, MenuIcon::CircleCheck, pal().green);
                    let found = RichText::new(found).size(text::SMALL);
                    ui.add(egui::Label::new(found).truncate());
                });
            }
        });
    });
    ends
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;

    fn app(root: &std::path::Path) -> App {
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        app
    }

    fn form(name: &str) -> Form {
        let mut form = Form::new(Kind::Sqlite);
        form.draft.name = name.into();
        form.draft.path = "app.db".into();
        form
    }

    fn names(app: &App) -> Vec<String> {
        let sources = app.database_sources().into_iter();
        sources.map(|source| source.name).collect()
    }

    #[test]
    fn a_renamed_source_keeps_its_place() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let mut app = app(temp.path());
        assert_eq!(app.save_source(&form("shop")), Ok(()));
        assert_eq!(app.save_source(&form("reports")), Ok(()));
        let mut edited = Form::edit(&app.database_sources()[0]);
        edited.draft.name = " store ".into();
        assert_eq!(app.save_source(&edited), Ok(()));
        assert_eq!(names(&app), ["store", "reports"]);
        Ok(())
    }

    #[test]
    fn a_source_does_not_replace_another_one() -> std::io::Result<()> {
        let temp = tempfile::tempdir()?;
        let mut app = app(temp.path());
        assert_eq!(app.save_source(&form("shop")), Ok(()));
        assert!(app.save_source(&form("shop")).is_err());
        assert!(app.save_source(&form("  ")).is_err());
        assert_eq!(names(&app), ["shop"]);
        assert_eq!(app.remove_source("shop"), Ok(()));
        assert_eq!(names(&app), Vec::<String>::new());
        Ok(())
    }
}
