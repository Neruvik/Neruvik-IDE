//! OAuth in the interface: the Authentication tab under a response, the list of tokens in
//! the HTTP panel, and the buttons that get, refresh and forget a token.

use super::{
    Scope, is_http_file,
    oauth::{self, Force, Grant, Kept, Used},
    script_view::{SIDE, heading, rule},
    ui::{TokenRead, TokenRow, TokenStatus},
};
use crate::button::ActionButton;
use crate::empty_state::EmptyState;
use crate::message::Message;
use crate::theme::text;
use crate::ui::menu_icons::MenuIcon;
use crate::{App, Context, Frame, PathBuf, RichText, Ui, pal};
use egui::{FontId, vec2};
use std::{
    collections::BTreeMap,
    sync::mpsc,
    time::{Duration, Instant},
};

/// How long what was read about the tokens is trusted.
const STALE: Duration = Duration::from_secs(5);

/// What a button asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenAction {
    Get,
    Refresh,
    Forget,
}

/// `59 min`, `2 h 5 min`, `45 s`.
fn span(seconds: u64) -> String {
    match seconds {
        0..=59 => format!("{seconds} s"),
        60..=3599 => format!("{} min", seconds / 60),
        _ => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
    }
}

/// `11:30:09`, local time.
fn clock(seconds: u64) -> String {
    let (_, _, _, hour, minute, second) = super::history::local_time(seconds);
    format!("{hour:02}:{minute:02}:{second:02}")
}

/// `Authorization Code (PKCE)  ·  scope: repo read:user`.
fn grant_line(grant: Grant, pkce: bool, scope: &str) -> String {
    let mut line = grant.name().to_owned();
    if pkce {
        line.push_str(" (PKCE)");
    }
    if !scope.is_empty() {
        line.push_str(&format!("   ·   {}", t!("http.auth.scope", scope = scope)));
    }
    line
}

/// How long the token works, and where it is kept.
fn validity(validity: oauth::Validity, kept: Option<Kept>) -> String {
    let now = oauth::unix_now();
    let first = match validity {
        oauth::Validity::Missing => t!("http.auth.no_token").into_owned(),
        oauth::Validity::Unlimited => t!("http.auth.no_expiry").into_owned(),
        oauth::Validity::Until(at) if at > now => {
            t!("http.auth.valid", span = span(at - now), at = clock(at)).into_owned()
        }
        oauth::Validity::Until(at) => t!("http.auth.expired", at = clock(at)).into_owned(),
    };
    match kept {
        Some(Kept::Keyring) => format!("{first}   ·   {}", t!("http.auth.kept.keyring")),
        Some(Kept::Session) => format!("{first}   ·   {}", t!("http.auth.kept.session")),
        None => first,
    }
}

impl App {
    /// The `.http` file in the active tab and the environment picked for it.
    fn active_http(&self) -> Option<(PathBuf, String, Option<String>)> {
        let tab = self
            .active
            .and_then(|index| self.tabs.get(index))
            .filter(|tab| is_http_file(&tab.relative))?;
        let choice = self.http.choice(&tab.relative);
        Some((
            tab.relative.clone(),
            tab.text.clone(),
            choice.name().map(str::to_owned),
        ))
    }

    /// The entry `name` of the active file's environment.
    fn token_config(&self, name: &str) -> Result<oauth::Config, String> {
        let (file, text, selected) = self
            .active_http()
            .ok_or_else(|| t!("http.auth.error.no_file").into_owned())?;
        let loaded = self.http_environment_at(&file, selected.as_deref());
        let scope = Scope::new(&text, &self.http.captured, &loaded.environment);
        let values: BTreeMap<String, String> = scope
            .all()
            .into_iter()
            .map(|(key, value)| (key, value.text))
            .collect();
        let fill = |value: &str| super::vars::substitute(value, &scope, &mut Vec::new());
        oauth::config::read(name, &values, &fill)
    }

