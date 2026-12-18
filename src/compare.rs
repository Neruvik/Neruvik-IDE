//! "Diff with HEAD": one file in two versions side by side in an editor tab. Each side can be
//! HEAD, the index, the previous commit, a branch or tag, any commit, or the working copy; the
//! working copy is the open tab's own text, so editing it here is editing the file.

use crate::diff_view::Whitespace;
use crate::diff_view::model::changed_words;
use crate::{App, Context, Path, PathBuf, git, proposal, tools};
use std::ops::Range;

mod view;

/// The filler line of the editable side: a zero-width space that is dropped again from what is
/// typed, so a gap opposite a removed line can be a line of the text box.
pub(crate) const FILLER: char = '\u{200b}';

/// One side of the comparison.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Version {
    #[default]
    Head,
    Index,
    Previous,
    Reference(String),
    Commit(String),
    Work,
}

impl Version {
    /// The name in the toolbar.
    pub fn name(&self, head: &str) -> String {
        match self {
            Self::Head => format!("HEAD \u{b7} {head}"),
            Self::Index => t!("diff.side.index").into_owned(),
            Self::Previous => "HEAD~1".to_owned(),
            Self::Reference(name) => name.clone(),
            Self::Commit(hash) => hash.chars().take(7).collect(),
            Self::Work => t!("compare.work").into_owned(),
        }
    }

    /// What follows the name above the side's text.
    pub fn note(&self) -> String {
        match self {
            Self::Head => t!("compare.note.head"),
            Self::Index => t!("diff.side.staged"),
            Self::Previous => t!("compare.note.previous"),
            Self::Reference(_) => t!("compare.note.reference"),
            Self::Commit(_) => t!("compare.note.commit"),
            Self::Work => t!("compare.note.work"),
        }
        .into_owned()
    }

