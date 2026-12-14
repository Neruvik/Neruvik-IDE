//! Server-sent events: the text of a `text/event-stream` response read into lines and
//! events, as the HTML standard describes it.
//!
//! The parser is fed the bytes as they arrive, in pieces of any size, and gives back what
//! they completed. It knows nothing about sockets, threads or the editor. Lines end with `LF`,
//! `CR` or `CRLF`; a `CR` at the end of a piece waits for the next one to see whether an `LF`
//! follows. Lines are split on bytes and decoded afterwards, so a character that is cut in two
//! by the network stays whole.

/// The type an event has when the server names none.
pub const DEFAULT_EVENT: &str = "message";

/// One dispatched event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Event {
    /// The `event:` field, or [`DEFAULT_EVENT`].
    pub name: String,
    /// The `data:` lines, joined with `\n`.
    pub data: String,
    /// The last `id:` the server gave, which stays in force for later events.
    pub id: Option<String>,
}

/// What a line or an event of the stream means for whoever reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Event(Event),
    /// A `: text` line, which servers send to keep the connection open.
    Comment(String),
    /// `retry: 3000`: how long the server asks a client to wait before reconnecting.
    Retry(u64),
}

/// What one piece of bytes completed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Fed {
    /// The complete lines, without their line ends, in the order they came.
    pub lines: Vec<String>,
    /// The events, comments and reconnection times the lines made.
    pub items: Vec<Item>,
}

/// An event stream being read.
#[derive(Debug, Default)]
pub struct Parser {
    /// The bytes of a line that is not complete.
    pending: Vec<u8>,
    /// The last byte of the previous piece was a `CR`, so an `LF` that starts this one belongs to it.
    after_cr: bool,
    /// Whether anything has been read yet, so that only a first `BOM` is dropped.
    started: bool,
    name: String,
    data: Vec<String>,
    /// Whether the event being read has a `data:` line, even an empty one.
    has_data: bool,
    last_id: Option<String>,
}

impl Parser {
    /// Reads `bytes`, which continue what was fed before.
    pub fn push(&mut self, bytes: &[u8]) -> Fed {
        let mut fed = Fed::default();
        let mut bytes = bytes;
        if !self.started && !bytes.is_empty() {
            self.started = true;
            bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        }
        for &byte in bytes {
            if std::mem::take(&mut self.after_cr) && byte == b'\n' {
                continue;
            }
            match byte {
                b'\n' | b'\r' => {
                    self.after_cr = byte == b'\r';
                    let line =
                        String::from_utf8_lossy(&std::mem::take(&mut self.pending)).into_owned();
                    self.line(&line, &mut fed.items);
                    fed.lines.push(line);
                }
                _ => self.pending.push(byte),
            }
        }
        fed
    }

    /// The stream ended. An event that was not closed by an empty line is dropped, as the
    /// standard says; a line without its end is still a line of the transcript.
    pub fn finish(&mut self) -> Fed {
        let mut fed = Fed::default();
        if !self.pending.is_empty() {
            let line = String::from_utf8_lossy(&std::mem::take(&mut self.pending)).into_owned();
            fed.lines.push(line);
        }
        self.name.clear();
        self.data.clear();
        self.has_data = false;
        fed
    }

    fn line(&mut self, line: &str, items: &mut Vec<Item>) {
        if line.is_empty() {
            self.dispatch(items);
            return;
        }
        if let Some(comment) = line.strip_prefix(':') {
            items.push(Item::Comment(
                comment.strip_prefix(' ').unwrap_or(comment).to_owned(),
            ));
            return;
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => value.clone_into(&mut self.name),
            "data" => {
                self.data.push(value.to_owned());
                self.has_data = true;
            }
            // An id with a NUL in it is ignored.
            "id" if !value.contains('\0') => self.last_id = Some(value.to_owned()),
            "retry" => {
                if !value.is_empty()
                    && value.bytes().all(|byte| byte.is_ascii_digit())
                    && let Ok(milliseconds) = value.parse()
                {
                    items.push(Item::Retry(milliseconds));
                }
            }
            _ => {}
        }
    }

    /// An empty line: the event read so far is complete. One without a `data:` line is not
    /// an event.
    fn dispatch(&mut self, items: &mut Vec<Item>) {
        let name = std::mem::take(&mut self.name);
        let has_data = std::mem::take(&mut self.has_data);
        let data = std::mem::take(&mut self.data);
        if !has_data {
            return;
        }
        items.push(Item::Event(Event {
            name: if name.is_empty() {
                DEFAULT_EVENT.to_owned()
            } else {
                name
            },
            data: data.join("\n"),
            id: self.last_id.clone(),
        }));
    }
}