    /// Starts getting, refreshing or forgetting the token of `name` in a thread; the answer
    /// shows in the tabs when it is in.
    pub(crate) fn start_token_job(&mut self, name: &str, action: TokenAction, ctx: &Context) {
        if self.http.tokens.job.is_some() {
            return;
        }
        let selected = self.active_http().and_then(|(_, _, selected)| selected);
        let kit = self.http_auth_kit(selected.as_deref(), ctx);
        let config = match self.token_config(name) {
            Ok(config) => config,
            Err(error) => {
                self.status = error;
                return;
            }
        };
        let (sender, receiver) = mpsc::channel();
        let ctx = ctx.clone();
        let entry = name.to_owned();
        std::thread::spawn(move || {
            let used = match action {
                TokenAction::Get => kit.token(&config, Force::Acquire).1,
                TokenAction::Refresh => kit.token(&config, Force::Refresh).1,
                TokenAction::Forget => {
                    let error = kit.forget(&entry).err();
                    Used {
                        name: entry.clone(),
                        grant: config.grant,
                        scope: config.scope.clone(),
                        pkce: config.pkce.is_some(),
                        validity: oauth::Validity::Missing,
                        kept: None,
                        events: Vec::new(),
                        error,
                    }
                }
            };
            let _ = sender.send(used);
            ctx.request_repaint();
        });
        self.http.tokens.job = Some((name.to_owned(), receiver));
    }

