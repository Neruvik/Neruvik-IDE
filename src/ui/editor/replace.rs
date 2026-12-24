//! Replacing the text of a document by one read from disk, while what is on screen stays put.

use super::view::DisplayLines;
use super::{SPACE_ABOVE, editor_selection, refresh_folds, set_editor_selection};
use crate::carets::{Caret, Lines};
use crate::foldview::FoldView;
use crate::undo::Snapshot;
use crate::{Context, Document, proposal};

/// Where the lines of a text went in the text that replaces it.
struct Moved {
    old: Lines,
    new: Lines,
    /// For every line of the old text, the one in its place in the new text.
    lines: Vec<usize>,
}

impl Moved {
    fn between(old: &str, new: &str) -> Self {
        let (before, after): (Vec<&str>, Vec<&str>) =
            (old.split('\n').collect(), new.split('\n').collect());
        let mut lines = Vec::with_capacity(before.len());
        let (mut line, mut removed, mut added) = (0, 0, 0);
        // The lines of a change take the places of those they replace, one by one.
        let replace = |lines: &mut Vec<usize>, line: usize, removed: usize, added: usize| {
            let last = added.saturating_sub(1);
            lines.extend((0..removed).map(|at| line - added + at.min(last)));
        };
        for op in proposal::operations(&before, &after) {
            match op {
                proposal::Op::Removed(_) => removed += 1,
                proposal::Op::Added(_) => {
                    added += 1;
                    line += 1;
                }
                proposal::Op::Same(_) => {
                    replace(&mut lines, line, removed, added);
                    (removed, added) = (0, 0);
                    lines.push(line);
                    line += 1;
                }
            }
        }
        replace(&mut lines, line, removed, added);
        Self {
            old: Lines::new(old),
            new: Lines::new(new),
            lines,
        }
    }

    fn line(&self, line: usize) -> usize {
        let line = self.lines.get(line).or(self.lines.last());
        line.map_or(0, |line| (*line).min(self.new.count() - 1))
    }

    /// The same column of the same line, or the line's end when it is shorter now.
    fn offset(&self, offset: usize) -> usize {
        let line = self.old.line(offset);
        self.new.at(self.line(line), self.old.column(offset))
    }
}

/// The display line at the top of a view scrolled this far.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a line number: rounded down and not negative"
)]
fn top_line(scrolled: f32, row_height: f32) -> usize {
    ((scrolled - SPACE_ABOVE) / row_height).max(0.0) as usize
}

/// Gives the document the text its file has now, as one step to undo. The caret, the selection,
/// the folds and the lines in view stay with their text.
pub(crate) fn replace_text(
    ctx: &Context,
    id: egui::Id,
    tab: &mut Document,
    (text, crlf, disk): (String, bool, String),
    row_height: f32,
) {
    if tab.text == text {
        tab.set_disk_baseline(text, crlf, disk);
        return;
    }
    let moved = Moved::between(&tab.text, &text);
    let (anchor, head) =
        editor_selection(ctx, id, &tab.view.folds).unwrap_or((tab.view.cursor, tab.view.cursor));
    tab.undo
        .checkpoint(&Snapshot::new(&tab.text, &[Caret::range(anchor, head)]));
    let top = |folds: &FoldView, scrolled: f32| {
        let shown = top_line(scrolled, row_height);
        (
            shown,
            moved.line(DisplayLines(folds.projection()).real(shown)),
        )
    };
    let scroll = |scrolled: f32, before: usize, now: usize| {
        (scrolled + (now as f32 - before as f32) * row_height).max(0.0)
    };
    let (shown, line) = top(&tab.view.folds, tab.view.scrolled);
    tab.view.scroll_aside(|folds, scrolled| {
        let (shown, line) = top(folds, scrolled);
        // A view with folds is brought up to date once it is drawn; until then only the lines
        // that moved are known.
        let real = DisplayLines(folds.projection()).real(shown);
        scroll(scrolled, real, line)
    });

    let (anchor, head) = (moved.offset(anchor), moved.offset(head));
    tab.set_disk_text(text, crlf, disk);
    tab.view.cursor = head;
    refresh_folds(ctx, id, tab);
    set_editor_selection(ctx, id, &tab.view.folds, anchor, head);
    let now = DisplayLines(tab.view.folds.projection()).display(line);
    if now != shown {
        tab.view.scroll_to = Some(scroll(tab.view.scrolled, shown, now));
    }
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::Moved;

    /// The line and the column in `new` of the place marked `|` in `old`.
    fn place(old: &str, new: &str) -> (usize, usize) {
        let offset = old.find('|').expect("a mark");
        let moved = Moved::between(&old.replace('|', ""), new);
        let to = moved.offset(offset);
        (moved.new.line(to), moved.new.column(to))
    }

    #[test]
    fn a_place_stays_with_its_line() {
        assert_eq!(place("a\nb|b\nc", "new\na\nbb\nc"), (2, 1), "added above");
        assert_eq!(place("a\nb|b\nc", "bb\nc"), (0, 1), "removed above");
        assert_eq!(place("a\nb|b\nc", "x\na\nbb\nc\ny"), (2, 1), "around it");
        assert_eq!(
            place("a\nb\nc|c\nd", "a1\nb\ncc\nd1\ne"),
            (2, 1),
            "changes on both sides"
        );
    }

    #[test]
    fn a_place_in_a_changed_line_stays_in_the_line_that_replaced_it() {
        assert_eq!(place("a\nold1\nold2 lo|ng\nz", "a\nnew1\nnew2\nz"), (2, 4));
        assert_eq!(place("a\nb\nc|\nz", "a\nz"), (1, 1), "its line is gone");
        assert_eq!(place("a\nb|", ""), (0, 0));
        assert_eq!(place("|", "a\nb"), (0, 0));
    }
}