    fn spec(&self) -> Option<String> {
        match self {
            Self::Head => Some("HEAD".into()),
            Self::Index => Some(String::new()),
            Self::Previous => Some("HEAD~1".into()),
            Self::Reference(name) | Self::Commit(name) => Some(name.clone()),
            Self::Work => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    Same,
    /// A line on both sides that differs.
    Changed,
    Removed,
    Added,
}

/// A row of the comparison: a line of each side, or a gap on one.
#[derive(Clone, Debug, PartialEq)]
pub struct Pair {
    pub left: Option<usize>,
    pub right: Option<usize>,
    pub kind: Match,
    /// The change this row belongs to.
    pub block: Option<usize>,
    pub left_words: Vec<Range<usize>>,
    pub right_words: Vec<Range<usize>>,
}

/// A run of changed rows.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub first_row: usize,
    /// The lines each side has in the block.
    pub left: Range<usize>,
    pub right: Range<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Alignment {
    pub rows: Vec<Pair>,
    pub blocks: Vec<Block>,
}

/// Line up two texts, treating lines that differ only as `mode` ignores as the same.
pub fn align(left: &str, right: &str, mode: Whitespace) -> Alignment {
    let (a, b): (Vec<&str>, Vec<&str>) = (left.split('\n').collect(), right.split('\n').collect());
    let (na, nb): (Vec<String>, Vec<String>) = (
        a.iter().map(|line| mode.normalize(line)).collect(),
        b.iter().map(|line| mode.normalize(line)).collect(),
    );
    let (ra, rb): (Vec<&str>, Vec<&str>) = (
        na.iter().map(String::as_str).collect(),
        nb.iter().map(String::as_str).collect(),
    );
    let mut out = Alignment::default();
    let (mut i, mut j) = (0, 0);
    let (mut gone, mut came): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
    for op in proposal::operations(&ra, &rb) {
        match op {
            proposal::Op::Removed(_) => {
                gone.push(i);
                i += 1;
            }
            proposal::Op::Added(_) => {
                came.push(j);
                j += 1;
            }
            proposal::Op::Same(_) => {
                flush(&mut out, &a, &b, &mut gone, &mut came, mode);
                out.rows.push(Pair {
                    left: Some(i),
                    right: Some(j),
                    kind: Match::Same,
                    block: None,
                    left_words: Vec::new(),
                    right_words: Vec::new(),
                });
                i += 1;
                j += 1;
            }
        }
    }
    flush(&mut out, &a, &b, &mut gone, &mut came, mode);
    out
}

/// Turn a run of removed and added lines into rows of one block.
fn flush(
    out: &mut Alignment,
    a: &[&str],
    b: &[&str],
    gone: &mut Vec<usize>,
    came: &mut Vec<usize>,
    mode: Whitespace,
) {
    if gone.is_empty() && came.is_empty() {
        return;
    }
    let blank =
        |lines: &[&str], at: &usize| mode == Whitespace::BlankLines && lines[*at].trim().is_empty();
    let first_row = out.rows.len();
    let block = out.blocks.len();
    let mut changed = false;
    for at in 0..gone.len().max(came.len()) {
        let (left, right) = (gone.get(at).copied(), came.get(at).copied());
        let ignored = left.is_none_or(|l| blank(a, &l)) && right.is_none_or(|r| blank(b, &r));
        let kind = match (left, right) {
            _ if ignored => Match::Same,
            (Some(_), Some(_)) => Match::Changed,
            (Some(_), None) => Match::Removed,
            _ => Match::Added,
        };
        let (mut left_words, mut right_words) = (Vec::new(), Vec::new());
        if kind == Match::Changed
            && let (Some(l), Some(r)) = (left, right)
            && let Some((before, after)) = changed_words(a[l], b[r])
        {
            (left_words, right_words) = (before, after);
        }
        changed |= kind != Match::Same;
        out.rows.push(Pair {
            left,
            right,
            kind,
            block: Some(block),
            left_words,
            right_words,
        });
    }
    if changed {
        let span = |lines: &[usize]| match (lines.first(), lines.last()) {
            (Some(first), Some(last)) => *first..*last + 1,
            _ => 0..0,
        };
        let (mut left, mut right) = (span(gone), span(came));
        // A gap has no lines: it sits where the lines around it meet.
        let before = &out.rows[..first_row];
        if left.is_empty() {
            let at = before
                .iter()
                .rev()
                .find_map(|row| row.left)
                .map_or(0, |l| l + 1);
            left = at..at;
        }
        if right.is_empty() {
            let at = before
                .iter()
                .rev()
                .find_map(|row| row.right)
                .map_or(0, |r| r + 1);
            right = at..at;
        }
        out.blocks.push(Block {
            first_row,
            left,
            right,
        });
    } else {
        for row in &mut out.rows[first_row..] {
            row.block = None;
        }
    }
    gone.clear();
    came.clear();
}

/// The text of the right side as shown in the editable box: its lines, with a filler line where
/// the left side has a line the right side lacks.
pub fn display(alignment: &Alignment, right: &str) -> String {
    let lines: Vec<&str> = right.split('\n').collect();
    let shown: Vec<String> = alignment
        .rows
        .iter()
        .map(|row| match row.right {
            Some(at) => lines[at].to_owned(),
            None => FILLER.to_string(),
        })
        .collect();
    shown.join("\n")
}

/// What the box holds, as the text of the right side: fillers go, typed text stays.
pub fn undisplay(shown: &str) -> String {
    let lines: Vec<String> = shown
        .split('\n')
        .filter(|line| *line != FILLER.to_string())
        .map(|line| line.replace(FILLER, ""))
        .collect();
    lines.join("\n")
}

/// Where in the box the line `line` of the right side is.
pub fn row_of_right(alignment: &Alignment, line: usize) -> usize {
    alignment
        .rows
        .iter()
        .position(|row| row.right == Some(line))
        .unwrap_or(alignment.rows.len().saturating_sub(1))
}

/// Replace the right side's lines of a block with the left side's.
pub fn take_left(left: &str, right: &str, block: &Block) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (left.split('\n').collect(), right.split('\n').collect());
    let mut lines: Vec<&str> = b[..block.right.start].to_vec();
    lines.extend(&a[block.left.clone()]);
    lines.extend(&b[block.right.end..]);
    lines.join("\n")
}

/// Open state of the comparison tab.
#[derive(Default)]
pub struct Compare {
    pub path: PathBuf,
    pub left: Version,
    pub right: Version,
    texts: [String; 2],
    /// Short hash of HEAD, for the names.
    head: String,
    pub error: Option<String>,
    pub whitespace: Whitespace,
    current: usize,
    jump: Option<usize>,
    /// The caret of the editable side after the last edit, as a line and a column of the text.
    caret: Option<(usize, usize)>,
    cache: Option<Cached>,
    chooser: Option<view::Chooser>,
    branches: Vec<String>,
    commits: Vec<(String, String)>,
}

struct Cached {
    key: (u64, usize, Whitespace, usize),
    alignment: Alignment,
}

impl Compare {
    fn new(path: PathBuf, head: String) -> Self {
        Self {
            path,
            head,
            right: Version::Work,
            ..Self::default()
        }
    }

    /// Whether the right side is the text box of the open file.
    pub fn editable(&self) -> bool {
        self.right == Version::Work
    }

