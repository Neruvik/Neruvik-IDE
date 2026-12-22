//! Empty room between the lines of a laid-out text, which the text itself knows nothing of.
//!
//! A comparison lines two texts up by leaving a gap where one of them lacks lines. The gaps
//! only move the rows of the layout, so the caret, the selection and copying see the text
//! as it is.

use std::sync::Arc;

use egui::{Galley, vec2};

/// Room left above a line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gap {
    /// The line below the gap, counted from zero; one past the last leaves room at the end.
    pub line: usize,
    /// In points.
    pub height: f32,
}

/// Lays gaps between lines, and keeps the last result for as long as nothing changes.
#[derive(Clone, Debug, Default)]
pub struct Spacing {
    last: Option<(Arc<Galley>, Vec<Gap>, Arc<Galley>)>,
}

impl Spacing {
    /// The same layout with `gaps`, which are ordered by line.
    pub fn apply(&mut self, galley: &Arc<Galley>, gaps: &[Gap]) -> Arc<Galley> {
        if gaps.is_empty() {
            self.last = None;
            return Arc::clone(galley);
        }
        if let Some((source, known, spaced)) = &self.last
            && Arc::ptr_eq(source, galley)
            && known == gaps
        {
            return Arc::clone(spaced);
        }
        let spaced = Arc::new(spaced(galley, gaps));
        self.last = Some((Arc::clone(galley), gaps.to_vec(), Arc::clone(&spaced)));
        spaced
    }
}

fn spaced(galley: &Galley, gaps: &[Gap]) -> Galley {
    let mut spaced = galley.clone();
    let mut gaps = gaps.iter().peekable();
    let (mut line, mut shift) = (0, 0.0);
    for row in &mut spaced.rows {
        while let Some(gap) = gaps.next_if(|gap| gap.line <= line) {
            shift += gap.height;
        }
        row.pos.y += shift;
        line += usize::from(row.ends_with_newline);
    }
    spaced.mesh_bounds.max.y += shift;
    shift += gaps.map(|gap| gap.height).sum::<f32>();
    spaced.rect.max += vec2(0.0, shift);
    spaced
}

/// The gaps after an edit that added (or removed, when negative) `added` lines at `line`,
/// until they are worked out for the new text: those below the edit stay with their lines.
pub fn shifted(gaps: &[Gap], line: usize, added: isize) -> Vec<Gap> {
    gaps.iter()
        .map(|gap| Gap {
            line: if gap.line > line {
                gap.line.saturating_add_signed(added).max(line + 1)
            } else {
                gap.line
            },
            ..*gap
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use egui::{Color32, Context, FontId, RawInput, text::CCursor};

    use super::*;

    fn galley(text: &str) -> Arc<Galley> {
        let ctx = Context::default();
        let mut galley = None;
        let mut output = ctx.run_ui(RawInput::default(), |ui| {
            galley = Some(ui.painter().layout_no_wrap(
                text.to_owned(),
                FontId::monospace(12.0),
                Color32::WHITE,
            ));
        });
        output.textures_delta.clear();
        galley.expect("a frame was drawn")
    }

    fn tops(galley: &Galley) -> Vec<f32> {
        galley.rows.iter().map(|row| row.pos.y).collect()
    }

    fn gap(line: usize, height: f32) -> Gap {
        Gap { line, height }
    }

    #[test]
    fn gaps_push_the_lines_below_them_down() {
        let plain = galley("a\nb\nc");
        let spaced = Spacing::default().apply(&plain, &[gap(1, 40.0), gap(3, 20.0)]);
        let before = tops(&plain);
        assert_eq!(
            tops(&spaced),
            [before[0], before[1] + 40.0, before[2] + 40.0]
        );
        assert_eq!(spaced.rect.height(), plain.rect.height() + 60.0);
    }

    #[test]
    fn a_gap_can_come_before_the_first_line() {
        let plain = galley("a\nb");
        let spaced = Spacing::default().apply(&plain, &[gap(0, 20.0)]);
        assert_eq!(tops(&spaced), [20.0, tops(&plain)[1] + 20.0]);
    }

    #[test]
    fn the_caret_does_not_stop_in_a_gap() {
        let spaced = Spacing::default().apply(&galley("a\nb"), &[gap(1, 100.0)]);
        let below = spaced.cursor_from_pos(vec2(0.0, 90.0));
        assert_eq!(
            below.index.0, 2,
            "a click in the gap goes to the nearest line"
        );
        let (down, _) = spaced.cursor_down_one_row(&CCursor::new(0), None);
        assert_eq!(down.index.0, 2);
    }

    #[test]
    fn the_layout_is_kept_until_the_gaps_change() {
        let plain = galley("a\nb");
        let mut spacing = Spacing::default();
        let first = spacing.apply(&plain, &[gap(1, 20.0)]);
        assert!(Arc::ptr_eq(&first, &spacing.apply(&plain, &[gap(1, 20.0)])));
        assert!(!Arc::ptr_eq(
            &first,
            &spacing.apply(&plain, &[gap(1, 40.0)])
        ));
        assert!(Arc::ptr_eq(&plain, &spacing.apply(&plain, &[])));
    }

    #[test]
    fn gaps_below_an_edit_follow_their_lines() {
        let gaps = [gap(1, 20.0), gap(4, 20.0)];
        assert_eq!(shifted(&gaps, 2, 1), [gap(1, 20.0), gap(5, 20.0)]);
        assert_eq!(shifted(&gaps, 2, -5), [gap(1, 20.0), gap(3, 20.0)]);
    }
}
