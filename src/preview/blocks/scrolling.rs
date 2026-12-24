//! Where a rendered text is in its pane. The blocks out of view are laid out over the frames
//! after the first one; until then their heights are estimates. What is in view stays in its
//! place when a height above it turns out to be another one.

use super::{Block, GAP, Prepared};
use crate::Ui;
use crate::panes::PaneId;
use egui::scroll_area::State;
use egui::{Id, IdSalt, ScrollArea};

/// How far a block can be out of view and still count as being there. It covers the margin
/// around the blocks, which their places leave out.
const SLACK: f32 = 2.0 * GAP;

/// The height of a block in a pane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Height {
    pub(super) pane: PaneId,
    pub(super) points: f32,
    /// False for an estimate, and for a height from before a change of the width or the look.
    pub(super) measured: bool,
}

/// A block that stays where it is on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Anchor {
    /// The number of the block; the number of blocks for the end of the text.
    pub(super) block: usize,
    /// From the top of the first block to the top of this one, as it was drawn.
    pub(super) top: f32,
    pub(super) height: f32,
}

/// What a pane shows.
#[derive(Debug)]
pub(super) struct View {
    pub(super) pane: PaneId,
    /// The width that the heights are for.
    pub(super) width: f32,
    /// The blocks in view.
    pub(super) shown: Vec<Anchor>,
    /// The anchor that this pass keeps in place.
    pub(super) fixed: Option<Anchor>,
    /// The anchor that the last pass could not keep in place, for the next one.
    pub(super) held: Option<Anchor>,
    /// The height of all blocks as they were drawn.
    pub(super) total: f32,
    /// The offset at which the end of the text is in view, less the height of all blocks.
    past_total: f32,
    at_start: bool,
    at_end: bool,
    /// The frame that measured blocks out of view last.
    pub(super) measured_in: Option<u64>,
}

impl View {
    pub(super) const fn new(pane: PaneId, width: f32) -> Self {
        Self {
            pane,
            width,
            shown: Vec::new(),
            fixed: None,
            held: None,
            total: 0.0,
            past_total: 0.0,
            at_start: true,
            at_end: false,
            measured_in: None,
        }
    }

    /// The anchor for a view that begins at `offset` and is `height` high: the first block that
    /// was in view before and still is. While the bar is dragged, only the end is one: the bar
    /// follows the pointer, wherever a correction puts it.
    fn anchor_at(
        &self,
        (offset, height): (f32, f32),
        blocks: usize,
        dragged: bool,
    ) -> Option<Anchor> {
        let in_view = |anchor: &&Anchor| {
            anchor.top + anchor.height + SLACK > offset && anchor.top < offset + height
        };
        let end = Anchor {
            block: blocks,
            top: self.total,
            height: 0.0,
        };
        self.held
            .or_else(|| self.shown.iter().find(in_view).copied())
            .filter(|_| !dragged)
            .or_else(|| self.at_end.then_some(end))
    }

    /// Follows an edit that replaced the blocks in `changed` of `old` with `new` others.
    pub(super) fn follow(&mut self, changed: &std::ops::Range<usize>, new: usize) {
        if self.at_start {
            // What is added before the first block comes into view, and nothing is above it.
            self.shown.clear();
        }
        let follow = |anchor: Anchor| {
            let block = if anchor.block >= changed.end {
                anchor.block - changed.len() + new
            } else if anchor.block < changed.start {
                anchor.block
            } else {
                return None;
            };
            Some(Anchor { block, ..anchor })
        };
        self.shown = self.shown.drain(..).filter_map(follow).collect();
        self.held = self.held.and_then(follow);
    }
}

impl Block {
    /// Its height in the pane, if it was laid out there.
    #[cfg(test)]
    pub(super) fn height(&self, pane: PaneId) -> Option<f32> {
        let known = self.known_height(pane).filter(|height| height.measured);
        known.map(|height| height.points)
    }

    fn known_height(&self, pane: PaneId) -> Option<Height> {
        self.heights
            .iter()
            .find(|height| height.pane == pane)
            .copied()
    }

