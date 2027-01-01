//! The dock's view of an event stream: one row for each event with its time, its type, its data and its id.
//!
//! The events are kept as they arrive (see [`live::View`]) and only the rows in sight are laid
//! out, so a long stream costs no more to draw than a short one.

use super::{
    head::{Does, Facts, PageButton},
    live::{self, Down, Reason, State, Up},
    tabs::Tab,
    view, websocket,
};
use crate::badge::{Badge, Tone};
use crate::message::Message;
use crate::tabs;
use crate::theme::text;
use crate::{App, Dock, Frame, RichText, Ui, pal};
use egui::{FontId, text::LayoutJob};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The height of an event row.
const ROW: f32 = 30.0;

/// The columns of an event row, from the left edge: the time, then the type of the event.
const TIME_X: f32 = 16.0;
const NAME_X: f32 = 116.0;
/// The width of the column on the right that holds the id.
const ID_WIDTH: f32 = 90.0;

impl App {
    /// Takes in what the thread of a followed stream has said since the last frame.
    pub(super) fn poll_live(&mut self) {
        let Some(handle) = &self.http.live else {
            return;
        };
        for message in handle.drain() {
            if let Up::Sent(sent) = message {
                self.http.sent = Some(sent);
            } else if let Up::Socket(websocket::Event::Connecting(url)) = &message {
                self.http.socket = Some(websocket::View::new(url.clone()));
                self.panels.show(Dock::Http);
            } else if let Some(socket) = &mut self.http.socket {
                socket.apply(message);
            } else if let Up::Opened(response) = message {
                self.http.stream = Some(live::View::new(response));
                self.panels.show(Dock::Http);
            } else if let Some(view) = &mut self.http.stream {
                view.apply(message);
            }
        }
    }

    /// Asks the stream that is being followed to stop; what was received is kept.
    pub(crate) fn stop_http_stream(&mut self) {
        if let Some(handle) = &self.http.live {
            handle.send(Down::Stop);
        }
    }

    /// The stream in `self.http.stream`, with the response `text` of the request behind it
    /// once the stream is over.
    pub(super) fn stream_response(&mut self, ui: &mut Ui, text: &str) {
        let Some(view) = self.http.stream.take() else {
            return;
        };
        let open = view.is_open();
        let buttons = if open {
            vec![PageButton::text(Does::Stop, t!("http.stream.stop"))]
        } else {
            PageButton::of_body(true, false)
        };
        let headers = &view.response.headers;
        // The pages of the scripts that ran for the request show once the stream is over.
        let (page, pressed) = self.http_pages(ui, headers.len(), !open, &buttons);
        self.http_does(&ui.ctx().clone(), pressed, text);
        tabs::panel(ui, page, |ui| {
            if self.http.tab == Tab::Response {
                Self::notes_panel(ui, view.notes.iter().chain(&self.http.notes));
                Self::stream_body(ui, &view);
            } else {
                self.http_tab_content(ui, headers);
            }
        });
        if view.is_open() {
            // The clock in the header moves.
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
        self.http.stream = Some(view);
    }

    /// The rows of the events, the newest at the bottom, or what to say when there are none.
    fn stream_body(ui: &mut Ui, view: &live::View) {
        if let State::Closed(Reason::Failed(error)) = &view.state {
            view::framed(ui, |ui| {
                Message::error(error).code().show(ui);
            });
        }
        if view.events.is_empty() {
            if matches!(view.state, State::Closed(Reason::Server)) {
                let text = RichText::new(t!("http.stream.empty_closed")).color(pal().muted);
                Frame::new()
                    .inner_margin(egui::Margin::symmetric(16, 10))
                    .show(ui, |ui| ui.label(text));
            }
            return;
        }
        if view.dropped() > 0 {
            let text = t!(
                "http.stream.dropped",
                shown = view.events.len(),
                n = view.count
            );
            let text = RichText::new(text).size(text::SMALL).color(pal().muted);
            Frame::new()
                .inner_margin(egui::Margin::symmetric(16, 4))
                .show(ui, |ui| ui.label(text));
        }
        let area = egui::ScrollArea::vertical()
            .id_salt("http-stream-events")
            .auto_shrink([false, false])
            .stick_to_bottom(view.is_open());
        crate::chrome::show_rows(ui, area, ROW, view.events.len(), |ui, range| {
            for received in view.events.range(range) {
                event_row(ui, received);
            }
        });
    }
}

/// `Receiving stream`, with the events, the size and the time.
pub(super) fn state_of(view: &live::View) -> Facts {
    let (lead, tone) = match &view.state {
        State::Waiting => (t!("http.stream.waiting"), Tone::Accent),
        State::Receiving => (t!("http.stream.receiving"), Tone::Accent),
        State::Closed(Reason::Server) => (t!("http.stream.closed"), Tone::Success),
        State::Closed(Reason::Stopped) => (t!("http.stream.stopped"), Tone::Warning),
        State::Closed(Reason::Failed(_)) => (t!("http.stream.error"), Tone::Error),
    };
    Facts {
        lead: lead.into_owned(),
        tone,
        more: facts(view).into(),
    }
}

/// The counters after the state: the events, the size and the time.
fn facts(view: &live::View) -> [String; 3] {
    [
        crate::i18n::plural("http.stream.events", view.count),
        size_text(view.bytes),
        clock_text(view.duration()),
    ]
}

/// `4.1 KB`, `812 B`.
fn size_text(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    }
}

