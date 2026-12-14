//! The dock's view of a WebSocket session: a status row with a button that closes the
//! connection (or opens it again), one row for each message with its time, direction, text and
//! size, and a field with a Send button at the bottom.
//!
//! The messages are kept as they arrive (see [`websocket::View`]) and only the rows in sight
//! are laid out, so a long session costs no more to draw than a short one.

use super::{
    live::Down,
    runner::Step,
    stream_view::{clock_text, time_text},
    tabs::Tab,
    view,
    websocket::{self, Close, Direction, Item, Kind, State, View},
};
use crate::{App, Color32, Context, Frame, RichText, Ui, pal};
use egui::{FontId, text::LayoutJob};
use std::time::Duration;

/// The height of a message row.
pub(super) const ROW: f32 = 28.0;

/// The columns of a row, from the left edge: the time, the arrow, then the text.
const TIME_X: f32 = 16.0;
const ARROW_X: f32 = 120.0;
const TEXT_X: f32 = 146.0;
/// The width of the column on the right that holds the size.
const SIZE_WIDTH: f32 = 90.0;

/// What the status row and the field ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Close,
    Reconnect,
    Send(String),
}

/// Where a request that was sent can be sent again from: its file and line, and the environment.
#[derive(Clone, Debug)]
pub(super) struct Origin {
    pub(super) file: std::path::PathBuf,
    pub(super) line: usize,
    pub(super) selected: Option<String>,
}

impl App {
    /// The session in `self.http.socket`, with the notes of the request under it.
    pub(super) fn socket_response(&mut self, ui: &mut Ui, ctx: &Context) {
        let Some(mut view) = self.http.socket.take() else {
            return;
        };
        // The tabs of the scripts that ran for the request show once the session is over.
        let tabs = self.http.has_tabs() && !view.is_live();
        let mut action = Self::socket_input(ui, &mut view);
        Self::notes_panel(ui, view.notes.iter().chain(&self.http.notes));
        action = Self::socket_status(ui, &view, self.http.job.is_some()).or(action);
        if tabs {
            self.tab_strip(ui);
        }
        if tabs && self.http.tab != Tab::Response {
            self.http_tab_content(ui);
        } else {
            Self::socket_headers(ui, &view);
            Self::socket_rows(ui, &view);
        }
        if view.is_live() {
            // The clock in the status row moves.
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        self.http.socket = Some(view);
        match action {
            Some(Action::Close) => self.stop_http_stream(),
            Some(Action::Send(text)) => self.send_http_socket(&text),
            Some(Action::Reconnect) => self.reconnect_http_socket(ctx),
            None => {}
        }
    }

    /// Hands a message the person typed to the session, and empties the field.
    fn send_http_socket(&mut self, text: &str) {
        if let Some(handle) = &self.http.live {
            handle.send(Down::Send(text.to_owned()));
        }
        if let Some(view) = &mut self.http.socket {
            view.draft.clear();
        }
    }

    /// Starts the request of the session again.
    pub(super) fn reconnect_http_socket(&mut self, ctx: &Context) {
        let Some(origin) = self.http.socket_origin.clone() else {
            return;
        };
        let step = Step::request(origin.file.clone(), origin.line);
        self.begin_http_run(
            &origin.file,
            vec![step],
            false,
            origin.selected.as_deref(),
            ctx,
        );
    }

    /// `● Connected · ws://host/chat · 00:42 · 6 messages`, and the button.
    fn socket_status(ui: &mut Ui, view: &View, busy: bool) -> Option<Action> {
        let mut action = None;
        let (label, color) = status_label(view);
        let row = Frame::new()
            .inner_margin(egui::Margin::symmetric(16, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    // The button sits at the right edge; what remains to its left holds the
                    // facts, and a fact that does not fit is cut, with the whole of it on hover.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        action = button(ui, view, busy);
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            status_facts(ui, view, &label, color);
                        });
                    });
                });
            });
        crate::chrome::bottom_border(ui, row.response.rect, pal().soft_line);
        action
    }

    /// The headers of the server's answer to the handshake, folded under their count.
    fn socket_headers(ui: &mut Ui, view: &View) {
        let Some(response) = view.response.as_ref().filter(|r| !r.headers.is_empty()) else {
            return;
        };
        let section = Frame::new()
            .inner_margin(egui::Margin::symmetric(12, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::CollapsingHeader::new(view::headers_title(response.headers.len()))
                    .id_salt("http-socket-headers")
                    .show(ui, |ui| {
                        for (name, value) in &response.headers {
                            ui.add(egui::Label::new(view::header_line(name, value)).extend());
                        }
                    });
            });
        crate::chrome::bottom_border(ui, section.response.rect, pal().soft_line);
    }

    /// The rows of the messages, the newest at the bottom.
    fn socket_rows(ui: &mut Ui, view: &View) {
        if view.dropped() > 0 {
            let text = t!("http.ws.dropped", shown = view.items.len(), n = view.count);
            let text = RichText::new(text).size(11.5).color(pal().muted);
            Frame::new()
                .inner_margin(egui::Margin::symmetric(16, 4))
                .show(ui, |ui| ui.label(text));
        }
        egui::ScrollArea::vertical()
            .id_salt("http-socket-messages")
            .auto_shrink([false, false])
            .stick_to_bottom(view.is_live())
            .show_rows(ui, ROW, view.items.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for item in view.items.range(range) {
                    message_row(ui, item);
                }
            });
    }

    /// The field and the Send button at the bottom. A disconnected session cannot send.
    fn socket_input(ui: &mut Ui, view: &mut View) -> Option<Action> {
        let mut action = None;
        let open = view.is_open();
        egui::Panel::bottom("http-socket-input")
            .resizable(false)
            .frame(Frame::new().inner_margin(egui::Margin::symmetric(16, 10)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 80.0).max(60.0);
                    let field = ui.add_enabled(
                        open,
                        egui::TextEdit::singleline(&mut view.draft)
                            .id_salt("http-socket-draft")
                            .hint_text(t!("http.ws.draft"))
                            .desired_width(width),
                    );
                    let entered =
                        field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let ready = open && !view.draft.is_empty();
                    let send = ui.add_enabled(
                        ready,
                        crate::theme::primary(crate::theme::compact(t!("http.ws.send"))),
                    );
                    if ready && (send.clicked() || entered) {
                        action = Some(Action::Send(view.draft.clone()));
                        field.request_focus();
                    }
                });
            });
        action
    }
}