    /// Takes the answer of a finished button.
    pub(crate) fn poll_token_job(&mut self) {
        let Some((_, receiver)) = &self.http.tokens.job else {
            return;
        };
        let used = match receiver.try_recv() {
            Ok(used) => used,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.http.tokens.job = None;
                return;
            }
        };
        self.http.tokens.job = None;
        *self.http.tokens.status.borrow_mut() = None;
        *self.http.tokens.reading.borrow_mut() = None;
        match self
            .http
            .auth
            .iter_mut()
            .find(|known| known.name == used.name)
        {
            Some(known) => *known = used,
            None => self.http.auth.push(used),
        }
    }

    /// The command that gets, or refreshes, the token the request under the cursor uses.
    pub(crate) fn token_command(&mut self, action: TokenAction, ctx: &Context) {
        let Some(tab) = self.active.and_then(|index| self.tabs.get(index)) else {
            return;
        };
        let line = tab.cursor_position().line;
        let name = super::resolve::scripts_at(&tab.text, line)
            .and_then(|found| found.tokens.into_iter().next());
        match name {
            Some(name) => {
                self.panels.show(crate::Dock::Http);
                self.http.tab = super::tabs::Tab::Auth;
                self.start_token_job(&name, action, ctx);
            }
            None => self.status = t!("http.auth.no_token_here").into_owned(),
        }
    }

    /// The Authentication tab: each token the request used, its buttons and its log.
    pub(super) fn auth_tab(&mut self, ui: &mut Ui) {
        let used = std::mem::take(&mut self.http.auth);
        let busy = self.http.tokens.job.is_some();
        let mut asked = None;
        egui::ScrollArea::vertical()
            .id_salt("http-auth")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if used.is_empty() {
                    EmptyState::new(MenuIcon::ShieldCheck, t!("http.auth.none")).show(ui);
                    return;
                }
                for entry in &used {
                    if let Some(action) = Self::auth_entry(ui, entry, busy) {
                        asked = Some((entry.name.clone(), action));
                    }
                }
            });
        self.http.auth = used;
        if let Some((name, action)) = asked {
            let ctx = ui.ctx().clone();
            self.start_token_job(&name, action, &ctx);
        }
    }

    fn auth_entry(ui: &mut Ui, entry: &Used, busy: bool) -> Option<TokenAction> {
        let mut asked = None;
        Frame::new()
            .inner_margin(egui::Margin {
                left: SIDE,
                top: 12,
                bottom: 0,
                right: SIDE,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(&entry.name)
                                .size(text::BODY)
                                .strong()
                                .color(pal().ink),
                        );
                        ui.add_space(3.0);
                        let line = grant_line(entry.grant, entry.pkce, &entry.scope);
                        ui.label(RichText::new(line).size(text::SMALL).color(pal().muted));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let forget = ActionButton::secondary(t!("http.auth.forget")).row();
                        if ui.add_enabled(!busy, forget).clicked() {
                            asked = Some(TokenAction::Forget);
                        }
                        let refresh = ActionButton::secondary(t!("http.auth.refresh")).row();
                        if ui.add_enabled(!busy, refresh).clicked() {
                            asked = Some(TokenAction::Refresh);
                        }
                        let get = ActionButton::primary(t!("http.auth.get")).row();
                        if ui.add(get.enabled(!busy)).clicked() {
                            asked = Some(TokenAction::Get);
                        }
                        if busy {
                            ui.spinner();
                        }
                    });
                });
                ui.add_space(8.0);
                let status = validity(entry.validity, entry.kept);
                ui.label(RichText::new(status).size(text::SMALL).color(pal().muted));
                if let Some(error) = &entry.error {
                    ui.add_space(4.0);
                    Message::error(error).show(ui);
                }
                ui.add_space(14.0);
                heading(ui, t!("http.auth.log"));
                ui.add_space(8.0);
            });
        for (index, event) in entry.events.iter().enumerate() {
            if index > 0 {
                rule(ui);
            }
            event_row(ui, event);
        }
        asked
    }

    /// The tokens of the environment of the active file, read now and then, not every frame.
    fn token_rows(&self, ctx: &egui::Context) -> Vec<TokenRow> {
        let Some((file, text, selected)) = self.active_http() else {
            return Vec::new();
        };
        let key = (file.clone(), selected.clone());
        if let Some(status) = self
            .http
            .tokens
            .status
            .borrow()
            .as_ref()
            .filter(|status| status.key == key && status.at.elapsed() < STALE)
        {
            return status.rows.clone();
        }
        if let Some(read) = self
            .http
            .tokens
            .reading
            .borrow()
            .as_ref()
            .filter(|read| read.key == key)
        {
            {
                match read.tokens.try_recv() {
                    Ok(tokens) => {
                        let mut rows = read.rows.clone();
                        for (row, token) in rows.iter_mut().zip(tokens) {
                            row.token = token;
                        }
                        *self.http.tokens.status.borrow_mut() = Some(TokenStatus {
                            at: Instant::now(),
                            key,
                            rows: rows.clone(),
                        });
                        return rows;
                    }
                    Err(mpsc::TryRecvError::Empty) => return read.rows.clone(),
                    Err(mpsc::TryRecvError::Disconnected) => {}
                }
            }
        }
        let loaded = self.http_environment_at(&file, selected.as_deref());
        let scope = Scope::new(&text, &self.http.captured, &loaded.environment);
        let values: BTreeMap<String, String> = scope
            .all()
            .into_iter()
            .map(|(name, value)| (name, value.text))
            .collect();
        let kit = self.http_auth_kit(selected.as_deref(), &Context::default());
        let rows: Vec<TokenRow> = oauth::config::names(&values)
            .into_iter()
            .map(|name| {
                let fill = |value: &str| super::vars::substitute(value, &scope, &mut Vec::new());
                let config = oauth::config::read(&name, &values, &fill);
                TokenRow {
                    problem: config.err(),
                    token: None,
                    name,
                }
            })
            .collect();
        // The keyring can be slow, or ask the person to unlock it: it is read in a thread.
        let (sender, receiver) = mpsc::channel();
        let names: Vec<String> = rows.iter().map(|row| row.name.clone()).collect();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let tokens = names.iter().map(|name| kit.status(name)).collect();
            let _ = sender.send(tokens);
            ctx.request_repaint();
        });
        *self.http.tokens.reading.borrow_mut() = Some(TokenRead {
            key,
            rows: rows.clone(),
            tokens: receiver,
        });
        rows
    }

    /// How many entries the environment of the active file has.
    pub(super) fn token_count(&self, ctx: &egui::Context) -> usize {
        self.token_rows(ctx).len()
    }

    /// The entries of the environment, how long each token works, and a button to get or
    /// refresh it.
    pub(super) fn http_tokens_section(&mut self, ui: &mut Ui) {
        let rows = self.token_rows(&ui.ctx().clone());
        if rows.is_empty() {
            ui.add_space(4.0);
            ui.label(
                RichText::new(t!("http.tokens.empty"))
                    .size(text::SMALL)
                    .color(pal().muted),
            );
            return;
        }
        let busy = self.http.tokens.job.as_ref().map(|(name, _)| name.clone());
        let mut asked = None;
        let now = oauth::unix_now();
        for row in &rows {
            let (dot, text) = match (&row.token, &row.problem) {
                (_, Some(problem)) => (pal().error, problem.clone()),
                (None, _) => (pal().muted, t!("http.tokens.none").into_owned()),
                (Some(token), _) => match token.expires_at {
                    Some(at) if at <= now => (pal().amber, t!("http.tokens.expired").into_owned()),
                    Some(at) => (pal().green, span(at - now)),
                    None => (pal().green, t!("http.tokens.no_expiry").into_owned()),
                },
            };
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 28.0), egui::Sense::hover());
            let painter = ui.painter();
            painter.circle_filled(egui::pos2(rect.left() + 14.0, rect.center().y), 4.0, dot);
            painter.text(
                egui::pos2(rect.left() + 26.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                &row.name,
                FontId::proportional(text::SMALL),
                pal().ink,
            );
            painter.text(
                egui::pos2(rect.left() + 116.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                &text,
                FontId::proportional(text::CAPTION),
                pal().muted,
            );
            let button = egui::Rect::from_center_size(
                egui::pos2(rect.right() - 14.0, rect.center().y),
                vec2(20.0, 20.0),
            );
            let (icon, hint, action, color) = if row.token.is_some() && row.problem.is_none() {
                (
                    "⟳",
                    t!("http.auth.refresh"),
                    TokenAction::Refresh,
                    pal().muted,
                )
            } else {
                ("⤓", t!("http.auth.get"), TokenAction::Get, pal().accent)
            };
            if busy.as_deref() == Some(row.name.as_str()) {
                ui.put(button, egui::Spinner::new().size(text::SMALL));
            } else {
                let hit = ui
                    .interact(
                        button,
                        ui.scope_id().with(("token", &row.name)),
                        egui::Sense::click(),
                    )
                    .on_hover_text(hint);
                ui.painter().text(
                    button.center(),
                    egui::Align2::CENTER_CENTER,
                    icon,
                    FontId::proportional(text::BODY),
                    color,
                );
                if hit.clicked() && busy.is_none() {
                    asked = Some((row.name.clone(), action));
                }
            }
        }
        if let Some((name, action)) = asked {
            let ctx = ui.ctx().clone();
            self.start_token_job(&name, action, &ctx);
            self.http.tab = super::tabs::Tab::Auth;
            self.panels.show(crate::Dock::Http);
        }
    }
}

/// One step of the log: the time, a mark, what happened and the detail below it.
fn event_row(ui: &mut Ui, event: &oauth::Event) {
    Frame::new()
        .inner_margin(egui::Margin {
            left: SIDE,
            top: 9,
            bottom: 9,
            right: SIDE,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.label(
                    RichText::new(&event.at)
                        .font(FontId::monospace(text::CAPTION))
                        .color(pal().muted),
                );
                ui.add_space(24.0);
                let (mark, color) = if event.ok {
                    ("✓", pal().green)
                } else {
                    ("✕", pal().error)
                };
                ui.label(RichText::new(mark).color(color));
                ui.add_space(16.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(
                        RichText::new(&event.title)
                            .size(text::BODY)
                            .color(pal().ink),
                    );
                    if !event.detail.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&event.detail)
                                    .font(FontId::monospace(text::CAPTION))
                                    .color(pal().muted),
                            )
                            .wrap(),
                        );
                    }
                });
            });
        });
}
