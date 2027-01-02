//! The files of a pull request as they are drawn: their hunks, the lines a comment can go on, and
//! the colors of the code.

use super::kept::Spot;
use super::model::Side;
use crate::diff_view::Layout;
use crate::diff_view::model::{self, Cell, Kind, Row, Shown};
use crate::theme::{Palette, text};
use crate::ui::editor::{file_syntax_set, syntax_for};
use crate::{hunks, pal};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;
use syntect::highlighting::Theme;
use syntect::parsing::SyntaxSet;

/// A file with more lines than this has no colors: they would be made in the frame that shows it.
const MOST_COLORED: usize = 5_000;

/// What takes one row of a file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Item {
    /// The line between two hunks, which says where the second one is.
    Gap(usize),
    /// A line, or a pair of them side by side, by its hunk and its place there.
    Line(usize, usize),
}

#[derive(Default)]
pub(super) struct File {
    pub path: String,
    /// What it was called before, if that was something else.
    pub old_path: Option<String>,
    pub added: usize,
    pub removed: usize,
    pub binary: bool,
    /// Tells one version of the changes from another.
    pub print: String,
    pub shown: Vec<Shown>,
    /// The hunks side by side; none while they are shown inline.
    pub pairs: Vec<Vec<(Cell, Cell)>>,
    pub items: Vec<Item>,
    /// The item of each line of either version.
    places: HashMap<(Side, u32), usize>,
    /// The characters of the longest line.
    pub widest: usize,
    /// The layout and the palette that the rows were made for.
    made: Option<(Layout, &'static str)>,
    /// How high its card was when it was last drawn.
    pub height: Option<f32>,
}

/// A path of a diff without its `a/` or `b/`. Git puts one with unusual characters in quotes, with
/// the bytes of the character as octal numbers.
fn path_of(text: &str) -> Option<String> {
    let text = text.trim_end_matches('\t');
    let path = match text
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        Some(quoted) => Cow::Owned(unquoted(quoted)),
        None => Cow::Borrowed(text),
    };
    let path = path
        .strip_prefix("a/")
        .or_else(|| path.strip_prefix("b/"))?;
    Some(path.to_owned())
}

fn unquoted(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes().peekable();
    while let Some(byte) = rest.next() {
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        let Some(next) = rest.next() else { break };
        bytes.push(match next {
            b'n' => b'\n',
            b't' => b'\t',
            b'0'..=b'7' => {
                let mut value = u32::from(next - b'0');
                for _ in 0..2 {
                    if let Some(digit) = rest.next_if(|digit| (b'0'..=b'7').contains(digit)) {
                        value = value * 8 + u32::from(digit - b'0');
                    }
                }
                u8::try_from(value).unwrap_or(b'?')
            }
            other => other,
        });
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// FNV-1a: the same in every version of the app, as it is kept with the project.
fn print_of<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    let mut sum = 0xcbf2_9ce4_8422_2325_u64;
    for line in lines {
        for byte in line.bytes().chain(*b"\n") {
            sum = (sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    format!("{sum:016x}")
}

/// A file that a patch changes, with the lines it adds and removes.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct Changed {
    pub path: String,
    pub added: usize,
    pub removed: usize,
}

/// The files that a patch changes, in its order.
pub(crate) fn changed(patch: &str) -> Vec<Changed> {
    let file = |file: File| Changed {
        path: file.path,
        added: file.added,
        removed: file.removed,
    };
    files(patch).into_iter().map(file).collect()
}

/// The part of a patch about one file.
pub(crate) fn patch_of<'a>(patch: &'a str, path: &str) -> Option<&'a str> {
    let is = |section: &&str| File::read(section).is_some_and(|file| file.path == path);
    sections(patch).into_iter().find(is)
}

/// The files of a diff, in its order.
pub(super) fn files(diff: &str) -> Vec<File> {
    sections(diff).into_iter().filter_map(File::read).collect()
}

/// A diff cut into its files.
fn sections(diff: &str) -> Vec<&str> {
    let mut sections = Vec::new();
    let mut from = None;
    let mut at = 0;
    for line in diff.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            sections.extend(from.map(|from| &diff[from..at]));
            from = Some(at);
        }
        at += line.len();
    }
    sections.extend(from.map(|from| &diff[from..]));
    sections
}

