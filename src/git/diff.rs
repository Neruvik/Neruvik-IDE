//! A diff ready to be shown, and where its two sides come from.

use super::{
    Change, HunkAction, Path, PathBuf, Place, base_text, diff, diff_view, fs, proposal, stash,
    version_text,
};
use crate::MAX_FILE;

/// A patch made elsewhere, such as a task's branch, ready for the diff view.
pub fn patch_diff(title: &str, patch: &str) -> Diff {
    Diff::from_lines(None, title, patch.lines())
}

/// One of the two whole texts the side-by-side view shows.
pub(super) enum Text<'a> {
    /// The file in a version `git show` takes before a colon; the index is an empty one.
    Version(&'a str, &'a Path),
    /// The file in the working directory.
    Work(&'a Path),
    /// The unsaved text of an open tab.
    Unsaved(&'a str),
    /// The file is not on this side.
    Missing,
}

impl Text<'_> {
    /// The text with `\n` line endings, unless it is too large or not text.
    fn read(&self, root: &Path) -> Option<String> {
        let text = match self {
            Self::Version(spec, path) => version_text(root, path, spec).ok()?,
            Self::Work(path) => {
                let file = root.join(path);
                let metadata = fs::symlink_metadata(&file).ok()?;
                if !metadata.is_file() || metadata.len() > MAX_FILE {
                    return None;
                }
                crate::FileText::read(&file)
                    .ok()?
                    .text
                    .replace("\r\n", "\n")
            }
            Self::Unsaved(text) => (*text).to_owned(),
            Self::Missing => String::new(),
        };
        // What is not text comes from git with replacement characters.
        let shown = text.len() as u64 <= MAX_FILE && !text.contains(['\0', '\u{fffd}']);
        shown.then_some(text)
    }
}

/// Both sides of a change, when the side-by-side view can show them whole.
fn change_texts(
    root: &Path,
    change: &Change,
    place: Place,
    unsaved: Option<&str>,
) -> Option<Box<[String; 2]>> {
    if !matches!(change.mark, 'M' | 'A' | 'D' | 'R' | 'C' | '?') {
        return None;
    }
    let before = change.original.as_deref().unwrap_or(&change.path);
    let left = match place {
        Place::Work => Text::Version("", before),
        Place::Staged | Place::Head => Text::Version("HEAD", before),
    };
    let right = match (place, unsaved) {
        _ if change.mark == 'D' => Text::Missing,
        (Place::Staged, _) => Text::Version("", &change.path),
        (_, Some(text)) => Text::Unsaved(text),
        (_, None) => Text::Work(&change.path),
    };
    Some(Box::new([left.read(root)?, right.read(root)?]))
}

/// The diff of one change, ready for the diff tab.
pub(super) fn shown_diff(
    root: &Path,
    change: &Change,
    place: Place,
    head: &str,
) -> Result<Diff, String> {
    let title = if place == Place::Head {
        t!("git.diff.head")
    } else {
        t!("git.diff.file")
    };
    diff(root, change, place).map(|text| {
        let mut diff =
            Diff::new(change.path.clone(), &title, &text).with_origin(change, place, false, head);
        diff.texts = change_texts(root, change, place, None);
        diff
    })
}

/// A diff between the committed or staged version and the unsaved text of an open tab.
pub fn unsaved_diff(root: &Path, path: &Path, place: Place, text: &str) -> Result<Diff, String> {
    let base = base_text(root, path, place)?;
    let title = if place == Place::Head {
        t!("git.diff.head_unsaved")
    } else {
        t!("git.diff.file_unsaved")
    };
    let lines = proposal::unified(&base, text);
    Ok(Diff::from_lines(
        Some(path.to_path_buf()),
        &title,
        lines.iter().map(String::as_str),
    ))
}

/// A diff of two texts, for the diff tab.
pub fn texts_diff(path: &Path, title: &str, old: &str, new: &str) -> Diff {
    let lines = proposal::unified(old, new);
    Diff::from_lines(
        Some(path.to_path_buf()),
        title,
        lines.iter().map(String::as_str),
    )
}

/// A diff to show in the diff tab, with the changes it was made from when they come from the
/// working tree or the index.
pub struct Diff {
    pub path: Option<PathBuf>,
    pub title: String,
    pub files: Vec<diff_view::model::File>,
    pub added: usize,
    pub removed: usize,
    /// Tells two diffs apart, so what was built for one is not drawn for the next.
    pub serial: u64,
    /// The change and where it is, when hunks of it can be staged or reverted.
    pub origin: Option<(Change, Place)>,
    /// Made from the unsaved text of a tab, so it does not match the file on disk.
    pub unsaved: bool,
    /// The names of the two sides, each with a note, for the side-by-side view.
    pub labels: Option<((String, String), (String, String))>,
    /// The two sides of a comparison, shown as "base → other" before the file's name.
    pub sides: Option<(String, String)>,
    /// The two sides as whole texts, for the side-by-side view; without them it shows the hunks.
    pub(super) texts: Option<Box<[String; 2]>>,
    /// What the diff shows, when its changes can be moved into the working directory.
    pub source: Option<Box<Source>>,
}

/// Where a diff that can move its changes into the working directory comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A file between two sides of the Compare tab; the patch goes from the first to the second.
    Compare {
        from: stash::Rev,
        to: stash::Rev,
        change: Change,
    },
    /// A file of a stash against the commit it was made on.
    Stash { index: usize, change: Change },
}

/// One move of changes into the working directory, as it was applied.
#[derive(Clone, Debug)]
pub struct Moved {
    pub(super) patch: String,
    pub(super) action: HunkAction,
    pub(super) source: Source,
}