/// The events of a complete transcript, as the history keeps it and the handlers read it.
pub fn events(text: &str) -> Vec<Event> {
    let mut parser = Parser::default();
    let mut items = parser.push(text.as_bytes()).items;
    // A transcript is made of whole lines; the closing empty line may be missing.
    items.extend(parser.push(b"\n").items);
    items
        .into_iter()
        .filter_map(|item| match item {
            Item::Event(event) => Some(event),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(name: &str, data: &str, id: Option<&str>) -> Item {
        Item::Event(Event {
            name: name.to_owned(),
            data: data.to_owned(),
            id: id.map(str::to_owned),
        })
    }

    #[test]
    fn an_event_has_a_name_data_and_an_id() {
        let mut parser = Parser::default();
        let fed = parser.push(b"event: progress\ndata: {\"percent\": 20}\nid: 8\n\n");
        assert_eq!(
            fed.items,
            [event("progress", "{\"percent\": 20}", Some("8"))]
        );
        assert_eq!(
            fed.lines,
            ["event: progress", "data: {\"percent\": 20}", "id: 8", ""]
        );
    }

    #[test]
    fn an_event_without_a_name_is_a_message() {
        let fed = Parser::default().push(b"data: hi\n\n");
        assert_eq!(fed.items, [event(DEFAULT_EVENT, "hi", None)]);
    }

    #[test]
    fn several_data_lines_join_with_a_line_feed() {
        let fed = Parser::default().push(b"data: a\ndata:\ndata: b\n\n");
        assert_eq!(fed.items, [event(DEFAULT_EVENT, "a\n\nb", None)]);
    }

    #[test]
    fn only_the_first_space_after_the_colon_is_dropped() {
        let fed = Parser::default().push(b"data:  two\ndata:none\n\n");
        assert_eq!(fed.items, [event(DEFAULT_EVENT, " two\nnone", None)]);
    }

    #[test]
    fn crlf_cr_and_lf_all_end_a_line() {
        for ending in ["\r\n", "\r", "\n"] {
            let text = format!("event: a{ending}data: b{ending}{ending}");
            let fed = Parser::default().push(text.as_bytes());
            assert_eq!(fed.items, [event("a", "b", None)], "{ending:?}");
            assert_eq!(fed.lines, ["event: a", "data: b", ""], "{ending:?}");
        }
    }

    #[test]
    fn a_cr_and_the_lf_after_it_in_the_next_piece_are_one_line_end() {
        let mut parser = Parser::default();
        let mut fed = parser.push(b"data: a\r");
        fed.lines.extend(parser.push(b"\ndata: b\r\n").lines);
        let last = parser.push(b"\r\n");
        assert_eq!(last.items, [event(DEFAULT_EVENT, "a\nb", None)]);
        assert_eq!(fed.lines, ["data: a", "data: b"]);
    }

    #[test]
    fn a_character_cut_in_two_by_the_network_stays_whole() {
        let bytes = "data: zażółć\n\n".as_bytes();
        let cut = bytes.iter().position(|&byte| byte == 0xC5).unwrap_or(0) + 1;
        let mut parser = Parser::default();
        assert_eq!(parser.push(&bytes[..cut]).items, []);
        let fed = parser.push(&bytes[cut..]);
        assert_eq!(fed.items, [event(DEFAULT_EVENT, "zażółć", None)]);
    }

    #[test]
    fn a_leading_byte_order_mark_is_dropped() {
        let fed = Parser::default().push(b"\xEF\xBB\xBFdata: x\n\n");
        assert_eq!(fed.items, [event(DEFAULT_EVENT, "x", None)]);
    }

    #[test]
    fn the_id_stays_for_the_events_after_it() {
        let fed = Parser::default().push(b"id: 7\ndata: a\n\ndata: b\n\nid: 9\ndata: c\n\n");
        assert_eq!(
            fed.items,
            [
                event(DEFAULT_EVENT, "a", Some("7")),
                event(DEFAULT_EVENT, "b", Some("7")),
                event(DEFAULT_EVENT, "c", Some("9")),
            ]
        );
    }

    #[test]
    fn comments_and_retry_are_items_of_their_own() {
        let fed = Parser::default().push(b": keep-alive\nretry: 3000\nretry: soon\ndata: x\n\n");
        assert_eq!(
            fed.items,
            [
                Item::Comment("keep-alive".to_owned()),
                Item::Retry(3000),
                event(DEFAULT_EVENT, "x", None),
            ]
        );
    }

    #[test]
    fn an_empty_line_without_data_dispatches_nothing() {
        let fed = Parser::default().push(b"event: lonely\n\nid: 3\n\n");
        assert_eq!(fed.items, []);
        // The name did not leak into the event after it.
        let more = Parser::default().push(b"event: lonely\n\ndata: x\n\n");
        assert_eq!(more.items, [event(DEFAULT_EVENT, "x", None)]);
    }

    #[test]
    fn an_event_cut_off_at_the_end_is_dropped_but_its_lines_are_kept() {
        let mut parser = Parser::default();
        let fed = parser.push(b"data: done\n\ndata: cut");
        assert_eq!(fed.items, [event(DEFAULT_EVENT, "done", None)]);
        assert_eq!(parser.finish().lines, ["data: cut"]);
    }

    #[test]
    fn a_transcript_is_read_back_into_its_events() {
        let text = "event: a\ndata: 1\n\n: ping\ndata: 2\n";
        let read = events(text);
        assert_eq!(read.len(), 2);
        assert_eq!(
            (read[1].name.as_str(), read[1].data.as_str()),
            ("message", "2")
        );
    }

    #[test]
    fn a_field_without_a_colon_is_the_field_with_an_empty_value() {
        let fed = Parser::default().push(b"data\n\n");
        assert_eq!(fed.items, [event(DEFAULT_EVENT, "", None)]);
    }
}