impl File {
    fn read(section: &str) -> Option<Self> {
        let head = || section.lines().take_while(|line| !line.starts_with("@@"));
        let after = |start: &str| head().find_map(|line| line.strip_prefix(start));
        let old = after("--- ")
            .and_then(path_of)
            .or_else(|| after("rename from ").map(str::to_owned));
        let new = after("+++ ")
            .and_then(path_of)
            .or_else(|| after("rename to ").map(str::to_owned));
        let named = || {
            // Without lines that changed there is only the title: `diff --git a/x b/x`.
            let names = section.lines().next()?.strip_prefix("diff --git ")?;
            let half = names.len() / 2;
            path_of(names.get(half..)?.trim_start())
        };
        let path = new.or_else(|| old.clone()).or_else(named)?;
        let hunks = hunks::parse(section);
        let shown: Vec<Shown> = hunks
            .iter()
            .map(|hunk| model::show(hunk, model::Whitespace::Keep))
            .collect();
        let lines = || hunks.iter().flat_map(|hunk| &hunk.lines);
        let widest = lines().map(|line| line.chars().count()).max();
        Some(Self {
            old_path: old.filter(|old| *old != path),
            path,
            added: hunks.iter().map(|hunk| hunk.counts().0).sum(),
            removed: hunks.iter().map(|hunk| hunk.counts().1).sum(),
            binary: head()
                .any(|line| line.starts_with("Binary files") || line == "GIT binary patch"),
            print: print_of(lines().map(String::as_str)),
            shown,
            widest: widest.unwrap_or_default(),
            ..Self::default()
        })
    }

    /// The name without its directory, and the directory.
    pub(super) fn name(&self) -> (&str, &str) {
        self.path
            .rsplit_once('/')
            .map_or((&*self.path, ""), |(directory, name)| (name, directory))
    }

    /// Makes the rows for this layout. The colors are made when the file is first drawn.
    pub(super) fn lay_out(&mut self, layout: Layout) {
        if self.made.is_some_and(|(made, _)| made == layout) {
            return;
        }
        self.arrange(layout);
        self.made = Some((layout, ""));
        self.height = None;
    }

    fn arrange(&mut self, layout: Layout) {
        self.pairs = match layout {
            Layout::Inline => Vec::new(),
            Layout::Split => {
                let sides = self.shown.iter().map(|shown| model::sides(&shown.rows));
                sides.collect()
            }
        };
        self.items.clear();
        self.places.clear();
        for (hunk, shown) in self.shown.iter().enumerate() {
            if hunk > 0 {
                self.items.push(Item::Gap(hunk));
            }
            let first = self.items.len();
            let mut place = |row: &Row, side, at: usize| {
                let line = if side == Side::Left { row.old } else { row.new };
                if let Some(line) = line.and_then(|line| u32::try_from(line).ok()) {
                    self.places.insert((side, line), first + at);
                }
            };
            let mut rows = 0;
            if let Some(pairs) = self.pairs.get(hunk) {
                for (at, (left, right)) in pairs.iter().enumerate() {
                    for (cell, side) in [(left, Side::Left), (right, Side::Right)] {
                        if let Some(row) = cell {
                            place(row, side, at);
                        }
                    }
                    rows += 1;
                }
            } else {
                for (at, row) in shown.rows.iter().enumerate() {
                    place(row, Side::Left, at);
                    place(row, Side::Right, at);
                    rows += 1;
                }
            }
            self.items
                .extend((0..rows).map(|row| Item::Line(hunk, row)));
        }
    }