/// `● Connected · ws://host/chat · 00:42 · 6 messages`, as far as it fits.
fn status_facts(ui: &mut Ui, view: &View, label: &str, color: Color32) {
    let size = 12.5;
    ui.label(RichText::new("●").size(size).color(color));
    ui.label(
        RichText::new(label)
            .monospace()
            .size(size)
            .strong()
            .color(color),
    );
    for fact in facts(view) {
        // What does not fit is left out, so that nothing runs under the button.
        if ui.available_width() < 64.0 {
            break;
        }
        let separator = RichText::new("·").monospace().size(size);
        ui.label(separator.color(pal().muted));
        let text = RichText::new(&fact).monospace().size(size);
        ui.add(egui::Label::new(text.color(pal().muted)).truncate())
            .on_hover_text(fact);
    }
}

/// The word that says where the session is, and its color.
fn status_label(view: &View) -> (String, Color32) {
    match &view.state {
        State::Connecting => (t!("http.ws.connecting").into_owned(), pal().accent),
        State::Connected => (t!("http.ws.connected").into_owned(), pal().green),
        State::Waiting(..) => (t!("http.ws.waiting").into_owned(), pal().amber),
        State::Disconnected(_) => (t!("http.ws.disconnected").into_owned(), pal().muted),
        State::Failed(_) => (t!("http.ws.failed_state").into_owned(), pal().error),
    }
}

/// How a session closed, in a few words: `closed (code 1000)`.
pub(super) fn close_text(close: &Close) -> String {
    let (code, reason) = (close.code, &close.reason);
    match (close.by_server, reason.is_empty()) {
        _ if code == websocket::ABNORMAL => t!("http.ws.broken", reason = reason).into_owned(),
        (false, true) => t!("http.ws.closed", code = code).into_owned(),
        (false, false) => t!("http.ws.closed_reason", code = code, reason = reason).into_owned(),
        (true, true) => t!("http.ws.closed_by_server", code = code).into_owned(),
        (true, false) => t!(
            "http.ws.closed_by_server_reason",
            code = code,
            reason = reason
        )
        .into_owned(),
    }
}

