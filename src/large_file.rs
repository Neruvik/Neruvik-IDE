//! Files too large to edit, which are shown for reading only: read in the background, without a
//! language server, folding or colors, and drawn one screen of rows at a time.

mod view;

use crate::encoding::{self, Encoding};
use crate::language::Position;
use crate::{Context, FileText, MAX_FILE, open_problem};
use open_problem::Kind;
use std::cell::Cell;
use std::collections::HashMap;
use std::io::{self, Read as _};
use std::ops::Range;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::SystemTime;
use std::{fs, thread};

pub(crate) use view::Look;

/// The largest file that opens at all: its whole text is held in memory.
pub(crate) const MAX_LARGE_FILE: u64 = 512 * 1024 * 1024;

/// A longer line is shown in several rows, because a row is laid out as a whole.
const MAX_ROW: usize = 1000;

/// How much of a file is looked at before it opens, to tell a binary one.
const HEAD: u64 = 8192;

/// Refuses a file that cannot be shown, from its size and its first bytes.
///
/// # Errors
///
/// Fails when the file cannot be read, is too large even for reading, or is binary.
pub(crate) fn check(path: &Path, size: u64) -> io::Result<()> {
    if size > MAX_LARGE_FILE {
        return Err(crate::app::document::invalid(Kind::TooLarge));
    }
    let mut head = Vec::new();
    fs::File::open(path)?.take(HEAD).read_to_end(&mut head)?;
    if encoding::looks_binary(&head) {
        return Err(crate::app::document::invalid(Kind::Binary));
    }
    Ok(())
}

/// A piece of a line that is drawn in one go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Row {
    /// Where it starts in the text, in bytes.
    start: u32,
    /// The line it belongs to, from 0.
    line: u32,
}

/// The text of a file with an index of its rows.
#[derive(Debug)]
struct Text {
    /// The whole text, with the line endings it has on disk.
    content: String,
    rows: Vec<Row>,
    encoding: Encoding,
}

/// Sizes stay below 4 GiB, as [`MAX_LARGE_FILE`] does even for UTF-16 written as UTF-8.
fn small(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

impl Text {
    fn new(text: String, encoding: Encoding) -> Self {
        let mut rows = Vec::new();
        let mut start = 0;
        for (line, content) in text.split('\n').enumerate() {
            let end = start + content.len();
            let mut row = start;
            loop {
                rows.push(Row {
                    start: small(row),
                    line: small(line),
                });
                if end - row <= MAX_ROW {
                    break;
                }
                row = text.floor_char_boundary(row + MAX_ROW);
            }
            start = end + 1;
        }
        rows.shrink_to_fit();
        Self {
            content: text,
            rows,
            encoding,
        }
    }

    fn from_disk(disk: Vec<u8>) -> Result<Self, Kind> {
        // Nearly every file is plain UTF-8, whose bytes need no second copy.
        let (text, encoding) = match encoding::decode_plain(disk) {
            Ok(text) => (text, Encoding::default()),
            Err(disk) => encoding::decode(&disk)?,
        };
        Ok(Self::new(text, encoding))
    }

    fn start(&self, row: usize) -> usize {
        self.rows
            .get(row)
            .map_or(self.content.len(), |row| row.start as usize)
    }

    /// The bytes of a row, without the line ending.
    fn range(&self, row: usize) -> Range<usize> {
        let start = self.start(row);
        let content = &self.content[start..self.start(row + 1)];
        let content = content.strip_suffix('\n').unwrap_or(content);
        let content = content.strip_suffix('\r').unwrap_or(content);
        start..start + content.len()
    }

    fn row_of(&self, offset: usize) -> usize {
        self.rows
            .partition_point(|row| row.start as usize <= offset)
            .saturating_sub(1)
    }

    /// The first row of a line, or of the last one.
    fn row_of_line(&self, line: usize) -> usize {
        let line = line.min(self.line_count() - 1);
        self.rows.partition_point(|row| (row.line as usize) < line)
    }

    fn line_count(&self) -> usize {
        self.rows.last().map_or(1, |row| row.line as usize + 1)
    }

    /// The offset of a column, where `width` says how many columns a character takes. Stops at
    /// the end of the line.
    fn offset(&self, line: usize, column: usize, width: fn(char) -> usize) -> usize {
        let start = self.start(self.row_of_line(line));
        let mut left = column;
        for (at, character) in self.content[start..].char_indices() {
            let ends = character == '\n' || self.content[start + at..].starts_with("\r\n");
            if ends || left < width(character) {
                return start + at;
            }
            left -= width(character);
            if left == 0 {
                return start + at + character.len_utf8();
            }
        }
        self.content.len()
    }

    /// The offset after `length` characters, with a line ending counted as one.
    fn after(&self, offset: usize, length: usize) -> usize {
        let mut left = length;
        for (at, character) in self.content[offset..].char_indices() {
            if left == 0 {
                return offset + at;
            }
            if !self.content[offset + at..].starts_with("\r\n") || character != '\r' {
                left -= 1;
            }
        }
        self.content.len()
    }

    fn position(&self, offset: usize) -> Position {
        let line = self.rows[self.row_of(offset)].line as usize;
        let start = self.start(self.row_of_line(line));
        Position {
            line,
            character: self.content[start..offset].encode_utf16().count(),
        }
    }
}

/// Where to go once the text is there.
#[derive(Clone, Copy, Debug)]
enum Jump {
    /// A place with columns in UTF-16 units, and a number of characters to select there.
    Select(Position, usize),
    /// A line, with columns in characters.
    Line(Position),
    Offset(usize),
}

/// The selected bytes: `anchor` stays while `head`, the caret, moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Selection {
    anchor: usize,
    head: usize,
}