/// `00:18`, or `1:02:03` when the stream lasted an hour.
pub(super) fn clock_text(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// `10:52:01.004` on the clock of the person.
pub(super) fn time_text(at: SystemTime) -> String {
    let (_, _, _, hour, minute, second) = super::clock::local_civil(at);
    let millis = at
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.subsec_millis());
    format!("{hour:02}:{minute:02}:{second:02}.{millis:03}")
}

/// What the color of an event says: `message` is green, `error` red, the rest blue.
fn event_tone(name: &str) -> Tone {
    if name == super::sse::DEFAULT_EVENT {
        Tone::Success
    } else if name == "error" {
        Tone::Error
    } else {
        Tone::Accent
    }
}

/// The data of an event on one line: the line ends show as `⏎`, and a very long text is cut.
fn one_line(data: &str) -> String {
    const MAX: usize = 400;
    let mut text: String = data
        .chars()
        .take(MAX)
        .map(|c| if c == '\n' || c == '\r' { '⏎' } else { c })
        .collect();
    if data.chars().nth(MAX).is_some() {
        text.push('…');
    }
    text
}

/// One event: time, type, data and id, on a row with a line under it.
fn event_row(ui: &mut Ui, received: &live::Received) {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::hover());
    let event = &received.event;
    // What a screen reader says and a QA scenario looks for: `progress: {"percent": 20} (id 8)`.
    response.widget_info(|| {
        let label = match &event.id {
            Some(id) => format!("{}: {} (id {id})", event.name, one_line(&event.data)),
            None => format!("{}: {}", event.name, one_line(&event.data)),
        };
        egui::WidgetInfo::labeled(egui::Role::ListItem, true, label)
    });
    let painter = ui.painter();
    let middle = rect.center().y;
    painter.text(
        egui::pos2(rect.left() + TIME_X, middle),
        egui::Align2::LEFT_CENTER,
        time_text(received.at),
        FontId::monospace(text::SMALL),
        pal().muted,
    );
    let name = Badge::new(&event.name, event_tone(&event.name)).lay_out(painter);
    let name = name.paint(painter, rect.left() + NAME_X, middle);
    // After short names the data begins in one column.
    let data_x = name.left() + name.width().max(66.0) + 14.0;
    let data_width = (rect.right() - ID_WIDTH - data_x).max(40.0);
    let mut job = LayoutJob::simple_singleline(
        one_line(&event.data),
        FontId::monospace(text::SMALL),
        pal().ink,
    );
    job.wrap = egui::text::TextWrapping {
        max_width: data_width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let data = painter.layout_job(job);
    painter.galley(
        egui::pos2(data_x, middle - data.size().y / 2.0),
        data,
        pal().ink,
    );
    if let Some(id) = &event.id {
        painter.text(
            egui::pos2(rect.right() - 16.0, middle),
            egui::Align2::RIGHT_CENTER,
            t!("http.stream.id", id = id),
            FontId::monospace(text::SMALL),
            pal().muted,
        );
    }
    painter.hline(
        rect.x_range(),
        rect.bottom(),
        egui::Stroke::new(1.0, pal().soft_line),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_counts_minutes_and_seconds() {
        assert_eq!(clock_text(Duration::from_secs(18)), "00:18");
        assert_eq!(clock_text(Duration::from_secs(4 * 60 + 9)), "04:09");
        assert_eq!(clock_text(Duration::from_secs(3723)), "1:02:03");
    }

    #[test]
    fn data_is_shown_on_one_line_and_cut_when_long() {
        assert_eq!(one_line("a\nb\r\nc"), "a⏎b⏎⏎c");
        let long = "x".repeat(500);
        assert_eq!(one_line(&long).chars().count(), 401);
    }

    #[test]
    fn a_size_is_bytes_below_a_kilobyte() {
        assert_eq!(size_text(812), "812 B");
        assert_eq!(size_text(4200), "4.1 KB");
    }
}
