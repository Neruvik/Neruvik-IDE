//! What the sending thread does with a response that turns out to be an event stream: follows
//! it while the interface shows it, or drops it when nobody is looking, and makes the response
//! the history and the handlers see.

use super::{
    har::StreamFacts,
    live::{self, Reason},
    send::{Opened, Response},
};

/// What was done with a stream.
pub(super) struct Streamed {
    /// What the history keeps besides the lines.
    pub facts: StreamFacts,
    /// Whether the events were followed. A stream in a run is not.
    pub followed: bool,
}

/// Follows `opened` on `link`, or, without a link, closes it. Returns the response with the
/// lines received as its body.
pub(super) fn receive(
    opened: Opened,
    link: Option<&live::Link>,
    notes: &mut Vec<String>,
) -> (Response, Streamed) {
    let Some(link) = link else {
        notes.push(t!("http.stream.not_followed").into_owned());
        let streamed = Streamed {
            facts: StreamFacts::default(),
            followed: false,
        };
        return (opened.into_head(), streamed);
    };
    let followed = live::follow(link, opened);
    let live::Followed {
        head,
        transcript,
        closing,
    } = followed;
    if transcript.dropped > 0 {
        notes.push(t!("http.stream.truncated", lines = transcript.dropped).into_owned());
    }
    if let Reason::Failed(error) = &closing.reason {
        notes.push(t!("http.stream.failed", error = error).into_owned());
    }
    let facts = StreamFacts {
        events: closing.events,
        duration_ms: closing.elapsed_ms,
        dropped_lines: transcript.dropped,
    };
    let response = Response {
        body: transcript.text().into_bytes(),
        elapsed_ms: head.elapsed_ms + closing.elapsed_ms,
        ..head
    };
    (
        response,
        Streamed {
            facts,
            followed: true,
        },
    )
}