impl Selection {
    fn at(offset: usize) -> Self {
        Self {
            anchor: offset,
            head: offset,
        }
    }

    fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
}

/// The part of the text that a pane shows.
#[derive(Clone, Copy, Debug, Default)]
struct Scroll {
    /// The first row, with the part of it above the edge. An `f32` of pixels would not tell
    /// neighboring rows apart in a file of millions of them.
    top: f64,
    left: f32,
}

/// What tells that a file is still the one that was read.
type Stamp = (u64, Option<SystemTime>);

fn stamp(metadata: &fs::Metadata) -> Stamp {
    (metadata.len(), metadata.modified().ok())
}

/// A file open for reading only.
#[derive(Default)]
pub(crate) struct LargeFile {
    content: Option<Text>,
    /// Why the last reading failed.
    failed: Option<String>,
    /// The file is to be read again.
    outdated: bool,
    loading: Option<Receiver<io::Result<(Text, Stamp)>>>,
    stamp: Option<Stamp>,
    selection: Selection,
    position: Cell<Option<(usize, Position)>>,
    jump: Option<Jump>,
    /// Scroll the pane with the focus to the caret.
    reveal: bool,
    scrolls: HashMap<egui::Id, Scroll>,
}

impl LargeFile {
    /// A file that is read when it is first shown.
    pub(crate) fn new() -> Self {
        Self {
            outdated: true,
            ..Self::default()
        }
    }

    pub(crate) fn reload(&mut self) {
        self.outdated = true;
    }

    /// Whether the file is not the one shown any more. One that was not read yet will be.
    pub(crate) fn changed(&self, metadata: &fs::Metadata) -> bool {
        self.stamp.is_some_and(|read| read != stamp(metadata))
    }

    /// Reads the file in the background when that is due, and takes what was read.
    fn poll(&mut self, path: &Path, ctx: &Context) {
        if let Some(loading) = &self.loading {
            let result = match loading.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return,
                Err(error @ TryRecvError::Disconnected) => Err(io::Error::other(error)),
            };
            self.loading = None;
            match result {
                Ok((content, stamp)) => self.show(content, stamp),
                Err(error) => {
                    self.content = None;
                    self.failed = Some(error.to_string());
                }
            }
        }
        if !std::mem::take(&mut self.outdated) {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let (path, ctx) = (path.to_path_buf(), ctx.clone());
        thread::spawn(move || {
            // Whoever closed the file does not wait for it.
            let _ = sender.send(read(&path));
            ctx.request_repaint();
        });
        self.loading = Some(receiver);
    }