impl Moved {
    /// The same patch applied the other way takes the move back.
    pub(super) fn undone(&self) -> Self {
        let action = match self.action {
            HunkAction::Apply => HunkAction::Revert,
            _ => HunkAction::Apply,
        };
        Self {
            action,
            ..self.clone()
        }
    }
}

static DIFF_SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Diff {
    pub(super) fn new(path: PathBuf, title: &str, text: &str) -> Self {
        Self::build(Some(path), title, text)
    }

    pub(super) fn from_lines<'a>(
        path: Option<PathBuf>,
        title: &str,
        lines: impl Iterator<Item = &'a str>,
    ) -> Self {
        let text: Vec<&str> = lines.collect();
        Self::build(path, title, &text.join("\n"))
    }

    fn build(path: Option<PathBuf>, title: &str, text: &str) -> Self {
        let count = |sign: &str, header: &str| {
            text.lines()
                .filter(|line| line.starts_with(sign) && !line.starts_with(header))
                .count()
        };
        Self {
            added: count("+", "+++"),
            removed: count("-", "---"),
            files: diff_view::model::parse(text),
            serial: DIFF_SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            path,
            title: title.to_owned(),
            origin: None,
            unsaved: false,
            labels: None,
            sides: None,
            texts: None,
            source: None,
        }
    }

    /// Adds the whole texts of a change from the unsaved text of its tab.
    pub(super) fn with_unsaved_texts(mut self, root: &Path, text: &str) -> Self {
        self.texts = self
            .origin
            .as_ref()
            .and_then(|(change, place)| change_texts(root, change, *place, Some(text)));
        self
    }

    /// The hunks of every file, in the order the diff view numbers them.
    pub fn hunk(&self, index: usize) -> Option<&crate::hunks::Hunk> {
        self.files.iter().flat_map(|file| &file.hunks).nth(index)
    }

    /// Remember what the diff was made from and name its two sides.
    pub(super) fn with_origin(
        mut self,
        change: &Change,
        place: Place,
        unsaved: bool,
        head: &str,
    ) -> Self {
        let short = head.get(..7).unwrap_or(head);
        let head_side = (
            format!("HEAD \u{b7} {short}"),
            t!("diff.side.previous").into_owned(),
        );
        let work = (
            t!("diff.side.work").into_owned(),
            t!("diff.side.modified").into_owned(),
        );
        self.labels = Some(match place {
            Place::Work => (
                (
                    t!("diff.side.index").into_owned(),
                    t!("diff.side.staged").into_owned(),
                ),
                work,
            ),
            Place::Staged => (
                head_side,
                (
                    t!("diff.side.index").into_owned(),
                    t!("diff.side.staged").into_owned(),
                ),
            ),
            Place::Head => (head_side, work),
        });
        self.origin = Some((change.clone(), place));
        self.unsaved = unsaved;
        self
    }
}

/// Both sides of a file in a comparison, when the side-by-side view can show them whole. A
/// change that would have to be typed into the left side, or that adds or deletes the file in
/// the working directory, is moved as a patch, from the view of the hunks.
pub(super) fn compared_texts(
    root: &Path,
    (from, to): (&stash::Rev, &stash::Rev),
    change: &Change,
    unsaved: Option<&str>,
) -> Option<Box<[String; 2]>> {
    use stash::Rev;
    let before = change.original.as_deref().unwrap_or(&change.path);
    let (left, right) = match (from, to, change.mark) {
        (Rev::Ref(from), Rev::Work, 'M' | 'R' | 'C') => (
            Text::Version(from, before),
            unsaved.map_or(Text::Work(&change.path), Text::Unsaved),
        ),
        (Rev::Ref(from), Rev::Ref(to), 'M' | 'A' | 'D' | 'R' | 'C') => {
            (Text::Version(from, before), Text::Version(to, &change.path))
        }
        _ => return None,
    };
    Some(Box::new([left.read(root)?, right.read(root)?]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::tests::{branch_filter, git_in, init_repo};
    use crate::git::{branches, fs, history, io, log};

    #[test]
    fn unsaved_text_diffs_against_the_index_and_head() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        init_repo(root, &["-b", "main"]);
        fs::create_dir(root.join("src"))?;
        fs::write(root.join("src/a.rs"), "one\r\ntwo\r\n")?;
        git_in(root, &["add", "."]);
        git_in(root, &["commit", "-q", "-m", "first"]);
        fs::write(root.join("src/a.rs"), "one\nTWO\n")?;
        git_in(root, &["add", "."]);
        let path = Path::new("src/a.rs");
        assert_eq!(base_text(root, path, Place::Head).unwrap(), "one\ntwo\n");
        assert_eq!(base_text(root, path, Place::Work).unwrap(), "one\nTWO\n");
        assert_eq!(
            base_text(root, Path::new("new.rs"), Place::Head).unwrap(),
            ""
        );
        let diff = unsaved_diff(root, path, Place::Head, "one\ntwo\nthree\n").unwrap();
        assert_eq!((diff.added, diff.removed), (1, 0));
        let diff = unsaved_diff(root, path, Place::Work, "one\ntwo\nthree\n").unwrap();
        assert_eq!((diff.added, diff.removed), (2, 1));

        git_in(root, &["commit", "-q", "-m", "second"]);
        git_in(root, &["branch", "side", "HEAD~1"]);
        assert_eq!(branches(root).unwrap(), ["main", "side"]);
        let side = history::parse(&log(root, 10, &branch_filter("side")).unwrap());
        assert_eq!(side.len(), 1);
        assert_eq!(side[0].subject, "first");
        let all = history::parse(&log(root, 1, &history::Filter::default()).unwrap());
        assert_eq!(all.len(), 1);
        let (rows, _) = history::load(root, 10, &branch_filter("gone")).unwrap();
        assert_eq!(rows.len(), 2);
        Ok(())
    }
}