/// What follows the state: the address, the clock and the number of messages.
fn facts(view: &View) -> Vec<String> {
    let messages = crate::i18n::plural("http.ws.messages", view.messages);
    match &view.state {
        State::Connecting => vec![view.url.clone()],
        State::Connected => vec![view.url.clone(), clock_text(view.duration()), messages],
        State::Waiting(position, total) => vec![
            t!("http.ws.waiting_for", n = position, total = total).into_owned(),
            clock_text(view.duration()),
            messages,
        ],
        State::Disconnected(close) => {
            vec![close_text(close), clock_text(view.duration()), messages]
        }
        State::Failed(error) => vec![view.url.clone(), error.clone()],
    }
}

/// Close while the connection is up, and a way back to it after it is not.
fn button(ui: &mut Ui, view: &View, busy: bool) -> Option<Action> {
    match view.state {
        State::Connecting => None,
        State::Connected | State::Waiting(..) => ui
            .add(crate::theme::compact(t!("http.ws.close")))
            .clicked()
            .then_some(Action::Close),
        State::Disconnected(_) | State::Failed(_) => {
            let label = if matches!(view.state, State::Failed(_)) {
                t!("http.ws.retry")
            } else {
                t!("http.ws.reconnect")
            };
            // The request that ran the session is still being kept in the history.
            let again = crate::theme::primary(crate::theme::compact(label));
            ui.add_enabled(!busy, again)
                .clicked()
                .then_some(Action::Reconnect)
        }
    }
}

/// The arrow of a row and its color: up for what was sent, down for what came.
fn arrow(item: &Item) -> (&'static str, Color32) {
    match item.direction {
        Direction::Sent => ("↑", pal().accent),
        Direction::Received => ("↓", pal().green),
    }
}

/// One message: time, arrow, text and size, on a row with a line under it.
pub(super) fn message_row(ui: &mut Ui, item: &Item) {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::hover());
    // What a screen reader says and a QA scenario looks for: `sent {"type":"hello"}`.
    response.widget_info(|| {
        let way = match item.direction {
            Direction::Sent => t!("http.ws.sent"),
            Direction::Received => t!("http.ws.received"),
        };
        egui::WidgetInfo::labeled(
            egui::Role::ListItem,
            true,
            format!("{way} {}", item.preview),
        )
    });
    if item.kind == Kind::Binary {
        response.on_hover_text(t!("http.ws.binary_hint"));
    }
    let painter = ui.painter();
    let middle = rect.center().y;
    painter.text(
        egui::pos2(rect.left() + TIME_X, middle),
        egui::Align2::LEFT_CENTER,
        time_text(item.at),
        FontId::monospace(11.5),
        pal().muted,
    );
    let (symbol, color) = arrow(item);
    painter.text(
        egui::pos2(rect.left() + ARROW_X, middle),
        egui::Align2::CENTER_CENTER,
        symbol,
        FontId::proportional(14.0),
        color,
    );
    let text_color = if matches!(item.kind, Kind::Text | Kind::Binary) {
        pal().ink
    } else {
        pal().muted
    };
    let width = (rect.width() - SIZE_WIDTH - TEXT_X).max(40.0);
    let mut job =
        LayoutJob::simple_singleline(item.preview.clone(), FontId::monospace(12.5), text_color);
    job.wrap = egui::text::TextWrapping {
        max_width: width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let text = painter.layout_job(job);
    painter.galley(
        egui::pos2(rect.left() + TEXT_X, middle - text.size().y / 2.0),
        text,
        text_color,
    );
    painter.text(
        egui::pos2(rect.right() - 16.0, middle),
        egui::Align2::RIGHT_CENTER,
        websocket::size_text(item.size),
        FontId::monospace(11.5),
        pal().muted,
    );
    painter.hline(
        rect.x_range(),
        rect.bottom(),
        egui::Stroke::new(1.0, pal().soft_line),
    );
}