    fn show(&mut self, content: Text, stamp: Stamp) {
        let clamp = |offset| content.content.floor_char_boundary(offset);
        self.selection = Selection {
            anchor: clamp(self.selection.anchor),
            head: clamp(self.selection.head),
        };
        self.position.take();
        self.content = Some(content);
        self.stamp = Some(stamp);
        self.failed = None;
        if let Some(jump) = self.jump.take() {
            self.go(jump);
        }
    }

    fn go(&mut self, jump: Jump) {
        let Some(content) = &self.content else {
            self.jump = Some(jump);
            return;
        };
        self.selection = match jump {
            Jump::Select(at, length) => {
                let start = content.offset(at.line, at.character, char::len_utf16);
                Selection {
                    anchor: start,
                    head: content.after(start, length),
                }
            }
            Jump::Line(at) => Selection::at(content.offset(at.line, at.character, |_| 1)),
            Jump::Offset(offset) => Selection::at(content.content.floor_char_boundary(offset)),
        };
        self.reveal = true;
    }

    /// Selects `length` characters at a place with columns in UTF-16 units.
    pub(crate) fn select(&mut self, position: Position, length: usize) {
        self.go(Jump::Select(position, length));
    }

    /// Goes to a line, with columns in characters.
    pub(crate) fn go_to_line(&mut self, position: Position) {
        self.go(Jump::Line(position));
    }

    /// Goes back to where [`Self::caret`] was.
    pub(crate) fn go_to(&mut self, caret: usize) {
        self.go(Jump::Offset(caret));
    }

    pub(crate) fn caret(&self) -> usize {
        self.selection.head
    }

    pub(crate) fn position(&self) -> Position {
        let caret = self.caret();
        if let Some((_, position)) = self.position.get().filter(|(at, _)| *at == caret) {
            return position;
        }
        let position = self
            .content
            .as_ref()
            .map_or(Position::default(), |content| content.position(caret));
        self.position.set(Some((caret, position)));
        position
    }

    pub(crate) fn line_count(&self) -> usize {
        self.content.as_ref().map_or(1, Text::line_count)
    }

    pub(crate) fn encoding(&self) -> Option<Encoding> {
        self.content.as_ref().map(|content| content.encoding)
    }

    /// The whole text, once it was read.
    pub(crate) fn text(&self) -> Option<&str> {
        self.content
            .as_ref()
            .map(|content| content.content.as_str())
    }

    /// The selected text with `\n` line endings.
    pub(crate) fn selected_text(&self) -> Option<String> {
        let selected = &self.text()?[self.selection.range()];
        (!selected.is_empty()).then(|| selected.replace("\r\n", "\n"))
    }

    /// Selects the next place with this text, from the start again after the last one. False
    /// when there is none.
    pub(crate) fn find_next(&mut self, wanted: &str) -> bool {
        let Some(text) = self.text() else {
            return false;
        };
        let from = self.selection.range().end;
        let found = text[from..]
            .find(wanted)
            .map(|at| from + at)
            .or_else(|| text.find(wanted));
        if let Some(anchor) = found {
            self.selection = Selection {
                anchor,
                head: anchor + wanted.len(),
            };
            self.reveal = true;
        }
        found.is_some()
    }
}

fn read(path: &Path) -> io::Result<(Text, Stamp)> {
    let metadata = path.metadata()?;
    check(path, metadata.len())?;
    let content = Text::from_disk(fs::read(path)?).map_err(crate::app::document::invalid)?;
    Ok((content, stamp(&metadata)))
}

/// A text file as it opens: to be edited, or for reading only.
pub(crate) enum Opened {
    Text(FileText),
    Large,
}

/// Opens a text file in the way its size allows.
///
/// # Errors
///
/// Fails when the path is not a readable file, or the file is not text the editor can show.
pub(crate) fn open(path: &Path, metadata: &fs::Metadata) -> io::Result<Opened> {
    if !metadata.is_file() {
        return Err(io::Error::other(t!("app.error.not_a_file")));
    }
    if metadata.len() > MAX_FILE {
        check(path, metadata.len())?;
        return Ok(Opened::Large);
    }
    FileText::read(path).map(Opened::Text)
}

#[cfg(test)]
mod tests;
