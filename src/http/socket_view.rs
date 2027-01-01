//! The dock's view of a WebSocket session: one row for each message with its time, direction, text and
//! size, and a field with a Send button at the bottom.
//!
//! The messages are kept as they arrive (see [`websocket::View`]) and only the rows in sight
//! are laid out, so a long session costs no more to draw than a short one.

use super::{
    head::{Does, Facts, PageButton},
    live::Down,
    runner::Step,
    stream_view::{clock_text, time_text},
    tabs::Tab,
    websocket::{self, Close, Direction, Item, Kind, State, View},
};
use crate::badge::Tone;
use crate::button::ActionButton;
use crate::tabs;
use crate::text_field::TextField;
use crate::theme::text;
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

/// Where a request that was sent can be sent again from: its file and line, and the environment.
#[derive(Clone, Debug)]
pub(super) struct Origin {
    pub(super) file: std::path::PathBuf,
    pub(super) line: usize,
    pub(super) selected: Option<String>,
}

impl App {
    /// The session in `self.http.socket`, with the notes of the request under it.
    pub(super) fn socket_response(&mut self, ui: &mut Ui, text: &str) {
        let Some(mut view) = self.http.socket.take() else {
            return;
        };
        let sent = Self::socket_input(ui, &mut view);
        Self::notes_panel(ui, view.notes.iter().chain(&self.http.notes));
        let none = Vec::new();
        let headers = view
            .response
            .as_ref()
            .map_or(&none, |answer| &answer.headers);
        let buttons: Vec<_> = button(&view, self.http.job.is_some()).into_iter().collect();
        // The pages of the scripts that ran for the request show once the session is over.
        let (page, pressed) = self.http_pages(ui, headers.len(), !view.is_live(), &buttons);
        tabs::panel(ui, page, |ui| {
            if self.http.tab == Tab::Response {
                Self::socket_rows(ui, &view);
            } else {
                self.http_tab_content(ui, headers);
            }
        });
        if view.is_live() {
            // The clock in the header moves.
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        self.http.socket = Some(view);
        if let Some(message) = sent {
            self.send_http_socket(&message);
        }
        self.http_does(&ui.ctx().clone(), pressed, text);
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

    /// The rows of the messages, the newest at the bottom.
    fn socket_rows(ui: &mut Ui, view: &View) {
        if view.dropped() > 0 {
            let text = t!("http.ws.dropped", shown = view.items.len(), n = view.count);
            let text = RichText::new(text).size(text::SMALL).color(pal().muted);
            Frame::new()
                .inner_margin(egui::Margin::symmetric(16, 4))
                .show(ui, |ui| ui.label(text));
        }
        let area = egui::ScrollArea::vertical()
            .id_salt("http-socket-messages")
            .auto_shrink([false, false])
            .stick_to_bottom(view.is_live());
        crate::chrome::show_rows(ui, area, ROW, view.items.len(), |ui, range| {
            for item in view.items.range(range) {
                message_row(ui, item);
            }
        });
    }

    /// The field and the Send button at the bottom. A disconnected session cannot send.
    fn socket_input(ui: &mut Ui, view: &mut View) -> Option<String> {
        let mut action = None;
        let open = view.is_open();
        egui::Panel::bottom("http-socket-input")
            .resizable(false)
            .frame(Frame::new().inner_margin(egui::Margin::symmetric(16, 10)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 80.0).max(60.0);
                    let id = ui.make_persistent_id("http-socket-draft");
                    let field = ui.add_enabled(
                        open,
                        TextField::new(&mut view.draft)
                            .id(id)
                            .hint(t!("http.ws.draft"))
                            .width(width),
                    );
                    let entered =
                        field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let ready = open && !view.draft.is_empty();
                    let send = ui.add_enabled(ready, ActionButton::primary(t!("http.ws.send")));
                    if ready && (send.clicked() || entered) {
                        action = Some(view.draft.clone());
                        field.request_focus();
                    }
                });
            });
        action
    }
}

/// `Connected`, with the address, the clock and the number of messages. The address is left out
/// when it is `beside` the pages.
pub(super) fn state_of(view: &View, beside: bool) -> Facts {
    let (lead, tone) = match &view.state {
        State::Connecting => (t!("http.ws.connecting"), Tone::Accent),
        State::Connected => (t!("http.ws.connected"), Tone::Success),
        State::Waiting(..) => (t!("http.ws.waiting"), Tone::Warning),
        State::Disconnected(_) => (t!("http.ws.disconnected"), Tone::Neutral),
        State::Failed(_) => (t!("http.ws.failed_state"), Tone::Error),
    };
    let mut more = facts(view);
    if beside {
        more.retain(|fact| *fact != view.url);
    }
    Facts {
        lead: lead.into_owned(),
        tone,
        more,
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
fn button(view: &View, busy: bool) -> Option<PageButton> {
    let again = match view.state {
        State::Connecting => return None,
        State::Connected | State::Waiting(..) => {
            return Some(PageButton::text(Does::Close, t!("http.ws.close")));
        }
        State::Disconnected(_) => t!("http.ws.reconnect"),
        State::Failed(_) => t!("http.ws.retry"),
    };
    // The request that ran the session is still being kept in the history.
    let again = PageButton::text(Does::Reconnect, again);
    Some(again.primary().enabled(!busy))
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
        FontId::monospace(text::SMALL),
        pal().muted,
    );
    let (symbol, color) = arrow(item);
    painter.text(
        egui::pos2(rect.left() + ARROW_X, middle),
        egui::Align2::CENTER_CENTER,
        symbol,
        FontId::proportional(text::BODY),
        color,
    );
    let text_color = if matches!(item.kind, Kind::Text | Kind::Binary) {
        pal().ink
    } else {
        pal().muted
    };
    let width = (rect.width() - SIZE_WIDTH - TEXT_X).max(40.0);
    let mut job = LayoutJob::simple_singleline(
        item.preview.clone(),
        FontId::monospace(text::SMALL),
        text_color,
    );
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
        FontId::monospace(text::SMALL),
        pal().muted,
    );
    painter.hline(
        rect.x_range(),
        rect.bottom(),
        egui::Stroke::new(1.0, pal().soft_line),
    );
}