    pub fn change_count(&self) -> usize {
        self.cache
            .as_ref()
            .map_or(0, |cache| cache.alignment.blocks.len())
    }
}

impl App {
    /// Open the comparison of the file with its HEAD version, as the editor toolbar does.
    pub(super) fn open_compare(&mut self, path: &Path, left: Version, ctx: &Context) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let head = git::head(&root).unwrap_or_default();
        let short = head.chars().take(7).collect();
        let mut compare = Compare::new(path.to_path_buf(), short);
        compare.branches = git::branches(&root).unwrap_or_default();
        compare.branches.extend(git::tags(&root));
        compare.commits = self
            .git
            .history
            .iter()
            .map(|row| (row.commit.hash.clone(), row.commit.subject.clone()))
            .collect();
        if let Some(look) = self.workspace.as_ref().and_then(|w| w.settings.diff) {
            compare.whitespace = look.whitespace;
        } else {
            compare.whitespace = self.preferences.diff.whitespace;
        }
        compare.left = left;
        compare.jump = Some(0);
        self.compare = Some(compare);
        self.load_compare(None, ctx);
        self.show_tool(tools::Tool::Compare);
    }

    /// Read the text of the side that changed, or of both.
    pub(super) fn load_compare(&mut self, side: Option<Side>, _ctx: &Context) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let Some(compare) = &mut self.compare else {
            return;
        };
        compare.error = None;
        for (index, which) in [(0, Side::Left), (1, Side::Right)] {
            if side.is_some_and(|only| only != which) {
                continue;
            }
            let version = if which == Side::Left {
                &compare.left
            } else {
                &compare.right
            };
            if let Some(spec) = version.spec() {
                match git::version_text(&root, &compare.path, &spec) {
                    Ok(text) => compare.texts[index] = text,
                    Err(error) => compare.error = Some(error),
                }
            } else {
                let text = self
                    .tabs
                    .iter()
                    .find(|tab| tab.relative == compare.path)
                    .map(|tab| tab.text.clone())
                    .or_else(|| std::fs::read_to_string(root.join(&compare.path)).ok());
                compare.texts[index] = text.unwrap_or_default().replace("\r\n", "\n");
            }
        }
        compare.cache = None;
    }

    /// The text of the open file, for the comparison to follow edits made in the editor.
    pub(super) fn sync_compare(&mut self) {
        let Some(compare) = &mut self.compare else {
            return;
        };
        for (index, version) in [(0, &compare.left), (1, &compare.right)] {
            if *version == Version::Work
                && let Some(tab) = self.tabs.iter().find(|tab| tab.relative == compare.path)
                && compare.texts[index] != tab.text
            {
                compare.texts[index].clone_from(&tab.text);
                compare.cache = None;
            }
        }
    }

    pub(super) fn compare_title(&self) -> Option<String> {
        let compare = self.compare.as_ref()?;
        let name = compare.path.file_name()?.to_string_lossy().into_owned();
        Some(format!(
            "{name} \u{b7} {} \u{2194} {}",
            compare.left.name(&compare.head),
            compare.right.name(&compare.head)
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_aligned_with_gaps_opposite_missing_lines() {
        let left = "a\nb\nc\nd";
        let right = "a\nB\nc\nx\ny\nd";
        let alignment = align(left, right, Whitespace::Keep);
        let kinds: Vec<Match> = alignment.rows.iter().map(|row| row.kind).collect();
        assert_eq!(
            kinds,
            [
                Match::Same,
                Match::Changed,
                Match::Same,
                Match::Added,
                Match::Added,
                Match::Same
            ]
        );
        assert_eq!(alignment.blocks.len(), 2);
        assert_eq!(alignment.blocks[1].left, 3..3);
        assert_eq!(alignment.blocks[1].right, 3..5);
    }

    #[test]
    fn a_whitespace_mode_makes_blank_differences_equal() {
        let alignment = align("a  b\nc", "a b\nc", Whitespace::Amount);
        assert_eq!(alignment.blocks, []);
        assert!(alignment.rows.iter().all(|row| row.kind == Match::Same));
    }

    #[test]
    fn taking_a_change_from_the_left_replaces_the_right_lines() {
        let left = "a\nb\nc";
        let right = "a\nX\nY\nc";
        let alignment = align(left, right, Whitespace::Keep);
        let block = &alignment.blocks[0];
        assert_eq!(take_left(left, right, block), "a\nb\nc");
        let removed = align("a\nb\nc", "a\nc", Whitespace::Keep);
        assert_eq!(take_left("a\nb\nc", "a\nc", &removed.blocks[0]), "a\nb\nc");
    }

    #[test]
    fn the_editable_box_adds_and_drops_fillers() {
        let alignment = align("a\nb\nc", "a\nc", Whitespace::Keep);
        let shown = display(&alignment, "a\nc");
        assert_eq!(shown, format!("a\n{FILLER}\nc"));
        assert_eq!(undisplay(&shown), "a\nc");
        assert_eq!(undisplay(&format!("a\n{FILLER}typed\nc")), "a\ntyped\nc");
        assert_eq!(row_of_right(&alignment, 1), 2);
    }
}
