//! What a unified diff shows: hunks of numbered rows, whitespace modes applied on top of the
//! exact patch, the changed words inside modified lines, and the pairing of lines for the
//! side-by-side view.
//!
//! The patch itself is never rewritten. Whitespace modes only decide what to *show*, so a hunk
//! that is staged or reverted is still applied exactly as git produced it.

use crate::{hunks, proposal};
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// How whitespace differences count, as git's `--ignore-*` options do.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Whitespace {
    #[default]
    Keep,
    EndOfLine,
    Amount,
    All,
    BlankLines,
}

impl Whitespace {
    pub const ALL: [Self; 5] = [
        Self::Keep,
        Self::EndOfLine,
        Self::Amount,
        Self::All,
        Self::BlankLines,
    ];

    pub(crate) fn normalize(self, line: &str) -> String {
        match self {
            Self::Keep | Self::BlankLines => line.to_owned(),
            Self::EndOfLine => line.trim_end().to_owned(),
            Self::Amount => line.split_whitespace().collect::<Vec<_>>().join(" "),
            Self::All => line.chars().filter(|c| !c.is_whitespace()).collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Context,
    Removed,
    Added,
}

/// Byte ranges of a line.
pub type Words = Vec<Range<usize>>;

/// One line of a hunk.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub kind: Kind,
    pub old: Option<usize>,
    pub new: Option<usize>,
    pub text: String,
    /// Byte ranges of the words that differ from the line this one was paired with.
    pub words: Vec<Range<usize>>,
    /// The colors of the code: up to which byte each one goes. Without them the text is plain.
    pub colors: Vec<(usize, egui::Color32)>,
}

impl Row {
    fn new(kind: Kind, old: Option<usize>, new: Option<usize>, text: &str) -> Self {
        Self {
            kind,
            old,
            new,
            text: text.to_owned(),
            words: Vec::new(),
            colors: Vec::new(),
        }
    }
}

/// A hunk as shown: the rows left after the whitespace mode, and whether the mode erased
/// every change in it.
#[derive(Clone, Debug)]
pub struct Shown {
    pub header: String,
    /// The text after the second `@@`: usually the function the hunk is in.
    pub section: String,
    pub rows: Vec<Row>,
    pub whitespace_only: bool,
}

impl Shown {
    /// The `@@ -a,b +c,d @@` part of the header, without the function name.
    pub fn header_range(&self) -> String {
        match self.header.match_indices("@@").nth(1) {
            Some((at, _)) => self.header[..at + 2].to_owned(),
            None => self.header.clone(),
        }
    }
}

/// A file of the diff with the hunks git found in it, exactly as git printed them.
#[derive(Clone, Debug)]
pub struct File {
    pub path: String,
    pub hunks: Vec<hunks::Hunk>,
    pub binary: bool,
}

/// Split a unified diff into files. Text before the first `@@` of a file is the file's header.
pub fn parse(raw: &str) -> Vec<File> {
    let mut files: Vec<File> = Vec::new();
    for hunk in hunks::parse(raw) {
        let path = hunk.path.to_string_lossy().into_owned();
        match files.last_mut() {
            Some(file) if file.path == path => file.hunks.push(hunk),
            _ => files.push(File {
                path,
                hunks: vec![hunk],
                binary: false,
            }),
        }
    }
    if files.is_empty() && raw.lines().any(|line| line.starts_with("Binary files")) {
        files.push(File {
            path: String::new(),
            hunks: Vec::new(),
            binary: true,
        });
    }
    files
}

/// `@@ -a,b +c,d @@ section` as the first old line, the first new line and the section.
pub fn header(text: &str) -> (usize, usize, String) {
    let mut numbers = text.split_whitespace().skip(1).map(|part| {
        part.trim_start_matches(['-', '+'])
            .split(',')
            .next()
            .and_then(|number| number.parse::<usize>().ok())
            .unwrap_or(1)
    });
    let old = numbers.next().unwrap_or(1);
    let new = numbers.next().unwrap_or(1);
    let section = text
        .splitn(3, "@@")
        .nth(2)
        .map_or_default(|rest| rest.trim().to_owned());
    (old, new, section)
}

/// The rows of a hunk before any whitespace mode.
pub fn rows(hunk: &hunks::Hunk) -> Vec<Row> {
    let (mut old, mut new, _) = header(&hunk.header);
    let mut rows = Vec::new();
    for line in &hunk.lines {
        let Some(sign) = line.chars().next() else {
            continue;
        };
        let text = &line[sign.len_utf8()..];
        match sign {
            '+' => {
                rows.push(Row::new(Kind::Added, None, Some(new), text));
                new += 1;
            }
            '-' => {
                rows.push(Row::new(Kind::Removed, Some(old), None, text));
                old += 1;
            }
            ' ' => {
                rows.push(Row::new(Kind::Context, Some(old), Some(new), text));
                old += 1;
                new += 1;
            }
            _ => {}
        }
    }
    rows
}

/// Apply a whitespace mode to a hunk: lines that differ only by whitespace become context.
pub fn show(hunk: &hunks::Hunk, mode: Whitespace) -> Shown {
    let (_, _, section) = header(&hunk.header);
    let original = rows(hunk);
    let had_changes = original.iter().any(|row| row.kind != Kind::Context);
    let mut shown = if mode == Whitespace::Keep {
        original
    } else {
        ignore(&original, mode)
    };
    pair_words(&mut shown);
    let whitespace_only = mode != Whitespace::Keep
        && had_changes
        && shown.iter().all(|row| row.kind == Kind::Context);
    Shown {
        header: hunk.header.clone(),
        section,
        rows: shown,
        whitespace_only,
    }
}

/// Keep the changes that survive the mode, and turn the rest into context.
fn ignore(rows: &[Row], mode: Whitespace) -> Vec<Row> {
    let mut out = Vec::with_capacity(rows.len());
    let mut index = 0;
    while index < rows.len() {
        if rows[index].kind == Kind::Context {
            out.push(rows[index].clone());
            index += 1;
            continue;
        }
        let end = rows[index..]
            .iter()
            .position(|row| row.kind == Kind::Context)
            .map_or(rows.len(), |len| index + len);
        out.extend(refine(&rows[index..end], mode));
        index = end;
    }
    out
}

/// One run of removed and added rows, with the lines that match under `mode` taken out.
fn refine(run: &[Row], mode: Whitespace) -> Vec<Row> {
    let removed: Vec<&Row> = run.iter().filter(|row| row.kind == Kind::Removed).collect();
    let added: Vec<&Row> = run.iter().filter(|row| row.kind == Kind::Added).collect();
    let old: Vec<String> = removed
        .iter()
        .map(|row| mode.normalize(&row.text))
        .collect();
    let new: Vec<String> = added.iter().map(|row| mode.normalize(&row.text)).collect();
    let old_lines: Vec<&str> = old.iter().map(String::as_str).collect();
    let new_lines: Vec<&str> = new.iter().map(String::as_str).collect();
    let (mut r, mut a) = (0, 0);
    let (mut gone, mut came): (Vec<Row>, Vec<Row>) = (Vec::new(), Vec::new());
    let mut out = Vec::new();
    let flush = |out: &mut Vec<Row>, gone: &mut Vec<Row>, came: &mut Vec<Row>| {
        out.append(gone);
        out.append(came);
    };
    for op in proposal::operations(&old_lines, &new_lines) {
        match op {
            proposal::Op::Same(_) => {
                flush(&mut out, &mut gone, &mut came);
                let mut row = added[a].clone();
                row.kind = Kind::Context;
                row.old = removed[r].old;
                out.push(row);
                r += 1;
                a += 1;
            }
            proposal::Op::Removed(_) => {
                if mode != Whitespace::BlankLines || !removed[r].text.trim().is_empty() {
                    gone.push(removed[r].clone());
                }
                r += 1;
            }
            proposal::Op::Added(_) => {
                if mode == Whitespace::BlankLines && added[a].text.trim().is_empty() {
                    flush(&mut out, &mut gone, &mut came);
                    let mut row = added[a].clone();
                    row.kind = Kind::Context;
                    out.push(row);
                } else {
                    came.push(added[a].clone());
                }
                a += 1;
            }
        }
    }
    flush(&mut out, &mut gone, &mut came);
    out
}

/// Mark the words that changed between the removed and added line of each pair in a run.
fn pair_words(rows: &mut [Row]) {
    let mut index = 0;
    while index < rows.len() {
        if rows[index].kind == Kind::Context {
            index += 1;
            continue;
        }
        let end = rows[index..]
            .iter()
            .position(|row| row.kind == Kind::Context)
            .map_or(rows.len(), |len| index + len);
        let removed: Vec<usize> = (index..end)
            .filter(|at| rows[*at].kind == Kind::Removed)
            .collect();
        let added: Vec<usize> = (index..end)
            .filter(|at| rows[*at].kind == Kind::Added)
            .collect();
        for (old, new) in removed.iter().zip(&added) {
            if let Some((before, after)) = changed_words(&rows[*old].text, &rows[*new].text) {
                rows[*old].words = before;
                rows[*new].words = after;
            }
        }
        index = end;
    }
}

/// Split into words, runs of blanks and single symbols.
fn tokens(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut previous: Option<u8> = None;
    for (at, c) in text.char_indices() {
        let class = if c.is_alphanumeric() || c == '_' {
            1
        } else if c.is_whitespace() {
            2
        } else {
            0
        };
        if previous != Some(class) || class == 0 {
            if at > start {
                parts.push(&text[start..at]);
            }
            start = at;
        }
        previous = Some(class);
    }
    if start < text.len() {
        parts.push(&text[start..]);
    }
    parts
}

/// The byte ranges that differ in each of two lines, or `None` when the lines have too little
/// in common for highlighting single words to help.
pub fn changed_words(old: &str, new: &str) -> Option<(Words, Words)> {
    let (a, b) = (tokens(old), tokens(new));
    let (mut at_old, mut at_new) = (0, 0);
    let (mut before, mut after): (Vec<Range<usize>>, Vec<Range<usize>>) = (Vec::new(), Vec::new());
    let mut common = 0;
    for op in proposal::operations(&a, &b) {
        match op {
            proposal::Op::Same(token) => {
                common += token.trim().len();
                at_old += token.len();
                at_new += token.len();
            }
            proposal::Op::Removed(token) => {
                push(&mut before, at_old..at_old + token.len());
                at_old += token.len();
            }
            proposal::Op::Added(token) => {
                push(&mut after, at_new..at_new + token.len());
                at_new += token.len();
            }
        }
    }
    let longest = old.trim().len().max(new.trim().len());
    (longest > 0 && common * 10 >= longest * 3).then_some((before, after))
}

fn push(ranges: &mut Vec<Range<usize>>, range: Range<usize>) {
    match ranges.last_mut() {
        Some(last) if last.end == range.start => last.end = range.end,
        _ => ranges.push(range),
    }
}

/// A line or a gap on one side of the side-by-side view.
pub type Cell = Option<Row>;

/// The rows as left and right cells: unchanged lines on both sides, a removed line against the
/// added line that replaces it, and a gap opposite a line that has no partner.
pub fn sides(rows: &[Row]) -> Vec<(Cell, Cell)> {
    let mut pairs = Vec::new();
    let mut index = 0;
    while index < rows.len() {
        if rows[index].kind == Kind::Context {
            pairs.push((Some(rows[index].clone()), Some(rows[index].clone())));
            index += 1;
            continue;
        }
        let end = rows[index..]
            .iter()
            .position(|row| row.kind == Kind::Context)
            .map_or(rows.len(), |len| index + len);
        let removed: Vec<&Row> = rows[index..end]
            .iter()
            .filter(|row| row.kind == Kind::Removed)
            .collect();
        let added: Vec<&Row> = rows[index..end]
            .iter()
            .filter(|row| row.kind == Kind::Added)
            .collect();
        for at in 0..removed.len().max(added.len()) {
            pairs.push((
                removed.get(at).map(|r| (*r).clone()),
                added.get(at).map(|r| (*r).clone()),
            ));
        }
        index = end;
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "diff --git a/a.rs b/a.rs\nindex 1..2 100644\n--- a/a.rs\n+++ b/a.rs\n\
@@ -1,4 +1,4 @@ fn main\n one\n-let x = 1;\n+let  x = 1; \n three\n four\n\
@@ -20,2 +20,3 @@ fn other\n keep\n-old name\n+new name\n+extra\n";

    fn files() -> Vec<File> {
        parse(PATCH)
    }

    #[test]
    fn hunks_are_numbered_from_their_header() {
        let file = &files()[0];
        assert_eq!(file.path, "a.rs");
        let rows = rows(&file.hunks[0]);
        assert_eq!(rows[1].old, Some(2));
        assert_eq!(rows[2].new, Some(2));
        assert_eq!(rows[3].old, Some(3));
        assert_eq!(rows[3].new, Some(3));
        assert_eq!(header("@@ -20,2 +20,3 @@ fn other").2, "fn other");
    }

    #[test]
    fn a_whitespace_mode_turns_blank_changes_into_context() {
        let file = &files()[0];
        let strict = show(&file.hunks[0], Whitespace::Keep);
        assert!(!strict.whitespace_only);
        let eol = show(&file.hunks[0], Whitespace::EndOfLine);
        assert!(!eol.whitespace_only, "the doubled space is not at the end");
        let amount = show(&file.hunks[0], Whitespace::Amount);
        assert!(amount.whitespace_only);
        assert!(amount.rows.iter().all(|row| row.kind == Kind::Context));
        let second = show(&file.hunks[1], Whitespace::All);
        assert!(!second.whitespace_only);
    }

    #[test]
    fn blank_lines_are_ignored_but_other_changes_stay() {
        let patch = "diff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -1,2 +1,4 @@\n a\n+\n+\n b\n";
        let file = &parse(patch)[0];
        let shown = show(&file.hunks[0], Whitespace::BlankLines);
        assert!(shown.whitespace_only);
        let kept = show(&file.hunks[0], Whitespace::Keep);
        assert!(!kept.whitespace_only);
    }

    #[test]
    fn changed_words_are_found_inside_a_modified_line() {
        let (before, after) = changed_words(r#"dialog("Delete?");"#, "dialog(ask(path));").unwrap();
        assert!(!before.is_empty() && !after.is_empty());
        let new = "dialog(ask(path));";
        assert!(after.iter().any(|range| new[range.clone()].contains("ask")));
        assert!(changed_words("abcdef", "uvwxyz").is_none());
    }

    #[test]
    fn side_by_side_pairs_a_removed_line_with_its_replacement() {
        let file = &files()[0];
        let rows = show(&file.hunks[1], Whitespace::Keep).rows;
        let pairs = sides(&rows);
        assert_eq!(pairs.len(), 3);
        assert_eq!(pairs[1].0.as_ref().unwrap().text, "old name");
        assert_eq!(pairs[1].1.as_ref().unwrap().text, "new name");
        assert!(pairs[2].0.is_none());
        assert_eq!(pairs[2].1.as_ref().unwrap().text, "extra");
    }
}