    /// Colors the code, unless it has the colors of this palette.
    pub(super) fn color(&mut self, defaults: &SyntaxSet, theme: &Theme) {
        let palette: &Palette = pal();
        let Some((layout, colored)) = self.made else {
            return;
        };
        let lines: usize = self.shown.iter().map(|shown| shown.rows.len()).sum();
        if colored == palette.id || lines > MOST_COLORED {
            return;
        }
        self.made = Some((layout, palette.id));
        let path = Path::new(&self.path);
        let set = file_syntax_set(defaults, path);
        let grammar = (syntax_for(set, path), set, theme);
        for shown in &mut self.shown {
            // Each version is read on its own: a removed line does not go on in an added one.
            for (own, other) in [(Kind::Removed, Kind::Added), (Kind::Added, Kind::Removed)] {
                let code: String = shown
                    .rows
                    .iter()
                    .filter(|row| row.kind != other)
                    .flat_map(|row| [&*row.text, "\n"])
                    .collect();
                let colored = crate::ui::colored_lines(&code, grammar, (text::CODE, 0.0));
                let rows = shown.rows.iter_mut().filter(|row| row.kind != other);
                for (row, line) in rows.zip(colored) {
                    if row.kind == own || own == Kind::Added {
                        let ends = line.sections.iter();
                        row.colors = ends
                            .map(|part| (usize::from(part.byte_range.end), part.format.color))
                            .collect();
                    }
                }
            }
        }
        self.arrange(layout);
    }

    /// The item with this line.
    pub(super) fn place(&self, side: Side, line: u32) -> Option<usize> {
        self.places.get(&(side, line)).copied()
    }

    /// The line at an item, on one of its sides when they are beside each other.
    fn row(&self, item: usize, side: Side) -> Option<&Row> {
        let Item::Line(hunk, at) = *self.items.get(item)? else {
            return None;
        };
        match self.pairs.get(hunk) {
            Some(pairs) => {
                let (left, right) = pairs.get(at)?;
                let (own, other) = match side {
                    Side::Left => (left, right),
                    Side::Right => (right, left),
                };
                own.as_ref().or(other.as_ref())
            }
            None => self.shown[hunk].rows.get(at),
        }
    }

    /// The text of an item, for a screen reader.
    pub(super) fn text(&self, item: usize) -> &str {
        self.row(item, Side::Right).map_or("", |row| &row.text)
    }

    /// Where a comment on this item goes. A line that did not change belongs to the new version.
    pub(super) fn spot(&self, item: usize, side: Side) -> Option<Spot> {
        let row = self.row(item, side)?;
        let number = |line: Option<usize>| line.and_then(|line| u32::try_from(line).ok());
        let (line, side, other) = match row.kind {
            Kind::Removed => (row.old, Side::Left, None),
            Kind::Added => (row.new, Side::Right, None),
            Kind::Context => (row.new, Side::Right, row.old),
        };
        Some(Spot {
            path: self.path.clone(),
            old_path: self.old_path.clone(),
            line: number(line)?,
            side,
            other: number(other),
        })
    }

    fn changed(&self, item: usize) -> bool {
        [Side::Left, Side::Right]
            .into_iter()
            .filter_map(|side| self.row(item, side))
            .any(|row| row.kind != Kind::Context)
    }