    /// Its height in the pane, or a guess from the length of its text.
    pub(super) fn height_or_guess(&mut self, view: (PaneId, f32), text_size: f32) -> Height {
        let (pane, width) = view;
        self.known_height(pane).unwrap_or_else(|| {
            let per_row = (width / (0.5 * text_size)).max(1.0);
            let rows = (self.source.chars().count() as f32 / per_row).ceil();
            let lines = self.source.trim_end().lines().count() as f32;
            let points = (rows.max(lines).max(1.0) * 1.3 * text_size).round();
            self.set_height(Height {
                pane,
                points,
                measured: false,
            })
        })
    }

    pub(super) fn set_height(&mut self, height: Height) -> Height {
        self.heights.retain(|known| known.pane != height.pane);
        self.heights.push(height);
        height
    }

    /// Keeps the heights only as estimates.
    pub(super) fn doubt_heights(&mut self) {
        for height in &mut self.heights {
            height.measured = false;
        }
    }
}

impl Prepared {
    /// Shows `contents`, which [`draw`](Self::draw) the blocks, in a pane that scrolls.
    pub(in crate::preview) fn show(
        &mut self,
        ui: &mut Ui,
        (salt, pane): (IdSalt, PaneId),
        contents: impl FnOnce(&mut Ui, &mut Self),
    ) {
        // The area makes its id like this, from the salt it is given.
        let scroll = ui.make_persistent_id(IdSalt::new(salt));
        let offset = self.corrected_offset(ui, (scroll, pane));
        let mut area = ScrollArea::vertical()
            .id_salt(salt)
            .auto_shrink([false, false]);
        let bounces = ui.spacing().scroll.kinetic.rubber_band;
        if let Some(offset) = offset {
            area = area.vertical_scroll_offset(offset);
            // The area knows only the length of the text before the correction. It would pull
            // back an offset past that.
            ui.spacing_mut().scroll.kinetic.rubber_band = false;
        }
        let output = area.show(ui, |ui| contents(ui, self));
        debug_assert_eq!(output.id, scroll, "the offset of another area was read");
        ui.spacing_mut().scroll.kinetic.rubber_band = bounces;
        if let Some(view) = self.views.iter_mut().find(|view| view.pane == pane) {
            let end = output.content_size.y - output.inner_rect.height();
            view.past_total = end - view.total;
            let offset = output.state.unclamped_offset().y;
            view.at_start = offset < 1.0;
            view.at_end = end > 0.0 && offset >= end - 1.0;
        }
    }

    /// Where to scroll to, so that what was in view is still there with the heights known now.
    /// What the person scrolled since is part of the offset and is kept. None if it is right.
    fn corrected_offset(&mut self, ui: &Ui, (scroll, pane): (Id, PaneId)) -> Option<f32> {
        let offset = State::load(ui.ctx(), scroll)?.unclamped_offset().y;
        let dragged = ui
            .ctx()
            .read_response(scroll.with(1_usize))
            .is_some_and(|bar| bar.is_pointer_button_down_on());
        let blocks = self.blocks.len();
        let view = self.views.iter_mut().find(|view| view.pane == pane)?;
        let anchor = view.anchor_at((offset, ui.available_height()), blocks, dragged);
        view.held = None;
        view.fixed = None;
        let anchor = anchor?;
        let width = view.width;
        let top = self.top_of(anchor.block, (pane, width));
        let view = self.views.iter_mut().find(|view| view.pane == pane)?;
        view.fixed = Some(Anchor { top, ..anchor });
        let corrected = if anchor.block == blocks {
            top + view.past_total
        } else {
            offset + top - anchor.top
        };
        ((corrected - offset).abs() > 0.01).then(|| corrected.max(0.0))
    }

    /// From the top of the first block to the top of this one, or to the end of the text.
    pub(super) fn top_of(&mut self, block: usize, view: (PaneId, f32)) -> f32 {
        let text_size = self.look.text_size;
        let mut end = 0.0;
        let mut gap = 0.0;
        for (index, known) in self.blocks.iter_mut().enumerate() {
            if known.shown.is_none() {
                continue;
            }
            if index == block {
                return end + gap;
            }
            end += gap + known.height_or_guess(view, text_size).points;
            gap = GAP;
        }
        end
    }
}