    /// The items where changes begin: a run of lines that were added or removed.
    pub(super) fn changes(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.items.len())
            .filter(|item| self.changed(*item) && (*item == 0 || !self.changed(*item - 1)))
    }

    /// The items of the change that begins at `first`.
    pub(super) fn change(&self, first: usize) -> std::ops::Range<usize> {
        let end = (first..self.items.len()).find(|item| !self.changed(*item));
        first..end.unwrap_or(self.items.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -10,3 +10,4 @@ fn x()\n keep\n-old\n+new\n+more\n tail\n@@ -30,2 +31,2 @@\n-last\n+end\n same\n\\ No newline at end of file\ndiff --git a/gone.txt b/gone.txt\ndeleted file mode 100644\n--- a/gone.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\ndiff --git a/one.rs b/two.rs\nsimilarity index 100%\nrename from one.rs\nrename to two.rs\ndiff --git a/logo.png b/logo.png\nindex 1..2 100644\nBinary files a/logo.png and b/logo.png differ\n";

    #[test]
    fn every_file_of_the_diff_is_there() {
        let files = files(DIFF);
        let seen: Vec<_> = files
            .iter()
            .map(|file| (&*file.path, file.added, file.removed, file.binary))
            .collect();
        assert_eq!(
            seen,
            [
                ("src/a.rs", 3, 2, false),
                ("gone.txt", 0, 1, false),
                ("two.rs", 0, 0, false),
                ("logo.png", 0, 0, true),
            ]
        );
        assert_eq!(files[2].old_path.as_deref(), Some("one.rs"));
        assert_eq!(files[0].name(), ("a.rs", "src"));
    }

    #[test]
    fn a_patch_is_told_by_its_files() {
        let changed = changed(DIFF);
        assert_eq!(changed.len(), 4);
        assert_eq!((changed[0].added, changed[0].removed), (3, 2));
        let one = patch_of(DIFF, "gone.txt").unwrap_or_default();
        assert!(one.starts_with("diff --git a/gone.txt") && one.ends_with("-bye\n"));
        assert_eq!(patch_of(DIFF, "none"), None);
    }

    #[test]
    fn a_path_in_quotes_is_read() {
        assert_eq!(
            path_of("\"b/za\\305\\274 \\\"x\\\".rs\"").as_deref(),
            Some("zaż \"x\".rs")
        );
        assert_eq!(path_of("/dev/null"), None);
    }

    #[test]
    fn a_comment_finds_its_line_in_both_layouts() {
        for layout in [Layout::Inline, Layout::Split] {
            let mut files = files(DIFF);
            let file = &mut files[0];
            file.lay_out(layout);
            let at = |side, line| file.place(side, line).expect("the line is in the diff");
            let removed = file.spot(at(Side::Left, 11), Side::Left).expect("a line");
            assert_eq!((removed.line, removed.side), (11, Side::Left));
            let kept = file.spot(at(Side::Right, 13), Side::Right).expect("a line");
            assert_eq!((kept.line, kept.side), (13, Side::Right));
            assert_eq!(kept.other, Some(12));
            assert_eq!(file.place(Side::Right, 20), None);
            assert_eq!(file.changes().count(), 2);
            assert_eq!(
                file.items
                    .iter()
                    .filter(|i| matches!(i, Item::Gap(_)))
                    .count(),
                1
            );
        }
    }

    #[test]
    fn only_other_lines_make_other_changes() {
        let moved = DIFF.replace("@@ -10,3 +10,4 @@", "@@ -20,3 +20,4 @@");
        let edited = DIFF.replace("+more", "+less");
        assert_eq!(files(DIFF)[0].print, files(&moved)[0].print);
        assert_ne!(files(DIFF)[0].print, files(&edited)[0].print);
    }

    #[test]
    fn the_colors_reach_both_layouts() {
        let syntax = SyntaxSet::load_defaults_newlines();
        let themes = syntect::highlighting::ThemeSet::load_defaults();
        let mut files = files(&DIFF.replace(" keep", " let keep = 1;"));
        files[0].lay_out(Layout::Split);
        files[0].color(&syntax, &themes.themes["base16-ocean.dark"]);
        assert!(files[0].shown[0].rows[0].colors.len() > 1);
        let (left, right) = &files[0].pairs[0][0];
        assert_eq!(left, right);
        assert!(left.as_ref().is_some_and(|row| row.colors.len() > 1));
    }
}
